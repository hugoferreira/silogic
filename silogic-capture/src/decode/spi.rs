use super::{Decoder, Emit, SpiWord};
use crate::capture::{Capture, channel_enabled};
use silogic_signal::spi::{Clock, append_bit};

pub(super) fn visit(c: &Capture, d: &Decoder, emit: &mut Emit<'_>, cancelled: &impl Fn() -> bool) {
    let clk = 1 << d.pins[0];
    let cs = if channel_enabled(c.enabled_channels, d.pins[3]) {
        1 << d.pins[3]
    } else {
        0
    };
    let clock = Clock::new(clk, cs, d.spi_mode, d.alternate);
    let (mut count, mut start, mut cursor) = (0, 0, 0);
    let mut data = [0u32; 2];
    let mut select_start = 0;
    let pins = [d.pins[1], d.pins[2]];
    let available = pins.map(|pin| channel_enabled(c.enabled_channels, pin));
    let digits = usize::from(d.bits.div_ceil(4));
    let partial_word = |select_start| SpiWord {
        select_start: (cs != 0).then_some(select_start),
        mosi: None,
        miso: None,
        digits,
    };
    let mut prev = c.mask(0);
    while !cancelled()
        && let Some(at) = c.next_change(cursor, clock.inputs())
    {
        cursor = at;
        let now = c.mask(at);
        let edge = clock.edge(prev, now);
        prev = now;
        if edge.reset {
            if count != 0
                && !emit(start, at, Some(partial_word(select_start)), &|| {
                    (
                        "Incomplete word".into(),
                        format!("{count}/{} bits · Chip select ended", d.bits),
                        true,
                    )
                })
            {
                return;
            }
            select_start = at;
            count = 0;
            data = [0; 2];
        }
        if !edge.sample {
            continue;
        }
        if count == 0 {
            start = at;
        }
        for ((word, pin), enabled) in data.iter_mut().zip(pins).zip(available) {
            if enabled {
                *word = append_bit(*word, now & (1 << pin) != 0, count, d.lsb);
            }
        }
        count += 1;
        if count == d.bits {
            let spi = SpiWord {
                select_start: (cs != 0).then_some(select_start),
                mosi: available[0].then_some(data[0]),
                miso: available[1].then_some(data[1]),
                digits,
            };
            if !emit(start, at + 1, Some(spi), &|| {
                let text = |i: usize| format!("0x{:0digits$X}", data[i]);
                let (value, detail) = match (available[0], available[1]) {
                    (true, true) => (text(0), format!("MOSI · MISO {}", text(1))),
                    (true, false) => (text(0), "MOSI".into()),
                    _ => (text(1), "MISO".into()),
                };
                (value, detail, false)
            }) {
                return;
            }
            data = [0; 2];
            count = 0;
        }
    }
    if count != 0 && !cancelled() {
        emit(start, c.len(), Some(partial_word(select_start)), &|| {
            (
                "Incomplete word".into(),
                format!("{count}/{} bits · Capture ended", d.bits),
                true,
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use crate::decode::{
        Decoder, Protocol, Scope, UNASSIGNED_PIN, run, run_cancellable,
        tests::{shape, trace},
        visit,
    };

    #[test]
    fn spi_decodes_full_duplex_32_bit_words_in_every_mode_and_bit_order() {
        for (mode, idle, sample_leading) in
            [(0, 0, true), (1, 0, false), (2, 1, true), (3, 1, false)]
        {
            for active_high in [false, true] {
                for lsb in [false, true] {
                    let active = if active_high { 8 } else { 0 };
                    let inactive = active ^ 8;
                    let (mosi, miso) = (0xA71B_785C_u32, 0x6502_CD93_u32);
                    let mut samples = vec![inactive | idle, active | idle];
                    for bit in 0..32 {
                        let mask = 1 << if lsb { bit } else { 31 - bit };
                        let data =
                            (u16::from(mosi & mask != 0) << 1) | (u16::from(miso & mask != 0) << 2);
                        let base = active | data;
                        let leading = base | (idle ^ 1);
                        let trailing = base | idle;
                        if sample_leading {
                            samples.extend([trailing, leading, trailing]);
                        } else {
                            samples.extend([active | (idle ^ 1), leading, trailing]);
                        }
                    }
                    samples.push(inactive | idle);
                    let decoder = Decoder {
                        pins: [0, 1, 2, 3],
                        bits: 32,
                        spi_mode: mode,
                        alternate: active_high,
                        lsb,
                        ..Decoder::new(Protocol::Spi)
                    };
                    let (events, _) = run(&trace(1_000_000, samples), &[decoder]);
                    assert_eq!(
                        events.len(),
                        1,
                        "mode {mode}, active high {active_high}, lsb {lsb}"
                    );
                    let word = events[0].spi.unwrap();
                    assert_eq!(
                        (word.mosi, word.miso, word.digits, word.select_start),
                        (Some(mosi), Some(miso), 8, Some(1))
                    );
                    assert!(!events[0].warning);
                }
            }
        }
    }

    #[test]
    fn spi_rejects_combined_select_and_clock_edges_and_reports_partial_words() {
        let decoder = Decoder {
            bits: 3,
            pins: [0, 1, UNASSIGNED_PIN, 2],
            ..Decoder::new(Protocol::Spi)
        };
        let capture = trace(1_000_000, vec![4, 3, 2, 3, 2, 1, 4, 0, 3, 2, 1, 0, 3, 2, 3]);
        let (events, _) = run(&capture, std::slice::from_ref(&decoder));
        assert_eq!(
            shape(&events),
            [
                (3..6, "Incomplete word", true),
                (8..13, "0x5", false),
                (14..15, "Incomplete word", true)
            ]
        );
        assert_eq!(events[0].detail, "2/3 bits · Chip select ended");
        assert_eq!(events[2].detail, "1/3 bits · Capture ended");
        assert_eq!(events[0].spi.unwrap().mosi, None);
        let (scoped, _) = run_cancellable(&capture, &[decoder], &Scope::Markers(4..5), || false);
        assert_eq!(shape(&scoped), [(3..6, "Incomplete word", true)]);
    }

    #[test]
    fn cancellation_does_not_turn_a_partial_spi_word_into_an_end_of_capture_warning() {
        let capture = trace(1_000_000, vec![0, 1, 0, 1, 0, 1]);
        let decoder = Decoder::new(Protocol::Spi);
        let calls = std::cell::Cell::new(0);
        visit(
            &capture,
            &decoder,
            0,
            &Scope::Full,
            &|| {
                calls.set(calls.get() + 1);
                calls.get() > 2
            },
            |_| panic!("cancellation emitted a packet"),
        );
    }
}
