pub mod export;
pub mod indexed;
pub mod timing;
pub mod vcd;

use crate::file::read_exact_at;
use silogic_signal::{SampleSlice, SampleWidth, Samples};
pub use silogic_signal::{channel_enabled, channel_indices};
use std::{
    fs::File,
    io::{BufReader, BufWriter, Read, Seek, Write},
    ops::{Range, RangeInclusive},
    path::Path,
    sync::Arc,
};
use zerocopy::{
    FromBytes, Immutable, IntoBytes, Unaligned,
    byteorder::little_endian::{U16, U32, U64},
};

pub(crate) const MAX_IN_MEMORY_SAMPLES: usize = 64_000_000;
const NATIVE_SAMPLE_RATES: RangeInclusive<u64> = 1..=800_000_000;
const EXPORT_CHECKPOINT_SAMPLES: usize = 16_384;
const MAX_SIGROK_METADATA_BYTES: u64 = 128 * 1024;
const BLOCK: usize = 32;
const LEGACY_MAGIC: [u8; 8] = *b"SILOGIC1";
const MASKED_MAGIC: [u8; 8] = *b"SILOGIC2";
const MAGIC: [u8; 8] = *b"SILOGIC3";
const TRIGGER_MAGIC: [u8; 8] = *b"SILOGIC5";
const COMPRESSED: u8 = 0x80;
const COMPRESSION_LEVEL: i32 = 1;

// Fixed prefix shared by native capture versions 1, 2, 3 and 5.
#[derive(FromBytes, IntoBytes, Immutable, Unaligned)]
#[repr(C)]
struct NativeHeader {
    magic: [u8; 8],
    rate: U64,
    samples: U64,
    channels: u8,
}

const _: () = assert!(size_of::<NativeHeader>() == 25);

fn channel_mask(count: usize) -> u16 {
    ((1u32 << count) - 1) as u16
}

#[derive(Clone, Copy)]
pub enum SampleQuery {
    Equal(u16, u16),
    Different(u16, u16),
}

impl SampleQuery {
    fn matches(self, sample: u16) -> bool {
        match self {
            Self::Equal(mask, value) => sample & mask == value,
            Self::Different(mask, value) => sample & mask != value,
        }
    }

    fn possible(self, (high, low): Summary) -> bool {
        match self {
            Self::Equal(mask, value) => ((value & !high) | (!value & low)) & mask == 0,
            Self::Different(mask, value) => ((high ^ value) | (low ^ value)) & mask != 0,
        }
    }
}

#[derive(Clone)]
pub struct Capture {
    pub title: String,
    pub rate: u64,
    pub names: Vec<String>,
    pub enabled_channels: u16,
    pub trigger_sample: Option<usize>,
    data: Data,
}

impl Capture {
    pub fn new(title: String, rate: u64, names: Vec<String>, samples: impl Into<Samples>) -> Self {
        let samples = samples.into();
        let summaries = Summaries::new(samples.block_summaries::<BLOCK>());
        Self {
            title,
            rate,
            enabled_channels: channel_mask(names.len()),
            trigger_sample: None,
            names,
            data: Data::Memory { samples, summaries },
        }
    }

    pub fn len(&self) -> usize {
        match &self.data {
            Data::Memory { samples, .. } => samples.len(),
            Data::Disk(recording) => recording.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_indexed(&self) -> bool {
        matches!(self.data, Data::Disk(_))
    }

    pub fn interrupted(&self) -> bool {
        matches!(&self.data, Data::Disk(recording) if recording.interrupted())
    }

    pub fn background_reader(self: &Arc<Self>) -> std::io::Result<Arc<Self>> {
        match &self.data {
            Data::Memory { .. } => Ok(self.clone()),
            Data::Disk(recording) => Ok(Arc::new(Self {
                data: Data::Disk(Arc::new(recording.fork_reader()?)),
                ..self.as_ref().clone()
            })),
        }
    }

    pub fn read_error(&self) -> Option<String> {
        match &self.data {
            Data::Memory { .. } => None,
            Data::Disk(recording) => recording.error(),
        }
    }

    #[cfg(test)]
    fn memory_samples(&self) -> &Samples {
        match &self.data {
            Data::Memory { samples, .. } => samples,
            Data::Disk(_) => panic!("expected in-memory capture"),
        }
    }

    pub fn channel_count(&self) -> usize {
        self.enabled_channels.count_ones() as usize
    }

    pub fn retain_channels(&mut self, wanted: u16) -> Result<(), String> {
        if wanted == 0 || wanted & self.enabled_channels != wanted {
            return Err("The capture is missing a selected digital input.".into());
        }
        self.enabled_channels = wanted;
        Ok(())
    }

    pub fn mask(&self, index: usize) -> u16 {
        let index = index.min(self.len() - 1);
        match &self.data {
            Data::Memory { samples, .. } => samples.value(index),
            Data::Disk(recording) => recording.mask(index),
        }
    }

    pub fn bit(&self, index: usize, channel: usize) -> bool {
        self.mask(index) & (1 << channel) != 0
    }

    pub fn next_change(&self, index: usize, mask: u16) -> Option<usize> {
        self.next_change_before(index, mask, self.len())
    }

    pub fn next_change_before(&self, index: usize, mask: u16, end: usize) -> Option<usize> {
        if mask == 0 || index >= end.saturating_sub(1) {
            return None;
        }
        match &self.data {
            Data::Memory { samples, summaries } => {
                summaries.find_change(samples, index + 1, end, mask, samples.value(index) & mask)
            }
            Data::Disk(recording) => recording.next_change(index, mask, end),
        }
    }

    pub fn search(
        &self,
        range: Range<usize>,
        query: SampleQuery,
        backwards: bool,
        cancelled: &impl Fn() -> bool,
    ) -> Option<usize> {
        let range = range.start..range.end.min(self.len());
        match &self.data {
            Data::Memory { samples, summaries } => {
                summaries.search(samples, range, query, backwards, cancelled)
            }
            Data::Disk(recording) => recording.search(range, query, backwards, cancelled),
        }
    }

    pub fn previous_edge(&self, at: usize, mask: u16, limit: usize) -> Option<usize> {
        let at = at.min(self.len() - 1);
        self.search(
            limit..at,
            SampleQuery::Different(mask, self.mask(at) & mask),
            true,
            &|| false,
        )
        .map(|sample| sample + 1)
    }

    fn visit_changes(
        &self,
        range: Range<usize>,
        mut checkpoint: impl FnMut(usize) -> std::io::Result<()>,
        mut visit: impl FnMut(usize, u16) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let mut previous = None;
        let mut block = |base, samples: &Samples, summaries: &Summaries<BLOCK>| {
            let mut first = range.start.saturating_sub(base);
            let end = (range.end - base).min(samples.len());
            checkpoint(base + first)?;
            let mut next_checkpoint = first.saturating_add(EXPORT_CHECKPOINT_SAMPLES);
            let mask = self.enabled_channels;
            while first < end {
                let sample = match previous {
                    None => first,
                    Some(value) => {
                        let Some(sample) = summaries.find_change(samples, first, end, mask, value)
                        else {
                            break;
                        };
                        sample
                    }
                };
                let value = samples.value(sample) & mask;
                if sample >= next_checkpoint {
                    checkpoint(base + sample)?;
                    next_checkpoint = sample.saturating_add(EXPORT_CHECKPOINT_SAMPLES);
                }
                visit(base + sample, value)?;
                previous = Some(value);
                first = sample + 1;
            }
            Ok(())
        };
        match &self.data {
            Data::Memory { samples, summaries } => block(0, samples, summaries),
            Data::Disk(recording) => recording.visit_blocks(range.clone(), block),
        }?;
        checkpoint(range.end)
    }

    fn visit_samples(
        &self,
        range: Range<usize>,
        mut visit: impl FnMut(usize, SampleSlice<'_>) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let mut block = |base, samples: &Samples, _: &Summaries<BLOCK>| {
            let first = range.start.saturating_sub(base);
            let end = (range.end - base).min(samples.len());
            for start in (first..end).step_by(EXPORT_CHECKPOINT_SAMPLES) {
                visit(
                    base + start,
                    samples.slice(start..(start + EXPORT_CHECKPOINT_SAMPLES).min(end)),
                )?;
            }
            Ok(())
        };
        match &self.data {
            Data::Memory { samples, summaries } => block(0, samples, summaries),
            Data::Disk(recording) => recording.visit_blocks(range.clone(), block),
        }
    }

    pub fn overview_activity(&self, start: usize, end: usize) -> u16 {
        let (high, low) = match &self.data {
            Data::Memory { samples, summaries } => summaries.samples(samples, start, end),
            Data::Disk(recording) => recording.overview(start, end),
        };
        (high ^ low) & self.enabled_channels
    }

    /// Bits that stay high, and bits that change, over the displayed interval.
    pub fn bucket(&self, start: usize, end: usize) -> (u16, u16) {
        let (high, low) = match &self.data {
            Data::Memory { samples, summaries } => summaries.samples(samples, start, end),
            Data::Disk(recording) => recording.bucket(start, end),
        };
        (low, (high ^ low) & self.enabled_channels)
    }

    pub fn save(&self, file: &mut File) -> Result<(), String> {
        if self
            .trigger_sample
            .is_some_and(|sample| sample > self.len())
        {
            return Err("Trigger is outside the capture".into());
        }
        let samples = match &self.data {
            Data::Memory { samples, .. } => samples,
            Data::Disk(recording) => {
                return recording.save(file).map_err(|error| error.to_string());
            }
        };
        let mut writer = BufWriter::new(file);
        (|| -> std::io::Result<()> {
            let payload = samples.bytes();
            let compression = choose_compression(payload)?;
            let flags = if compression.is_some() { COMPRESSED } else { 0 };
            let format = samples.width() as u8 | flags;
            let magic = if self.trigger_sample.is_some() {
                TRIGGER_MAGIC
            } else {
                MAGIC
            };
            let header = NativeHeader {
                magic,
                rate: self.rate.into(),
                samples: (samples.len() as u64).into(),
                channels: self.names.len() as u8,
            };
            writer.write_all(header.as_bytes())?;
            writer.write_all(U16::new(self.enabled_channels).as_bytes())?;
            writer.write_all(&[format])?;
            if let Some(sample) = self.trigger_sample {
                writer.write_all(U64::new(sample as u64).as_bytes())?;
            }
            for name in &self.names {
                let mut end = name.len().min(255);
                while !name.is_char_boundary(end) {
                    end -= 1;
                }
                writer.write_all(&[end as u8])?;
                writer.write_all(&name.as_bytes()[..end])?;
            }
            if let Some((mut compressor, buffer)) = compression {
                let operation = zstd::stream::raw::Encoder::with_context(compressor.context_mut());
                let stream =
                    zstd::stream::zio::Writer::with_output_buffer(buffer, &mut writer, operation);
                let mut encoder = zstd::stream::write::Encoder::with_writer(stream);
                encoder.include_checksum(true)?;
                encoder.write_all(payload)?;
                encoder.finish()?;
            } else {
                writer.write_all(payload)?;
                writer.write_all(U32::new(crc32fast::hash(payload)).as_bytes())?;
            }
            writer.flush()
        })()
        .map_err(|e| e.to_string())
    }
}

#[derive(Clone)]
enum Data {
    Memory {
        samples: Samples,
        summaries: Summaries<BLOCK>,
    },
    Disk(Arc<indexed::Recording>),
}

type Summary = (u16, u16);

fn combine((high, low): Summary, (other_high, other_low): Summary) -> Summary {
    (high | other_high, low & other_low)
}

#[derive(Clone)]
struct Summaries<const TILE: usize> {
    levels: Vec<Vec<Summary>>,
}

impl<const TILE: usize> Summaries<TILE> {
    fn new(mut tiles: Vec<Summary>) -> Self {
        let mut levels = Vec::new();
        while tiles.len() > 1 {
            let parents = tiles
                .chunks(BLOCK)
                .map(|span| span.iter().copied().fold((0, u16::MAX), combine))
                .collect();
            levels.push(tiles);
            tiles = parents;
        }
        levels.push(tiles);
        Self { levels }
    }

    fn range(&self, mut first: usize, end: usize) -> Summary {
        let mut summary = (0, u16::MAX);
        while first < end {
            let (span, value) = self.span(first, end, |_| true);
            summary = combine(summary, value);
            first += span;
        }
        summary
    }

    fn span(&self, first: usize, end: usize, accept: impl Fn(Summary) -> bool) -> (usize, Summary) {
        let mut span = 1usize;
        let mut value = self.levels[0][first];
        for level in &self.levels[1..] {
            let Some(larger) = span.checked_mul(BLOCK) else {
                break;
            };
            if larger > end - first || !first.is_multiple_of(larger) {
                break;
            }
            let candidate = level[first / larger];
            if !accept(candidate) {
                break;
            }
            value = candidate;
            span = larger;
        }
        (span, value)
    }

    fn differs(&self, index: usize, mask: u16, value: u16) -> bool {
        let (high, low) = self.levels[0][index];
        ((high ^ value) | (low ^ value)) & mask != 0
    }

    fn candidate(&self, tiles: Range<usize>, query: SampleQuery, backwards: bool) -> Option<usize> {
        let Range { start, end } = tiles;
        if backwards {
            let mut stop = end;
            while stop > start {
                if query.possible(self.levels[0][stop - 1]) {
                    return Some(stop - 1);
                }
                let mut span = 1;
                for level in &self.levels[1..] {
                    let larger = span * BLOCK;
                    if larger > stop - start || !stop.is_multiple_of(larger) {
                        break;
                    }
                    if query.possible(level[stop / larger - 1]) {
                        break;
                    }
                    span = larger;
                }
                stop -= span;
            }
        } else {
            let mut start = start;
            while start < end {
                if query.possible(self.levels[0][start]) {
                    return Some(start);
                }
                start += self.span(start, end, |summary| !query.possible(summary)).0;
            }
        }
        None
    }

    fn search(
        &self,
        samples: &Samples,
        mut range: Range<usize>,
        query: SampleQuery,
        backwards: bool,
        cancelled: &impl Fn() -> bool,
    ) -> Option<usize> {
        while range.start < range.end && !cancelled() {
            let tile = self.candidate(
                range.start / TILE..range.end.div_ceil(TILE),
                query,
                backwards,
            )?;
            let start = range.start.max(tile * TILE);
            let end = range.end.min((tile + 1) * TILE);
            if backwards {
                if let Some(at) = (start..end)
                    .rev()
                    .find(|&at| query.matches(samples.value(at)))
                {
                    return Some(at);
                }
                range.end = start;
            } else {
                if let Some(at) = (start..end).find(|&at| query.matches(samples.value(at))) {
                    return Some(at);
                }
                range.start = end;
            }
        }
        None
    }

    fn skip_equal(&self, mut first: usize, end: usize, mask: u16, value: u16) -> usize {
        while first < end && !self.differs(first, mask, value) {
            first += self
                .span(first, end, |(high, low)| {
                    ((high ^ value) | (low ^ value)) & mask == 0
                })
                .0;
        }
        first
    }

    fn samples(&self, samples: &Samples, start: usize, end: usize) -> Summary {
        let end = end.min(samples.len());
        let first = start.div_ceil(TILE);
        let last = end / TILE;
        let fold = |result, lo, hi| {
            samples
                .slice(lo..hi)
                .iter()
                .fold(result, |summary, value| combine(summary, (value, value)))
        };
        if first >= last {
            return fold((0, u16::MAX), start, end);
        }
        let result = self.range(first, last);
        let result = fold(result, start, first * TILE);
        fold(result, last * TILE, end)
    }

    fn find_change(
        &self,
        samples: &Samples,
        mut start: usize,
        end: usize,
        mask: u16,
        value: u16,
    ) -> Option<usize> {
        while start < end {
            let first = start / TILE;
            if !self.differs(first, mask, value) {
                let next = self.skip_equal(first, end.div_ceil(TILE), mask, value);
                start = next.saturating_mul(TILE);
                continue;
            }
            let limit = ((first + 1) * TILE).min(end);
            if let Some(hit) = samples
                .slice(start..limit)
                .iter()
                .position(|sample| sample & mask != value)
            {
                return Some(start + hit);
            }
            start = limit;
        }
        None
    }
}

fn choose_compression(
    payload: &[u8],
) -> std::io::Result<Option<(zstd::bulk::Compressor<'static>, Vec<u8>)>> {
    const SPAN: usize = 16 * 1024;
    if payload.len() < 32 {
        return Ok(None);
    }
    // Probe across the recording so a quiet prefix or a short burst does not
    // dictate the encoding. Keep the original packed bytes for noisy captures.
    let span = payload.len().min(SPAN);
    let probes = payload.len().div_ceil(SPAN).min(8);
    let mut compressor = zstd::bulk::Compressor::new(COMPRESSION_LEVEL)?;
    // Reuse this workspace for the stream when a probe finds useful compression.
    let mut output = Vec::with_capacity(zstd::zstd_safe::CCtx::out_size());
    for index in 0..probes {
        let start = (payload.len() - span) * index / (probes - 1).max(1);
        let compressed =
            compressor.compress_to_buffer(&payload[start..start + span], &mut output)?;
        if compressed < span * 15 / 16 {
            output.clear();
            return Ok(Some((compressor, output)));
        }
        output.clear();
    }
    Ok(None)
}

pub fn open(path: &Path) -> Result<Arc<Capture>, String> {
    let filename = path
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let file = File::open(path).map_err(|e| e.to_string())?;
    let capture = if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("sr"))
    {
        read_sigrok(file, filename, false)?
    } else {
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        open_native(file, filename, 0..size).map_err(|e| e.to_string())?
    };
    Ok(Arc::new(capture))
}

pub fn open_native(mut file: File, title: String, range: Range<u64>) -> std::io::Result<Capture> {
    if range.end.saturating_sub(range.start) < size_of::<NativeHeader>() as u64
        || range.end > file.metadata()?.len()
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Invalid native capture extent",
        ));
    }
    let base = range.start;
    let size = range.end - base;
    let mut magic = [0; 8];
    read_exact_at(&file, &mut magic, base)?;
    if magic == indexed::MAGIC {
        let (recording, rate, enabled_channels) = indexed::Recording::open(file, base, size)?;
        Ok(Capture {
            title,
            rate,
            names: (0..u16::BITS).map(|pin| format!("D{pin}")).collect(),
            enabled_channels,
            trigger_sample: None,
            data: Data::Disk(Arc::new(recording)),
        })
    } else {
        file.seek(std::io::SeekFrom::Start(base))?;
        read_native(file.take(size), title)
    }
}

fn read_native(file: impl Read, title: String) -> std::io::Result<Capture> {
    use std::io::{Error, ErrorKind};
    let mut r = BufReader::new(file);
    let header = NativeHeader::read_from_io(&mut r)?;
    let rate = header.rate.get();
    let count = header.samples.get();
    let channels = usize::from(header.channels);
    if !matches!(
        header.magic,
        LEGACY_MAGIC | MASKED_MAGIC | MAGIC | TRIGGER_MAGIC
    ) || !NATIVE_SAMPLE_RATES.contains(&rate)
        || !(1..=MAX_IN_MEMORY_SAMPLES as u64).contains(&count)
        || !(1..=16).contains(&channels)
    {
        return Err(Error::new(
            ErrorKind::InvalidData,
            "Invalid SiLogic capture header",
        ));
    }
    let mut enabled = channel_mask(channels);
    if header.magic != LEGACY_MAGIC {
        enabled = U16::read_from_io(&mut r)?.get();
        if enabled == 0 || enabled & !channel_mask(channels) != 0 {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Invalid digital input selection",
            ));
        }
    }
    let has_trigger = header.magic == TRIGGER_MAGIC;
    let packed = header.magic == MAGIC || has_trigger;
    let (width, compressed) = if packed {
        let mut value = [0];
        r.read_exact(&mut value)?;
        let width = SampleWidth::from_bits(value[0] & !COMPRESSED)
            .ok_or_else(|| Error::new(ErrorKind::InvalidData, "Invalid SiLogic sample width"))?;
        (width, value[0] & COMPRESSED != 0)
    } else {
        (SampleWidth::Word, false)
    };
    let trigger_sample = if has_trigger {
        let sample = U64::read_from_io(&mut r)?.get();
        if sample > count {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Trigger is outside the capture",
            ));
        }
        Some(sample as usize)
    } else {
        None
    };
    let mut names = Vec::new();
    for _ in 0..channels {
        let mut length = [0];
        r.read_exact(&mut length)?;
        let mut text = vec![0; length[0] as usize];
        r.read_exact(&mut text)?;
        names.push(String::from_utf8_lossy(&text).into_owned());
    }
    let count = count as usize;
    let bytes = if compressed {
        let mut decoder = zstd::stream::read::Decoder::with_buffer(r)?;
        decoder.window_log_max(26)?;
        read_payload(decoder, width.byte_len(count), false)?
    } else {
        read_payload(r, width.byte_len(count), packed)?
    };
    let samples = Samples::from_packed(width, count, bytes).unwrap();
    let mut capture = Capture::new(title, rate, names, samples);
    capture.enabled_channels = enabled;
    capture.trigger_sample = trigger_sample;
    Ok(capture)
}

fn read_payload(mut reader: impl Read, size: usize, check_crc: bool) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes
        .try_reserve_exact(size)
        .map_err(std::io::Error::other)?;
    reader.by_ref().take(size as u64).read_to_end(&mut bytes)?;
    if bytes.len() != size {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "Capture is missing samples",
        ));
    }
    if check_crc && U32::read_from_io(&mut reader)?.get() != crc32fast::hash(&bytes) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "Capture checksum does not match.",
        ));
    }
    if reader.read(&mut [0])? != 0 {
        return Err(std::io::Error::other(
            "Capture contains more samples than expected.",
        ));
    }
    Ok(bytes)
}

pub(crate) fn sigrok_fields(
    archive: &mut zip::ZipArchive<File>,
) -> Result<std::collections::HashMap<String, String>, String> {
    let mut metadata = String::new();
    archive
        .by_name("metadata")
        .map_err(|e| e.to_string())?
        .take(MAX_SIGROK_METADATA_BYTES)
        .read_to_string(&mut metadata)
        .map_err(|e| e.to_string())?;
    let mut fields = std::collections::HashMap::new();
    let mut first_device = false;
    let mut devices = 0;
    for line in metadata.lines().map(str::trim) {
        if line.starts_with('[') {
            first_device = line.starts_with("[device ");
            devices += usize::from(first_device);
        } else if first_device && let Some((key, value)) = line.split_once('=') {
            fields.insert(key.trim().to_owned(), value.trim().to_owned());
        }
    }
    if devices != 1 {
        return Err("Choose a capture with one digital device.".into());
    }
    Ok(fields)
}

pub(crate) fn sigrok_chunks(archive: &zip::ZipArchive<File>, prefix: &str) -> Vec<(u64, String)> {
    let mut chunks: Vec<_> = archive
        .file_names()
        .filter_map(|file| {
            if file == prefix {
                Some((0, file.to_owned()))
            } else {
                Some((
                    file.strip_prefix(prefix)?
                        .strip_prefix('-')?
                        .parse::<u64>()
                        .ok()?,
                    file.to_owned(),
                ))
            }
        })
        .collect();
    chunks.sort_unstable();
    chunks
}

pub(crate) fn sigrok_label(value: &str) -> String {
    let mut name = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            name.push(ch);
            continue;
        }
        let escaped = match chars.next() {
            Some('s') => ' ',
            Some('n') => '\n',
            Some('r') => '\r',
            Some('t') => '\t',
            Some('\\') | None => '\\',
            Some(ch) => {
                name.push('\\');
                ch
            }
        };
        name.push(escaped);
    }
    name
}

pub(crate) fn read_sigrok(file: File, title: String, allow_mixed: bool) -> Result<Capture, String> {
    let mut archive =
        zip::ZipArchive::new(file).map_err(|e| format!("Cannot open Sigrok capture: {e}"))?;
    let fields = sigrok_fields(&mut archive)?;
    let field = |key| fields.get(key).map(String::as_str).unwrap_or_default();
    if !allow_mixed
        && fields
            .get("total analog")
            .is_some_and(|value| value.parse::<usize>().ok() != Some(0))
    {
        return Err(
            "This Sigrok session contains analog channels. Open it in the trace viewer.".into(),
        );
    }
    let rate = parse_rate(field("samplerate"))
        .filter(|rate| NATIVE_SAMPLE_RATES.contains(rate))
        .ok_or("The capture has no supported sample rate.")?;
    let channels = field("total probes")
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=16).contains(n))
        .ok_or("Expected 1–16 digital channels.")?;
    let unit = field("unitsize")
        .parse::<usize>()
        .ok()
        .filter(|n| (1..=2).contains(n))
        .ok_or("Unsupported Sigrok sample width.")?;
    let prefix = field("capturefile");
    if prefix.is_empty() {
        return Err("The capture has no digital sample data.".into());
    }
    let encoded_channels = channel_mask(channels.min(unit * 8));
    let mut declared = 0;
    let names = (0..channels)
        .map(|pin| {
            let probe = format!("probe{}", pin + 1);
            if let Some(label) = fields.get(probe.as_str()) {
                declared |= 1 << pin;
                if !label.is_empty() && label.parse::<usize>().ok() != Some(pin) {
                    return sigrok_label(label);
                }
            }
            format!("D{pin}")
        })
        .collect();
    if declared & !encoded_channels != 0 {
        return Err("Sigrok sample width cannot represent the recorded digital inputs.".into());
    }
    let chunks = sigrok_chunks(&archive, prefix);
    let mut samples = Samples::new(if unit == 1 {
        SampleWidth::Byte
    } else {
        SampleWidth::Word
    });
    for (_, chunk) in chunks {
        read_samples(
            archive.by_name(&chunk).map_err(|e| e.to_string())?,
            MAX_IN_MEMORY_SAMPLES,
            &mut samples,
        )
        .map_err(|e| e.to_string())?;
    }
    if samples.is_empty() {
        return Err("The capture contains no samples.".into());
    }
    let mut capture = Capture::new(title, rate, names, samples);
    capture.enabled_channels = if declared == 0 {
        encoded_channels
    } else {
        declared
    };
    Ok(capture)
}

fn read_samples(mut reader: impl Read, limit: usize, samples: &mut Samples) -> std::io::Result<()> {
    let width = samples.width();
    let unit = width.byte_len(1);
    let mut packet = vec![0; 128 * 1024];
    let mut carry = 0;
    loop {
        let read = reader.read(&mut packet[carry..])?;
        if read == 0 {
            break;
        }
        let total = read + carry;
        let whole = total / unit * unit;
        if samples.len() + whole / unit > limit {
            return Err(std::io::Error::other(format!(
                "Capture exceeds {limit} samples."
            )));
        }
        samples.append(SampleSlice::from_bytes(width, &packet[..whole]).unwrap());
        carry = total - whole;
        if carry != 0 {
            packet[0] = packet[whole];
        }
    }
    if carry != 0 {
        return Err(std::io::Error::other("Incomplete digital sample."));
    }
    Ok(())
}

pub(crate) fn parse_rate(value: &str) -> Option<u64> {
    let value = value.trim().to_ascii_lowercase();
    let value = value.strip_suffix("hz").unwrap_or(&value).trim_end();
    let (number, multiplier) = match value.chars().last()? {
        'g' => (&value[..value.len() - 1], 1e9),
        'm' => (&value[..value.len() - 1], 1e6),
        'k' => (&value[..value.len() - 1], 1e3),
        _ => (value, 1.0),
    };
    let rate = number.trim().parse::<f64>().ok()? * multiplier;
    (rate >= 1.0 && rate < u64::MAX as f64).then_some(rate as u64)
}

pub fn demo() -> Arc<Capture> {
    let mut samples = vec![0b0101_0111; 48_000];
    fn set(samples: &mut [u16], a: usize, b: usize, pin: usize, high: bool) {
        for s in &mut samples[a..b] {
            if high {
                *s |= 1 << pin;
            } else {
                *s &= !(1 << pin);
            }
        }
    }
    for (offset, bytes) in [
        (1_900, b"READY".as_slice()),
        (15_200, b"OK 42".as_slice()),
        (30_000, b"TEMP=24".as_slice()),
        (41_000, b"OK".as_slice()),
    ] {
        for (i, &byte) in bytes.iter().enumerate() {
            let start = offset + i * 1_080;
            for bit in 0..10 {
                let high = bit == 9 || (bit > 0 && byte & (1 << (bit - 1)) != 0);
                let a = start + (bit as f64 * 104.1667).round() as usize;
                let b = start + ((bit + 1) as f64 * 104.1667).round() as usize;
                set(&mut samples, a, b, 0, high);
            }
        }
    }
    for (offset, bytes) in [
        (3_200, [0x90, 0x00, 0x18]),
        (18_300, [0x91, 0x19, 0x80]),
        (33_200, [0x90, 0x01, 0x60]),
    ] {
        set(&mut samples, offset, offset + 28, 1, false);
        let mut t = offset + 28;
        for byte in bytes {
            for bit in (0..9).rev() {
                let high = bit != 0 && byte & (1 << (bit - 1)) != 0;
                set(&mut samples, t, t + 196, 1, high);
                set(&mut samples, t, t + 98, 2, false);
                set(&mut samples, t + 98, t + 196, 2, true);
                t += 196;
            }
        }
        set(&mut samples, t, t + 98, 1, false);
        set(&mut samples, t, t + 49, 2, false);
    }
    for (offset, bytes) in [
        (7_600, [0x9F, 0xEF, 0x40, 0x18]),
        (23_000, [0x03, 0x00, 0x28, 0xA5]),
        (36_700, [0x05, 0x00, 0x02, 0x00]),
    ] {
        set(&mut samples, offset, offset + 5_420, 6, false);
        for (i, byte) in bytes.into_iter().enumerate() {
            for bit in 0..8 {
                let a = offset + 160 + i * 1_280 + bit * 160;
                set(&mut samples, a + 80, a + 160, 3, true);
                set(&mut samples, a, a + 160, 4, byte & (128 >> bit) != 0);
                set(&mut samples, a, a + 160, 5, i > 0 && (0xC8 >> bit) & 1 != 0);
            }
        }
    }
    for (a, b) in [(7150, 13200), (22400, 28500), (36100, 42300)] {
        set(&mut samples, a, b, 7, true);
    }
    let names = [
        "UART TX", "I²C SDA", "I²C SCL", "SPI CLK", "SPI MOSI", "SPI MISO", "SPI CS", "INT",
    ];
    Arc::new(Capture::new(
        "Bench bring-up".into(),
        12_000_000,
        names.map(str::to_owned).to_vec(),
        samples,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_summary_keeps_a_one_sample_pulse_at_a_block_boundary() {
        let mut samples = vec![0; 4 * BLOCK * BLOCK + 5];
        samples[BLOCK * BLOCK] = 1 << 12;
        let capture = Capture::new(
            "Pulse".into(),
            200_000_000,
            (0..16).map(|pin| format!("D{pin}")).collect(),
            samples,
        );
        assert_eq!(capture.next_change(0, 1 << 12), Some(BLOCK * BLOCK));
        assert_eq!(
            capture.next_change(BLOCK * BLOCK, 1 << 12),
            Some(BLOCK * BLOCK + 1)
        );
        assert_eq!(capture.next_change(0, 1), None);
        assert_eq!(capture.overview_activity(0, capture.len()), 1 << 12);
        assert_eq!(
            capture.overview_activity(BLOCK * BLOCK, BLOCK * BLOCK + 1),
            0
        );
    }

    #[test]
    fn sigrok_reads_deflated_chunks_in_numeric_order() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("signal.sr");
        let archive = File::create(&path).unwrap();
        let mut zip = zip::ZipWriter::new(archive);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("metadata", options).unwrap();
        zip.write_all(b"[global]\nsigrok version=0.6.0\n[device 1]\ncapturefile=logic-1\n            total probes=16\nsamplerate=10 MHz\nprobe1=Trigger\nprobe14=D13\nunitsize=2\n").unwrap();
        zip.start_file("logic-1-10", options).unwrap();
        zip.write_all(&[3, 32]).unwrap();
        zip.start_file("logic-1-2", options).unwrap();
        zip.write_all(&[1, 2]).unwrap();
        zip.finish().unwrap();
        let capture = open(&path).unwrap();
        assert_eq!(capture.rate, 10_000_000);
        assert_eq!(capture.names[0], "Trigger");
        assert_eq!(capture.names[15], "D15");
        assert_eq!(capture.enabled_channels, 1 | (1 << 13));
        assert_eq!(capture.channel_count(), 2);
        assert_eq!(capture.mask(0), 0x0201);
        assert_eq!(capture.mask(1), 0x2003);
        assert!(capture.bit(1, 13));
        let copy = folder.path().join("copy.silogic");
        crate::write_atomic(&copy, |file| capture.save(file)).unwrap();
        let restored = open(&copy).unwrap();
        assert_eq!(restored.names, capture.names);
        assert_eq!(restored.enabled_channels, capture.enabled_channels);
        assert_eq!(restored.memory_samples(), capture.memory_samples());
    }

    #[test]
    fn older_native_files_enable_each_stored_input() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("legacy.silogic");
        let mut file = File::create(&path).unwrap();
        file.write_all(&LEGACY_MAGIC).unwrap();
        file.write_all(&5_000_000u64.to_le_bytes()).unwrap();
        file.write_all(&2u64.to_le_bytes()).unwrap();
        file.write_all(&[2, 2, b'D', b'0', 2, b'D', b'1']).unwrap();
        file.write_all(&[0, 0, 2, 0]).unwrap();
        let capture = open(&path).unwrap();
        assert_eq!(capture.enabled_channels, 0b11);
        assert_eq!(capture.trigger_sample, None);
        assert!(capture.bit(1, 1));
    }

    #[test]
    fn triggered_captures_preserve_sample_boundaries_and_reject_invalid_metadata() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("trigger.silogic");
        for (count, trigger) in [(3, 0), (130_001, 123_456), (130_001, 130_001)] {
            let mut original = Capture::new(
                "trigger".into(),
                100_000_000,
                vec!["D0".into()],
                vec![0; count],
            );
            original.trigger_sample = Some(trigger);
            original.save(&mut File::create(&path).unwrap()).unwrap();
            let reopened = open(&path).unwrap();
            assert_eq!(reopened.trigger_sample, Some(trigger));
            assert_eq!(reopened.memory_samples(), original.memory_samples());
            assert_eq!(&std::fs::read(&path).unwrap()[..8], &TRIGGER_MAGIC);
        }
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[28..36].copy_from_slice(&u64::MAX.to_le_bytes());
        std::fs::write(&path, &bytes).unwrap();
        assert!(open(&path).err().unwrap().contains("Trigger is outside"));
    }

    #[test]
    fn older_masked_files_keep_their_full_sample_words() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("masked.silogic");
        let mut file = File::create(&path).unwrap();
        file.write_all(&MASKED_MAGIC).unwrap();
        file.write_all(&5_000_000u64.to_le_bytes()).unwrap();
        file.write_all(&2u64.to_le_bytes()).unwrap();
        file.write_all(&[2, 2, 0, 2, b'D', b'0', 2, b'D', b'1'])
            .unwrap();
        file.write_all(&[0x01, 0x80, 0x02, 0x00]).unwrap();
        let capture = open(&path).unwrap();
        assert_eq!(capture.enabled_channels, 0b10);
        assert_eq!(capture.mask(0), 0x8001);
        assert_eq!(capture.mask(1), 2);
    }

    #[test]
    fn compressed_capture_preserves_odd_sample_counts_and_checks_the_complete_frame() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("packed.silogic");
        let mut values = vec![0; 100_001];
        values[32] = 4;
        values[100_000] = 8;
        let mut capture = Capture::new(
            "Sparse".into(),
            5_000_000,
            vec!["A".into(), "B".into(), "C".into(), "D".into()],
            values,
        );
        capture.enabled_channels = 0b1100;
        capture.save(&mut File::create(&path).unwrap()).unwrap();
        let restored = open(&path).unwrap();
        assert_eq!(restored.names, capture.names);
        assert_eq!(restored.enabled_channels, capture.enabled_channels);
        assert_eq!(restored.memory_samples(), capture.memory_samples());
        assert_eq!(restored.next_change(31, 0xf), Some(32));
        assert_eq!(restored.overview_activity(99_999, 100_001), 8);

        let contents = std::fs::read(&path).unwrap();
        assert!(contents.len() < 1024);
        assert_ne!(contents[27] & COMPRESSED, 0);
        std::fs::write(&path, &contents[..contents.len() - 1]).unwrap();
        assert!(open(&path).is_err());
    }

    #[test]
    fn reusing_the_probe_preserves_the_original_zstd_frame() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("reference.silogic");
        for count in [10_001, 524_289] {
            let bytes = (0..count)
                .map(|i| ((i / 51) ^ (i / 173) ^ (i / 601)) as u8)
                .collect();
            let samples = Samples::from_packed(SampleWidth::Byte, count, bytes).unwrap();
            let capture = Capture::new("Reference".into(), 5_000_000, vec!["D0".into()], samples);
            capture.save(&mut File::create(&path).unwrap()).unwrap();

            let mut reference =
                zstd::stream::write::Encoder::new(Vec::new(), COMPRESSION_LEVEL).unwrap();
            reference.include_checksum(true).unwrap();
            reference
                .write_all(capture.memory_samples().bytes())
                .unwrap();
            let frame = reference.finish().unwrap();
            let encoded = std::fs::read(&path).unwrap();
            assert!(
                encoded.ends_with(&frame),
                "different frame for {count} samples"
            );
            assert_eq!(
                open(&path).unwrap().memory_samples(),
                capture.memory_samples()
            );
        }
    }

    #[test]
    fn noisy_capture_uses_packed_bytes_and_detects_corruption() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("noise.silogic");
        let mut state = 0x12345678u32;
        let bytes: Vec<_> = (0..64 * 1024)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                state as u8
            })
            .collect();
        let samples = Samples::from_packed(SampleWidth::Word, bytes.len() / 2, bytes).unwrap();
        let capture = Capture::new(
            "Noise".into(),
            5_000_000,
            (0..16).map(|pin| format!("D{pin}")).collect(),
            samples,
        );
        capture.save(&mut File::create(&path).unwrap()).unwrap();
        let mut contents = std::fs::read(&path).unwrap();
        assert_eq!(contents[27] & COMPRESSED, 0);
        assert!(contents.len() < capture.memory_samples().bytes().len() + 100);
        assert_eq!(
            open(&path).unwrap().memory_samples(),
            capture.memory_samples()
        );
        let in_payload = contents.len() - 5;
        contents[in_payload] ^= 1;
        std::fs::write(&path, contents).unwrap();
        assert!(open(&path).is_err());
    }
}
