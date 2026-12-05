use crate::{
    Capture, Condition, Config, Error, HERTZ_PER_MEGAHERTZ, SampleSlice, SampleWidth, Samples,
    Trigger, channel_mode,
};

// The first four bytes after each RUN are a device prefix, not samples.
const PREFIX_BYTES: usize = 4;
const TARGET_TRANSFERS_PER_SECOND: usize = 200;
const MIN_TRANSFER_BYTES: usize = 32 * 1024;
const MAX_TRANSFER_BYTES: usize = 2 * 1024 * 1024;
const STREAM_QUEUE_DEPTH: usize = 6;

pub struct SampleDecoder {
    width: SampleWidth,
    prefix_left: usize,
    low_byte: Option<u8>,
}

impl SampleDecoder {
    pub fn new(bank: usize) -> Self {
        Self {
            width: SampleWidth::from_bits(bank as u8).expect("valid hardware sample width"),
            prefix_left: PREFIX_BYTES,
            low_byte: None,
        }
    }

    pub(crate) fn receive(
        &mut self,
        bytes: &[u8],
        mut consume: impl FnMut(SampleSlice<'_>) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let skip = self.prefix_left.min(bytes.len());
        self.prefix_left -= skip;
        let mut body = &bytes[skip..];
        if body.is_empty() {
            return Ok(());
        }
        if self.width == SampleWidth::Word {
            if let Some(low) = self.low_byte.take() {
                let word = [low, body[0]];
                consume(SampleSlice::from_bytes(self.width, &word).unwrap())?;
                body = &body[1..];
            }
            if !body.len().is_multiple_of(2) {
                let (tail, words) = body.split_last().unwrap();
                self.low_byte = Some(*tail);
                body = words;
            }
        }
        consume(SampleSlice::from_bytes(self.width, body).unwrap())
    }
}

pub fn transfer_plan(bank: usize, config: Config, max_packet: usize) -> (usize, usize) {
    let (target, depth) = stream_transfer_plan(bank, config.rate_mhz, max_packet);
    if config.trigger.is_some() {
        return (target, depth);
    }
    let capture_bytes = (config.samples * bank).div_ceil(8) + PREFIX_BYTES;
    let size = target.min(capture_bytes).next_multiple_of(max_packet);
    (size, capture_bytes.div_ceil(size).min(depth))
}

pub(crate) fn stream_transfer_plan(
    bank: usize,
    rate_mhz: u64,
    max_packet: usize,
) -> (usize, usize) {
    // Keep about 5 ms in each receive buffer, up to 2 MiB per transfer.
    // Six such transfers fit in Linux's default USB buffer budget.
    let wire_bytes_per_second = rate_mhz as usize * HERTZ_PER_MEGAHERTZ as usize * bank / 8;
    let target = (wire_bytes_per_second / TARGET_TRANSFERS_PER_SECOND)
        .clamp(MIN_TRANSFER_BYTES, MAX_TRANSFER_BYTES);
    (target.next_multiple_of(max_packet), STREAM_QUEUE_DEPTH)
}

pub struct Collector {
    target: usize,
    samples: Samples,
    trigger_index: Option<usize>,
    armed: Option<Armed>,
}

impl Collector {
    pub fn new(config: Config) -> Result<Self, Error> {
        let width = SampleWidth::from_bits(channel_mode(config.inputs) as u8)
            .expect("validated capture settings");
        let mut samples = Samples::new(width);
        let armed = if let Some(trigger) = config.trigger {
            Some(Armed::new(trigger, config.samples, width)?)
        } else {
            samples
                .try_reserve_exact(config.samples)
                .map_err(|_| Error::Memory)?;
            None
        };
        Ok(Self {
            target: config.samples,
            samples,
            trigger_index: None,
            armed,
        })
    }

    pub fn waiting(&self) -> bool {
        self.armed.is_some()
    }
    pub fn complete(&self) -> bool {
        self.samples.len() == self.target
    }

    pub fn receive(&mut self, decoder: &mut SampleDecoder, bytes: &[u8]) -> Result<(), Error> {
        decoder.receive(bytes, |samples| self.receive_samples(samples))
    }

    fn receive_samples(&mut self, incoming: SampleSlice<'_>) -> Result<(), Error> {
        if let Some(armed) = &mut self.armed {
            let Some(hit) = armed.find_trigger(incoming) else {
                return Ok(());
            };
            let mut armed = self.armed.take().expect("trigger is armed");
            armed.before.rotate_left(armed.oldest);
            self.samples = armed.before;
            self.trigger_index = Some(self.samples.len());
            self.samples
                .try_reserve_exact(self.target - self.samples.len())
                .map_err(|_| Error::Memory)?;
            self.append(incoming.slice(hit..incoming.len()));
        } else {
            self.append(incoming);
        }
        Ok(())
    }

    fn append(&mut self, incoming: SampleSlice<'_>) {
        let remaining = self.target - self.samples.len();
        self.samples
            .append(incoming.slice(0..remaining.min(incoming.len())));
    }

    pub fn finish(self) -> Capture {
        Capture {
            samples: self.samples,
            trigger_index: self.trigger_index,
        }
    }
}

struct Armed {
    trigger: Trigger,
    pin_mask: u16,
    pretrigger: usize,
    before: Samples,
    oldest: usize,
    previous: Option<bool>,
    pulse_length: Option<u64>,
    spi: Option<crate::spi::Matcher>,
}

impl Armed {
    fn new(trigger: Trigger, target: usize, width: SampleWidth) -> Result<Self, Error> {
        let pretrigger = target * usize::from(trigger.pretrigger_percent) / 100;
        let mut before = Samples::new(width);
        before
            .try_reserve_exact(pretrigger)
            .map_err(|_| Error::Memory)?;
        Ok(Self {
            trigger,
            pin_mask: 1 << trigger.pin,
            pretrigger,
            before,
            oldest: 0,
            previous: None,
            pulse_length: None,
            spi: match trigger.condition {
                Condition::SpiWord(setup) => Some(crate::spi::Matcher::new(trigger.pin, setup)),
                _ => None,
            },
        })
    }

    fn find_trigger(&mut self, incoming: SampleSlice<'_>) -> Option<usize> {
        let fill = (self.pretrigger - self.before.len()).min(incoming.len());
        if fill != 0 {
            let history = incoming.slice(0..fill);
            self.before.append(history);
            if let Some(spi) = &mut self.spi {
                for sample in history.iter() {
                    spi.push(sample);
                }
            }
            self.previous = Some(incoming.value(fill - 1) & self.pin_mask != 0);
        }
        let candidates = incoming.slice(fill..incoming.len());
        let qualified =
            |sample| sample & self.trigger.qualifier_mask == self.trigger.qualifier_value;
        let hit = match self.trigger.condition {
            Condition::SpiWord(_) => {
                let spi = self.spi.as_mut().expect("SPI trigger has a matcher");
                candidates
                    .iter()
                    .position(|sample| spi.push(sample) && qualified(sample))
            }
            Condition::Pulse {
                high: polarity,
                min,
                max,
            } => candidates.iter().position(|sample| {
                let high = sample & self.pin_mask != 0;
                let previous = self.previous.replace(high);
                if high == polarity {
                    if self.trigger.qualifier_during_pulse && !qualified(sample) {
                        self.pulse_length = None;
                    } else if previous == Some(!high) {
                        self.pulse_length = Some(1);
                    } else if let Some(length) = &mut self.pulse_length {
                        *length = length.saturating_add(1);
                    }
                    false
                } else {
                    self.pulse_length
                        .take()
                        .is_some_and(|length| length >= min && max.is_none_or(|max| length <= max))
                        && qualified(sample)
                }
            }),
            condition => candidates.iter().position(|sample| {
                let high = sample & self.pin_mask != 0;
                let previous = self.previous.replace(high);
                let hit = match condition {
                    Condition::Rising => high && previous == Some(false),
                    Condition::Falling => !high && previous == Some(true),
                    Condition::Either => previous.is_some_and(|value| value != high),
                    Condition::High => high,
                    Condition::Low => !high,
                    Condition::Pulse { .. } | Condition::SpiWord(_) => {
                        unreachable!("stateful trigger")
                    }
                };
                hit && qualified(sample)
            }),
        };

        self.remember(candidates.slice(0..hit.unwrap_or(candidates.len())));
        hit.map(|offset| fill + offset)
    }

    fn remember(&mut self, history: SampleSlice<'_>) {
        if self.pretrigger == 0 || history.is_empty() {
            return;
        }
        if history.len() >= self.pretrigger {
            self.before.overwrite(
                0,
                history.slice(history.len() - self.pretrigger..history.len()),
            );
            self.oldest = 0;
        } else {
            let contiguous = history.len().min(self.pretrigger - self.oldest);
            self.before
                .overwrite(self.oldest, history.slice(0..contiguous));
            self.before
                .overwrite(0, history.slice(contiguous..history.len()));
            self.oldest = (self.oldest + history.len()) % self.pretrigger;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn spi_word_triggers_on_the_final_bit_even_when_history_fills_mid_word() {
        let mut config = config(10);
        config.inputs = 0b0111;
        let setup = crate::spi::WordMatch {
            data_pin: 1,
            select_pin: Some(2),
            mode: 0,
            bits: 4,
            lsb_first: false,
            select_high: false,
            expected: 0xA,
        };
        config.trigger = Some(Trigger::new(0, Condition::SpiWord(setup), 50));
        assert!(setup.validate(0, config.inputs).is_ok());
        assert!(setup.validate(1, config.inputs).is_err());
        assert!(
            crate::spi::WordMatch {
                expected: 16,
                ..setup
            }
            .validate(0, config.inputs)
            .is_err()
        );
        let mut collector = Collector::new(config).unwrap();
        for (index, values) in [
            &[4, 7, 4, 2, 3][..],
            &[0, 1, 2, 3, 0][..],
            &[1, 4, 4, 4, 4][..],
        ]
        .into_iter()
        .enumerate()
        {
            let packed = Samples::from(values.to_vec());
            collector
                .receive_samples(packed.slice(0..packed.len()))
                .unwrap();
            assert_eq!(collector.waiting(), index < 2);
        }
        assert!(collector.complete());
        let capture = collector.finish();
        assert_eq!(capture.trigger_index, Some(5));
        assert_eq!(
            capture.samples.slice(0..10).iter().collect::<Vec<_>>(),
            [0, 1, 2, 3, 0, 1, 4, 4, 4, 4]
        );
    }

    fn config(samples: usize) -> Config {
        Config {
            inputs: 0x8001,
            rate_mhz: 100,
            threshold_volts: 1.7,
            samples,
            trigger: None,
            timeout: Duration::from_secs(1),
        }
    }

    #[test]
    fn reconstructs_each_bank_with_split_prefix_word_and_exact_cutoff() {
        for (bank, expected) in [
            (4, [1, 2, 3]),
            (8, [0x21, 0x43, 0x65]),
            (16, [0x4321, 0x8765, 0xcba9]),
        ] {
            let mut decoder = SampleDecoder::new(bank);
            let mut config = config(3);
            config.inputs = ((1u32 << bank) - 1) as u16;
            let mut collector = Collector::new(config).unwrap();
            for bytes in [
                &[0xaa][..],
                &[0xbb, 0xcc, 0xdd, 0x21],
                &[0x43, 0x65],
                &[0x87],
                &[0xa9, 0xcb, 0xfe],
            ] {
                collector.receive(&mut decoder, bytes).unwrap();
            }
            let capture = collector.finish();
            assert_eq!(
                capture.samples.slice(0..3).iter().collect::<Vec<_>>(),
                expected,
                "bank {bank}"
            );
            assert_eq!(capture.samples.bytes().len(), (3 * bank).div_ceil(8));
        }
    }

    #[test]
    fn keeps_exact_pretrigger_history_and_finds_edge_across_transfers() {
        let mut config = config(5);
        config.trigger = Some(Trigger::new(15, Condition::Rising, 40));
        let mut collector = Collector::new(config).unwrap();
        let mut decoder = SampleDecoder::new(16);
        collector.receive(&mut decoder, &[0; 4]).unwrap();
        collector
            .receive(&mut decoder, &[1, 0, 2, 0, 3, 0])
            .unwrap();
        assert!(collector.waiting());
        collector
            .receive(&mut decoder, &[4, 0x80, 5, 0x80])
            .unwrap();
        assert!(!collector.waiting());
        assert!(!collector.complete());
        collector
            .receive(&mut decoder, &[6, 0x80, 7, 0x80])
            .unwrap();
        assert!(collector.complete());
        let capture = collector.finish();
        assert_eq!(capture.trigger_index, Some(2));
        assert_eq!(
            capture.samples.slice(0..5).iter().collect::<Vec<_>>(),
            [2, 3, 0x8004, 0x8005, 0x8006]
        );
    }

    #[test]
    fn arms_after_history_is_full_even_when_all_samples_precede_the_trigger() {
        let mut config = config(2);
        config.inputs = 1;
        config.trigger = Some(Trigger::new(0, Condition::High, 100));
        let mut collector = Collector::new(config).unwrap();
        let mut decoder = SampleDecoder::new(4);
        collector
            .receive(&mut decoder, &[0, 0, 0, 0, 0x21, 0x34])
            .unwrap();
        assert!(collector.complete());
        let capture = collector.finish();
        assert_eq!(capture.trigger_index, Some(2));
        assert_eq!(capture.samples.bytes(), [0x42]);
    }

    #[test]
    fn wraps_odd_pretrigger_history_and_appends_odd_aligned_nibbles() {
        let mut config = config(6);
        config.inputs = 0x0f;
        config.trigger = Some(Trigger::new(0, Condition::Rising, 50));
        let mut collector = Collector::new(config).unwrap();
        let mut decoder = SampleDecoder::new(4);
        for bytes in [&[0, 0][..], &[0, 0, 0x42, 0x86], &[0xca], &[0xf7], &[0x3b]] {
            collector.receive(&mut decoder, bytes).unwrap();
        }
        let capture = collector.finish();
        assert_eq!(capture.trigger_index, Some(3));
        assert_eq!(
            capture.samples.slice(0..6).iter().collect::<Vec<_>>(),
            [8, 10, 12, 7, 15, 11]
        );
    }

    #[test]
    fn pulse_trigger_uses_exact_width_and_qualifiers_across_usb_transfers() {
        let mut config = config(6);
        let mut trigger = Trigger::new(
            15,
            Condition::Pulse {
                high: true,
                min: 2,
                max: Some(3),
            },
            50,
        );
        trigger.qualifier_mask = 1;
        trigger.qualifier_value = 1;
        config.trigger = Some(trigger);
        let mut collector = Collector::new(config).unwrap();
        let mut decoder = SampleDecoder::new(16);
        collector.receive(&mut decoder, &[0; 4]).unwrap();
        let mut feed = |collector: &mut Collector, values: &[u16]| {
            let bytes: Vec<_> = values
                .iter()
                .flat_map(|value| value.to_le_bytes())
                .collect();
            collector.receive(&mut decoder, &bytes).unwrap();
        };
        feed(&mut collector, &[0, 0, 0, 0x8000, 1, 0x8000, 0x8000, 0]);
        assert!(
            collector.waiting(),
            "short and unqualified pulses must be ignored"
        );
        feed(&mut collector, &[0x8000, 0x8000, 0x8000, 0x8000, 1, 0x8000]);
        assert!(collector.waiting(), "an overlong pulse must be ignored");
        feed(&mut collector, &[0x8001, 0x8000, 1, 0, 1]);
        assert!(collector.complete());
        let capture = collector.finish();
        assert_eq!(capture.trigger_index, Some(3));
        assert_eq!(
            capture.samples.slice(0..6).iter().collect::<Vec<_>>(),
            [0x8000, 0x8001, 0x8000, 1, 0, 1]
        );
    }

    #[test]
    fn pulse_qualifier_can_require_a_level_for_the_whole_pulse() {
        for throughout in [false, true] {
            let mut config = config(3);
            let mut trigger = Trigger::new(
                15,
                Condition::Pulse {
                    high: true,
                    min: 2,
                    max: None,
                },
                34,
            );
            trigger.qualifier_mask = 1;
            trigger.qualifier_value = 1;
            trigger.qualifier_during_pulse = throughout;
            config.trigger = Some(trigger);
            let mut collector = Collector::new(config).unwrap();
            let mut decoder = SampleDecoder::new(16);
            collector.receive(&mut decoder, &[0; 4]).unwrap();
            let mut feed = |collector: &mut Collector, values: &[u16]| {
                let bytes: Vec<_> = values
                    .iter()
                    .flat_map(|value| value.to_le_bytes())
                    .collect();
                collector.receive(&mut decoder, &bytes).unwrap();
            };
            feed(&mut collector, &[1, 0x8001, 0x8000]);
            feed(&mut collector, &[0x8001, 1, 0]);
            assert_eq!(collector.waiting(), throughout);
            if throughout {
                feed(&mut collector, &[0x8001, 0x8001, 1, 1]);
            }
            let capture = collector.finish();
            assert_eq!(capture.trigger_index, Some(1));
            assert_eq!(
                capture.samples.slice(0..3).iter().collect::<Vec<_>>(),
                [0x8001, 1, u16::from(throughout)]
            );
        }
    }

    #[test]
    fn finite_transfer_sizes_align_to_packets_and_bound_the_queue() {
        assert_eq!(transfer_plan(4, config(1), 1024), (1024, 1));
        let (size, depth) = transfer_plan(16, config(64_000_000), 1024);
        assert_eq!(size % 1024, 0);
        assert_eq!(depth, 6);
        assert!(size * depth <= 12 * 1024 * 1024);
    }
}
