use super::{Decoder, Event, Protocol, Scope, visit};
use crate::capture::{Capture, indexed::read_at};
use ::csv::Writer;
use std::{
    cell::RefCell,
    cmp::Reverse,
    collections::BinaryHeap,
    fmt::Write as _,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write},
    ops::Range,
    path::Path,
};

const HEADER: [&str; 6] = [
    "Start (s)",
    "End (s)",
    "Protocol",
    "Value",
    "Details",
    "Decoder",
];

pub fn displayed(output: impl Write, rate: u64, events: &[Event]) -> io::Result<()> {
    let mut output = Writer::from_writer(output);
    output.write_record(&HEADER[..5])?;
    let mut fields = Fields::default();
    for event in events {
        fields.write(&mut output, rate, event, false)?;
    }
    output.flush()
}

pub struct Selection {
    pub range: Option<Range<usize>>,
    pub protocol: Option<Protocol>,
    pub text: String,
}

pub fn all(
    capture: &Capture,
    decoders: &[Decoder],
    selection: &Selection,
    folder: &Path,
    output: impl Write,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    let mut output = Writer::from_writer(output);
    output.write_record(HEADER)?;
    let mut fields = Fields::default();
    let active = decoders
        .iter()
        .enumerate()
        .filter(|(_, decoder)| {
            decoder.enabled
                && decoder.valid(capture.enabled_channels)
                && selection
                    .protocol
                    .is_none_or(|protocol| decoder.protocol == protocol)
        })
        .collect::<Vec<_>>();
    let scope = selection
        .range
        .as_ref()
        .map_or(Scope::Full, |range| Scope::Time(range.clone()));
    let scan = |index, decoder, emit: &mut dyn FnMut(Event) -> io::Result<()>| {
        let mut result = Ok(());
        visit(capture, decoder, index, &scope, cancelled, |event| {
            if event.matches(None, &selection.text) {
                result = emit(event);
            }
            result.is_ok()
        });
        result?;
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        capture.read_error().map_or(Ok(()), |error| {
            Err(io::Error::new(io::ErrorKind::InvalidData, error))
        })
    };
    if let [(index, decoder)] = active.as_slice() {
        scan(*index, decoder, &mut |event| {
            fields.write(&mut output, capture.rate, &event, true)
        })?;
    } else if !active.is_empty() {
        let mut output = output.into_inner().map_err(|error| error.into_error())?;
        let file = tempfile::tempfile_in(folder)?;
        let mut spool = BufWriter::with_capacity(64 * 1024, &file);
        let mut ranges = Vec::with_capacity(active.len());
        let mut start = 0;
        let mut records = Writer::from_writer(RecordBuffer::default());
        for (index, decoder) in active {
            scan(index, decoder, &mut |event| {
                fields.write(&mut records, capture.rate, &event, true)?;
                records.flush()?;
                let mut line = records.get_ref().0.borrow_mut();
                spool.write_all(&(event.start as u64).to_le_bytes())?;
                let length = u32::try_from(line.len()).map_err(io::Error::other)?;
                spool.write_all(&length.to_le_bytes())?;
                spool.write_all(&line)?;
                line.clear();
                Ok(())
            })?;
            let end = spool.stream_position()?;
            ranges.push(start..end);
            start = end;
        }
        merge(&file, ranges, &mut output, cancelled)?;
        return output.flush();
    }
    output.flush()
}

fn merge(
    file: &File,
    ranges: Vec<Range<u64>>,
    mut output: impl Write,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    let mut readers = ranges
        .into_iter()
        .map(|range| BufReader::new(Window { file, range }))
        .collect::<Vec<_>>();
    let mut queue = BinaryHeap::new();
    for (index, reader) in readers.iter_mut().enumerate() {
        if let Some(time) = next_time(reader)? {
            queue.push(Reverse((time, index)));
        }
    }
    let mut line = Vec::new();
    while let Some(Reverse((_, index))) = queue.pop() {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let reader = &mut readers[index];
        let mut length = [0; 4];
        reader.read_exact(&mut length)?;
        line.resize(u32::from_le_bytes(length) as usize, 0);
        reader.read_exact(&mut line)?;
        output.write_all(&line)?;
        if let Some(time) = next_time(reader)? {
            queue.push(Reverse((time, index)));
        }
    }
    Ok(())
}

fn next_time(reader: &mut impl BufRead) -> io::Result<Option<u64>> {
    if reader.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let mut time = [0; 8];
    reader.read_exact(&mut time)?;
    Ok(Some(u64::from_le_bytes(time)))
}

struct Window<'a> {
    file: &'a File,
    range: Range<u64>,
}

impl Read for Window<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = (buf.len() as u64).min(self.range.end - self.range.start) as usize;
        if count != 0 {
            read_at(self.file, &mut buf[..count], self.range.start)?;
            self.range.start += count as u64;
        }
        Ok(count)
    }
}

#[derive(Default)]
struct Fields {
    start: String,
    end: String,
    decoder: String,
}

impl Fields {
    fn write(
        &mut self,
        output: &mut Writer<impl Write>,
        rate: u64,
        event: &Event,
        include_decoder: bool,
    ) -> io::Result<()> {
        self.start.clear();
        self.end.clear();
        write!(self.start, "{:.12}", event.start as f64 / rate as f64).unwrap();
        write!(self.end, "{:.12}", event.end as f64 / rate as f64).unwrap();
        if include_decoder {
            self.decoder.clear();
            write!(self.decoder, "{}", event.decoder + 1).unwrap();
        }
        let fields = [
            self.start.as_str(),
            &self.end,
            event.protocol.name(),
            &event.value,
            &event.detail,
            &self.decoder,
        ];
        output.write_record(&fields[..5 + usize::from(include_decoder)])?;
        Ok(())
    }
}

// The CSV writer exposes its sink by shared reference. Reuse a single record
// buffer so the merge can prefix each encoded row with its length and time.
#[derive(Default)]
struct RecordBuffer(RefCell<Vec<u8>>);

impl Write for RecordBuffer {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.get_mut().write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn displayed_csv_preserves_values_with_quotes_and_line_breaks() {
        let event = Event {
            start: 1,
            end: 3,
            decoder: 2,
            protocol: Protocol::I2c,
            value: "a,\"b\"".into(),
            detail: "first\rsecond\nthird".into(),
            warning: false,
            spi: None,
        };
        let mut bytes = Vec::new();
        displayed(&mut bytes, 8, std::slice::from_ref(&event)).unwrap();
        assert!(bytes.starts_with(b"Start (s),End (s),Protocol,Value,Details\n"));
        assert!(bytes.ends_with(b"\n"));
        let mut csv = ::csv::Reader::from_reader(bytes.as_slice());
        let row = csv.records().next().unwrap().unwrap();
        assert_eq!(
            row.iter().collect::<Vec<_>>(),
            [
                "0.125000000000",
                "0.375000000000",
                "I²C",
                &event.value,
                &event.detail
            ]
        );
        assert!(csv.records().next().is_none());
    }

    #[test]
    #[ignore = "profiles single-decoder and merged CSV exports"]
    fn profile_packet_csv() {
        const PACKETS: usize = 250_000;
        let capture = Capture::new(
            "Two SPI buses".into(),
            1_000_000,
            (0..4).map(|pin| format!("D{pin}")).collect(),
            [0, 15].repeat(PACKETS),
        );
        let mut a = Decoder::new(Protocol::Spi);
        a.bits = 1;
        let mut b = a.clone();
        b.pins = [2, 3, 16, 16];
        let decoders = [a, b];
        let selection = Selection {
            range: None,
            protocol: None,
            text: String::new(),
        };
        let dir = tempfile::tempdir().unwrap();
        for count in 1..=decoders.len() {
            for _ in 0..5 {
                let started = std::time::Instant::now();
                all(
                    &capture,
                    &decoders[..count],
                    &selection,
                    dir.path(),
                    BufWriter::new(io::sink()),
                    &|| false,
                )
                .unwrap();
                println!(
                    "{count} decoder(s), {} packets: {:.2} ms",
                    PACKETS * count,
                    started.elapsed().as_secs_f64() * 1000.0
                );
            }
        }
    }

    #[test]
    fn uncapped_csv_merges_decoder_times_and_keeps_stable_ties() {
        let capture = Capture::new(
            "Two SPI buses".into(),
            1_000_000,
            (0..4).map(|pin| format!("D{pin}")).collect(),
            vec![0, 3, 12, 0, 15, 0, 3],
        );
        let mut a = Decoder::new(Protocol::Spi);
        a.bits = 1;
        let mut b = a.clone();
        b.pins = [2, 3, 16, 16];
        let dir = tempfile::tempdir().unwrap();
        let selection = Selection {
            range: Some(2..7),
            protocol: Some(Protocol::Spi),
            text: "0x1".into(),
        };
        let decoders = [a, b];
        let mut result = Vec::new();
        all(
            &capture,
            &decoders,
            &selection,
            dir.path(),
            &mut result,
            &|| false,
        )
        .unwrap();
        let result = String::from_utf8(result).unwrap();
        let first_and_last = result
            .lines()
            .skip(1)
            .map(|row| {
                (
                    row.split(',').next().unwrap(),
                    row.rsplit(',').next().unwrap(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            first_and_last,
            [
                ("0.000002000000", "2"),
                ("0.000004000000", "1"),
                ("0.000004000000", "2"),
                ("0.000006000000", "1"),
            ]
        );
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);

        let path = dir.path().join("packets.csv");
        std::fs::write(&path, b"existing export").unwrap();
        let result = crate::library::write_atomic(&path, |file| {
            let error =
                all(&capture, &decoders, &selection, dir.path(), file, &|| true).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
            Err(error.to_string())
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"existing export");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }
}
