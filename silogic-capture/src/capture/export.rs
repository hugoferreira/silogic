use super::{Capture, EXPORT_CHECKPOINT_SAMPLES, channel_indices, vcd};
use std::io::{self, Seek, Write};
use std::ops::Range;
use zip::{ZipWriter, write::SimpleFileOptions};

pub use super::vcd::ExportProgress;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Vcd,
    Sigrok,
    Csv,
    Binary,
}

impl Format {
    pub const ALL: [Self; 4] = [Self::Vcd, Self::Sigrok, Self::Csv, Self::Binary];

    pub fn extension(self) -> &'static str {
        match self {
            Self::Vcd => "vcd",
            Self::Sigrok => "sr",
            Self::Csv => "csv",
            Self::Binary => "bin",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Vcd => "VCD",
            Self::Sigrok => "Sigrok session",
            Self::Csv => "Raw CSV",
            Self::Binary => "Packed binary",
        }
    }

    pub fn write(
        self,
        capture: &Capture,
        range: Range<usize>,
        aliases: &[String],
        mut output: impl Write + Seek,
        progress: Option<&ExportProgress>,
    ) -> io::Result<()> {
        if capture.rate == 0
            || capture.enabled_channels == 0
            || range.is_empty()
            || range.end > capture.len()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Waveform export needs an enabled input and a nonempty range within the capture",
            ));
        }
        let checkpoint =
            |sample| progress.map_or(Ok(()), |progress| progress.checkpoint(sample - range.start));
        checkpoint(range.start)?;
        match self {
            Self::Vcd => vcd::write(capture, range.clone(), aliases, &mut output, progress)?,
            Self::Sigrok => write_sigrok(capture, range.clone(), aliases, &mut output, checkpoint)?,
            Self::Csv => write_csv(capture, range.clone(), aliases, &mut output, checkpoint)?,
            Self::Binary => write_binary(capture, range.clone(), &mut output, checkpoint)?,
        }
        output.flush()?;
        checkpoint(range.end)
    }
}

fn label<'a>(capture: &'a Capture, aliases: &'a [String], pin: usize) -> &'a str {
    aliases
        .get(pin)
        .filter(|name| !name.is_empty())
        .unwrap_or(&capture.names[pin])
}

fn write_csv(
    capture: &Capture,
    range: Range<usize>,
    aliases: &[String],
    mut output: impl Write,
    mut checkpoint: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<()> {
    let pins: Vec<_> = channel_indices(capture.enabled_channels).collect();
    {
        let mut writer = csv::Writer::from_writer(&mut output);
        writer.write_record(
            ["sample", "time_s"]
                .into_iter()
                .chain(pins.iter().map(|&pin| label(capture, aliases, pin))),
        )?;
        writer.flush()?;
    }
    let first = range.start;
    capture.visit_samples(range, |start, samples| {
        checkpoint(start)?;
        for (offset, state) in samples.iter().enumerate() {
            let sample = start + offset - first;
            write!(
                output,
                "{sample},{:.15}",
                sample as f64 / capture.rate as f64
            )?;
            for &pin in &pins {
                output.write_all(&[b',', b'0' + ((state >> pin) & 1) as u8])?;
            }
            output.write_all(b"\n")?;
        }
        Ok(())
    })
}

fn probe_span(capture: &Capture) -> usize {
    (u16::BITS - capture.enabled_channels.leading_zeros()) as usize
}

fn unitsize(capture: &Capture) -> usize {
    probe_span(capture).div_ceil(8)
}

fn write_binary(
    capture: &Capture,
    range: Range<usize>,
    mut output: impl Write,
    mut checkpoint: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<()> {
    let unit = unitsize(capture);
    let mut bytes = Vec::with_capacity(EXPORT_CHECKPOINT_SAMPLES * size_of::<u16>());
    capture.visit_samples(range, |start, samples| {
        checkpoint(start)?;
        bytes.clear();
        for sample in samples.iter() {
            bytes.extend_from_slice(&(sample & capture.enabled_channels).to_le_bytes()[..unit]);
        }
        output.write_all(&bytes)
    })
}

fn write_sigrok(
    capture: &Capture,
    range: Range<usize>,
    aliases: &[String],
    output: impl Write + Seek,
    checkpoint: impl FnMut(usize) -> io::Result<()>,
) -> io::Result<()> {
    let mut zip = ZipWriter::new(output);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("version", options)?;
    zip.write_all(b"2")?;
    zip.start_file("metadata", options)?;
    writeln!(
        zip,
        "[global]\nsigrok version=0.6.0\n\n[device 1]\ncapturefile=logic-1"
    )?;
    writeln!(
        zip,
        "samplerate={} Hz\nunitsize={}\ntotal probes={}\ntotal analog=0",
        capture.rate,
        unitsize(capture),
        probe_span(capture)
    )?;
    for pin in channel_indices(capture.enabled_channels) {
        let name = label(capture, aliases, pin);
        let mut escaped = String::with_capacity(name.len());
        for ch in name.chars() {
            match ch {
                ' ' => escaped.push_str("\\s"),
                '\n' => escaped.push_str("\\n"),
                '\r' => escaped.push_str("\\r"),
                '\t' => escaped.push_str("\\t"),
                '\\' => escaped.push_str("\\\\"),
                _ => escaped.push(ch),
            }
        }
        writeln!(zip, "probe{}={escaped}", pin + 1)?;
    }
    let large = range.len() as u64 * unitsize(capture) as u64 >= u32::MAX as u64;
    zip.start_file("logic-1-1", options.large_file(large))?;
    write_binary(capture, range, &mut zip, checkpoint)?;
    zip.finish()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn the_raw_formats_preserve_sparse_pins_and_the_selected_sample_boundaries() {
        let mut capture = Capture::new(
            "Waveform".into(),
            1_000_000,
            (0..10).map(|pin| format!("D{pin}")).collect(),
            vec![1, 514, 513, 0],
        );
        capture.retain_channels(513).unwrap();
        let mut binary = Cursor::new(Vec::new());
        Format::Binary
            .write(&capture, 1..3, &[], &mut binary, None)
            .unwrap();
        assert_eq!(binary.into_inner(), [0, 2, 1, 2]);

        let mut csv = Cursor::new(Vec::new());
        Format::Csv
            .write(&capture, 1..3, &["A,B".into()], &mut csv, None)
            .unwrap();
        assert_eq!(
            String::from_utf8(csv.into_inner()).unwrap(),
            "sample,time_s,\"A,B\",D9\n0,0.000000000000000,0,1\n1,0.000001000000000,1,1\n"
        );

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("waveform.sr");
        Format::Sigrok
            .write(
                &capture,
                1..3,
                &[" SPI\\MOSI\n".into()],
                std::fs::File::create(&path).unwrap(),
                None,
            )
            .unwrap();
        let reopened = super::super::open(&path).unwrap();
        assert_eq!(reopened.enabled_channels, 513);
        assert_eq!(reopened.rate, capture.rate);
        assert_eq!(reopened.names[0], " SPI\\MOSI\n");
        assert_eq!(reopened.len(), 2);
        assert_eq!([reopened.mask(0), reopened.mask(1)], [512, 513]);
    }
}
