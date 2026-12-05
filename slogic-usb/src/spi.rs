use crate::Error;
use silogic_signal::distinct_enabled_channels;

pub use silogic_signal::spi::{Clock, Edge, MODES, WORD_BITS, append_bit};

#[derive(Clone, Copy, Debug)]
pub struct WordMatch {
    pub data_pin: usize,
    pub select_pin: Option<usize>,
    pub mode: u8,
    pub bits: u8,
    pub lsb_first: bool,
    pub select_high: bool,
    pub expected: u32,
}

impl WordMatch {
    pub fn validate(self, clock: usize, inputs: u16) -> Result<(), Error> {
        let pins = [Some(clock), Some(self.data_pin), self.select_pin];
        if !distinct_enabled_channels(inputs, pins.into_iter().flatten()) {
            return Err(Error::Invalid("Choose distinct, enabled SPI inputs."));
        }
        if !WORD_BITS.contains(&self.bits)
            || !MODES.contains(&self.mode)
            || (self.bits < *WORD_BITS.end() && self.expected >= 1 << self.bits)
        {
            return Err(Error::Invalid(
                "Choose a valid SPI mode and a value that fits the word width.",
            ));
        }
        Ok(())
    }
}

pub(crate) struct Matcher {
    setup: WordMatch,
    clock: Clock,
    data_mask: u16,
    previous: Option<u16>,
    count: u8,
    value: u32,
}

impl Matcher {
    pub(crate) fn new(clock_pin: usize, setup: WordMatch) -> Self {
        let select = setup.select_pin.map_or(0, |pin| 1 << pin);
        let clock = Clock::new(1 << clock_pin, select, setup.mode, setup.select_high);
        Self {
            setup,
            clock,
            data_mask: 1 << setup.data_pin,
            previous: None,
            count: 0,
            value: 0,
        }
    }

    pub(crate) fn push(&mut self, current: u16) -> bool {
        let Some(previous) = self.previous.replace(current) else {
            return false;
        };
        let edge = self.clock.edge(previous, current);
        if edge.reset {
            self.count = 0;
            self.value = 0;
        }
        if !edge.sample {
            return false;
        }
        self.value = append_bit(
            self.value,
            current & self.data_mask != 0,
            self.count,
            self.setup.lsb_first,
        );
        self.count += 1;
        if self.count == self.setup.bits {
            self.count = 0;
            return std::mem::take(&mut self.value) == self.setup.expected;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sampling_edge_that_asserts_chip_select_cannot_trigger() {
        let setup = WordMatch {
            data_pin: 1,
            select_pin: Some(2),
            mode: 0,
            bits: 1,
            lsb_first: false,
            select_high: false,
            expected: 1,
        };
        let mut matcher = Matcher::new(0, setup);
        assert!(!matcher.push(4));
        assert!(!matcher.push(3));
        assert!(!matcher.push(2));
        assert!(matcher.push(3));
    }

    #[test]
    fn matches_lsb_first_words_in_all_clock_modes() {
        for mode in 0..4 {
            let setup = WordMatch {
                data_pin: 1,
                select_pin: Some(2),
                mode,
                bits: 3,
                lsb_first: true,
                select_high: true,
                expected: 3,
            };
            let mut matcher = Matcher::new(0, setup);
            let sampling_clock = u16::from(matches!(mode, 0 | 3));
            let other_clock = 1 - sampling_clock;
            assert!(!matcher.push(other_clock));
            for (index, high) in [true, true, false].into_iter().enumerate() {
                let word = 4 | (u16::from(high) << 1);
                assert!(!matcher.push(word | other_clock));
                assert_eq!(
                    matcher.push(word | sampling_clock),
                    index == 2,
                    "mode {mode}"
                );
            }
        }
    }
}
