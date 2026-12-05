use slogic_usb::{SampleWidth, Samples};
use std::{
    fs::File,
    io::{self, Seek, Write},
    ops::Range,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
};
use zerocopy::{
    FromBytes, FromZeros, Immutable, IntoBytes, KnownLayout, Unaligned,
    byteorder::little_endian::{U16, U32, U64},
};

use super::{BLOCK, SampleQuery, Summaries, Summary, channel_mask, combine};

mod space;
pub(crate) use space::Space;

pub(super) const MAGIC: [u8; 8] = *b"SILOGIC4";
pub(crate) const CHUNK_BYTES: usize = 512 * 1024;
pub(crate) const TILE: usize = 1024;
const CACHE_BLOCKS: usize = 12;
const HEADER_BYTES: u64 = size_of::<RecordingHeader>() as u64;
const COMPRESSED: u32 = 1 << 31;

pub(crate) fn chunk_samples(width: SampleWidth) -> usize {
    CHUNK_BYTES * 8 / width as usize
}

// A page commits up to 64 MiB of wire data; only one page's index is buffered.
const INDEX_BLOCKS: usize = 128;
const PAGE_HEADER: u64 = size_of::<PageHeader>() as u64;
const INDEX_RESERVE: usize = 64 * 1024;

#[derive(FromBytes, IntoBytes, Immutable, Unaligned)]
#[repr(C)]
struct RecordingHeader {
    magic: [u8; 8],
    rate: U64,
    samples: U64,
    last_page: U64,
    enabled: U16,
    width: u8,
    interrupted: u8,
}

#[derive(FromBytes, IntoBytes, Immutable, Unaligned)]
#[repr(C)]
struct PageHeader {
    previous_page: U64,
    first_data: U64,
    first_sample: U64,
    compressed_bytes: U32,
    checksum: U32,
}

#[derive(FromBytes, IntoBytes, Immutable, KnownLayout, Unaligned)]
#[repr(C)]
struct BlockEntry {
    size_flags: U32,
    checksum: U32,
}

const _: () = {
    assert!(HEADER_BYTES == 36);
    assert!(PAGE_HEADER == 32);
    assert!(size_of::<BlockEntry>() == 8);
};

pub(crate) struct Writer {
    file: tempfile::NamedTempFile,
    reserve: Option<File>,
    width: SampleWidth,
    rate: u64,
    enabled: u16,
    offset: u64,
    count: usize,
    checkpoint: Checkpoint,
    finished_block: bool,
    compressor: zstd::bulk::Compressor<'static>,
    encoded: Vec<u8>,
    entries: Vec<u8>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct WriterUsage {
    pub samples: usize,
    pub memory: usize,
    pub space: Space,
}

struct Checkpoint {
    page: u64,
    end: u64,
    samples: usize,
}

impl Writer {
    pub(crate) fn new(
        folder: &Path,
        width: SampleWidth,
        rate: u64,
        enabled: u16,
    ) -> io::Result<Self> {
        let mut file = tempfile::Builder::new()
            .prefix("recording-")
            .suffix(".silogic")
            .tempfile_in(folder)?;
        file.write_all(&[0; HEADER_BYTES as usize])?;
        // Free this space before sealing the header if the volume fills.
        let mut reserve = tempfile::tempfile_in(folder)?;
        reserve.write_all(&[0; INDEX_RESERVE])?;
        Ok(Self {
            file,
            reserve: Some(reserve),
            width,
            rate,
            enabled,
            offset: HEADER_BYTES,
            count: 0,
            checkpoint: Checkpoint {
                page: 0,
                end: HEADER_BYTES,
                samples: 0,
            },
            finished_block: false,
            compressor: zstd::bulk::Compressor::new(1)?,
            encoded: Vec::with_capacity(zstd::zstd_safe::compress_bound(CHUNK_BYTES)),
            entries: Vec::with_capacity(INDEX_BLOCKS * (8 + chunk_samples(width) / TILE * 4)),
        })
    }

    pub(crate) fn inputs(&self) -> u16 {
        self.enabled
    }

    #[cfg(test)]
    pub(crate) fn push(&mut self, samples: &Samples) -> io::Result<()> {
        self.push_with_summaries(samples, |_, _| {})
    }

    pub(crate) fn push_with_summaries(
        &mut self,
        samples: &Samples,
        mut visit: impl FnMut(usize, Summary),
    ) -> io::Result<()> {
        if self.finished_block
            || samples.is_empty()
            || samples.width() != self.width
            || samples.len() > chunk_samples(self.width)
        {
            return Err(invalid("Invalid recording block"));
        }
        let raw = samples.bytes();
        self.encoded.clear();
        // Reuse the compressor and its output allocation across all blocks.
        self.compressor.compress_to_buffer(raw, &mut self.encoded)?;
        let (payload, flag) = if self.encoded.len() < raw.len() {
            (self.encoded.as_slice(), COMPRESSED)
        } else {
            (raw, 0)
        };
        let count = self
            .count
            .checked_add(samples.len())
            .ok_or_else(|| invalid("Recording is too large for this platform"))?;
        self.file.write_all(payload)?;
        let entry = BlockEntry {
            size_flags: (payload.len() as u32 | flag).into(),
            checksum: crc32fast::hash(raw).into(),
        };
        self.entries.extend_from_slice(entry.as_bytes());
        let mut remaining = samples.len();
        samples.for_each_block_summary::<TILE>(|(high, low)| {
            self.entries
                .extend_from_slice([U16::new(high), U16::new(low)].as_bytes());
            let count = remaining.min(TILE);
            remaining -= count;
            visit(count, (high, low));
        });
        self.offset += payload.len() as u64;
        self.count = count;
        self.finished_block = samples.len() != chunk_samples(self.width);
        if self.checkpoint.samples == 0
            || self.count - self.checkpoint.samples >= INDEX_BLOCKS * chunk_samples(self.width)
        {
            self.commit()?;
        }
        Ok(())
    }

    fn commit(&mut self) -> io::Result<()> {
        if self.entries.is_empty() {
            return Ok(());
        }
        self.encoded.clear();
        self.encoded
            .reserve(zstd::zstd_safe::compress_bound(self.entries.len()));
        self.compressor
            .compress_to_buffer(&self.entries, &mut self.encoded)?;
        let header = PageHeader {
            previous_page: self.checkpoint.page.into(),
            first_data: self.checkpoint.end.into(),
            first_sample: (self.checkpoint.samples as u64).into(),
            compressed_bytes: (self.encoded.len() as u32).into(),
            checksum: crc32fast::hash(&self.entries).into(),
        };
        self.file.write_all(header.as_bytes())?;
        self.file.write_all(&self.encoded)?;
        let end = self.offset + PAGE_HEADER + self.encoded.len() as u64;
        self.checkpoint = Checkpoint {
            page: self.offset,
            end,
            samples: self.count,
        };
        self.offset = end;
        self.entries.clear();
        Ok(())
    }

    pub(crate) fn usage(&mut self) -> WriterUsage {
        let mut space = Space::inspect(self.file.as_file()).unwrap_or(Space {
            file_bytes: self.offset,
            allocated_bytes: None,
        });
        if let Some(reserve) = &self.reserve {
            space.allocated_bytes = space
                .allocated_bytes
                .zip(
                    Space::inspect(reserve)
                        .ok()
                        .and_then(|space| space.allocated_bytes),
                )
                .map(|(file, reserve)| file.saturating_add(reserve));
        }
        WriterUsage {
            samples: self.count,
            memory: self.encoded.capacity()
                + self.entries.capacity()
                + self.compressor.context_mut().sizeof(),
            space,
        }
    }

    pub(crate) fn finish(
        mut self,
        interrupted: bool,
        fault: Option<io::Error>,
        mut report: impl FnMut(WriterUsage),
    ) -> io::Result<(Option<tempfile::NamedTempFile>, Option<io::Error>)> {
        drop(self.reserve.take());
        let fault = fault.or_else(|| self.commit().err());
        if self.checkpoint.samples == 0 {
            return match fault {
                Some(error) => Err(error),
                None => Ok((None, None)),
            };
        }
        if fault.is_some() {
            self.file.as_file().set_len(self.checkpoint.end)?;
            self.offset = self.checkpoint.end;
            self.count = self.checkpoint.samples;
        }
        self.file.rewind()?;
        let header = RecordingHeader {
            magic: MAGIC,
            rate: self.rate.into(),
            samples: (self.checkpoint.samples as u64).into(),
            last_page: self.checkpoint.page.into(),
            enabled: self.enabled.into(),
            width: self.width as u8,
            interrupted: u8::from(interrupted || fault.is_some()),
        };
        self.file.write_all(header.as_bytes())?;
        report(self.usage());
        self.file.as_file().sync_data()?;
        Ok((Some(self.file), fault))
    }
}

struct Block {
    offset: u64,
    size: usize,
    compressed: bool,
    crc: u32,
}

pub(super) struct Recording {
    source: Arc<Source>,
    cache: Mutex<Cache>,
}

struct Source {
    file: File,
    base: u64,
    file_len: u64,
    width: SampleWidth,
    count: usize,
    blocks: Vec<Block>,
    summaries: Summaries<TILE>,
    interrupted: bool,
}

struct DecodedBlock {
    block: usize,
    samples: Samples,
    summaries: Summaries<BLOCK>,
}

struct Cache {
    blocks: Vec<DecodedBlock>,
    encoded: Vec<u8>,
    decoder: zstd::bulk::Decompressor<'static>,
    error: Option<(usize, String)>,
}

impl Recording {
    pub(super) fn open(mut file: File, base: u64, file_len: u64) -> io::Result<(Self, u64, u16)> {
        if file_len < HEADER_BYTES {
            return Err(invalid("Incomplete recording header"));
        }
        let header = RecordingHeader::read_from_io(&mut file)?;
        let rate = header.rate.get();
        let count = usize::try_from(header.samples.get())
            .map_err(|_| invalid("Recording is too large for this platform"))?;
        let index_offset = header.last_page.get();
        let enabled = header.enabled.get();
        let width = SampleWidth::from_bits(header.width)
            .ok_or_else(|| invalid("Invalid recording sample width"))?;
        if header.magic != MAGIC
            || header.interrupted & !1 != 0
            || !(1..=800_000_000).contains(&rate)
            || count == 0
            || !(HEADER_BYTES..file_len).contains(&index_offset)
            || enabled == 0
            || enabled & !channel_mask(width as usize) != 0
        {
            return Err(invalid("Invalid indexed capture header"));
        }

        let (blocks, summaries) = read_index(&file, base, file_len, width, count, index_offset)?;
        let source = Source {
            file,
            base,
            file_len,
            width,
            count,
            blocks,
            summaries,
            interrupted: header.interrupted != 0,
        };
        Ok((Self::reader(Arc::new(source))?, rate, enabled))
    }

    fn reader(source: Arc<Source>) -> io::Result<Self> {
        let mut decoder = zstd::bulk::Decompressor::new()?;
        decoder.set_parameter(zstd::zstd_safe::DParameter::WindowLogMax(20))?;
        Ok(Self {
            source,
            cache: Mutex::new(Cache {
                blocks: Vec::with_capacity(CACHE_BLOCKS),
                encoded: Vec::new(),
                decoder,
                error: None,
            }),
        })
    }

    pub(super) fn fork_reader(&self) -> io::Result<Self> {
        Self::reader(self.source.clone())
    }

    pub(super) fn interrupted(&self) -> bool {
        self.source.interrupted
    }

    pub(super) fn len(&self) -> usize {
        self.source.count
    }

    fn cached(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn block<'a>(&self, cache: &'a mut Cache, block: usize) -> Option<&'a DecodedBlock> {
        if let Some(position) = cache.blocks.iter().rposition(|entry| entry.block == block) {
            cache.blocks[position..].rotate_left(1);
            return cache.blocks.last();
        }
        if cache
            .error
            .as_ref()
            .is_some_and(|(failed, _)| *failed == block)
        {
            return None;
        }
        match self.load_block(cache, block) {
            Ok(decoded) => {
                if cache.blocks.len() == CACHE_BLOCKS {
                    cache.blocks.remove(0);
                }
                cache.blocks.push(decoded);
                cache.blocks.last()
            }
            Err(error) => {
                cache.error = Some((
                    block,
                    format!("Could not read recording block {}: {error}", block + 1),
                ));
                None
            }
        }
    }

    fn load_block(&self, cache: &mut Cache, block: usize) -> io::Result<DecodedBlock> {
        let entry = &self.source.blocks[block];
        let per_block = chunk_samples(self.source.width);
        let count = per_block.min(self.source.count - block * per_block);
        let expected = self.source.width.byte_len(count);
        let bytes = if entry.compressed {
            cache.encoded.resize(entry.size, 0);
            read_at(
                &self.source.file,
                &mut cache.encoded,
                self.source.base + entry.offset,
            )?;
            cache.decoder.decompress(&cache.encoded, expected)?
        } else {
            let mut bytes = vec![0; entry.size];
            read_at(
                &self.source.file,
                &mut bytes,
                self.source.base + entry.offset,
            )?;
            bytes
        };
        if crc32fast::hash(&bytes) != entry.crc {
            return Err(invalid("Sample checksum failed"));
        }
        let samples = Samples::from_packed(self.source.width, count, bytes)
            .ok_or_else(|| invalid("Sample count did not match index"))?;
        let summaries = Summaries::new(samples.block_summaries::<BLOCK>());
        Ok(DecodedBlock {
            block,
            samples,
            summaries,
        })
    }

    pub(super) fn mask(&self, index: usize) -> u16 {
        let per_block = chunk_samples(self.source.width);
        self.block(&mut self.cached(), index / per_block)
            .map_or(0, |entry| entry.samples.value(index % per_block))
    }

    pub(super) fn exact(&self, start: usize, end: usize) -> Summary {
        debug_assert!(start < end && end <= self.source.count);
        let first = start.div_ceil(TILE);
        let last = end / TILE;
        if first >= last {
            return self.detail(start, end);
        }
        let mut result = self.source.summaries.range(first, last);
        if !start.is_multiple_of(TILE) {
            result = combine(result, self.detail(start, first * TILE));
        }
        if !end.is_multiple_of(TILE) {
            result = combine(result, self.detail(last * TILE, end));
        }
        result
    }

    fn detail(&self, mut start: usize, end: usize) -> Summary {
        let mut result = (0, u16::MAX);
        let per_block = chunk_samples(self.source.width);
        let mut cache = self.cached();
        while start < end {
            let offset = start % per_block;
            let span = (per_block - offset).min(end - start);
            let Some(entry) = self.block(&mut cache, start / per_block) else {
                return (0, 0);
            };
            result = combine(
                result,
                entry
                    .summaries
                    .samples(&entry.samples, offset, offset + span),
            );
            start += span;
        }
        result
    }

    pub(super) fn overview(&self, start: usize, end: usize) -> Summary {
        self.source
            .summaries
            .range(start / TILE, end.div_ceil(TILE))
    }

    pub(super) fn bucket(&self, start: usize, end: usize) -> Summary {
        if end - start >= TILE {
            self.overview(start, end)
        } else {
            self.exact(start, end)
        }
    }

    pub(super) fn next_change(&self, mut index: usize, mask: u16, end: usize) -> Option<usize> {
        let original = self.mask(index) & mask;
        let per_block = chunk_samples(self.source.width);
        index += 1;
        while index < end {
            let tile = index / TILE;
            if !self.source.summaries.differs(tile, mask, original) {
                let next =
                    self.source
                        .summaries
                        .skip_equal(tile, end.div_ceil(TILE), mask, original);
                index = next.saturating_mul(TILE);
                continue;
            }
            let tile_end = ((tile + 1).saturating_mul(TILE)).min(end);
            let mut cache = self.cached();
            let entry = self.block(&mut cache, index / per_block)?;
            let base = index / per_block * per_block;
            if let Some(hit) = entry.summaries.find_change(
                &entry.samples,
                index - base,
                tile_end - base,
                mask,
                original,
            ) {
                return Some(base + hit);
            }
            index = tile_end;
        }
        None
    }

    pub(super) fn error(&self) -> Option<String> {
        self.cached().error.as_ref().map(|(_, error)| error.clone())
    }

    pub(super) fn search(
        &self,
        mut range: Range<usize>,
        query: SampleQuery,
        backwards: bool,
        cancelled: &impl Fn() -> bool,
    ) -> Option<usize> {
        let per_block = chunk_samples(self.source.width);
        let mut cache = self.cached();
        while range.start < range.end && !cancelled() {
            let tile = self.source.summaries.candidate(
                range.start / TILE..range.end.div_ceil(TILE),
                query,
                backwards,
            )?;
            let block = tile * TILE / per_block;
            let base = block * per_block;
            let start = range.start.max(base);
            let end = range.end.min(base + per_block);
            let entry = self.block(&mut cache, block)?;
            if let Some(hit) = entry.summaries.search(
                &entry.samples,
                start - base..end - base,
                query,
                backwards,
                cancelled,
            ) {
                return Some(base + hit);
            }
            if backwards {
                range.end = start;
            } else {
                range.start = end;
            }
        }
        None
    }

    pub(super) fn visit_blocks(
        &self,
        range: Range<usize>,
        mut visit: impl FnMut(usize, &Samples, &Summaries<BLOCK>) -> io::Result<()>,
    ) -> io::Result<()> {
        let per_block = chunk_samples(self.source.width);
        for index in range.start / per_block..range.end.div_ceil(per_block) {
            let mut cache = self.cached();
            match self.block(&mut cache, index) {
                Some(block) => visit(index * per_block, &block.samples, &block.summaries)?,
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        cache.error.as_ref().unwrap().1.clone(),
                    ));
                }
            }
        }
        Ok(())
    }

    pub(super) fn save(&self, destination: &mut File) -> io::Result<()> {
        let mut buffer = vec![0; CHUNK_BYTES];
        let mut offset = 0;
        while offset < self.source.file_len {
            let size = (self.source.file_len - offset).min(CHUNK_BYTES as u64) as usize;
            read_at(
                &self.source.file,
                &mut buffer[..size],
                self.source.base + offset,
            )?;
            destination.write_all(&buffer[..size])?;
            offset += size as u64;
        }
        Ok(())
    }
}

struct Page {
    index: u64,
    first_data: u64,
    samples: usize,
    size: usize,
    crc: u32,
}

fn read_index(
    file: &File,
    base: u64,
    file_len: u64,
    width: SampleWidth,
    count: usize,
    mut index: u64,
) -> io::Result<(Vec<Block>, Summaries<TILE>)> {
    let per_block = chunk_samples(width);
    let mut pages = Vec::new();
    let mut end_offset = file_len;
    let mut end_sample = count;
    while index != 0 {
        if index < HEADER_BYTES || end_offset.saturating_sub(index) <= PAGE_HEADER {
            return Err(invalid("Invalid index page offset"));
        }
        let mut header = PageHeader::new_zeroed();
        read_at(file, header.as_mut_bytes(), base + index)?;
        let previous = header.previous_page.get();
        let first_data = header.first_data.get();
        let first_sample = usize::try_from(header.first_sample.get())
            .map_err(|_| invalid("Invalid index page sample count"))?;
        let size = header.compressed_bytes.get() as usize;
        if first_data < HEADER_BYTES
            || first_data >= index
            || first_sample >= end_sample
            || !first_sample.is_multiple_of(per_block)
            || end_sample - first_sample > INDEX_BLOCKS * per_block
            || size as u64 != end_offset - index - PAGE_HEADER
            || (previous == 0 && (first_data != HEADER_BYTES || first_sample != 0))
            || (previous != 0 && (previous >= first_data || first_sample == 0))
        {
            return Err(invalid("Invalid index page"));
        }
        pages.push(Page {
            index,
            first_data,
            samples: end_sample - first_sample,
            size,
            crc: header.checksum.get(),
        });
        end_sample = first_sample;
        end_offset = first_data;
        index = previous;
    }

    let mut blocks = Vec::new();
    let mut tiles = Vec::new();
    let mut encoded = Vec::new();
    let mut entries = Vec::new();
    let mut decoder = zstd::bulk::Decompressor::new()?;
    decoder.set_parameter(zstd::zstd_safe::DParameter::WindowLogMax(20))?;
    for page in pages.into_iter().rev() {
        let entries_size = page.samples.div_ceil(per_block) * size_of::<BlockEntry>()
            + page.samples.div_ceil(TILE) * size_of::<[U16; 2]>();
        if page.size > zstd::zstd_safe::compress_bound(entries_size) {
            return Err(invalid("Invalid compressed index size"));
        }
        encoded.resize(page.size, 0);
        read_at(file, &mut encoded, base + page.index + PAGE_HEADER)?;
        entries.resize(entries_size, 0);
        let size = decoder.decompress_to_buffer(&encoded, &mut entries)?;
        if size != entries_size || crc32fast::hash(&entries) != page.crc {
            return Err(invalid("Index page checksum failed"));
        }
        let mut offset = page.first_data;
        let mut entries = entries.as_slice();
        for start in (0..page.samples).step_by(per_block) {
            let samples = per_block.min(page.samples - start);
            let (entry, rest) = BlockEntry::ref_from_prefix(entries)
                .map_err(|_| invalid("Missing recording block entry"))?;
            let (summaries, rest) =
                <[[U16; 2]]>::ref_from_prefix_with_elems(rest, samples.div_ceil(TILE))
                    .map_err(|_| invalid("Missing waveform summaries"))?;
            entries = rest;
            let flags = entry.size_flags.get();
            let size = (flags & !COMPRESSED) as usize;
            let compressed = flags & COMPRESSED != 0;
            let expected = width.byte_len(samples);
            if size == 0
                || size > expected
                || (!compressed && size != expected)
                || size as u64 > page.index - offset
            {
                return Err(invalid("Invalid recording block offset or length"));
            }
            blocks.push(Block {
                offset,
                size,
                compressed,
                crc: entry.checksum.get(),
            });
            offset += size as u64;
            for &[high, low] in summaries {
                let (high, low) = (high.get(), low.get());
                if low & !high != 0 || high & !channel_mask(width as usize) != 0 {
                    return Err(invalid("Invalid waveform summary"));
                }
                tiles.push((high, low));
            }
        }
        if offset != page.index {
            return Err(invalid("Unexpected recording index length"));
        }
    }
    Ok((blocks, Summaries::new(tiles)))
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(unix)]
pub(crate) fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    file.read_exact_at(buffer, offset)
}

#[cfg(windows)]
pub(crate) fn read_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buffer.is_empty() {
        match file.seek_read(buffer, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(read) => {
                buffer = &mut buffer[read..];
                offset += read as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
