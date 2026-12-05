pub mod csv;

use crate::capture::{Capture, channel_enabled};
use serde::{Deserialize, Serialize};
use silogic_signal::distinct_enabled_channels;
use std::ops::Range;

const RESULT_LIMIT: usize = 100_000;
const UART_FIRST_DATA_BIT: f64 = 1.5;
const I2C_DATA_BITS: u8 = 8;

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
                (5..=9).contains(&self.bits) && self.baud > 0 && (1..=2).contains(&self.stops)
            }
            Protocol::I2c => available(self.pins[1]) && self.pins[0] != self.pins[1],
            Protocol::Spi => {
                let pins = self.pins.into_iter().filter(|&pin| pin != UNASSIGNED_PIN);
                (available(self.pins[1]) || available(self.pins[2]))
                    && (1..=32).contains(&self.bits)
                    && self.spi_mode <= 3
                    && distinct_enabled_channels(channels, pins)
            }
        }
    }

    fn active_for(&self, channels: u16, protocol: Option<Protocol>) -> bool {
        self.enabled
            && protocol.is_none_or(|protocol| self.protocol == protocol)
            && self.valid(channels)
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
        protocol.is_none_or(|protocol| self.protocol == protocol)
            && (text.is_empty()
                || contains_folded(&self.value, text)
                || contains_folded(&self.detail, text)
                || contains_folded(self.protocol.name(), text))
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
    if !config.active_for(capture.enabled_channels, protocol) {
        return;
    }
    let mut emit = |start, end, spi, describe: &dyn Fn() -> Description| {
        if let Some(range) = scope.range() {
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
        !event.matches(protocol, text) || visit(event)
    };
    match config.protocol {
        Protocol::Uart => uart(capture, config, &mut emit, cancelled),
        Protocol::I2c => i2c(capture, config, &mut emit, cancelled),
        Protocol::Spi => spi(capture, config, &mut emit, cancelled),
    }
}

type Description = (String, String, bool);
type Emit<'a> = dyn FnMut(usize, usize, Option<SpiWord>, &dyn Fn() -> Description) -> bool + 'a;

fn uart(c: &Capture, d: &Decoder, emit: &mut Emit<'_>, cancelled: &impl Fn() -> bool) {
    let channel = d.pins[0];
    let bit_time = c.rate as f64 / f64::from(d.baud);
    if bit_time < 2.0 {
        return;
    }
    let read = |time| c.bit(time, channel) ^ d.alternate;
    let mut cursor = 0;
    while !cancelled()
        && let Some(edge) = c.next_change(cursor, 1 << channel)
    {
        cursor = edge;
        if read(edge) {
            continue;
        }
        let data_bits = usize::from(d.bits);
        let parity_bits = usize::from(d.parity != Parity::None);
        let stop_start = 1 + data_bits + parity_bits;
        let sample = |bit: f64| edge + (bit_time * bit).round() as usize;
        let end = sample((stop_start + d.stops as usize) as f64);
        if sample(stop_start as f64 + f64::from(d.stops) - 0.5) >= c.len() {
            break;
        }
        if read(sample(0.5)) {
            continue;
        }
        let mut value = 0u16;
        for i in 0..data_bits {
            let shift = if d.lsb { i } else { data_bits - 1 - i };
            value |= u16::from(read(sample(i as f64 + UART_FIRST_DATA_BIT))) << shift;
        }
        let parity_error = d.parity != Parity::None
            && ((value.count_ones()
                + u32::from(read(sample(data_bits as f64 + UART_FIRST_DATA_BIT))))
                % 2
                != u32::from(d.parity == Parity::Odd));
        let framing_error =
            (0..usize::from(d.stops)).any(|i| !read(sample((stop_start + i) as f64 + 0.5)));
        if !emit(edge, end.min(c.len()), None, &|| {
            let detail = match (framing_error, parity_error) {
                (true, true) => "Framing and parity errors".into(),
                (true, false) => "Framing error".into(),
                (false, true) => "Parity error".into(),
                _ if (32..=126).contains(&value) => format!("Data · '{}'", value as u8 as char),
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
        cursor = end.saturating_sub(1).min(c.len() - 1);
    }
}

fn i2c(c: &Capture, d: &Decoder, emit: &mut Emit<'_>, cancelled: &impl Fn() -> bool) {
    let (sda, scl) = (1 << d.pins[0], 1 << d.pins[1]);
    let mut prev = c.mask(0);
    let mut cursor = 0;
    let (mut active, mut address) = (false, true);
    let (mut count, mut value, mut start) = (0, 0u8, 0);
    let mut ten_bit_address = None;
    while !cancelled()
        && let Some(at) = c.next_change(cursor, sda | scl)
    {
        cursor = at;
        let now = c.mask(at);
        let changed = prev ^ now;
        prev = now;
        if changed & sda != 0 && changed & scl == 0 && now & scl != 0 {
            if now & sda == 0 {
                let label = if active { "Repeated start" } else { "Start" };
                if !emit(at, at + 1, None, &|| {
                    (label.into(), "SDA falls while SCL is high".into(), false)
                }) {
                    break;
                }
                active = true;
                address = true;
                count = 0;
                value = 0;
                ten_bit_address = None;
            } else if active {
                if !emit(at, at + 1, None, &|| {
                    ("Stop".into(), "SDA rises while SCL is high".into(), false)
                }) {
                    break;
                }
                active = false;
            }
        } else if active && changed & scl != 0 && now & scl != 0 {
            if count < I2C_DATA_BITS {
                if count == 0 {
                    start = at;
                }
                value = (value << 1) | u8::from(now & sda != 0);
                count += 1;
                continue;
            }
            let ack = if now & sda == 0 { "ACK" } else { "NACK" };
            let mut shown = u16::from(value);
            let mut width = 2;
            let mut direction = "";
            let kind = if address {
                address = false;
                direction = if value & 1 == 0 {
                    " · Write"
                } else {
                    " · Read"
                };
                if value & 0xF8 == 0xF0 {
                    if value & 1 == 0 {
                        ten_bit_address = Some(u16::from(value & 6) << 7);
                    }
                    "10-bit address header"
                } else {
                    shown >>= 1;
                    "Address"
                }
            } else if let Some(high) = ten_bit_address.take() {
                shown |= high;
                width = 3;
                "10-bit address"
            } else {
                "Data"
            };
            if !emit(start, at + 1, None, &|| {
                (
                    format!("0x{shown:0width$X}"),
                    format!("{kind}{direction} · {ack}"),
                    false,
                )
            }) {
                break;
            }
            count = 0;
            value = 0;
        }
    }
}

fn spi(c: &Capture, d: &Decoder, emit: &mut Emit<'_>, cancelled: &impl Fn() -> bool) {
    let clk = 1 << d.pins[0];
    let cs = if channel_enabled(c.enabled_channels, d.pins[3]) {
        1 << d.pins[3]
    } else {
        0
    };
    let clock = silogic_signal::spi::Clock::new(clk, cs, d.spi_mode, d.alternate);
    let (mut count, mut start, mut cursor) = (0, 0, 0);
    let mut data = [0u32; 2];
    let mut select_start = 0;
    let pins = [d.pins[1], d.pins[2]];
    let available = pins.map(|pin| channel_enabled(c.enabled_channels, pin));
    let digits = usize::from(d.bits.div_ceil(4));
    let mut prev = c.mask(0);
    while !cancelled()
        && let Some(at) = c.next_change(cursor, clock.inputs())
    {
        cursor = at;
        let now = c.mask(at);
        let edge = clock.edge(prev, now);
        prev = now;
        if edge.reset {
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
                *word = silogic_signal::spi::append_bit(*word, now & (1 << pin) != 0, count, d.lsb);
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
                break;
            }
            data = [0; 2];
            count = 0;
        }
    }
}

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
}
