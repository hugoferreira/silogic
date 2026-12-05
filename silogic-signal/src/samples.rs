//! Digital samples in USB wire order. Pin numbers stay in their original bits.

use std::{collections::TryReserveError, ops::Range};

const NIBBLE_BITS: usize = SampleWidth::Nibble as usize;
const NIBBLE_MASK: u8 = (1 << NIBBLE_BITS) - 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum SampleWidth {
    Nibble = 4,
    Byte = 8,
    Word = 16,
}

impl SampleWidth {
    pub fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            4 => Some(Self::Nibble),
            8 => Some(Self::Byte),
            16 => Some(Self::Word),
            _ => None,
        }
    }

    pub fn byte_len(self, samples: usize) -> usize {
        match self {
            Self::Nibble => samples.div_ceil(2),
            Self::Byte => samples,
            Self::Word => samples * 2,
        }
    }

    fn byte_offset(self, sample: usize) -> usize {
        match self {
            Self::Nibble => sample / 2,
            Self::Byte => sample,
            Self::Word => sample * 2,
        }
    }

    fn value(self, bytes: &[u8], sample: usize) -> u16 {
        match self {
            Self::Nibble => {
                u16::from((bytes[sample / 2] >> (NIBBLE_BITS * (sample % 2))) & NIBBLE_MASK)
            }
            Self::Byte => u16::from(bytes[sample]),
            Self::Word => u16::from_le_bytes([bytes[sample * 2], bytes[sample * 2 + 1]]),
        }
    }

    fn aligned(self, sample: usize) -> bool {
        self != Self::Nibble || sample.is_multiple_of(2)
    }
}

/// Contiguous packed samples. The unused high nibble of an odd final byte is zero.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Samples {
    width: SampleWidth,
    len: usize,
    bytes: Vec<u8>,
}

impl Samples {
    pub fn new(width: SampleWidth) -> Self {
        Self {
            width,
            len: 0,
            bytes: Vec::new(),
        }
    }

    pub fn from_packed(width: SampleWidth, len: usize, mut bytes: Vec<u8>) -> Option<Self> {
        if bytes.len() != width.byte_len(len) {
            return None;
        }
        if !width.aligned(len) {
            bytes[len / 2] &= NIBBLE_MASK;
        }
        Some(Self { width, len, bytes })
    }

    pub fn width(&self) -> SampleWidth {
        self.width
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn clear(&mut self) {
        self.len = 0;
        self.bytes.clear();
    }
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn capacity_bytes(&self) -> usize {
        self.bytes.capacity()
    }

    #[inline]
    pub fn value(&self, index: usize) -> u16 {
        debug_assert!(index < self.len);
        self.width.value(&self.bytes, index)
    }

    #[inline]
    pub fn slice(&self, range: Range<usize>) -> SampleSlice<'_> {
        assert!(range.start <= range.end && range.end <= self.len);
        SampleSlice {
            width: self.width,
            bytes: &self.bytes,
            start: range.start,
            len: range.len(),
        }
    }

    pub fn try_reserve_exact(&mut self, additional: usize) -> Result<(), TryReserveError> {
        self.bytes
            .try_reserve_exact(self.width.byte_len(self.len + additional) - self.bytes.len())
    }

    /// OR and AND of each consecutive block, including the last partial block.
    pub fn block_summaries<const BLOCK: usize>(&self) -> Vec<(u16, u16)> {
        let mut summaries = Vec::with_capacity(self.len.div_ceil(BLOCK));
        self.for_each_block_summary::<BLOCK>(|summary| summaries.push(summary));
        summaries
    }

    pub fn for_each_block_summary<const BLOCK: usize>(&self, mut visit: impl FnMut((u16, u16))) {
        assert!(BLOCK > 0 && BLOCK.is_multiple_of(2));
        match self.width {
            SampleWidth::Nibble => {
                let pairs = &self.bytes[..self.len / 2];
                let odd = (!self.len.is_multiple_of(2)).then(|| self.value(self.len - 1));
                for block in pairs.chunks(BLOCK / 2) {
                    let (high, low) = byte_summary(block);
                    let mut summary = (
                        u16::from((high | (high >> NIBBLE_BITS)) & NIBBLE_MASK),
                        u16::from((low & (low >> NIBBLE_BITS)) & NIBBLE_MASK),
                    );
                    if block.len() < BLOCK / 2
                        && let Some(sample) = odd
                    {
                        summary.0 |= sample;
                        summary.1 &= sample;
                    }
                    visit(summary);
                }
                if pairs.len().is_multiple_of(BLOCK / 2)
                    && let Some(sample) = odd
                {
                    visit((sample, sample));
                }
            }
            SampleWidth::Byte => {
                for block in self.bytes.chunks(BLOCK) {
                    let (high, low) = byte_summary(block);
                    visit((u16::from(high), u16::from(low)));
                }
            }
            SampleWidth::Word => {
                for block in self.bytes.as_chunks::<2>().0.chunks(BLOCK) {
                    let summary = block
                        .iter()
                        .copied()
                        .map(u16::from_le_bytes)
                        .fold((0, u16::MAX), |(high, low), word| (high | word, low & word));
                    visit(summary);
                }
            }
        }
    }

    pub fn append(&mut self, mut source: SampleSlice<'_>) {
        assert_eq!(self.width, source.width);
        if source.is_empty() {
            return;
        }
        if !self.width.aligned(self.len) {
            self.push(source.value(0));
            source = source.slice(1..source.len);
        }
        if self.width.aligned(source.start) {
            self.bytes.extend_from_slice(source.aligned_bytes());
            self.len += source.len;
            if !self.width.aligned(self.len) {
                self.bytes[self.len / 2] &= NIBBLE_MASK;
            }
        } else if !source.is_empty() {
            self.bytes.extend(source.shifted_nibble_pairs());
            self.len += source.len / 2 * 2;
            if !source.len.is_multiple_of(2) {
                self.push(source.value(source.len - 1));
            }
        }
    }

    fn push(&mut self, sample: u16) {
        match self.width {
            SampleWidth::Nibble if self.len.is_multiple_of(2) => {
                self.bytes.push(sample as u8 & NIBBLE_MASK)
            }
            SampleWidth::Nibble => {
                self.bytes[self.len / 2] |= (sample as u8 & NIBBLE_MASK) << NIBBLE_BITS
            }
            SampleWidth::Byte => self.bytes.push(sample as u8),
            SampleWidth::Word => self.bytes.extend_from_slice(&sample.to_le_bytes()),
        }
        self.len += 1;
    }

    /// Writes samples of the same width into an existing in-bounds range.
    pub fn overwrite(&mut self, mut start: usize, mut source: SampleSlice<'_>) {
        assert_eq!(self.width, source.width);
        assert!(start + source.len <= self.len);
        if source.is_empty() {
            return;
        }
        if !self.width.aligned(start) {
            self.set_nibble(start, source.value(0));
            start += 1;
            source = source.slice(1..source.len);
        }
        let begin = self.width.byte_offset(start);
        let whole = self.width.byte_offset(source.len);
        let destination = &mut self.bytes[begin..begin + whole];
        if self.width.aligned(source.start) {
            destination.copy_from_slice(&source.aligned_bytes()[..whole]);
        } else {
            for (byte, value) in destination.iter_mut().zip(source.shifted_nibble_pairs()) {
                *byte = value;
            }
        }
        if !self.width.aligned(source.len) {
            self.set_nibble(start + source.len - 1, source.value(source.len - 1));
        }
    }

    fn set_nibble(&mut self, index: usize, sample: u16) {
        let shift = NIBBLE_BITS * (index % 2);
        let byte = &mut self.bytes[index / 2];
        *byte = (*byte & !(NIBBLE_MASK << shift)) | ((sample as u8 & NIBBLE_MASK) << shift);
    }

    /// Rotates by a sample offset in `0..=self.len()`, including odd nibble offsets.
    pub fn rotate_left(&mut self, offset: usize) {
        if offset == 0 {
            return;
        }
        if self.width.aligned(offset) && self.width.aligned(self.len) {
            self.bytes.rotate_left(self.width.byte_offset(offset));
        } else {
            // An odd nibble offset cannot be represented as a byte rotation.
            self.reverse_nibbles(0..offset);
            self.reverse_nibbles(offset..self.len);
            self.reverse_nibbles(0..self.len);
        }
    }

    fn reverse_nibbles(&mut self, span: Range<usize>) {
        for (left, right) in span.clone().zip(span.clone().rev()).take(span.len() / 2) {
            let a = self.value(left);
            let b = self.value(right);
            self.set_nibble(left, b);
            self.set_nibble(right, a);
        }
    }
}

impl From<Vec<u16>> for Samples {
    fn from(words: Vec<u16>) -> Self {
        let mask = words.iter().fold(0, |mask, value| mask | value);
        let width = if mask <= u16::from(NIBBLE_MASK) {
            SampleWidth::Nibble
        } else if mask <= u16::from(u8::MAX) {
            SampleWidth::Byte
        } else {
            SampleWidth::Word
        };
        let mut samples = Self {
            width,
            len: 0,
            bytes: Vec::with_capacity(width.byte_len(words.len())),
        };
        for word in words {
            samples.push(word);
        }
        samples
    }
}

#[derive(Clone, Copy)]
pub struct SampleSlice<'a> {
    width: SampleWidth,
    bytes: &'a [u8],
    start: usize,
    len: usize,
}

impl<'a> SampleSlice<'a> {
    pub fn width(self) -> SampleWidth {
        self.width
    }

    pub fn from_bytes(width: SampleWidth, bytes: &'a [u8]) -> Option<Self> {
        let len = match width {
            SampleWidth::Nibble => bytes.len() * 2,
            SampleWidth::Byte => bytes.len(),
            SampleWidth::Word if bytes.len().is_multiple_of(2) => bytes.len() / 2,
            SampleWidth::Word => return None,
        };
        Some(Self {
            width,
            bytes,
            start: 0,
            len,
        })
    }

    pub fn len(self) -> usize {
        self.len
    }
    pub fn is_empty(self) -> bool {
        self.len == 0
    }

    pub fn slice(self, range: Range<usize>) -> Self {
        assert!(range.start <= range.end && range.end <= self.len);
        Self {
            start: self.start + range.start,
            len: range.len(),
            ..self
        }
    }

    #[inline]
    pub fn value(self, index: usize) -> u16 {
        debug_assert!(index < self.len);
        self.width.value(self.bytes, self.start + index)
    }

    pub fn iter(self) -> impl Iterator<Item = u16> + 'a {
        (0..self.len).map(move |index| self.value(index))
    }

    fn aligned_bytes(self) -> &'a [u8] {
        debug_assert!(self.width.aligned(self.start));
        let begin = self.width.byte_offset(self.start);
        &self.bytes[begin..begin + self.width.byte_len(self.len)]
    }

    fn shifted_nibble_pairs(self) -> impl Iterator<Item = u8> + 'a {
        debug_assert_eq!(self.width, SampleWidth::Nibble);
        debug_assert!(!self.start.is_multiple_of(2));
        let start = self.start / 2;
        self.bytes[start..=start + self.len / 2]
            .windows(2)
            .map(|pair| (pair[0] >> NIBBLE_BITS) | (pair[1] << NIBBLE_BITS))
    }
}

fn byte_summary(bytes: &[u8]) -> (u8, u8) {
    bytes
        .iter()
        .fold((0, u8::MAX), |(high, low), &byte| (high | byte, low & byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nibble_copies_keep_adjacent_samples_at_every_alignment() {
        let values = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
        let source = Samples::from(values.to_vec());
        let original = [15; 11];
        for start in 0..=values.len() {
            for end in start..=values.len() {
                let len = end - start;
                let span = source.slice(start..end);
                for offset in 0..=original.len() - len {
                    let mut appended = Samples::from(original[..offset].to_vec());
                    appended.append(span);
                    let expected: Vec<_> = original[..offset]
                        .iter()
                        .chain(&values[start..end])
                        .copied()
                        .collect();
                    assert_eq!(appended, Samples::from(expected));

                    let mut overwritten = Samples::from(original.to_vec());
                    overwritten.overwrite(offset, span);
                    let mut expected = original;
                    expected[offset..offset + len].copy_from_slice(&values[start..end]);
                    assert_eq!(overwritten, Samples::from(expected.to_vec()));
                }
            }
        }
    }
}
