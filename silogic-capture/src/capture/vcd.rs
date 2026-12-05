use super::{Capture, channel_indices};
use std::io::{self, Write};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

const PS_PER_SECOND: u64 = 1_000_000_000_000;

pub struct ExportProgress {
    end: usize,
    sample: AtomicUsize,
    cancelled: AtomicBool,
}

impl ExportProgress {
    pub fn new(end: usize) -> Self {
        Self {
            end,
            sample: AtomicUsize::new(0),
            cancelled: AtomicBool::new(false),
        }
    }

    pub fn percent(&self) -> u8 {
        ((self.sample.load(Relaxed) as u128 * 100) / self.end.max(1) as u128) as u8
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Relaxed);
    }

    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Relaxed)
    }

    pub(super) fn checkpoint(&self, sample: usize) -> io::Result<()> {
        if self.cancelled() {
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        self.sample.store(sample, Relaxed);
        Ok(())
    }
}

pub fn write(
    capture: &Capture,
    range: Range<usize>,
    aliases: &[String],
    mut output: impl Write,
    progress: Option<&ExportProgress>,
) -> io::Result<()> {
    if capture.rate == 0 || range.is_empty() || range.end > capture.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "VCD export needs a nonempty range within the capture",
        ));
    }
    let units = [
        (1, "s"),
        (1_000, "ms"),
        (1_000_000, "us"),
        (1_000_000_000, "ns"),
        (PS_PER_SECOND, "ps"),
    ];
    let (ticks, magnitude, unit) = units
        .into_iter()
        .flat_map(|(ticks, unit)| {
            [
                (ticks / 100, 100, unit),
                (ticks / 10, 10, unit),
                (ticks, 1, unit),
            ]
        })
        .find(|(ticks, _, _)| *ticks != 0 && ticks % capture.rate == 0)
        .unwrap_or((PS_PER_SECOND, 1, "ps"));
    let rate = u128::from(capture.rate);
    let rounded = |sample: usize| (sample as u128 * u128::from(ticks) + rate / 2) / rate;
    let first = range.start;
    let end = u64::try_from(rounded(range.len())).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "Capture duration exceeds the VCD timestamp range",
        )
    })?;
    let integral_step = ticks
        .is_multiple_of(capture.rate)
        .then_some(ticks / capture.rate);
    let timestamp = |sample: usize| match integral_step {
        Some(step) => sample as u64 * step,
        None => rounded(sample) as u64,
    };
    let checkpoint =
        |sample| progress.map_or(Ok(()), |progress| progress.checkpoint(sample - first));
    checkpoint(first)?;
    writeln!(
        output,
        "$timescale {magnitude} {unit} $end\n$scope module SiLogic $end"
    )?;
    let mut seen = Vec::new();
    for pin in channel_indices(capture.enabled_channels) {
        let label = aliases
            .get(pin)
            .filter(|name| !name.is_empty())
            .unwrap_or(&capture.names[pin]);
        let mut name: String = label
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        if name.is_empty() || name.as_bytes()[0].is_ascii_digit() {
            name.insert_str(0, &format!("D{pin}_"));
        }
        while seen.contains(&name) {
            name.push('_');
        }
        writeln!(
            output,
            "$var wire 1 {} {name} $end",
            char::from(identifier(pin))
        )?;
        seen.push(name);
    }
    writeln!(output, "$upscope $end\n$enddefinitions $end")?;
    let mut previous = 0;
    capture.visit_changes(range, checkpoint, |sample, state| {
        let sample = sample - first;
        writeln!(output, "#{}", timestamp(sample))?;
        let mut changed = if sample == 0 {
            writeln!(output, "$dumpvars")?;
            capture.enabled_channels
        } else {
            state ^ previous
        };
        while changed != 0 {
            let pin = changed.trailing_zeros() as usize;
            let high = ((state >> pin) & 1) as u8;
            output.write_all(&[b'0' + high, identifier(pin), b'\n'])?;
            changed &= changed - 1;
        }
        if sample == 0 {
            writeln!(output, "$end")?;
        }
        previous = state;
        Ok(())
    })?;
    writeln!(output, "#{end}")
}

fn identifier(pin: usize) -> u8 {
    b'A' + pin as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_initial_state_sparse_inputs_and_exclusive_end_time() {
        let mut capture = Capture::new(
            "Example".into(),
            10_000_000,
            vec!["Data in".into(), "Disabled".into(), "Data_in".into()],
            vec![5, 7, 4, 1, 1],
        );
        capture.retain_channels(5).unwrap();
        let mut output = Vec::new();
        write(
            &capture,
            0..capture.len(),
            &["Data in".into()],
            &mut output,
            None,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "$timescale 100 ns $end\n$scope module SiLogic $end\n\
             $var wire 1 A Data_in $end\n$var wire 1 C Data_in_ $end\n\
             $upscope $end\n$enddefinitions $end\n#0\n$dumpvars\n1A\n1C\n$end\n\
             #2\n0A\n#3\n1A\n0C\n#5\n"
        );
    }

    #[test]
    fn cancellation_keeps_the_destination_and_cleans_up_partial_output() {
        struct CancelOnWrite<'a>(&'a mut std::fs::File, &'a ExportProgress);
        impl Write for CancelOnWrite<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.1.cancel();
                self.0.write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                self.0.flush()
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trace.vcd");
        std::fs::write(&path, b"previous trace").unwrap();
        let capture = Capture::new("test".into(), 10_000_000, vec!["D0".into()], vec![0, 1]);
        let progress = ExportProgress::new(capture.len());
        let result = crate::write_atomic(&path, |file| {
            let error = write(
                &capture,
                0..capture.len(),
                &[],
                CancelOnWrite(file, &progress),
                Some(&progress),
            )
            .unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Interrupted);
            Err(error.to_string())
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"previous trace");
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[test]
    fn selection_starts_at_zero_with_the_state_at_a_and_excludes_b() {
        let capture = Capture::new(
            "Selection".into(),
            10_000_000,
            vec!["D0".into(), "D1".into()],
            vec![0, 3, 2, 2, 1],
        );
        let mut output = Vec::new();
        let progress = ExportProgress::new(3);
        write(&capture, 1..4, &[], &mut output, Some(&progress)).unwrap();
        assert_eq!(progress.percent(), 100);
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "$timescale 100 ns $end\n$scope module SiLogic $end\n\
             $var wire 1 A D0 $end\n$var wire 1 B D1 $end\n\
             $upscope $end\n$enddefinitions $end\n#0\n$dumpvars\n1A\n1B\n$end\n#1\n0A\n#3\n"
        );
    }
}
