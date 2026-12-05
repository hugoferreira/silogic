//! SLogic16U3 register and AUX mailbox protocol.

use std::{sync::atomic::AtomicBool, time::Duration};

use nusb::{
    Interface, MaybeFuture,
    transfer::{ControlIn, ControlOut, ControlType, Recipient, TransferError},
};

use crate::{Error, InputConfig, channel_mode, check_cancel};

const CTRL: u16 = 0x0004;
pub const STOP: u32 = 0;
pub const RUN: u32 = 1;
const RESET: u32 = 2;
const FLAGS: u16 = 0x0008;
const FIFO_OVERFLOW: u32 = 1 << 1;
const INTERNAL_ERROR: u32 = 1 << 2;
const AUX: u16 = 0x000c;
const PAYLOAD: u16 = 0x0010;
const CLOCK_DIVIDER: u16 = 0x0014;
const AUX_READY: u32 = 1 << 16;
const AUX_LENGTH_MASK: u32 = 0xfe00;
const AUX_LENGTH_SHIFT: u32 = 9;
const REGISTER_READ_REQUEST: u8 = 0;
const REGISTER_WRITE_REQUEST: u8 = 1;
const REGISTER_BYTES: usize = size_of::<u32>();
const CONTROL_TIMEOUT: Duration = Duration::from_millis(500);
const CONTROL_CONFIRM_ATTEMPTS: usize = 3;
const MAILBOX_ACK_POLLS: usize = 8;
const CLOCK_CONFIG_ATTEMPTS: usize = 3;
const CLOCK_BASE_SHIFT: u32 = 16;
const CLOCK_BASE_MASK: u32 = u32::MAX << CLOCK_BASE_SHIFT;
const PREFERRED_CLOCK_BASE_MHZ: u32 = 800;
const MAX_CLOCK_DIVISOR: u64 = 256;
const THRESHOLD_DAC_STEPS: f64 = 1_024.0;
const THRESHOLD_DAC_REFERENCE_VOLTS: f64 = 3.33;
const THRESHOLD_INPUT_VOLTAGE_SCALE: f64 = 2.0;

pub trait RegisterIo {
    fn read(&self, address: u16) -> Result<u32, Error>;
    fn write(&self, address: u16, value: u32) -> Result<(), Error>;
}

impl RegisterIo for Interface {
    fn read(&self, address: u16) -> Result<u32, Error> {
        read_register(address, |request, timeout| {
            self.control_in(request, timeout).wait()
        })
    }

    fn write(&self, address: u16, value: u32) -> Result<(), Error> {
        self.control_out(
            ControlOut {
                control_type: ControlType::Vendor,
                recipient: Recipient::Device,
                request: REGISTER_WRITE_REQUEST,
                value: address,
                index: 0,
                data: &value.to_le_bytes(),
            },
            CONTROL_TIMEOUT,
        )
        .wait()
        .map_err(|error| Error::RegisterTransfer {
            address,
            writing: true,
            error,
        })
    }
}

pub(super) fn read_register(
    address: u16,
    control_in: impl FnOnce(ControlIn, Duration) -> Result<Vec<u8>, TransferError>,
) -> Result<u32, Error> {
    let request = ControlIn {
        control_type: ControlType::Vendor,
        recipient: Recipient::Device,
        request: REGISTER_READ_REQUEST,
        value: address,
        index: 0,
        length: REGISTER_BYTES as u16,
    };
    let bytes = control_in(request, CONTROL_TIMEOUT).map_err(|error| Error::RegisterTransfer {
        address,
        writing: false,
        error,
    })?;
    let word = bytes
        .try_into()
        .map_err(|_| Error::Protocol("The analyzer returned a short register read."))?;
    Ok(u32::from_le_bytes(word))
}

// Some revisions do not answer every readback. A USB STALL on an optional read
// means that register cannot be checked. Disconnections and other failures propagate.
pub(super) fn optional_register(result: Result<u32, Error>) -> Result<Option<u32>, Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(Error::RegisterTransfer {
            error: TransferError::Stall,
            ..
        }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn read_optional(io: &impl RegisterIo, address: u16) -> Result<Option<u32>, Error> {
    optional_register(io.read(address))
}

pub fn set_control(io: &impl RegisterIo, value: u32) -> Result<(), Error> {
    for _ in 0..CONTROL_CONFIRM_ATTEMPTS {
        io.write(CTRL, value)?;
        if read_optional(io, CTRL)?.is_none_or(|actual| actual as u8 == value as u8) {
            return Ok(());
        }
    }
    Err(Error::Protocol(
        "The analyzer did not confirm its start or stop command.",
    ))
}

pub fn reset_module(io: &impl RegisterIo) -> Result<(), Error> {
    let asserted = io.write(CTRL, RESET);
    let released = set_control(io, STOP);
    asserted.and(released)
}

fn check_internal_error(flags: u32) -> Result<(), Error> {
    if flags & INTERNAL_ERROR != 0 {
        return Err(Error::Protocol(
            "The analyzer reported an internal error. Reconnect it to USB and try again.",
        ));
    }
    Ok(())
}

pub fn ready_capture(io: &impl RegisterIo) -> Result<(), Error> {
    let Some(flags) = read_optional(io, FLAGS)? else {
        return Ok(());
    };
    // The ready bit can remain clear on a working SLogic. Only the error bits
    // are useful here. Write only the overflow bit; the rest are read-only.
    check_internal_error(flags)?;
    if flags & FIFO_OVERFLOW != 0 {
        io.write(FLAGS, FIFO_OVERFLOW)?;
        check_capture(io)?;
    }
    Ok(())
}

pub fn check_capture(io: &impl RegisterIo) -> Result<(), Error> {
    let Some(flags) = read_optional(io, FLAGS)? else {
        return Ok(());
    };
    check_internal_error(flags)?;
    if flags & FIFO_OVERFLOW != 0 {
        return Err(Error::Overflow);
    }
    Ok(())
}

#[repr(u8)]
#[derive(Clone, Copy)]
enum Command {
    Channels = 1,
    Rate = 2,
    Threshold = 3,
    Pattern = 5,
}

struct Mailbox<'a, T> {
    io: &'a T,
    bytes: usize,
}

impl<'a, T: RegisterIo> Mailbox<'a, T> {
    fn open(io: &'a T, command: Command, cancel: &AtomicBool) -> Result<Self, Error> {
        let selector = command as u8;
        check_cancel(cancel)?;
        io.write(AUX, u32::from(selector))?;
        for _ in 0..MAILBOX_ACK_POLLS {
            check_cancel(cancel)?;
            let header = io.read(AUX)?;
            if header & AUX_READY != 0 && header as u8 == selector {
                let bytes = ((header & AUX_LENGTH_MASK) >> AUX_LENGTH_SHIFT) as usize;
                let required = match command {
                    Command::Channels | Command::Threshold => 2,
                    Command::Rate => 8,
                    Command::Pattern => 1,
                };
                if bytes < required {
                    return Err(Error::Protocol(
                        "The analyzer returned an incomplete configuration payload.",
                    ));
                }
                return Ok(Self { io, bytes });
            }
        }
        Err(Error::Protocol(
            "The analyzer did not acknowledge its configuration command.",
        ))
    }

    fn set_value(&self, value: u32, error: &'static str) -> Result<(), Error> {
        // Control transfers always move a word. Verify only the declared data bytes.
        // Touch only the register this command needs, even if it claims a longer
        // payload. The following addresses include debug controls on newer images.
        let mask =
            u32::MAX >> (u8::BITS as usize * (REGISTER_BYTES - self.bytes.min(REGISTER_BYTES)));
        self.io.write(PAYLOAD, value)?;
        if self.io.read(PAYLOAD)? & mask != value {
            return Err(Error::Protocol(error));
        }
        Ok(())
    }
}

pub fn configure(
    io: &impl RegisterIo,
    config: InputConfig,
    cancel: &AtomicBool,
) -> Result<(), Error> {
    let channel_mask = (1u32 << channel_mode(config.inputs)) - 1;
    Mailbox::open(io, Command::Channels, cancel)?.set_value(
        channel_mask,
        "The analyzer did not accept the requested input bank.",
    )?;
    configure_clock(io, config.rate_mhz, cancel)?;
    let threshold = (f64::from(config.threshold_volts) * THRESHOLD_DAC_STEPS
        / (THRESHOLD_DAC_REFERENCE_VOLTS * THRESHOLD_INPUT_VOLTAGE_SCALE))
        .round() as u32;
    Mailbox::open(io, Command::Threshold, cancel)?.set_value(
        threshold,
        "The analyzer did not accept the requested switching threshold.",
    )?;
    Mailbox::open(io, Command::Pattern, cancel)?
        .set_value(0, "The analyzer did not return to normal input mode.")
}

fn configure_clock(io: &impl RegisterIo, rate_mhz: u64, cancel: &AtomicBool) -> Result<(), Error> {
    for _ in 0..CLOCK_CONFIG_ATTEMPTS {
        let _clock = Mailbox::open(io, Command::Rate, cancel)?;
        let base = select_clock(io, rate_mhz)?;
        let divider = (u64::from(base >> CLOCK_BASE_SHIFT) / rate_mhz - 1) as u32;
        io.write(PAYLOAD, base)?;
        io.write(CLOCK_DIVIDER, divider)?;

        // A plain read sees the mailbox scratch word. A fresh command asks
        // the clock logic again and can expose a write that never took effect.
        let _confirmed = Mailbox::open(io, Command::Rate, cancel)?;
        if io.read(PAYLOAD)? == base && io.read(CLOCK_DIVIDER)? == divider {
            return Ok(());
        }
    }
    Err(Error::Protocol(
        "The analyzer did not accept the requested sampling clock.",
    ))
}

fn select_clock(io: &impl RegisterIo, rate_mhz: u64) -> Result<u32, Error> {
    fn supports(word: u32, rate_mhz: u64) -> bool {
        let base = u64::from(word >> CLOCK_BASE_SHIFT);
        base > 0 && base.is_multiple_of(rate_mhz) && base / rate_mhz <= MAX_CLOCK_DIVISOR
    }

    let first = io.read(PAYLOAD)?;
    let index = first as u16;
    if index > 1 {
        return Err(Error::Protocol(
            "The analyzer reported an unknown clock slot.",
        ));
    }
    if first >> CLOCK_BASE_SHIFT == PREFERRED_CLOCK_BASE_MHZ && supports(first, rate_mhz) {
        return Ok(first);
    }

    let next = index ^ 1;
    io.write(PAYLOAD, (first & CLOCK_BASE_MASK) | u32::from(next))?;
    let other = io.read(PAYLOAD)?;
    if other as u16 == next
        && supports(other, rate_mhz)
        && (other >> CLOCK_BASE_SHIFT == PREFERRED_CLOCK_BASE_MHZ || !supports(first, rate_mhz))
    {
        return Ok(other);
    }
    if supports(first, rate_mhz) {
        io.write(PAYLOAD, first)?;
        if io.read(PAYLOAD)? == first {
            return Ok(first);
        }
    }

    Err(Error::Protocol(
        "The analyzer has no clock for the selected sample rate.",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque};

    #[derive(Debug, PartialEq, Eq)]
    enum Operation {
        Read(u16, u32),
        Write(u16, u32),
        ReadError(u16, TransferError),
    }
    use Operation::{Read, ReadError, Write};

    struct Registers(RefCell<VecDeque<Operation>>);

    impl Registers {
        fn script(operations: impl IntoIterator<Item = Operation>) -> Self {
            Self(RefCell::new(operations.into_iter().collect()))
        }

        fn assert_consumed(&self) {
            assert!(
                self.0.borrow().is_empty(),
                "remaining operations: {:?}",
                self.0.borrow()
            );
        }
    }

    impl RegisterIo for Registers {
        fn read(&self, address: u16) -> Result<u32, Error> {
            match self.0.borrow_mut().pop_front() {
                Some(Read(expected, value)) if address == expected => Ok(value),
                Some(ReadError(expected, error)) if address == expected => {
                    Err(Error::RegisterTransfer {
                        address,
                        writing: false,
                        error,
                    })
                }
                other => panic!("read from {address:#06x}, expected {other:?}"),
            }
        }

        fn write(&self, address: u16, value: u32) -> Result<(), Error> {
            assert_eq!(self.0.borrow_mut().pop_front(), Some(Write(address, value)));
            Ok(())
        }
    }

    fn header(cmd: Command, len: u32) -> u32 {
        AUX_READY | (len << 9) | cmd as u32
    }

    #[test]
    fn programs_bank_clock_dac_and_normal_mode_using_measured_mailbox_sizes() {
        let clock_slot_zero = 1400 << 16;
        let clock_slot_one = (800 << 16) | 1;
        let io = Registers::script([
            Write(AUX, 1),
            Read(AUX, header(Command::Pattern, 1)), // Ready belongs to the previous request.
            Read(AUX, header(Command::Channels, 2)),
            Write(PAYLOAD, 0xffff),
            Read(PAYLOAD, 0xcafe_ffff), // Upper bytes are USB padding.
            Write(AUX, 2),
            Read(AUX, header(Command::Rate, 8)),
            Read(PAYLOAD, clock_slot_zero),
            Write(PAYLOAD, clock_slot_zero | 1),
            Read(PAYLOAD, clock_slot_one),
            Write(PAYLOAD, clock_slot_one),
            Write(CLOCK_DIVIDER, 7),
            Write(AUX, 2),
            Read(AUX, header(Command::Rate, 8)),
            Read(PAYLOAD, clock_slot_one),
            Read(CLOCK_DIVIDER, 7),
            Write(AUX, 3),
            Read(AUX, header(Command::Threshold, 2)),
            Write(PAYLOAD, 261),
            Read(PAYLOAD, 0x5a5a_0105),
            Write(AUX, 5),
            Read(AUX, header(Command::Pattern, 1)),
            Write(PAYLOAD, 0),
            Read(PAYLOAD, 0xa5a5_a500),
        ]);
        let config = InputConfig {
            inputs: 0x8001,
            rate_mhz: 100,
            threshold_volts: 1.7,
        };
        configure(&io, config, &AtomicBool::new(false)).unwrap();
        io.assert_consumed();
    }

    #[test]
    fn reissues_the_clock_transaction_when_the_first_write_did_not_stick() {
        let clock = 800 << 16;
        let transaction = [
            Write(AUX, 2),
            Read(AUX, header(Command::Rate, 8)),
            Read(PAYLOAD, clock),
            Write(PAYLOAD, clock),
            Write(CLOCK_DIVIDER, 7),
            Write(AUX, 2),
            Read(AUX, header(Command::Rate, 8)),
            Read(PAYLOAD, clock),
        ];
        let io = Registers::script(
            transaction
                .into_iter()
                .chain([Read(CLOCK_DIVIDER, 15)])
                .chain([
                    Write(AUX, 2),
                    Read(AUX, header(Command::Rate, 8)),
                    Read(PAYLOAD, clock),
                    Write(PAYLOAD, clock),
                    Write(CLOCK_DIVIDER, 7),
                    Write(AUX, 2),
                    Read(AUX, header(Command::Rate, 8)),
                    Read(PAYLOAD, clock),
                    Read(CLOCK_DIVIDER, 7),
                ]),
        );
        configure_clock(&io, 100, &AtomicBool::new(false)).unwrap();
        io.assert_consumed();
    }

    #[test]
    fn mailbox_timeout_and_short_payload_never_touch_configuration_data() {
        let cancel = AtomicBool::new(false);
        let io = Registers::script(
            [Write(AUX, 1)]
                .into_iter()
                .chain(std::iter::repeat_with(|| Read(AUX, header(Command::Pattern, 1))).take(8)),
        );
        assert!(matches!(
            Mailbox::open(&io, Command::Channels, &cancel),
            Err(Error::Protocol(_))
        ));
        io.assert_consumed();
        assert!(matches!(
            Mailbox::open(&io, Command::Channels, &AtomicBool::new(true)),
            Err(Error::Cancelled)
        ));

        let io = Registers::script([Write(AUX, 2), Read(AUX, header(Command::Rate, 4))]);
        assert!(matches!(
            configure_clock(&io, 100, &cancel),
            Err(Error::Protocol(_))
        ));
        io.assert_consumed();
    }

    #[test]
    fn oversized_mailbox_claim_never_touches_debug_registers() {
        let io = Registers::script([
            Write(AUX, 5),
            Read(AUX, header(Command::Pattern, 127)),
            Write(PAYLOAD, 0),
            Read(PAYLOAD, 2),
        ]);
        let tx = Mailbox::open(&io, Command::Pattern, &AtomicBool::new(false)).unwrap();
        assert!(matches!(
            tx.set_value(0, "Pattern did not stick."),
            Err(Error::Protocol(_))
        ));
        io.assert_consumed();
    }

    #[test]
    fn retries_a_missed_control_write_and_accepts_older_stalling_readback() {
        let io = Registers::script([
            Write(CTRL, RUN),
            Read(CTRL, STOP),
            Write(CTRL, RUN),
            Read(CTRL, RUN),
            Write(CTRL, STOP),
            ReadError(CTRL, TransferError::Stall),
        ]);
        set_control(&io, RUN).unwrap();
        set_control(&io, STOP).unwrap();
        io.assert_consumed();
    }

    #[test]
    fn clears_a_prior_overrun_without_gating_on_ready_and_rejects_new_overflows() {
        let io = Registers::script([
            Read(FLAGS, 0), // The ready bit is clear on some working firmware.
            Read(FLAGS, FIFO_OVERFLOW),
            Write(FLAGS, FIFO_OVERFLOW),
            Read(FLAGS, 0),
            Read(FLAGS, FIFO_OVERFLOW),
            Read(FLAGS, INTERNAL_ERROR | FIFO_OVERFLOW),
            ReadError(FLAGS, TransferError::Stall),
            ReadError(FLAGS, TransferError::Disconnected),
        ]);
        ready_capture(&io).unwrap();
        ready_capture(&io).unwrap();
        assert!(matches!(check_capture(&io), Err(Error::Overflow)));
        assert!(matches!(ready_capture(&io), Err(Error::Protocol(_))));
        ready_capture(&io).unwrap();
        assert!(matches!(
            check_capture(&io),
            Err(Error::RegisterTransfer {
                error: TransferError::Disconnected,
                ..
            })
        ));
        io.assert_consumed();
    }
}
