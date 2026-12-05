//! Optional diagnostic registers described by Sipeed's SLogicWeb protocol notes.

use std::{thread, time::Duration};

use crate::{Error, protocol::optional_register};

const ADC_TEMP: u16 = 0x0048;
const DEBUG_STATE: u16 = 0x004c;
const READBACK_REGISTERS: [u16; 3] = [0x0018, 0x001c, 0x0020];
const TEMP_VALID: u32 = 1 << 16;
const TEMP_CONVERSION_COUNTER_SHIFT: u32 = 24;
const TEMP_COUNTS_PER_CELSIUS: f32 = 4.0;
const STATE_PLL_OFF: u32 = 1;
const STATE_DDR_OFF: u32 = 1 << 1;
const STATE_VBUS_PRESENT: u32 = 1 << 2;
const STATE_KNOWN_BITS: u32 = STATE_PLL_OFF | STATE_DDR_OFF | STATE_VBUS_PRESENT;
const CONVERSION_INTERVAL: Duration = Duration::from_millis(60);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum DieTemperature {
    #[default]
    Unavailable,
    NotUpdating,
    Celsius(f32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FirmwareState {
    pub vbus_present: bool,
    pub ddr_off: bool,
    pub pll_off: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FirmwareDiagnostics {
    pub die_temperature: DieTemperature,
    pub state: Option<FirmwareState>,
    pub readbacks: Option<[(u16, Option<u32>); 3]>,
}

pub(super) fn read(
    mut register: impl FnMut(u16) -> Result<u32, Error>,
) -> Result<FirmwareDiagnostics, Error> {
    let mut read = |address| optional_register(register(address));
    let first = read(ADC_TEMP)?;
    let last = if first.is_some() {
        thread::sleep(CONVERSION_INTERVAL);
        read(ADC_TEMP)?
    } else {
        None
    };

    let die_temperature = match (first, last) {
        (Some(first), Some(last)) if last & TEMP_VALID != 0 => {
            if first >> TEMP_CONVERSION_COUNTER_SHIFT == last >> TEMP_CONVERSION_COUNTER_SHIFT {
                DieTemperature::NotUpdating
            } else {
                DieTemperature::Celsius(f32::from(last as i16) / TEMP_COUNTS_PER_CELSIUS)
            }
        }
        _ => DieTemperature::Unavailable,
    };
    let state = read(DEBUG_STATE)?;
    let valid_adc = first
        .into_iter()
        .chain(last)
        .any(|word| word & TEMP_VALID != 0);
    // Old images return zero for every diagnostic address. A valid ADC word or
    // a decoded nonzero state establishes support without using the USB serial.
    if !valid_adc && !state.is_some_and(|word| (1..=STATE_KNOWN_BITS).contains(&word)) {
        return Ok(FirmwareDiagnostics::default());
    }
    let state = state.map(|word| FirmwareState {
        vbus_present: word & STATE_VBUS_PRESENT != 0,
        ddr_off: word & STATE_DDR_OFF != 0,
        pll_off: word & STATE_PLL_OFF != 0,
    });
    let mut readbacks = READBACK_REGISTERS.map(|address| (address, None));
    for (address, value) in &mut readbacks {
        *value = read(*address)?;
    }
    Ok(FirmwareDiagnostics {
        die_temperature,
        state,
        readbacks: Some(readbacks),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use nusb::transfer::TransferError;

    fn probe<const N: usize>(
        replies: [(u16, Result<u32, Error>); N],
    ) -> Result<FirmwareDiagnostics, Error> {
        let mut replies = replies.into_iter();
        let result = read(|address| {
            let (expected, value) = replies.next().expect("unexpected diagnostic read");
            assert_eq!(address, expected);
            value
        });
        assert!(replies.next().is_none());
        result
    }

    #[test]
    fn zero_registers_on_legacy_firmware_produce_no_diagnostics() {
        let diagnostics =
            probe([(ADC_TEMP, Ok(0)), (ADC_TEMP, Ok(0)), (DEBUG_STATE, Ok(0))]).unwrap();
        assert_eq!(diagnostics, FirmwareDiagnostics::default());
    }

    #[test]
    fn decodes_signed_quarter_degrees_after_counter_wrap_and_preserves_readbacks() {
        let diagnostics = probe([
            (ADC_TEMP, Ok(0xff01_0010)),
            (ADC_TEMP, Ok(0x0001_ffe7)),
            (DEBUG_STATE, Ok(6)),
            (0x0018, Ok(0)),
            (0x001c, Ok(0xfeed)),
            (0x0020, Ok(0xbeef)),
        ])
        .unwrap();
        assert_eq!(diagnostics.die_temperature, DieTemperature::Celsius(-6.25));
        assert_eq!(
            diagnostics.state,
            Some(FirmwareState {
                vbus_present: true,
                ddr_off: true,
                pll_off: false,
            })
        );
        assert_eq!(
            diagnostics.readbacks,
            Some([
                (0x0018, Some(0)),
                (0x001c, Some(0xfeed)),
                (0x0020, Some(0xbeef))
            ])
        );
    }

    #[test]
    fn distinguishes_a_frozen_conversion_from_a_valid_zero_degree_reading() {
        for (last, expected) in [
            (0x1201_0000, DieTemperature::NotUpdating),
            (0x1301_0000, DieTemperature::Celsius(0.0)),
        ] {
            let diagnostics = probe([
                (ADC_TEMP, Ok(0x1201_0000)),
                (ADC_TEMP, Ok(last)),
                (DEBUG_STATE, Ok(5)),
                (0x0018, Ok(0)),
                (0x001c, Ok(0)),
                (0x0020, Ok(0)),
            ])
            .unwrap();
            assert_eq!(diagnostics.die_temperature, expected);
        }
    }

    #[test]
    fn a_stalled_temperature_read_allows_other_diagnostics() {
        let stall = |address| Error::RegisterTransfer {
            address,
            writing: false,
            error: TransferError::Stall,
        };
        let diagnostics = probe([
            (ADC_TEMP, Err(stall(ADC_TEMP))),
            (DEBUG_STATE, Ok(4)),
            (0x0018, Ok(0)),
            (0x001c, Err(stall(0x001c))),
            (0x0020, Ok(0)),
        ])
        .unwrap();
        assert_eq!(diagnostics.die_temperature, DieTemperature::Unavailable);
        assert_eq!(
            diagnostics.readbacks,
            Some([(0x0018, Some(0)), (0x001c, None), (0x0020, Some(0))])
        );
    }
}
