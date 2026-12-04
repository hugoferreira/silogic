pub mod continuous;

use crate::capture::{self, Capture, CaptureError};
use serde::{Deserialize, Serialize};
use slogic_usb::{Condition, Config};
use std::{
    sync::{Arc, atomic::AtomicBool},
    time::Duration,
};

pub use slogic_usb::{CHANNELS as CHANNEL_COUNT, Device, LinkSpeed, Phase, THRESHOLD_VOLTS};
pub const ALL_CHANNELS: u16 = u16::MAX;
const CAPTURE_TIMEOUT_SECS: u64 = 120;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trigger {
    Off,
    Rising,
    Falling,
    Either,
    High,
    Low,
}
impl Trigger {
    pub const CONDITIONS: [Self; 5] = [
        Self::Rising,
        Self::Falling,
        Self::Either,
        Self::High,
        Self::Low,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Immediate",
            Self::Rising => "Rising edge",
            Self::Falling => "Falling edge",
            Self::Either => "Either edge",
            Self::High => "High level",
            Self::Low => "Low level",
        }
    }
    fn condition(self) -> Option<Condition> {
        match self {
            Self::Off => None,
            Self::Rising => Some(Condition::Rising),
            Self::Falling => Some(Condition::Falling),
            Self::Either => Some(Condition::Either),
            Self::High => Some(Condition::High),
            Self::Low => Some(Condition::Low),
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
        capture::MAX_SAMPLES as u64 / self.rate_mhz.saturating_mul(1000).max(1)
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
    }

    fn capture_config(&self, link: LinkSpeed) -> Result<Config, String> {
        let samples = usize::try_from(self.sample_count()).unwrap_or(usize::MAX);
        let trigger = if self.mode == CaptureMode::Trigger {
            Some(slogic_usb::Trigger {
                pin: self.trigger_pin,
                condition: self
                    .trigger
                    .condition()
                    .ok_or("Choose a trigger condition.")?,
                pretrigger_percent: self.pretrigger_percent,
            })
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
        "SLogic16U3".into(),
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
        assert!(matches!(
            settings.trigger.condition(),
            Some(Condition::Either)
        ));
        assert_eq!(settings.trigger_pin, 7);
        let saved = serde_json::to_string(&settings).unwrap();
        assert!(serde_json::from_str::<Settings>(&saved).unwrap() == settings);
    }
}
