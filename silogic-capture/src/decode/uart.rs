use super::{Decoder, Emit, Parity};
use crate::capture::Capture;
use std::ops::RangeInclusive;

pub(super) const DATA_BITS: RangeInclusive<u8> = 5..=9;
pub(super) const STOP_BITS: RangeInclusive<u8> = 1..=2;
const MAX_FRAME_BITS: usize = 2 + *DATA_BITS.end() as usize + *STOP_BITS.end() as usize;

pub(super) fn visit(c: &Capture, d: &Decoder, emit: &mut Emit<'_>, cancelled: &impl Fn() -> bool) {
    let channel = d.pins[0];
    let mask = 1 << channel;
    let bit_time = c.rate as f64 / f64::from(d.baud);
    let data_bits = usize::from(d.bits);
    let parity_bits = usize::from(d.parity != Parity::None);
    let stop_start = 1 + data_bits + parity_bits;
    let frame_bits = stop_start + usize::from(d.stops);
    let offset = |bit: f64| (bit_time * bit).round() as usize;
    let mut centers = [0; MAX_FRAME_BITS];
    for (bit, center) in centers[..frame_bits].iter_mut().enumerate() {
        *center = offset(bit as f64 + 0.5);
    }
    let frame_length = offset(frame_bits as f64);
    let read = |time| c.bit(time, channel) ^ d.alternate;
    let mut cursor = 0;
    while !cancelled()
        && let Some(edge) = c.next_change(cursor, mask)
    {
        cursor = edge;
        if read(edge) {
            continue;
        }
        let start = edge.saturating_add(centers[0]);
        if start >= c.len() {
            break;
        }
        if read(start) {
            continue;
        }
        let last_stop = edge.saturating_add(centers[frame_bits - 1]);
        if last_stop >= c.len() {
            emit(edge, c.len(), None, &|| {
                (
                    "Truncated frame".into(),
                    "Capture ended before the last stop bit could be sampled".into(),
                    true,
                )
            });
            break;
        }
        let center = |bit: usize| edge + centers[bit];
        let frame_end = edge.saturating_add(frame_length);
        let mut value = 0u16;
        for i in 0..data_bits {
            let shift = if d.lsb { i } else { data_bits - 1 - i };
            value |= u16::from(read(center(i + 1))) << shift;
        }
        let parity_error = d.parity != Parity::None
            && ((value.count_ones() + u32::from(read(center(data_bits + 1)))) % 2
                != u32::from(d.parity == Parity::Odd));
        let last_stop_high = read(last_stop);
        let framing_error =
            !last_stop_high || (stop_start..frame_bits - 1).any(|bit| !read(center(bit)));
        if framing_error && frame_end <= c.len() {
            let idle = c.next_change(edge, mask).unwrap_or(c.len());
            if idle >= frame_end {
                if !emit(edge, idle, None, &|| {
                    (
                        "Break".into(),
                        "Line held active for at least one frame".into(),
                        true,
                    )
                }) {
                    break;
                }
                cursor = idle;
                continue;
            }
        }
        let mut end = frame_end.min(c.len());
        // A faster transmitter can start the next frame during the nominal stop interval.
        if last_stop_high
            && last_stop + 1 < end
            && !read(end - 1)
            && let Some(next_start) = c.previous_edge(end - 1, mask, last_stop)
        {
            end = next_start;
        }
        if !emit(edge, end, None, &|| {
            let detail = match (framing_error, parity_error) {
                (true, true) => "Framing and parity errors".into(),
                (true, false) => "Framing error".into(),
                (false, true) => "Parity error".into(),
                _ if (u16::from(b' ')..=u16::from(b'~')).contains(&value) => {
                    format!("Data · '{}'", value as u8 as char)
                }
                _ => "Data".into(),
            };
            (
                format!("0x{value:02X}"),
                detail,
                framing_error || parity_error,
            )
        }) {
            break;
        }
        cursor = if framing_error { last_stop } else { end - 1 };
    }
}

#[cfg(test)]
mod tests {
    use crate::decode::{
        Decoder, Parity, Protocol, run,
        tests::{shape, trace},
    };

    fn uart_bits(samples: &mut Vec<u16>, bits: &[u16], ticks: usize, inverted: bool) {
        for &bit in bits {
            samples.extend(std::iter::repeat_n(bit ^ u16::from(inverted), ticks));
        }
    }

    #[test]
    fn uart_decodes_back_to_back_frames_with_a_faster_transmitter() {
        let decoder = Decoder {
            baud: 10_000,
            ..Decoder::new(Protocol::Uart)
        };
        let mut samples = vec![1; 5];
        uart_bits(&mut samples, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 1], 98, false);
        uart_bits(&mut samples, &[0, 1, 0, 1, 0, 0, 1, 0, 1, 1], 98, false);
        uart_bits(&mut samples, &[0, 1, 1, 0, 0, 0, 0, 1, 1, 1], 98, false);
        samples[964..969].fill(0);
        let (packets, _) = run(&trace(1_000_000, samples), &[decoder]);
        assert_eq!(
            shape(&packets),
            [
                (5..985, "0x00", false),
                (985..1965, "0xA5", false),
                (1965..2945, "0xC3", false)
            ]
        );
    }

    #[test]
    fn uart_keeps_nine_bit_data_and_reports_parity_and_both_stop_bits() {
        let decoder = Decoder {
            baud: 10_000,
            bits: 9,
            parity: Parity::Odd,
            stops: 2,
            alternate: true,
            lsb: false,
            ..Decoder::new(Protocol::Uart)
        };
        let mut samples = vec![0; 10];
        uart_bits(
            &mut samples,
            &[0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 0, 1, 1],
            100,
            true,
        );
        uart_bits(
            &mut samples,
            &[0, 1, 0, 0, 1, 0, 1, 1, 0, 1, 1, 1, 0],
            100,
            true,
        );
        let (packets, _) = run(&trace(1_000_000, samples), &[decoder]);
        assert_eq!(
            shape(&packets),
            [(10..1310, "0x12D", false), (1310..2610, "0x12D", true)]
        );
        assert_eq!(packets[1].detail, "Framing and parity errors");
    }

    #[test]
    fn uart_skips_short_start_glitches_and_distinguishes_breaks_and_truncation() {
        let decoder = Decoder {
            baud: 10_000,
            ..Decoder::new(Protocol::Uart)
        };
        let mut samples = vec![1; 10];
        samples.extend([0; 20]);
        samples.extend([1; 80]);
        samples.extend([0; 1_200]);
        samples.extend([1; 100]);
        uart_bits(&mut samples, &[0, 1, 0, 1, 0, 0, 1, 0, 1, 1], 100, false);
        samples.extend([0; 75]);
        let (packets, _) = run(&trace(1_000_000, samples), &[decoder]);
        assert_eq!(
            shape(&packets),
            [
                (110..1310, "Break", true),
                (1410..2410, "0xA5", false),
                (2410..2485, "Truncated frame", true)
            ]
        );
    }

    #[test]
    fn uart_handles_oversized_sample_periods_and_undersampled_captures() {
        let decoder = Decoder {
            baud: 1,
            ..Decoder::new(Protocol::Uart)
        };
        assert!(
            run(
                &trace(u64::MAX, vec![1, 0, 0]),
                std::slice::from_ref(&decoder)
            )
            .0
            .is_empty()
        );
        assert!(run(&trace(1, vec![1, 0, 0]), &[decoder]).0.is_empty());
    }
}
