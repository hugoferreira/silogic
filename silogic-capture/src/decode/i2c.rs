use super::{Decoder, Emit};
use crate::capture::Capture;

const DATA_BITS: u8 = 8;
const TEN_BIT_HEADER_MASK: u8 = 0b1111_1000;
const TEN_BIT_HEADER: u8 = 0b1111_0000;
const TEN_BIT_HIGH_ADDRESS_MASK: u8 = 0b0000_0110;

enum AddressPhase {
    Header,
    LowByte(u16),
    Data,
}

struct Transfer {
    phase: AddressPhase,
    ten_bit_address: Option<u16>,
    count: u8,
    value: u8,
    start: usize,
}

impl Transfer {
    fn new(ten_bit_address: Option<u16>) -> Self {
        Self {
            phase: AddressPhase::Header,
            ten_bit_address,
            count: 0,
            value: 0,
            start: 0,
        }
    }

    fn clock(&mut self, at: usize, high: bool, emit: &mut Emit<'_>) -> bool {
        if self.count < DATA_BITS {
            if self.count == 0 {
                self.start = at;
            }
            self.value = (self.value << 1) | u8::from(high);
            self.count += 1;
            return true;
        }

        let raw = std::mem::take(&mut self.value);
        self.count = 0;
        let ack = if high { "NACK" } else { "ACK" };
        let mut shown = u16::from(raw);
        let mut width = 2;
        let mut direction = "";
        let mut warning = false;
        let kind = match std::mem::replace(&mut self.phase, AddressPhase::Data) {
            AddressPhase::Header => {
                let read = raw & 1 != 0;
                direction = if read { " · Read" } else { " · Write" };
                let previous = self.ten_bit_address.take();
                if raw & TEN_BIT_HEADER_MASK == TEN_BIT_HEADER {
                    let upper = u16::from(raw & TEN_BIT_HIGH_ADDRESS_MASK) << (DATA_BITS - 1);
                    if !read {
                        if !high {
                            self.phase = AddressPhase::LowByte(upper);
                        }
                        "10-bit address header"
                    } else if let Some(address) =
                        previous.filter(|&address| address >> 8 == upper >> 8)
                    {
                        shown = address;
                        width = 3;
                        self.ten_bit_address = (!high).then_some(address);
                        "10-bit address"
                    } else {
                        warning = true;
                        "10-bit address header without a matching write address"
                    }
                } else {
                    shown >>= 1;
                    "Address"
                }
            }
            AddressPhase::LowByte(upper) => {
                shown |= upper;
                width = 3;
                self.ten_bit_address = (!high).then_some(shown);
                "10-bit address"
            }
            AddressPhase::Data => "Data",
        };
        emit(self.start, at + 1, None, &|| {
            (
                format!("0x{shown:0width$X}"),
                format!("{kind}{direction} · {ack}"),
                warning,
            )
        })
    }

    fn incomplete(&self, end: usize, emit: &mut Emit<'_>) -> bool {
        self.count == 0
            || emit(self.start, end, None, &|| {
                (
                    "Incomplete byte".into(),
                    format!("{} of 9 clocks observed, including ACK/NACK", self.count),
                    true,
                )
            })
    }
}

pub(super) fn visit(c: &Capture, d: &Decoder, emit: &mut Emit<'_>, cancelled: &impl Fn() -> bool) {
    let (sda, scl) = (1 << d.pins[0], 1 << d.pins[1]);
    let mut prev = c.mask(0);
    let mut cursor = 0;
    let mut transfer: Option<Transfer> = None;
    let mut pending = None;
    while !cancelled()
        && let Some(at) = c.next_change(cursor, sda | scl)
    {
        cursor = at;
        let now = c.mask(at);
        let changed = prev ^ now;
        prev = now;
        let data_high = now & sda != 0;
        if changed & sda != 0 && changed & scl == 0 && now & scl != 0 {
            pending = None;
            let previous = transfer.take();
            if let Some(old) = &previous
                && !old.incomplete(at, emit)
            {
                return;
            }
            if !data_high {
                let label = if previous.is_some() {
                    "Repeated start"
                } else {
                    "Start"
                };
                if !emit(at, at + 1, None, &|| {
                    (label.into(), "SDA falls while SCL is high".into(), false)
                }) {
                    return;
                }
                transfer = Some(Transfer::new(previous.and_then(|old| old.ten_bit_address)));
            } else if previous.is_some()
                && !emit(at, at + 1, None, &|| {
                    ("Stop".into(), "SDA rises while SCL is high".into(), false)
                })
            {
                return;
            }
        } else if let Some(active) = &mut transfer
            && changed & scl != 0
        {
            if now & scl != 0 {
                if changed & sda != 0 {
                    if !emit(at, at + 1, None, &|| {
                        (
                            "Ambiguous clock".into(),
                            "SDA changed on the SCL rising edge".into(),
                            true,
                        )
                    }) {
                        return;
                    }
                    transfer = None;
                    pending = None;
                } else {
                    // A START or STOP during this high phase consumes the preceding rise.
                    pending = Some((at, data_high));
                }
            } else if let Some((edge, bit)) = pending.take()
                && !active.clock(edge, bit, emit)
            {
                return;
            }
        }
    }

    if let Some(mut active) = transfer
        && !cancelled()
    {
        if let Some((edge, bit)) = pending
            && !active.clock(edge, bit, emit)
        {
            return;
        }
        active.incomplete(c.len(), emit);
    }
}

#[cfg(test)]
mod tests {
    use crate::decode::{
        Decoder, Protocol, Scope, csv, run, run_cancellable,
        tests::{shape, trace},
    };

    struct I2cWire(Vec<u16>);

    impl I2cWire {
        fn new() -> Self {
            Self(vec![3])
        }

        fn start(&mut self) {
            if self.0.last().unwrap() & 2 == 0 {
                self.0.extend([1, 3]);
            }
            self.0.extend([2, 0]);
        }

        fn stop(&mut self) {
            self.0.extend([0, 2, 3]);
        }

        fn bit(&mut self, high: bool) {
            let data = u16::from(high);
            self.0.extend([data, data | 2, data]);
        }

        fn data_bits(&mut self, byte: u8) {
            for mask in [128, 64, 32, 16, 8, 4, 2, 1] {
                self.bit(byte & mask != 0);
            }
        }

        fn byte(&mut self, byte: u8, ack: bool) {
            self.data_bits(byte);
            self.bit(!ack);
        }
    }

    #[test]
    fn i2c_repeated_start_read_recovers_the_acknowledged_ten_bit_address() {
        let mut bus = I2cWire::new();
        bus.start();
        bus.byte(0xF4, true);
        bus.byte(0xC3, true);
        bus.start();
        bus.byte(0xF5, true);
        bus.byte(0x5A, false);
        bus.stop();
        let decoder = Decoder::new(Protocol::I2c);
        let (packets, _) = run(&trace(1_000_000, bus.0), &[decoder]);
        let values = packets
            .iter()
            .map(|event| event.value.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            values,
            [
                "Start",
                "0xF4",
                "0x2C3",
                "Repeated start",
                "0x2C3",
                "0x5A",
                "Stop"
            ]
        );
        assert_eq!(packets[4].detail, "10-bit address · Read · ACK");
        assert_eq!(packets[5].detail, "Data · NACK");
        assert!(packets.iter().all(|event| !event.warning));
    }

    #[test]
    fn i2c_does_not_borrow_ten_bit_addresses_from_unrelated_transfers() {
        for (acknowledged, stop, read_header) in [
            (false, false, 0xF5),
            (true, true, 0xF5),
            (true, false, 0xF7),
        ] {
            let mut bus = I2cWire::new();
            bus.start();
            bus.byte(0xF4, true);
            bus.byte(0xC3, acknowledged);
            if stop {
                bus.stop();
            }
            bus.start();
            bus.byte(read_header, false);
            bus.stop();
            let (packets, _) = run(&trace(1_000_000, bus.0), &[Decoder::new(Protocol::I2c)]);
            let warnings = packets
                .iter()
                .filter(|packet| packet.warning)
                .collect::<Vec<_>>();
            assert_eq!(warnings.len(), 1);
            assert_eq!(warnings[0].value, format!("0x{read_header:02X}"));
            assert!(
                warnings[0]
                    .detail
                    .contains("without a matching write address")
            );
        }
    }

    #[test]
    fn i2c_stop_setup_is_not_mistaken_for_the_ninth_clock() {
        let mut bus = I2cWire::new();
        bus.start();
        bus.data_bits(0x90);
        bus.stop();
        let capture = trace(1_000_000, bus.0);
        let decoder = Decoder::new(Protocol::I2c);
        let (packets, _) = run(&capture, std::slice::from_ref(&decoder));
        assert_eq!(
            packets.iter().map(|p| p.value.as_str()).collect::<Vec<_>>(),
            ["Start", "Incomplete byte", "Stop"]
        );
        assert!(packets[1].warning);
        assert!(packets[1].detail.contains("8 of 9"));

        let search = Scope::Search {
            protocol: Some(Protocol::I2c),
            text: "I²C".into(),
        };
        let (found, _) =
            run_cancellable(&capture, std::slice::from_ref(&decoder), &search, || false);
        assert_eq!(shape(&packets), shape(&found));
        let selection = csv::Selection {
            range: None,
            protocol: Some(Protocol::I2c),
            text: "INCOMPLETE".into(),
        };
        let root = tempfile::tempdir().unwrap();
        let mut bytes = Vec::new();
        csv::all(
            &capture,
            &[decoder],
            &selection,
            root.path(),
            &mut bytes,
            &|| false,
        )
        .unwrap();
        let rows = ::csv::Reader::from_reader(bytes.as_slice())
            .records()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(&rows[0][3], "Incomplete byte");
    }

    #[test]
    fn i2c_resynchronizes_on_start_after_a_simultaneous_data_and_clock_edge() {
        let mut bus = I2cWire::new();
        bus.start();
        bus.bit(false);
        bus.0.extend([3, 1]);
        bus.byte(0xEE, true);
        bus.start();
        bus.byte(0x90, true);
        bus.stop();
        let (packets, _) = run(&trace(1_000_000, bus.0), &[Decoder::new(Protocol::I2c)]);
        assert_eq!(
            packets.iter().map(|p| p.value.as_str()).collect::<Vec<_>>(),
            ["Start", "Ambiguous clock", "Start", "0x48", "Stop"]
        );
        assert!(packets[1].warning);
    }

    #[test]
    fn i2c_accepts_an_ack_at_the_end_of_a_capture() {
        let mut bus = I2cWire::new();
        bus.start();
        bus.byte(0x90, true);
        bus.0.pop();
        let (packets, _) = run(&trace(1_000_000, bus.0), &[Decoder::new(Protocol::I2c)]);
        assert_eq!(packets.len(), 2);
        assert_eq!(packets[1].detail, "Address · Write · ACK");
    }

    #[test]
    fn i2c_ten_bit_context_survives_indexed_blocks_and_time_scoping() {
        use crate::capture::{self, indexed};
        use silogic_signal::{SampleWidth, Samples};

        let mut bus = I2cWire::new();
        bus.start();
        bus.byte(0xF4, true);
        bus.byte(0xC3, true);
        let first_transfer = bus.0.len();
        bus.start();
        bus.byte(0xF5, true);
        bus.byte(0x5A, false);
        bus.stop();

        let width = SampleWidth::Nibble;
        let block = indexed::chunk_samples(width);
        let mut samples = vec![3; block - first_transfer];
        samples.extend(bus.0);
        let directory = tempfile::tempdir().unwrap();
        let mut writer = indexed::Writer::new(directory.path(), width, 1_000_000, 3).unwrap();
        for chunk in samples.chunks(block) {
            writer.push(&Samples::from(chunk.to_vec())).unwrap();
        }
        let file = writer.finish(false, None, |_| {}).unwrap().0.unwrap();
        let indexed = capture::open(file.path()).unwrap();
        let memory = trace(1_000_000, samples);
        let scope = Scope::Time(block..memory.len());
        let decoders = [Decoder::new(Protocol::I2c)];
        let (actual, _) = run_cancellable(&indexed, &decoders, &scope, || false);
        let (expected, _) = run_cancellable(&memory, &decoders, &scope, || false);
        assert_eq!(shape(&actual), shape(&expected));
        assert_eq!(actual[1].value, "0x2C3");
        assert_eq!(actual[1].detail, "10-bit address · Read · ACK");
        assert_eq!(indexed.read_error(), None);
    }
}
