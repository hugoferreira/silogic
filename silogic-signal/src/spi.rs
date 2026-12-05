use std::ops::RangeInclusive;

pub const MODES: RangeInclusive<u8> = 0..=3;
pub const WORD_BITS: RangeInclusive<u8> = 1..=u32::BITS as u8;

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
    #[inline]
    pub fn new(clock: u16, select: u16, mode: u8, select_high: bool) -> Self {
        Self {
            clock,
            select,
            rising: matches!(mode, 0 | 3),
            select_high,
        }
    }

    #[inline]
    pub fn inputs(self) -> u16 {
        self.clock | self.select
    }

    #[inline]
    pub fn edge(self, previous: u16, current: u16) -> Edge {
        let changed = previous ^ current;
        let reset = changed & self.select != 0;
        let selected = self.select == 0 || (current & self.select != 0) == self.select_high;
        Edge {
            reset,
            sample: selected
                && !reset
                && changed & self.clock != 0
                && (current & self.clock != 0) == self.rising,
        }
    }
}

#[inline]
pub fn append_bit(word: u32, high: bool, offset: u8, lsb_first: bool) -> u32 {
    let bit = u32::from(high);
    if lsb_first {
        word | (bit << offset)
    } else {
        (word << 1) | bit
    }
}
