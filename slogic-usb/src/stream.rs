use crate::{
    Capture, Condition, Config, Error, SampleSlice, SampleWidth, Samples, Trigger, channel_mode,
};

// The first four bytes after each RUN are a device prefix, not samples.
const PREFIX_BYTES: usize = 4;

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
    let wire_bytes_per_second = rate_mhz as usize * 1_000_000 * bank / 8;
    let target = (wire_bytes_per_second / 200).clamp(32 * 1024, 2 * 1024 * 1024);
    (target.next_multiple_of(max_packet), 6)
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
    condition: Condition,
    pin_mask: u16,
    pretrigger: usize,
    before: Samples,
    oldest: usize,
    previous: Option<bool>,
}

impl Armed {
    fn new(trigger: Trigger, target: usize, width: SampleWidth) -> Result<Self, Error> {
        let pretrigger = target * usize::from(trigger.pretrigger_percent) / 100;
        let mut before = Samples::new(width);
        before
            .try_reserve_exact(pretrigger)
            .map_err(|_| Error::Memory)?;
        Ok(Self {
            condition: trigger.condition,
            pin_mask: 1 << trigger.pin,
            pretrigger,
            before,
            oldest: 0,
            previous: None,
        })
    }

    fn find_trigger(&mut self, incoming: SampleSlice<'_>) -> Option<usize> {
        let fill = (self.pretrigger - self.before.len()).min(incoming.len());
        if fill != 0 {
            self.before.append(incoming.slice(0..fill));
            self.previous = Some(incoming.value(fill - 1) & self.pin_mask != 0);
        }
        let candidates = incoming.slice(fill..incoming.len());
        let hit = candidates.iter().position(|sample| {
            let high = sample & self.pin_mask != 0;
            let previous = self.previous.replace(high);
            match self.condition {
                Condition::Rising => high && previous == Some(false),
                Condition::Falling => !high && previous == Some(true),
                Condition::Either => previous.is_some_and(|value| value != high),
                Condition::High => high,
                Condition::Low => !high,
            }
        });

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
        config.trigger = Some(Trigger {
            pin: 15,
            condition: Condition::Rising,
            pretrigger_percent: 40,
        });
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
        config.trigger = Some(Trigger {
            pin: 0,
            condition: Condition::High,
            pretrigger_percent: 100,
        });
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
        config.trigger = Some(Trigger {
            pin: 0,
            condition: Condition::Rising,
            pretrigger_percent: 50,
        });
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
    fn finite_transfer_sizes_align_to_packets_and_bound_the_queue() {
        assert_eq!(transfer_plan(4, config(1), 1024), (1024, 1));
        let (size, depth) = transfer_plan(16, config(64_000_000), 1024);
        assert_eq!(size % 1024, 0);
        assert_eq!(depth, 6);
        assert!(size * depth <= 12 * 1024 * 1024);
    }
}
