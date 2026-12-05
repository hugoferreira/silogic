//! Packed digital samples, channel masks, and SPI primitives for acquisition and analysis.

mod samples;
pub mod spi;

pub use samples::{SampleSlice, SampleWidth, Samples};

#[inline]
pub fn channel_enabled(mask: u16, pin: usize) -> bool {
    pin < u16::BITS as usize && mask & (1 << pin) != 0
}

pub fn channel_indices(mask: u16) -> impl Iterator<Item = usize> {
    (0..u16::BITS as usize).filter(move |&pin| channel_enabled(mask, pin))
}

pub fn distinct_enabled_channels(
    mut remaining: u16,
    pins: impl IntoIterator<Item = usize>,
) -> bool {
    pins.into_iter().all(|pin| {
        if !channel_enabled(remaining, pin) {
            return false;
        }
        remaining &= !(1 << pin);
        true
    })
}
