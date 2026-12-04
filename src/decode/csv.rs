use super::{Decoder, Event, Protocol, Scope, visit};
use crate::capture::{Capture, indexed::read_at};
use std::{
    cmp::Reverse,
    collections::BinaryHeap,
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Read, Seek, Write},
    ops::Range,
    path::Path,
};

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
    mut output: impl Write,
    cancelled: &impl Fn() -> bool,
) -> io::Result<()> {
    writeln!(output, "Start (s),End (s),Protocol,Value,Details,Decoder")?;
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
            row(&mut output, capture.rate, &event, true)
        })?;
    } else if !active.is_empty() {
        let file = tempfile::tempfile_in(folder)?;
        let mut spool = BufWriter::with_capacity(64 * 1024, &file);
        let mut ranges = Vec::with_capacity(active.len());
        let mut start = 0;
        let mut line = Vec::new();
        for (index, decoder) in active {
            scan(index, decoder, &mut |event| {
                line.clear();
                row(&mut line, capture.rate, &event, true)?;
                spool.write_all(&(event.start as u64).to_le_bytes())?;
                spool.write_all(&(line.len() as u32).to_le_bytes())?;
                spool.write_all(&line)
            })?;
            let end = spool.stream_position()?;
            ranges.push(start..end);
            start = end;
        }
        merge(&file, ranges, &mut output, cancelled)?;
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

pub fn row(
    mut output: impl Write,
    rate: u64,
    row: &Event,
    include_decoder: bool,
) -> io::Result<()> {
    write!(
        output,
        "{:.12},{:.12},{},\"{}\",\"{}\"",
        row.start as f64 / rate as f64,
        row.end as f64 / rate as f64,
        row.protocol.name(),
        row.value.replace('"', "\"\""),
        row.detail.replace('"', "\"\"")
    )?;
    if include_decoder {
        write!(output, ",{}", row.decoder + 1)?;
    }
    writeln!(output)
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let mut result = Vec::new();
        all(
            &capture,
            &[a, b],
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
    }
}
