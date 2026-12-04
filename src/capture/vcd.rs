use super::{Capture, channel_indices};
use std::io::{self, Write};

const PS_PER_SECOND: u64 = 1_000_000_000_000;

pub fn write(capture: &Capture, aliases: &[String], mut output: impl Write) -> io::Result<()> {
    if capture.rate == 0 || capture.len() == 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Capture has no sample timeline",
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
    let rate = u128::from(capture.rate);
    let timestamp = |sample: usize| (sample as u128 * u128::from(ticks) + rate / 2) / rate;
    let mut previous = 0;
    capture.visit_changes(|sample, state| {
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
    writeln!(output, "#{}", timestamp(capture.len()))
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
        write(&capture, &["Data in".into()], &mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "$timescale 100 ns $end\n$scope module SiLogic $end\n\
             $var wire 1 A Data_in $end\n$var wire 1 C Data_in_ $end\n\
             $upscope $end\n$enddefinitions $end\n#0\n$dumpvars\n1A\n1C\n$end\n\
             #2\n0A\n#3\n1A\n0C\n#5\n"
        );
    }
}
