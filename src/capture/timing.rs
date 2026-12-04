use super::{Capture, SampleQuery};
use std::ops::Range;

pub fn pattern(
    capture: &Capture,
    from: usize,
    mask: u16,
    value: u16,
    backwards: bool,
    skip_match: bool,
    cancelled: &impl Fn() -> bool,
) -> Option<usize> {
    let query = SampleQuery::Equal(mask, value & mask);
    let in_match = skip_match && from < capture.len() && query.matches(capture.mask(from));
    let different = SampleQuery::Different(mask, value & mask);
    if backwards {
        let end = if in_match {
            capture.search(0..from, different, true, cancelled)? + 1
        } else {
            from.saturating_add(1)
        };
        capture.search(0..end, query, true, cancelled)
    } else {
        let start = if in_match {
            capture.search(from + 1..capture.len(), different, false, cancelled)?
        } else {
            from
        };
        capture.search(start..capture.len(), query, false, cancelled)
    }
}

pub fn edge(
    capture: &Capture,
    from: usize,
    pin: usize,
    backwards: bool,
    skip_match: bool,
    cancelled: &impl Fn() -> bool,
) -> Option<usize> {
    let mask = 1 << pin;
    if backwards {
        let at = from
            .checked_sub(usize::from(skip_match))?
            .min(capture.len() - 1);
        let query = SampleQuery::Different(mask, capture.mask(at) & mask);
        capture
            .search(0..at, query, true, cancelled)
            .map(|before| before + 1)
    } else {
        let baseline = if skip_match {
            from
        } else {
            from.saturating_sub(1)
        };
        let query = SampleQuery::Different(mask, capture.mask(baseline) & mask);
        capture.search(
            baseline.saturating_add(1)..capture.len(),
            query,
            false,
            cancelled,
        )
    }
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub samples: usize,
    pub high_samples: usize,
    pub rising: usize,
    pub falling: usize,
    pub high_pulse: Option<(usize, usize)>,
    pub low_pulse: Option<(usize, usize)>,
    pub rising_span: Option<usize>,
}

pub fn measure(
    capture: &Capture,
    range: Range<usize>,
    pin: usize,
    cancelled: impl Fn() -> bool,
) -> Option<Stats> {
    let end = range.end.min(capture.len());
    if range.start >= end {
        return None;
    }
    let mut stats = Stats {
        samples: end - range.start,
        ..Stats::default()
    };
    let mut at = range.start;
    let mut high = capture.bit(at, pin);
    let mut first_rising = None;
    let mut whole_pulse = at > 0 && capture.bit(at - 1, pin) != high;
    if whole_pulse {
        if high {
            stats.rising = 1;
            first_rising = Some(at);
        } else {
            stats.falling = 1;
        }
    }
    let edge_limit = end.saturating_add(1).min(capture.len());
    while !cancelled() {
        let edge = capture.next_change_before(at, 1 << pin, edge_limit);
        let width = edge.unwrap_or(end) - at;
        if high {
            stats.high_samples += width;
        }
        let Some(next) = edge else {
            return Some(stats);
        };
        if whole_pulse {
            let pulse = if high {
                &mut stats.high_pulse
            } else {
                &mut stats.low_pulse
            };
            *pulse = Some(pulse.map_or((width, width), |(min, max)| {
                (min.min(width), max.max(width))
            }));
        }
        if next == end {
            return Some(stats);
        }
        if high {
            stats.falling += 1;
        } else {
            stats.rising += 1;
            if let Some(first) = first_rising {
                stats.rising_span = Some(next - first);
            } else {
                first_rising = Some(next);
            }
        }
        at = next;
        high = !high;
        whole_pulse = true;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn measures_a_clipped_window_and_searches_distinct_pattern_runs() {
        let capture = Capture::new(
            "test".into(),
            10,
            vec!["D0".into(), "D1".into()],
            vec![1, 1, 0, 2, 3, 1, 1, 0, 0, 1, 1, 0],
        );
        let stats = measure(&capture, 1..11, 0, || false).unwrap();
        assert_eq!(
            stats,
            Stats {
                samples: 10,
                high_samples: 6,
                rising: 2,
                falling: 2,
                high_pulse: Some((2, 3)),
                low_pulse: Some((2, 2)),
                rising_span: Some(5),
            }
        );
        assert_eq!(pattern(&capture, 0, 3, 1, false, false, &|| false), Some(0));
        assert_eq!(pattern(&capture, 0, 3, 1, false, true, &|| false), Some(5));
        assert_eq!(pattern(&capture, 6, 3, 1, true, true, &|| false), Some(1));
        assert_eq!(pattern(&capture, 7, 3, 3, true, true, &|| false), Some(4));
        assert_eq!(pattern(&capture, 0, 3, 1, false, false, &|| true), None);
        assert_eq!(edge(&capture, 4, 0, false, false, &|| false), Some(4));
        assert_eq!(edge(&capture, 4, 0, false, true, &|| false), Some(7));
        assert_eq!(edge(&capture, 4, 0, true, false, &|| false), Some(4));
        assert_eq!(edge(&capture, 4, 0, true, true, &|| false), Some(2));
        let exact = measure(&capture, 4..9, 0, || false).unwrap();
        assert_eq!((exact.rising, exact.falling), (1, 1));
        assert_eq!(
            (exact.high_pulse, exact.low_pulse),
            (Some((3, 3)), Some((2, 2)))
        );
        assert_eq!(capture.previous_edge(9, 1, 0), Some(9));
        assert_eq!(capture.previous_edge(8, 1, 0), Some(7));
        assert_eq!(capture.previous_edge(8, 1, 8), None);
        assert!(measure(&capture, 1..11, 0, || true).is_none());
    }
}
