pub mod continuous;

use crate::capture::{self, Capture};
use serde::{Deserialize, Serialize};
use slogic_usb::{Condition, Config};
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

pub use slogic_usb::{CHANNELS as CHANNEL_COUNT, Device, LinkSpeed, Phase, THRESHOLD_VOLTS};
#[derive(Debug)]
pub enum CaptureError {
    Cancelled,
    Failed(String),
}

pub const ALL_CHANNELS: u16 = u16::MAX;
pub const MODEL_NAME: &str = "SLogic16U3";
const CAPTURE_TIMEOUT_SECS: u64 = 120;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger {
    Off,
    Rising,
    Falling,
    Either,
    High,
    Low,
    HighPulse,
    LowPulse,
    SpiWord,
}
impl Trigger {
    pub const CONDITIONS: [Self; 8] = [
        Self::Rising,
        Self::Falling,
        Self::Either,
        Self::High,
        Self::Low,
        Self::HighPulse,
        Self::LowPulse,
        Self::SpiWord,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Immediate",
            Self::Rising => "Rising edge",
            Self::Falling => "Falling edge",
            Self::Either => "Either edge",
            Self::High => "High level",
            Self::Low => "Low level",
            Self::HighPulse => "High pulse width",
            Self::LowPulse => "Low pulse width",
            Self::SpiWord => "SPI word",
        }
    }
    pub fn is_pulse(self) -> bool {
        matches!(self, Self::HighPulse | Self::LowPulse)
    }
    fn condition(self, rate: u64, pulse: PulseSettings) -> Result<Condition, String> {
        match self {
            Self::Off => Err("Choose a trigger condition.".into()),
            Self::Rising => Ok(Condition::Rising),
            Self::Falling => Ok(Condition::Falling),
            Self::Either => Ok(Condition::Either),
            Self::High => Ok(Condition::High),
            Self::Low => Ok(Condition::Low),
            Self::HighPulse | Self::LowPulse => {
                let width = capture::timing::pulse_bounds(
                    rate.saturating_mul(1_000_000),
                    pulse.min_ns,
                    pulse.max_ns,
                )
                .ok_or("No whole sample period fits these pulse width limits.")?;
                Ok(Condition::Pulse {
                    high: self == Self::HighPulse,
                    min: width.start,
                    max: (pulse.max_ns != 0).then_some(width.end - 1),
                })
            }
            Self::SpiWord => unreachable!("SPI uses settings and input validation"),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PulseSettings {
    pub min_ns: u64,
    pub max_ns: u64,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SpiTriggerSettings {
    pub data_pin: usize,
    pub select_pin: Option<usize>,
    pub mode: u8,
    pub bits: u8,
    pub lsb_first: bool,
    pub select_high: bool,
    pub expected: u32,
}

impl Default for SpiTriggerSettings {
    fn default() -> Self {
        Self {
            data_pin: 1,
            select_pin: None,
            mode: 0,
            bits: 8,
            lsb_first: false,
            select_high: false,
            expected: 0,
        }
    }
}

impl From<SpiTriggerSettings> for slogic_usb::spi::WordMatch {
    fn from(settings: SpiTriggerSettings) -> Self {
        Self {
            data_pin: settings.data_pin,
            select_pin: settings.select_pin,
            mode: settings.mode,
            bits: settings.bits,
            lsb_first: settings.lsb_first,
            select_high: settings.select_high,
            expected: settings.expected,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CaptureMode {
    Timer,
    Trigger,
    Continuous,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedSettings")]
pub struct Settings {
    pub enabled_channels: u16,
    pub rate_mhz: u64,
    pub milliseconds: u64,
    pub threshold: f32,
    pub mode: CaptureMode,
    pub trigger: Trigger,
    pub trigger_pin: usize,
    pub pretrigger_percent: u8,
    pub pulse: PulseSettings,
    pub spi_trigger: SpiTriggerSettings,
    pub qualifier_mask: u16,
    pub qualifier_value: u16,
    pub qualifier_during_pulse: bool,
}

// Earlier versions stored a contiguous device mode as `channels`.
#[derive(Deserialize)]
struct SavedSettings {
    channels: Option<usize>,
    enabled_channels: Option<u16>,
    rate_mhz: u64,
    milliseconds: u64,
    threshold: f32,
    mode: Option<CaptureMode>,
    use_trigger: Option<bool>,
    trigger: Trigger,
    trigger_pin: usize,
    #[serde(default = "default_pretrigger")]
    pretrigger_percent: u8,
    #[serde(default)]
    pulse: PulseSettings,
    #[serde(default)]
    spi_trigger: SpiTriggerSettings,
    #[serde(default)]
    qualifier_mask: u16,
    #[serde(default)]
    qualifier_value: u16,
    #[serde(default)]
    qualifier_during_pulse: bool,
}

const fn default_pretrigger() -> u8 {
    10
}

impl From<SavedSettings> for Settings {
    fn from(saved: SavedSettings) -> Self {
        let mut settings = Self {
            enabled_channels: saved.enabled_channels.unwrap_or(match saved.channels {
                Some(4) => 0x000f,
                Some(8) => 0x00ff,
                _ => ALL_CHANNELS,
            }),
            rate_mhz: saved.rate_mhz,
            milliseconds: saved.milliseconds,
            threshold: saved.threshold,
            mode: saved.mode.unwrap_or_else(|| {
                if saved.use_trigger.unwrap_or(saved.trigger != Trigger::Off) {
                    CaptureMode::Trigger
                } else {
                    CaptureMode::Timer
                }
            }),
            trigger: if saved.trigger == Trigger::Off {
                Trigger::Rising
            } else {
                saved.trigger
            },
            trigger_pin: saved.trigger_pin,
            pretrigger_percent: saved.pretrigger_percent.min(100),
            pulse: saved.pulse,
            spi_trigger: saved.spi_trigger,
            qualifier_mask: saved.qualifier_mask,
            qualifier_value: saved.qualifier_value,
            qualifier_during_pulse: saved.qualifier_during_pulse,
        };
        settings.apply_channel_limits(LinkSpeed::Unknown);
        settings.threshold = settings
            .threshold
            .clamp(*THRESHOLD_VOLTS.start(), *THRESHOLD_VOLTS.end());
        settings
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            enabled_channels: ALL_CHANNELS,
            rate_mhz: 100,
            milliseconds: 20,
            threshold: 1.7,
            mode: CaptureMode::Timer,
            trigger: Trigger::Rising,
            trigger_pin: 0,
            pretrigger_percent: default_pretrigger(),
            pulse: PulseSettings::default(),
            spi_trigger: SpiTriggerSettings::default(),
            qualifier_mask: 0,
            qualifier_value: 0,
            qualifier_during_pulse: false,
        }
    }
}

impl Settings {
    pub fn channel_mode(&self) -> usize {
        slogic_usb::channel_mode(self.enabled_channels)
    }

    pub fn sample_rates(&self, link: LinkSpeed) -> &'static [u64] {
        slogic_usb::sample_rates(self.enabled_channels, link)
    }

    pub fn sample_count(&self) -> u64 {
        self.rate_mhz
            .saturating_mul(self.milliseconds)
            .saturating_mul(1000)
    }

    pub fn max_duration_ms(&self) -> u64 {
        slogic_usb::MAX_SAMPLES as u64 / self.rate_mhz.saturating_mul(1000).max(1)
    }

    pub fn apply_channel_limits(&mut self, link: LinkSpeed) {
        if let Some((&first, rest)) = self.sample_rates(link).split_first() {
            self.rate_mhz = rest
                .iter()
                .copied()
                .rfind(|&rate| rate <= self.rate_mhz)
                .unwrap_or(first);
        }
        if self.enabled_channels != 0
            && !capture::channel_enabled(self.enabled_channels, self.trigger_pin)
        {
            self.trigger_pin = self.enabled_channels.trailing_zeros() as usize;
        }
        self.milliseconds = self.milliseconds.clamp(1, self.max_duration_ms().max(1));
        self.qualifier_mask &= self.enabled_channels & !(1 << self.trigger_pin.min(15));
        self.qualifier_value &= self.qualifier_mask;
        if self.trigger == Trigger::SpiWord {
            let signals = self.enabled_channels & !(1 << self.trigger_pin.min(15));
            if !capture::channel_enabled(signals, self.spi_trigger.data_pin) {
                self.spi_trigger.data_pin = signals.trailing_zeros() as usize;
            }
            self.spi_trigger.select_pin = self.spi_trigger.select_pin.filter(|&pin| {
                pin != self.spi_trigger.data_pin && capture::channel_enabled(signals, pin)
            });
        }
    }

    fn capture_config(&self, link: LinkSpeed) -> Result<Config, String> {
        let samples = usize::try_from(self.sample_count()).unwrap_or(usize::MAX);
        let trigger = if self.mode == CaptureMode::Trigger {
            let mut trigger = slogic_usb::Trigger::new(
                self.trigger_pin,
                self.trigger_condition()?,
                self.pretrigger_percent,
            );
            trigger.qualifier_mask = self.qualifier_mask;
            trigger.qualifier_value = self.qualifier_value;
            trigger.qualifier_during_pulse = self.qualifier_during_pulse;
            Some(trigger)
        } else {
            None
        };
        let config = Config {
            inputs: self.enabled_channels,
            rate_mhz: self.rate_mhz,
            threshold_volts: self.threshold,
            samples,
            trigger,
            timeout: Duration::from_secs(CAPTURE_TIMEOUT_SECS),
        };
        config.validate(link).map_err(|error| error.to_string())?;
        Ok(config)
    }

    pub fn trigger_condition(&self) -> Result<Condition, String> {
        if self.trigger == Trigger::SpiWord {
            let word = slogic_usb::spi::WordMatch::from(self.spi_trigger);
            word.validate(self.trigger_pin, self.enabled_channels)
                .map_err(|err| err.to_string())?;
            return Ok(Condition::SpiWord(word));
        }
        self.trigger.condition(self.rate_mhz, self.pulse)
    }
}

pub fn scan() -> Result<Vec<Device>, String> {
    slogic_usb::scan().map_err(|error| error.to_string())
}

pub fn record(
    device: &Device,
    settings: &Settings,
    stop: &AtomicBool,
    phase: impl FnMut(Phase),
) -> Result<Arc<Capture>, CaptureError> {
    let config = settings
        .capture_config(device.link_speed())
        .map_err(CaptureError::Failed)?;
    let raw = device
        .capture(config, stop, phase)
        .map_err(|error| match error {
            slogic_usb::Error::Cancelled => CaptureError::Cancelled,
            error => CaptureError::Failed(error.to_string()),
        })?;
    let names = (0..settings.channel_mode())
        .map(|pin| format!("D{pin}"))
        .collect();
    let mut capture = Capture::new(
        MODEL_NAME.into(),
        config.rate_mhz * 1_000_000,
        names,
        raw.samples,
    );
    capture.trigger_sample = raw.trigger_index;
    capture
        .retain_channels(settings.enabled_channels)
        .map_err(CaptureError::Failed)?;
    Ok(Arc::new(capture))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulse_limits_round_inward_and_excluded_qualifiers_clear() {
        let mut settings = Settings {
            rate_mhz: 100,
            enabled_channels: 0b0111,
            trigger: Trigger::LowPulse,
            trigger_pin: 1,
            pulse: PulseSettings {
                min_ns: 11,
                max_ns: 29,
            },
            qualifier_mask: 0b1111,
            qualifier_value: 0b1111,
            ..Settings::default()
        };
        settings.apply_channel_limits(LinkSpeed::Usb3);
        assert_eq!(settings.qualifier_mask, 0b0101);
        assert_eq!(settings.qualifier_value, 0b0101);
        assert!(matches!(
            settings.trigger_condition().unwrap(),
            Condition::Pulse {
                high: false,
                min: 2,
                max: Some(2)
            }
        ));
        settings.pulse.max_ns = 19;
        assert!(settings.trigger_condition().is_err());
    }

    #[test]
    fn highest_input_and_negotiated_link_limit_sample_rates() {
        let mut settings = Settings {
            enabled_channels: 1 << 2,
            rate_mhz: 800,
            trigger_pin: 15,
            ..Settings::default()
        };
        settings.apply_channel_limits(LinkSpeed::Usb3);
        assert_eq!(settings.channel_mode(), 4);
        assert_eq!(settings.rate_mhz, if cfg!(windows) { 400 } else { 800 });
        assert_eq!(settings.trigger_pin, 2);

        settings.enabled_channels |= 1 << 7;
        settings.apply_channel_limits(LinkSpeed::Usb2);
        assert_eq!(settings.channel_mode(), 8);
        assert_eq!(settings.rate_mhz, 40);
        settings.enabled_channels |= 1 << 15;
        settings.apply_channel_limits(LinkSpeed::Usb2);
        assert_eq!(settings.channel_mode(), 16);
        assert_eq!(settings.rate_mhz, 20);
        assert!(settings.sample_rates(LinkSpeed::FullOrLow).is_empty());

        settings.enabled_channels = 0;
        settings.apply_channel_limits(LinkSpeed::Usb3);
        assert_eq!(settings.channel_mode(), 0);
        assert!(settings.sample_rates(LinkSpeed::Usb3).is_empty());
    }

    #[test]
    fn capture_keeps_sparse_physical_inputs_and_arms_only_in_trigger_mode() {
        let mut settings = Settings {
            enabled_channels: (1 << 15) | 1,
            rate_mhz: 20,
            milliseconds: 12,
            threshold: 2.4,
            trigger_pin: 15,
            trigger: Trigger::Falling,
            pretrigger_percent: 40,
            ..Settings::default()
        };
        let timer = settings.capture_config(LinkSpeed::Usb2).unwrap();
        assert_eq!(timer.inputs, 0x8001);
        assert_eq!(timer.samples, 240_000);
        assert!(timer.trigger.is_none());
        settings.mode = CaptureMode::Trigger;
        let trigger = settings
            .capture_config(LinkSpeed::Usb2)
            .unwrap()
            .trigger
            .unwrap();
        assert_eq!(trigger.pin, 15);
        assert!(matches!(trigger.condition, Condition::Falling));
        assert_eq!(trigger.pretrigger_percent, 40);

        settings.trigger_pin = 8;
        assert!(settings.capture_config(LinkSpeed::Usb2).is_err());
        settings.enabled_channels = 0;
        assert!(settings.capture_config(LinkSpeed::Usb2).is_err());
    }

    #[test]
    fn earlier_settings_preserve_channel_width_and_trigger_selection() {
        let legacy = r#"{"channels":8,"rate_mhz":50,"milliseconds":10,"threshold":2.4,"trigger":"Either","trigger_pin":7}"#;
        let settings: Settings = serde_json::from_str(legacy).unwrap();
        assert_eq!(settings.enabled_channels, 0xff);
        assert_eq!(settings.sample_count(), 500_000);
        assert_eq!(settings.mode, CaptureMode::Trigger);
        assert_eq!(settings.pretrigger_percent, 10);
        assert!(!settings.qualifier_during_pulse);
        assert!(matches!(
            settings.trigger_condition(),
            Ok(Condition::Either)
        ));
        assert_eq!(settings.trigger_pin, 7);
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(serde_json::from_str::<Settings>(&saved).unwrap() == settings);
    }
}
