use crate::capture::{Capture, channel_enabled};
use serde::{Deserialize, Serialize};

const RESULT_LIMIT: usize = 100_000;
const UART_FIRST_DATA_BIT: f64 = 1.5;
const I2C_DATA_BITS: u8 = 8;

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
            Protocol::Uart => [0, 16, 16, 16],
            Protocol::I2c => [0, 1, 16, 16],
            Protocol::Spi => [0, 1, 16, 16],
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
            Protocol::Spi => format!("CLK {}  ·  Mode {}", pin(0), self.spi_mode),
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
                let used: Vec<_> = self.pins.into_iter().filter(|&pin| pin != 16).collect();
                (available(self.pins[1]) || available(self.pins[2]))
                    && (1..=32).contains(&self.bits)
                    && self.spi_mode <= 3
                    && used
                        .iter()
                        .enumerate()
                        .all(|(i, &pin)| available(pin) && !used[..i].contains(&pin))
            }
        }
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
}

pub fn run(capture: &Capture, decoders: &[Decoder]) -> (Vec<Event>, bool) {
    run_cancellable(capture, decoders, || false)
}

pub fn run_cancellable(
    capture: &Capture,
    decoders: &[Decoder],
    cancelled: impl Fn() -> bool,
) -> (Vec<Event>, bool) {
    let mut events = Vec::new();
    let mut truncated = false;
    for (index, config) in decoders.iter().enumerate() {
        if cancelled() {
            break;
        }
        if !config.enabled || !config.valid(capture.enabled_channels) {
            continue;
        }
        let before = events.len();
        let mut emit = |start, end, value, detail, warning| {
            if events.len() - before >= RESULT_LIMIT {
                truncated = true;
                return false;
            }
            events.push(Event {
                start,
                end,
                decoder: index,
                protocol: config.protocol,
                value,
                detail,
                warning,
            });
            true
        };
        match config.protocol {
            Protocol::Uart => uart(capture, config, &mut emit, &cancelled),
            Protocol::I2c => i2c(capture, config, &mut emit, &cancelled),
            Protocol::Spi => spi(capture, config, &mut emit, &cancelled),
        }
    }
    events.sort_by_key(|e| (e.start, e.decoder));
    (events, truncated)
}

type Emit<'a> = dyn FnMut(usize, usize, String, String, bool) -> bool + 'a;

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
        let detail = match (framing_error, parity_error) {
            (true, true) => "Framing and parity errors".into(),
            (true, false) => "Framing error".into(),
            (false, true) => "Parity error".into(),
            _ if (32..=126).contains(&value) => format!("Data · '{}'", value as u8 as char),
            _ => "Data".into(),
        };
        if !emit(
            edge,
            end.min(c.len()),
            format!("0x{value:02X}"),
            detail,
            framing_error || parity_error,
        ) {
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
                if !emit(
                    at,
                    at + 1,
                    label.into(),
                    "SDA falls while SCL is high".into(),
                    false,
                ) {
                    break;
                }
                active = true;
                address = true;
                count = 0;
                value = 0;
                ten_bit_address = None;
            } else if active {
                if !emit(
                    at,
                    at + 1,
                    "Stop".into(),
                    "SDA rises while SCL is high".into(),
                    false,
                ) {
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
            let (shown, detail) = if address {
                address = false;
                let direction = if value & 1 == 0 { "Write" } else { "Read" };
                if value & 0xF8 == 0xF0 {
                    if value & 1 == 0 {
                        ten_bit_address = Some(u16::from(value & 6) << 7);
                    }
                    (
                        format!("0x{value:02X}"),
                        format!("10-bit address header · {direction} · {ack}"),
                    )
                } else {
                    (
                        format!("0x{:02X}", value >> 1),
                        format!("Address · {direction} · {ack}"),
                    )
                }
            } else if let Some(high) = ten_bit_address.take() {
                (
                    format!("0x{:03X}", high | u16::from(value)),
                    format!("10-bit address · {ack}"),
                )
            } else {
                (format!("0x{value:02X}"), format!("Data · {ack}"))
            };
            if !emit(start, at + 1, shown, detail, false) {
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
    let rising = matches!(d.spi_mode, 0 | 3);
    let (mut count, mut start, mut cursor) = (0, 0, 0);
    let mut data = [0u32; 2];
    let mut prev = c.mask(0);
    while !cancelled()
        && let Some(at) = c.next_change(cursor, clk | cs)
    {
        cursor = at;
        let now = c.mask(at);
        let changed = prev ^ now;
        prev = now;
        if changed & cs != 0 {
            count = 0;
            data = [0; 2];
        }
        let selected = cs == 0 || (now & cs != 0) == d.alternate;
        if !selected || changed & clk == 0 || (now & clk != 0) != rising {
            continue;
        }
        if count == 0 {
            start = at;
        }
        for (word, pin) in data.iter_mut().zip(d.pins[1..3].iter().copied()) {
            if channel_enabled(c.enabled_channels, pin) {
                let bit = u32::from(now & (1 << pin) != 0);
                if d.lsb {
                    *word |= bit << count;
                } else {
                    *word = (*word << 1) | bit;
                }
            }
        }
        count += 1;
        if count == d.bits {
            let width = usize::from(d.bits.div_ceil(4));
            let text = |i: usize| format!("0x{:0width$X}", data[i]);
            let (value, detail) = match (
                channel_enabled(c.enabled_channels, d.pins[1]),
                channel_enabled(c.enabled_channels, d.pins[2]),
            ) {
                (true, true) => (text(0), format!("MOSI · MISO {}", text(1))),
                (true, false) => (text(0), "MOSI".into()),
                _ => (text(1), "MISO".into()),
            };
            if !emit(start, at + 1, value, detail, false) {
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
        pins: [1, 2, 16, 16],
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
