//! Direct USB acquisition for Sipeed's SLogic16U3.
//!
//! The crate owns the capture settings, register protocol, transfer queue, and
//! sample reconstruction. A caller supplies a cancellation flag and can observe
//! capture phases without managing USB buffers or touching the filesystem.

mod diagnostics;
mod discovery;
mod protocol;
mod stream;
pub use diagnostics::{DieTemperature, FirmwareDiagnostics, FirmwareState};
pub use discovery::{DiscoveryUpdate, DiscoveryWatch, scan, watch_devices};
pub use silogic_signal::{SampleSlice, SampleWidth, Samples};
pub mod spi;

use std::{
    fmt,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
    time::{Duration, Instant},
};

use nusb::{
    DeviceInfo, Endpoint, MaybeFuture, Speed,
    transfer::{Buffer, Bulk, In, TransferError},
};
use protocol::{RUN, RegisterIo, STOP, set_control};
use silogic_signal::channel_enabled;
use stream::{Collector, SampleDecoder, stream_transfer_plan, transfer_plan};

const VENDOR_ID: u16 = 0x359f;
const PRODUCT_ID: u16 = 0x3031;
const INTERFACE: u8 = 0;
const DATA_IN: u8 = 0x82;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const DATA_TIMEOUT: Duration = Duration::from_secs(1);
const DRAIN_TIMEOUT: Duration = Duration::from_millis(50);
const DRAIN_READ_BYTES: usize = 64 * 1024;
const DRAIN_READ_LIMIT: usize = 32;
const CANCEL_TIMEOUT: Duration = Duration::from_millis(500);
const CAPTURE_START_ATTEMPTS: usize = 2;
const USB3_PAYLOAD_LIMIT_MBPS: u64 = 3_200;
const WINDOWS_PAYLOAD_LIMIT_MBPS: u64 = 1_600;
const USB2_PAYLOAD_LIMIT_MBPS: u64 = 320;
pub const MAX_SAMPLES: usize = 64_000_000;
pub const CHANNELS: usize = 16;
pub const HERTZ_PER_MEGAHERTZ: u64 = 1_000_000;
pub const THRESHOLD_VOLTS: std::ops::RangeInclusive<f32> = 0.0..=6.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LinkSpeed {
    Usb3,
    Usb2,
    FullOrLow,
    #[default]
    Unknown,
}

impl From<Option<Speed>> for LinkSpeed {
    fn from(speed: Option<Speed>) -> Self {
        match speed {
            Some(Speed::Super | Speed::SuperPlus) => Self::Usb3,
            Some(Speed::High) => Self::Usb2,
            Some(Speed::Full | Speed::Low) => Self::FullOrLow,
            _ => Self::Unknown,
        }
    }
}

impl LinkSpeed {
    pub fn label(self) -> &'static str {
        match self {
            Self::Usb3 => "USB 3",
            Self::Usb2 => "USB 2 · High Speed",
            Self::FullOrLow => "USB · Low bandwidth",
            Self::Unknown => "USB",
        }
    }
}

/// The hardware samples a contiguous bank covering the highest selected pin.
pub fn channel_mode(inputs: u16) -> usize {
    match inputs {
        0 => 0,
        0x0001..=0x000f => 4,
        0x0010..=0x00ff => 8,
        _ => CHANNELS,
    }
}

pub fn sample_rates(inputs: u16, link: LinkSpeed) -> &'static [u64] {
    const RATES_MHZ: [u64; 15] = [
        5, 8, 10, 16, 20, 25, 32, 40, 50, 80, 100, 160, 200, 400, 800,
    ];
    let bank = channel_mode(inputs) as u64;
    if bank == 0 {
        return &[];
    }
    // Cap the USB payload rate in Mbit/s for the host and negotiated link.
    let host_limit = if cfg!(windows) {
        WINDOWS_PAYLOAD_LIMIT_MBPS
    } else {
        USB3_PAYLOAD_LIMIT_MBPS
    };
    let link_limit = match link {
        LinkSpeed::Usb3 | LinkSpeed::Unknown => host_limit,
        LinkSpeed::Usb2 => USB2_PAYLOAD_LIMIT_MBPS,
        LinkSpeed::FullOrLow => 0,
    };
    &RATES_MHZ[..RATES_MHZ.partition_point(|&rate| rate <= host_limit.min(link_limit) / bank)]
}

#[derive(Clone, Debug)]
pub struct Device {
    info: DeviceInfo,
}

/// USB descriptor data and the negotiated speed cached by the operating system.
#[derive(Clone, Copy, Debug)]
pub struct UsbInfo<'a> {
    pub product: Option<&'a str>,
    pub manufacturer: Option<&'a str>,
    pub serial: Option<&'a str>,
    pub vendor_id: u16,
    pub product_id: u16,
    pub usb_version: u16,
    pub device_revision: u16,
    pub negotiated_speed: Option<&'static str>,
}

impl Device {
    /// The operating system's identifier for this USB attachment.
    pub fn id(&self) -> nusb::DeviceId {
        self.info.id()
    }

    pub fn name(&self) -> String {
        let id = self.info.device_address();
        match self
            .info
            .serial_number()
            .filter(|serial| !serial.is_empty())
        {
            Some(serial) => format!("SLogic16U3 · {serial}"),
            None => format!("SLogic16U3 · USB device {id}"),
        }
    }

    pub fn link_speed(&self) -> LinkSpeed {
        self.info.speed().into()
    }

    /// Read the discovery snapshot without opening the device or interrupting a capture.
    pub fn usb_info(&self) -> UsbInfo<'_> {
        UsbInfo {
            product: self.info.product_string(),
            manufacturer: self.info.manufacturer_string(),
            serial: self.info.serial_number(),
            vendor_id: self.info.vendor_id(),
            product_id: self.info.product_id(),
            usb_version: self.info.usb_version(),
            device_revision: self.info.device_version(),
            negotiated_speed: match self.info.speed() {
                Some(Speed::Low) => Some("1.5 Mb/s"),
                Some(Speed::Full) => Some("12 Mb/s"),
                Some(Speed::High) => Some("480 Mb/s"),
                Some(Speed::Super) => Some("5 Gb/s"),
                Some(Speed::SuperPlus) => Some("10 Gb/s"),
                _ => None,
            },
        }
    }

    /// Read one diagnostic snapshot while the analyzer is idle.
    pub fn firmware_diagnostics(&self) -> Result<FirmwareDiagnostics, Error> {
        let device = self
            .info
            .open()
            .wait()
            .map_err(|error| Error::usb("Open analyzer", error))?;

        #[cfg(target_os = "windows")]
        {
            let interface = device
                .claim_interface(INTERFACE)
                .wait()
                .map_err(|error| Error::usb("Claim analyzer USB interface", error))?;
            diagnostics::read(|address| interface.read(address))
        }
        #[cfg(not(target_os = "windows"))]
        {
            diagnostics::read(|address| {
                protocol::read_register(address, |request, timeout| {
                    device.control_in(request, timeout).wait()
                })
            })
        }
    }

    /// Capture exact-length samples, each with the original physical pin indices.
    pub fn capture(
        &self,
        config: Config,
        cancel: &AtomicBool,
        mut phase: impl FnMut(Phase),
    ) -> Result<Capture, Error> {
        config.validate(self.link_speed())?;
        check_cancel(cancel)?;
        let inputs = config.input_config();
        let (interface, mut endpoint) = self.connect(inputs)?;
        let bank = channel_mode(config.inputs);
        let mut collector = Collector::new(config)?;
        let (size, depth) = transfer_plan(bank, config, endpoint.max_packet_size());

        for attempt in 1..=CAPTURE_START_ATTEMPTS {
            check_cancel(cancel)?;
            prepare_stream(&interface, &mut endpoint, inputs, cancel, size, depth)?;
            let result = set_control(&interface, RUN).and_then(|()| {
                phase(if config.trigger.is_some() {
                    Phase::WaitingForTrigger
                } else {
                    Phase::Recording
                });
                collect(
                    &mut endpoint,
                    config,
                    &mut collector,
                    size,
                    cancel,
                    &mut phase,
                )
            });
            stop_stream(&interface, &mut endpoint, None)?;

            match result {
                Ok(()) => {
                    protocol::check_capture(&interface)?;
                    return Ok(collector.finish());
                }
                Err(Error::NoData) if attempt < CAPTURE_START_ATTEMPTS => {}
                Err(error) => return Err(error),
            }
        }
        Err(Error::NoData)
    }

    /// Receive packed samples until stopped. The sink must keep pace and may reject data.
    /// On stop, all samples already delivered to the sink form the recording.
    /// `buffer_bytes` reports the capacity of the owned USB transfer buffers.
    pub fn stream(
        &self,
        config: InputConfig,
        stop: &AtomicBool,
        buffer_bytes: &AtomicUsize,
        mut phase: impl FnMut(Phase),
        mut sink: impl FnMut(SampleSlice<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let _usage = ResetBufferUsage(buffer_bytes);
        config.validate(self.link_speed())?;
        check_cancel(stop)?;
        let (interface, mut endpoint) = self.connect(config)?;
        let bank = channel_mode(config.inputs);
        let (size, depth) = stream_transfer_plan(bank, config.rate_mhz, endpoint.max_packet_size());
        for attempt in 1..=CAPTURE_START_ATTEMPTS {
            let queued = prepare_stream(&interface, &mut endpoint, config, stop, size, depth)?;
            let mut spare = endpoint.allocate(size);
            buffer_bytes.store(queued + spare.capacity(), Ordering::Relaxed);
            let mut decoder = SampleDecoder::new(bank);
            let result = set_control(&interface, RUN).and_then(|()| {
                phase(Phase::Recording);
                receive(
                    &mut endpoint,
                    size,
                    stop,
                    None,
                    &mut spare,
                    Some(buffer_bytes),
                    |bytes| {
                        decoder.receive(bytes, &mut sink)?;
                        Ok(false)
                    },
                )
            });
            let capacity = spare.capacity();
            drop(spare);
            buffer_bytes.fetch_sub(capacity, Ordering::Relaxed);
            stop_stream(&interface, &mut endpoint, Some(buffer_bytes))?;
            match result {
                Err(Error::Cancelled) => {
                    phase(Phase::Finishing);
                    return protocol::check_capture(&interface);
                }
                Err(Error::NoData) if attempt < CAPTURE_START_ATTEMPTS => {}
                result => return result,
            }
        }
        Err(Error::NoData)
    }

    fn connect(&self, config: InputConfig) -> Result<(nusb::Interface, Endpoint<Bulk, In>), Error> {
        let device = self
            .info
            .open()
            .wait()
            .map_err(|e| Error::usb("Open analyzer", e))?;
        config.validate(
            device
                .speed()
                .map_or(self.link_speed(), |speed| Some(speed).into()),
        )?;
        #[cfg(not(target_os = "windows"))]
        activate_capture_configuration(&device)?;
        let interface = device
            .claim_interface(INTERFACE)
            .wait()
            .map_err(|e| Error::usb("Claim analyzer USB interface", e))?;
        let endpoint = interface
            .endpoint::<Bulk, In>(DATA_IN)
            .map_err(|e| Error::usb("Open analyzer data endpoint", e))?;
        Ok((interface, endpoint))
    }
}

#[cfg(not(target_os = "windows"))]
fn activate_capture_configuration(device: &nusb::Device) -> Result<(), Error> {
    // Some hosts enumerate the analyzer but leave it at configuration zero.
    // Selecting its advertised configuration makes the capture interface usable.
    if device.active_configuration().is_err() {
        let configuration = device
            .configurations()
            .find(|configuration| {
                configuration.interface_alt_settings().any(|interface| {
                    interface.interface_number() == INTERFACE
                        && interface.alternate_setting() == 0
                        && interface.endpoints().any(|endpoint| {
                            endpoint.address() == DATA_IN
                                && endpoint.transfer_type() == nusb::descriptors::TransferType::Bulk
                        })
                })
            })
            .ok_or(Error::Protocol(
                "The analyzer did not report a USB configuration for capture.",
            ))?;
        device
            .set_configuration(configuration.configuration_value())
            .wait()
            .map_err(|error| Error::usb("Activate analyzer USB configuration", error))?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
pub enum Condition {
    Rising,
    Falling,
    Either,
    High,
    Low,
    Pulse {
        high: bool,
        min: u64,
        max: Option<u64>,
    },
    SpiWord(spi::WordMatch),
}

#[derive(Clone, Copy, Debug)]
pub struct Trigger {
    pub pin: usize,
    pub condition: Condition,
    pub pretrigger_percent: u8,
    pub qualifier_mask: u16,
    pub qualifier_value: u16,
    pub qualifier_during_pulse: bool,
}

impl Trigger {
    pub fn new(pin: usize, condition: Condition, pretrigger_percent: u8) -> Self {
        Self {
            pin,
            condition,
            pretrigger_percent,
            qualifier_mask: 0,
            qualifier_value: 0,
            qualifier_during_pulse: false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub inputs: u16,
    pub rate_mhz: u64,
    pub threshold_volts: f32,
    pub samples: usize,
    pub trigger: Option<Trigger>,
    pub timeout: Duration,
}

impl Config {
    fn input_config(self) -> InputConfig {
        InputConfig {
            inputs: self.inputs,
            rate_mhz: self.rate_mhz,
            threshold_volts: self.threshold_volts,
        }
    }

    pub fn validate(self, link: LinkSpeed) -> Result<(), Error> {
        self.input_config().validate(link)?;
        if !(1..=MAX_SAMPLES).contains(&self.samples) {
            return Err(Error::Invalid(
                "One capture can hold between one and 64 million samples.",
            ));
        }
        if self.timeout.is_zero() {
            return Err(Error::Invalid("The capture timeout must be positive."));
        }
        if let Some(trigger) = self.trigger {
            if !channel_enabled(self.inputs, trigger.pin) {
                return Err(Error::Invalid(
                    "Choose an enabled digital input for the trigger.",
                ));
            }
            if trigger.pretrigger_percent > 100 {
                return Err(Error::Invalid("Set pre-trigger between 0% and 100%."));
            }
            if trigger.qualifier_mask & !(self.inputs & !(1 << trigger.pin)) != 0
                || trigger.qualifier_value & !trigger.qualifier_mask != 0
            {
                return Err(Error::Invalid(
                    "Trigger qualifiers must use other enabled inputs.",
                ));
            }
            if let Condition::Pulse { min, max, .. } = trigger.condition
                && (min == 0 || max.is_some_and(|max| max < min))
            {
                return Err(Error::Invalid(
                    "Pulse widths must include at least one whole sample period.",
                ));
            }
            if let Condition::SpiWord(word) = trigger.condition {
                word.validate(trigger.pin, self.inputs)?;
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug)]
pub struct InputConfig {
    pub inputs: u16,
    pub rate_mhz: u64,
    pub threshold_volts: f32,
}

impl InputConfig {
    pub fn validate(self, link: LinkSpeed) -> Result<(), Error> {
        if self.inputs == 0 {
            return Err(Error::Invalid(
                "Select at least one digital input before recording.",
            ));
        }
        if !sample_rates(self.inputs, link).contains(&self.rate_mhz) {
            return Err(Error::Invalid(
                "Choose a supported sample rate for the USB connection and selected inputs.",
            ));
        }
        if !THRESHOLD_VOLTS.contains(&self.threshold_volts) {
            return Err(Error::Invalid(
                "Choose a switching threshold between 0 and 6 V.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    WaitingForTrigger,
    Recording,
    Finishing,
}

#[derive(Debug)]
pub struct Capture {
    pub samples: Samples,
    /// The index of the trigger, or the end of a 100% pre-trigger capture.
    pub trigger_index: Option<usize>,
}

#[derive(Debug)]
pub enum Error {
    Invalid(&'static str),
    Usb {
        operation: &'static str,
        details: String,
    },
    RegisterTransfer {
        address: u16,
        writing: bool,
        error: TransferError,
    },
    Protocol(&'static str),
    Cancelled,
    Timeout {
        waiting_for_trigger: bool,
    },
    NoData,
    StreamStalled,
    Sink(&'static str),
    Overflow,
    Memory,
}

impl Error {
    fn usb(operation: &'static str, error: impl fmt::Display) -> Self {
        Self::Usb {
            operation,
            details: error.to_string(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Protocol(message) | Self::Sink(message) => f.write_str(message),
            Self::Usb { operation, details } => write!(f, "{operation}: {details}"),
            Self::RegisterTransfer { address, writing, error } => {
                let action = if *writing { "Write" } else { "Read" };
                write!(f, "{action} analyzer register {address:#06x}: {error}")
            }
            Self::Cancelled => f.write_str("Capture stopped."),
            Self::Timeout {
                waiting_for_trigger: true,
            } => f.write_str("Timed out waiting for the trigger."),
            Self::Timeout {
                waiting_for_trigger: false,
            } => f.write_str("Capture timed out."),
            Self::NoData => {
                f.write_str("The analyzer sent no data. Reconnect it to USB and try again.")
            }
            Self::StreamStalled => f.write_str("The USB sample stream stalled during capture."),
            Self::Overflow => f.write_str("The analyzer reported a buffer overflow. Try lowering the sample rate or using a faster USB port."),
            Self::Memory => f.write_str("There is not enough memory for this capture."),
        }
    }
}

impl std::error::Error for Error {}

fn check_cancel(cancel: &AtomicBool) -> Result<(), Error> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::Cancelled)
    } else {
        Ok(())
    }
}

fn prepare(
    io: &impl RegisterIo,
    endpoint: &mut Endpoint<Bulk, In>,
    cancel: &AtomicBool,
) -> Result<(), Error> {
    set_control(io, STOP)?;
    // Firmware can reject a redundant clear. Treat an actual bulk failure as the error.
    let _ = endpoint.clear_halt().wait();

    // Remove any buffered samples left by a previous process or cancelled run.
    let drain_size = DRAIN_READ_BYTES.next_multiple_of(endpoint.max_packet_size());
    let mut buffer = endpoint.allocate(drain_size);
    for _ in 0..DRAIN_READ_LIMIT {
        check_cancel(cancel)?;
        endpoint.submit(buffer);
        let completed = match endpoint.wait_next_complete(DRAIN_TIMEOUT) {
            Some(completed) => completed,
            None => {
                endpoint.cancel_all();
                endpoint
                    .wait_next_complete(CANCEL_TIMEOUT)
                    .ok_or(Error::Protocol(
                        "The USB connection did not release an analyzer transfer.",
                    ))?
            }
        };
        match completed.status {
            Ok(()) if completed.buffer.len() < drain_size => break,
            Err(TransferError::Cancelled) if completed.buffer.is_empty() => break,
            Err(TransferError::Stall) => break,
            Ok(()) | Err(TransferError::Cancelled) => {
                buffer = completed.buffer;
                buffer.set_requested_len(drain_size);
            }
            Err(error) => return Err(Error::usb("Drain analyzer data endpoint", error)),
        }
    }
    check_cancel(cancel)?;
    protocol::reset_module(io)?;
    let _ = endpoint.clear_halt().wait();
    Ok(())
}

struct ResetBufferUsage<'a>(&'a AtomicUsize);

impl Drop for ResetBufferUsage<'_> {
    fn drop(&mut self) {
        self.0.store(0, Ordering::Relaxed);
    }
}

fn stop_stream(
    io: &impl RegisterIo,
    endpoint: &mut Endpoint<Bulk, In>,
    buffer_bytes: Option<&AtomicUsize>,
) -> Result<(), Error> {
    // The pending reads keep draining the FIFO while STOP is sent.
    let stopped = set_control(io, STOP).or_else(|_| set_control(io, STOP));
    endpoint.cancel_all();
    let started = Instant::now();
    while endpoint.pending() != 0 && started.elapsed() < CANCEL_TIMEOUT {
        if let Some(completed) = endpoint.wait_next_complete(POLL_INTERVAL)
            && let Some(usage) = buffer_bytes
        {
            usage.fetch_sub(completed.buffer.capacity(), Ordering::Relaxed);
        }
    }
    stopped?;
    if endpoint.pending() != 0 {
        return Err(Error::Protocol(
            "The USB connection did not release the analyzer transfers.",
        ));
    }
    Ok(())
}

fn prepare_stream(
    io: &impl RegisterIo,
    endpoint: &mut Endpoint<Bulk, In>,
    config: InputConfig,
    cancel: &AtomicBool,
    size: usize,
    depth: usize,
) -> Result<usize, Error> {
    check_cancel(cancel)?;
    prepare(io, endpoint, cancel)?;
    protocol::configure(io, config, cancel)?;
    protocol::ready_capture(io)?;
    check_cancel(cancel)?;
    // Queue reads before RUN to receive the start of the sample stream.
    let mut capacity = 0;
    for _ in 0..depth {
        let buffer = endpoint.allocate(size);
        capacity += buffer.capacity();
        endpoint.submit(buffer);
    }
    Ok(capacity)
}

fn collect(
    endpoint: &mut Endpoint<Bulk, In>,
    config: Config,
    collector: &mut Collector,
    size: usize,
    cancel: &AtomicBool,
    phase: &mut impl FnMut(Phase),
) -> Result<(), Error> {
    let mut decoder = SampleDecoder::new(channel_mode(config.inputs));
    let mut spare = endpoint.allocate(size);
    receive(
        endpoint,
        size,
        cancel,
        Some(config.timeout),
        &mut spare,
        None,
        |bytes| {
            let was_waiting = collector.waiting();
            collector.receive(&mut decoder, bytes)?;
            if was_waiting && !collector.waiting() {
                phase(Phase::Recording);
            }
            if collector.complete() {
                phase(Phase::Finishing);
            }
            Ok(collector.complete())
        },
    )
    .map_err(|error| match error {
        Error::Timeout { .. } => Error::Timeout {
            waiting_for_trigger: collector.waiting(),
        },
        error => error,
    })
}

fn receive(
    endpoint: &mut Endpoint<Bulk, In>,
    size: usize,
    cancel: &AtomicBool,
    timeout: Option<Duration>,
    spare: &mut Buffer,
    buffer_bytes: Option<&AtomicUsize>,
    mut consume: impl FnMut(&[u8]) -> Result<bool, Error>,
) -> Result<(), Error> {
    let started = Instant::now();
    let mut last_data = started;
    let mut received_data = false;
    loop {
        check_cancel(cancel)?;
        if timeout.is_some_and(|limit| started.elapsed() >= limit) {
            return Err(Error::Timeout {
                waiting_for_trigger: false,
            });
        }
        if last_data.elapsed() >= DATA_TIMEOUT {
            return Err(if received_data {
                Error::StreamStalled
            } else {
                Error::NoData
            });
        }
        let Some(completed) = endpoint.wait_next_complete(POLL_INTERVAL) else {
            continue;
        };
        if let Err(error) = completed.status {
            if let Some(usage) = buffer_bytes {
                usage.fetch_sub(completed.buffer.capacity(), Ordering::Relaxed);
            }
            return Err(Error::usb("Read analyzer samples", error));
        }
        let mut previous_spare = std::mem::replace(spare, completed.buffer);
        previous_spare.set_requested_len(size);
        endpoint.submit(previous_spare);
        if !spare.is_empty() {
            received_data = true;
            last_data = Instant::now();
            if consume(spare)? {
                return Ok(());
            }
        }
        spare.clear();
    }
}
