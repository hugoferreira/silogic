pub mod csv;
mod i2c;
mod spi;
mod uart;

use crate::capture::{Capture, channel_enabled};
use serde::{Deserialize, Serialize};
use silogic_signal::{
    distinct_enabled_channels,
    spi::{MODES, WORD_BITS},
};
use std::{borrow::Cow, iter, ops::Range};

const RESULT_LIMIT: usize = 100_000;

/// Sentinel stored for unassigned decoder pins in saved sessions.
pub const UNASSIGNED_PIN: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Protocol {
    Uart,
    I2c,
    Spi,
}
impl Protocol {
    pub const ALL: [Self; 3] = [Self::Uart, Self::I2c, Self::Spi];
    pub fn name(self) -> &'static str {
        match self {
            Self::Uart => "UART",
            Self::I2c => "I²C",
            Self::Spi => "SPI",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Parity {
    None,
    Even,
    Odd,
}
impl Parity {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Even => "Even",
            Self::Odd => "Odd",
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Decoder {
    pub protocol: Protocol,
    pub pins: [usize; 4],
    pub baud: u32,
    pub bits: u8,
    pub parity: Parity,
    pub stops: u8,
    pub alternate: bool,
    pub lsb: bool,
    pub spi_mode: u8,
    pub enabled: bool,
}
impl Decoder {
    pub fn new(protocol: Protocol) -> Self {
        let pins = match protocol {
            Protocol::Uart => [0, UNASSIGNED_PIN, UNASSIGNED_PIN, UNASSIGNED_PIN],
            Protocol::I2c | Protocol::Spi => [0, 1, UNASSIGNED_PIN, UNASSIGNED_PIN],
        };
        Self {
            protocol,
            pins,
            baud: 115_200,
            bits: 8,
            parity: Parity::None,
            stops: 1,
            alternate: false,
            lsb: protocol == Protocol::Uart,
            spi_mode: 0,
            enabled: true,
        }
    }

    pub fn mapping(&self) -> String {
        let pin = |index: usize| format!("D{}", self.pins[index]);
        match self.protocol {
            Protocol::Uart => format!("{}  ·  {} baud", pin(0), self.baud),
            Protocol::I2c => format!("SDA {}  ·  SCL {}", pin(0), pin(1)),
            Protocol::Spi => {
                let optional = |index| {
                    if self.pins[index] < UNASSIGNED_PIN {
                        pin(index)
                    } else {
                        "—".into()
                    }
                };
                let order = if self.lsb { "LSB first" } else { "MSB first" };
                format!(
                    "CLK {} · MOSI {} · MISO {} · CS {}\nMode {} · {} bits · {order}",
                    pin(0),
                    optional(1),
                    optional(2),
                    optional(3),
                    self.spi_mode,
                    self.bits
                )
            }
        }
    }

    pub fn valid(&self, channels: u16) -> bool {
        let available = |pin| channel_enabled(channels, pin);
        if !available(self.pins[0]) {
            return false;
        }
        match self.protocol {
            Protocol::Uart => {
                uart::DATA_BITS.contains(&self.bits)
                    && self.baud > 0
                    && uart::STOP_BITS.contains(&self.stops)
            }
            Protocol::I2c => available(self.pins[1]) && self.pins[0] != self.pins[1],
            Protocol::Spi => {
                let pins = self.pins.into_iter().filter(|&pin| pin != UNASSIGNED_PIN);
                (available(self.pins[1]) || available(self.pins[2]))
                    && WORD_BITS.contains(&self.bits)
                    && MODES.contains(&self.spi_mode)
                    && distinct_enabled_channels(channels, pins)
            }
        }
    }

    pub fn supports_rate(&self, sample_rate: u64) -> bool {
        self.protocol != Protocol::Uart || sample_rate >= 2 * u64::from(self.baud)
    }

    fn active_for(&self, capture: &Capture, protocol: Option<Protocol>) -> bool {
        self.enabled
            && protocol.is_none_or(|protocol| self.protocol == protocol)
            && self.valid(capture.enabled_channels)
            && self.supports_rate(capture.rate)
    }
}

#[derive(Clone)]
pub struct Event {
    pub start: usize,
    pub end: usize,
    pub decoder: usize,
    pub protocol: Protocol,
    pub value: String,
    pub detail: String,
    pub warning: bool,
    pub spi: Option<SpiWord>,
}

#[derive(Clone, Copy)]
pub struct SpiWord {
    pub select_start: Option<usize>,
    pub mosi: Option<u32>,
    pub miso: Option<u32>,
    pub digits: usize,
}

impl Event {
    pub fn matches(&self, protocol: Option<Protocol>, text: &str) -> bool {
        PacketFilter::new(protocol, text).matches(self)
    }
}

pub struct PacketFilter<'a> {
    protocol: Option<Protocol>,
    query: Cow<'a, str>,
}

impl<'a> PacketFilter<'a> {
    pub fn new(protocol: Option<Protocol>, text: &'a str) -> Self {
        let query = if text.chars().any(|ch| ch.to_lowercase().ne(iter::once(ch))) {
            Cow::Owned(text.to_lowercase())
        } else {
            Cow::Borrowed(text)
        };
        Self { protocol, query }
    }

    pub fn matches(&self, event: &Event) -> bool {
        self.protocol
            .is_none_or(|protocol| event.protocol == protocol)
            && (self.query.is_empty()
                || contains_folded(&event.value, &self.query)
                || contains_folded(&event.detail, &self.query)
                || contains_folded(event.protocol.name(), &self.query))
    }
}

fn contains_folded(value: &str, query: &str) -> bool {
    if value.is_ascii() && query.is_ascii() {
        value
            .as_bytes()
            .windows(query.len())
            .any(|candidate| candidate.eq_ignore_ascii_case(query.as_bytes()))
    } else {
        value.to_lowercase().contains(query)
    }
}

#[derive(Clone, Default)]
pub enum Scope {
    #[default]
    Full,
    Time(Range<usize>),
    Markers(Range<usize>),
    Search {
        protocol: Option<Protocol>,
        text: String,
    },
}

impl Scope {
    pub fn range(&self) -> Option<&Range<usize>> {
        match self {
            Self::Time(range) | Self::Markers(range) => Some(range),
            Self::Full | Self::Search { .. } => None,
        }
    }
}

pub fn run(capture: &Capture, decoders: &[Decoder]) -> (Vec<Event>, bool) {
    run_cancellable(capture, decoders, &Scope::Full, || false)
}

pub fn run_cancellable(
    capture: &Capture,
    decoders: &[Decoder],
    scope: &Scope,
    cancelled: impl Fn() -> bool,
) -> (Vec<Event>, bool) {
    let mut events = Vec::new();
    let mut truncated = false;
    for (index, config) in decoders.iter().enumerate() {
        if cancelled() {
            break;
        }
        let mut count = 0;
        visit(capture, config, index, scope, &cancelled, |event| {
            if count >= RESULT_LIMIT {
                truncated = true;
                return false;
            }
            count += 1;
            events.push(event);
            true
        });
    }
    events.sort_by_key(|e| (e.start, e.decoder));
    (events, truncated)
}

pub fn visit(
    capture: &Capture,
    config: &Decoder,
    index: usize,
    scope: &Scope,
    cancelled: &impl Fn() -> bool,
    mut visit: impl FnMut(Event) -> bool,
) {
    let (protocol, text) = match scope {
        Scope::Search { protocol, text } => (*protocol, text.as_str()),
        _ => (None, ""),
    };
    let range = scope.range();
    if capture.is_empty()
        || range.is_some_and(|range| range.is_empty() || range.start >= capture.len())
        || !config.active_for(capture, protocol)
    {
        return;
    }
    let filter = PacketFilter::new(protocol, text);
    let mut emit = |start, end, spi, describe: &dyn Fn() -> Description| {
        if let Some(range) = range {
            if start >= range.end {
                return false;
            }
            if end <= range.start {
                return true;
            }
        }
        let (value, detail, warning) = describe();
        let event = Event {
            start,
            end,
            decoder: index,
            protocol: config.protocol,
            value,
            detail,
            warning,
            spi,
        };
        !filter.matches(&event) || visit(event)
    };
    match config.protocol {
        Protocol::Uart => uart::visit(capture, config, &mut emit, cancelled),
        Protocol::I2c => i2c::visit(capture, config, &mut emit, cancelled),
        Protocol::Spi => spi::visit(capture, config, &mut emit, cancelled),
    }
}

type Description = (String, String, bool);
type Emit<'a> = dyn FnMut(usize, usize, Option<SpiWord>, &dyn Fn() -> Description) -> bool + 'a;

pub fn demo_decoders() -> Vec<Decoder> {
    let uart = Decoder {
        baud: 115_200,
        ..Decoder::new(Protocol::Uart)
    };
    let i2c = Decoder {
        pins: [1, 2, UNASSIGNED_PIN, UNASSIGNED_PIN],
        ..Decoder::new(Protocol::I2c)
    };
    let spi = Decoder {
        pins: [3, 4, 5, 6],
        ..Decoder::new(Protocol::Spi)
    };
    vec![uart, i2c, spi]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spi_accepts_unassigned_inputs_and_rejects_reused_or_invalid_pins() {
        let mut decoder = Decoder::new(Protocol::Spi);
        let enabled = 1 | (1 << 15);
        decoder.pins = [0, UNASSIGNED_PIN, 15, UNASSIGNED_PIN];
        assert!(decoder.valid(enabled));
        decoder.pins[3] = 15;
        assert!(!decoder.valid(enabled));
        decoder.pins[3] = UNASSIGNED_PIN + 1;
        assert!(!decoder.valid(enabled));
        decoder.pins = [UNASSIGNED_PIN, UNASSIGNED_PIN, 15, UNASSIGNED_PIN];
        assert!(!decoder.valid(enabled));
    }

    #[test]
    fn packet_filter_preserves_case_insensitive_and_unicode_matches() {
        let event = Event {
            start: 0,
            end: 1,
            decoder: 0,
            protocol: Protocol::I2c,
            value: "0xF0".into(),
            detail: "Data · NACK".into(),
            warning: false,
            spi: None,
        };
        assert!(event.matches(Some(Protocol::I2c), "i²c"));
        assert!(event.matches(None, "0xf0"));
        assert!(event.matches(None, "· nack"));
        assert!(!event.matches(Some(Protocol::Spi), "0xf0"));
        assert!(!event.matches(None, "acknowledged"));
    }

    #[test]
    fn long_decode_finds_and_streams_packets_past_the_display_limit() {
        let mut config = Decoder::new(Protocol::Spi);
        config.bits = 1;
        let mut samples = vec![0; (RESULT_LIMIT + 2) * 2];
        for high in samples.iter_mut().skip(1).step_by(2) {
            *high = 1;
        }
        let last_edge = samples.len() - 1;
        samples[last_edge] |= 2;
        let capture = Capture::new(
            "long SPI".into(),
            10_000_000,
            vec!["CLK".into(), "MOSI".into()],
            samples,
        );
        let configs = [config];
        let (visible, truncated) = run(&capture, &configs);
        assert!(truncated);
        assert_eq!(visible.len(), RESULT_LIMIT);
        let scope = Scope::Time(last_edge..last_edge + 1);
        let (late, truncated) = run_cancellable(&capture, &configs, &scope, || false);
        assert!(!truncated);
        assert_eq!(late[0].start, last_edge);
        assert_eq!(late[0].value, "0x1");
        let search = Scope::Search {
            protocol: Some(Protocol::Spi),
            text: "0x1".into(),
        };
        let (found, truncated) = run_cancellable(&capture, &configs, &search, || false);
        assert!(!truncated);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].start, last_edge);
        let mut streamed = 0;
        visit(&capture, &configs[0], 0, &Scope::Full, &|| false, |event| {
            assert_eq!(event.start, streamed * 2 + 1);
            streamed += 1;
            true
        });
        assert_eq!(streamed, RESULT_LIMIT + 2);
    }

    #[test]
    fn decoder_uses_physical_inputs_in_a_sparse_capture() {
        let mut decoder = Decoder::new(Protocol::Uart);
        decoder.pins[0] = 13;
        assert!(decoder.valid((1 << 13) | 1));
        assert!(!decoder.valid(3));
    }

    #[test]
    fn known_buses_decode_to_expected_values() {
        let (events, truncated) = run(&crate::capture::demo(), &demo_decoders());
        assert!(!truncated);
        let bytes = |p| {
            events
                .iter()
                .filter(|e| e.protocol == p)
                .map(|e| e.value.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            &bytes(Protocol::Uart)[..5],
            &["0x52", "0x45", "0x41", "0x44", "0x59"]
        );
        assert_eq!(
            &bytes(Protocol::I2c)[..5],
            &["Start", "0x48", "0x00", "0x18", "Stop"]
        );
        assert_eq!(
            &bytes(Protocol::Spi)[..4],
            &["0x9F", "0xEF", "0x40", "0x18"]
        );
        assert!(!events.iter().any(|e| e.warning));
    }

    pub(super) fn trace(rate: u64, samples: Vec<u16>) -> Capture {
        Capture::new(
            "Protocol replay".into(),
            rate,
            (0..4).map(|pin| format!("D{pin}")).collect(),
            samples,
        )
    }

    pub(super) fn shape(events: &[Event]) -> Vec<(Range<usize>, &str, bool)> {
        events
            .iter()
            .map(|event| (event.start..event.end, event.value.as_str(), event.warning))
            .collect()
    }

    #[test]
    fn empty_traces_and_empty_or_out_of_bounds_scopes_emit_no_packets() {
        for protocol in Protocol::ALL {
            let decoder = Decoder::new(protocol);
            assert!(run(&trace(1_000_000, vec![]), &[decoder]).0.is_empty());
        }
        let capture = trace(1_000_000, vec![0, 1, 0, 1, 0, 1, 0, 1]);
        let decoder = Decoder {
            bits: 4,
            ..Decoder::new(Protocol::Spi)
        };
        let empty = Scope::Time(3..3);
        let reversed = Scope::Time(Range { start: 6, end: 2 });
        let past_end = Scope::Markers(8..10);
        for scope in [empty, reversed, past_end] {
            let mut cancelled = false;
            visit(
                &capture,
                &decoder,
                0,
                &scope,
                &|| panic!("scanned an empty scope"),
                |_| {
                    cancelled = true;
                    false
                },
            );
            assert!(!cancelled);
        }
    }
}
