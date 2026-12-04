use crate::{CHANNELS, Error};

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
        let available = |pin: usize| pin < CHANNELS && inputs & (1u16 << pin) != 0;
        if !available(clock)
            || !available(self.data_pin)
            || clock == self.data_pin
            || self
                .select_pin
                .is_some_and(|pin| !available(pin) || pin == clock || pin == self.data_pin)
        {
            return Err(Error::Invalid("Choose distinct, enabled SPI inputs."));
        }
        if !(1..=32).contains(&self.bits)
            || self.mode > 3
            || (self.bits < 32 && self.expected >= 1 << self.bits)
        {
            return Err(Error::Invalid(
                "Choose a valid SPI mode and a value that fits the word width.",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
pub struct Clock {
    clock: u16,
    select: u16,
    rising: bool,
    select_high: bool,
}

pub struct Edge {
    pub reset: bool,
    pub sample: bool,
}

impl Clock {
    pub fn new(clock: u16, select: u16, mode: u8, select_high: bool) -> Self {
        Self {
            clock,
            select,
            rising: matches!(mode, 0 | 3),
            select_high,
        }
    }

    pub fn inputs(self) -> u16 {
        self.clock | self.select
    }

    pub fn edge(self, previous: u16, current: u16) -> Edge {
        let changed = previous ^ current;
        let selected = self.select == 0 || (current & self.select != 0) == self.select_high;
        Edge {
            reset: changed & self.select != 0,
            sample: selected
                && changed & self.clock != 0
                && (current & self.clock != 0) == self.rising,
        }
    }
}

pub fn append_bit(word: u32, high: bool, offset: u8, lsb_first: bool) -> u32 {
    let bit = u32::from(high);
    if lsb_first {
        word | (bit << offset)
    } else {
        (word << 1) | bit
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
