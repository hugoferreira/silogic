use crate::{
    capture::{self, Capture, channel_enabled, channel_indices},
    decode::Decoder,
    waveform::View,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
    sync::Arc,
};

pub const EXTENSION: &str = "slsession";
const MAGIC: &[u8; 8] = b"SILOGICS";
const MAX_METADATA: usize = 1024 * 1024;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout {
    pub aliases: [String; 16],
    pub order: Vec<usize>,
    pub buses: Vec<Bus>,
    pub bookmarks: Vec<Bookmark>,
}

impl Layout {
    pub fn pins(&self, enabled: u16) -> impl Iterator<Item = usize> + '_ {
        self.order
            .iter()
            .copied()
            .filter(move |&pin| channel_enabled(enabled, pin))
            .chain(channel_indices(enabled).filter(|pin| !self.order.contains(pin)))
    }

    fn normalize(&mut self, capture: &Capture) {
        let mut seen = 0;
        self.order.retain(|&pin| {
            if !channel_enabled(capture.enabled_channels & !seen, pin) {
                return false;
            }
            seen |= 1 << pin;
            true
        });
        self.buses.retain_mut(|bus| {
            let mut seen = 0;
            bus.pins.retain(|&pin| {
                if !channel_enabled(capture.enabled_channels & !seen, pin) {
                    return false;
                }
                seen |= 1 << pin;
                true
            });
            !bus.pins.is_empty()
        });
        self.bookmarks.retain(|mark| mark.sample <= capture.len());
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub name: String,
    pub sample: usize,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Bus {
    pub name: String,
    pub pins: Vec<usize>,
    pub radix: Radix,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Radix {
    #[default]
    Hex,
    Binary,
    Decimal,
}

impl Bus {
    pub fn mask(&self) -> u16 {
        self.pins.iter().fold(0, |mask, pin| mask | 1 << pin)
    }

    pub fn value(&self, sample: u16) -> String {
        let value = self
            .pins
            .iter()
            .fold(0u16, |value, pin| (value << 1) | ((sample >> pin) & 1));
        match self.radix {
            Radix::Hex => format!("0x{value:0width$X}", width = self.pins.len().div_ceil(4)),
            Radix::Binary => format!("{value:0width$b}", width = self.pins.len()),
            Radix::Decimal => value.to_string(),
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Session {
    pub title: String,
    pub layout: Layout,
    pub view: View,
    pub markers: [Option<usize>; 2],
    pub decoders: Vec<Decoder>,
}

pub fn write(file: &mut File, capture: &Capture, state: &Session) -> Result<(), String> {
    let metadata = serde_json::to_vec(state).map_err(|err| err.to_string())?;
    if metadata.len() > MAX_METADATA {
        return Err("Analysis metadata is too large.".into());
    }
    file.write_all(MAGIC)
        .and_then(|()| file.write_all(&(metadata.len() as u32).to_le_bytes()))
        .and_then(|()| file.write_all(&metadata))
        .map_err(|err| err.to_string())?;
    capture.save(file)
}

pub fn open(path: &Path) -> Result<(Arc<Capture>, Session), String> {
    let mut file = File::open(path).map_err(|err| err.to_string())?;
    let mut header = [0; 12];
    file.read_exact(&mut header)
        .map_err(|err| err.to_string())?;
    let size = u32::from_le_bytes(header[8..].try_into().unwrap()) as usize;
    if &header[..8] != MAGIC || size > MAX_METADATA {
        return Err("Invalid SiLogic session header.".into());
    }
    let mut metadata = vec![0; size];
    file.read_exact(&mut metadata)
        .map_err(|err| err.to_string())?;
    let mut state: Session = serde_json::from_slice(&metadata).map_err(|err| err.to_string())?;
    let base = (header.len() + metadata.len()) as u64;
    let capture =
        capture::open_native(file, state.title.clone(), base).map_err(|err| err.to_string())?;
    state.layout.normalize(&capture);
    state.markers.iter_mut().for_each(|marker| {
        *marker = marker.filter(|&sample| sample <= capture.len());
    });
    Ok((Arc::new(capture), state))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::indexed;
    use slogic_usb::{SampleWidth, Samples};

    #[test]
    fn embedded_indexed_recording_reopens_and_exports_without_its_source() {
        let root = tempfile::tempdir().unwrap();
        let mut writer =
            indexed::Writer::new(root.path(), SampleWidth::Nibble, 10_000_000, 5).unwrap();
        let samples = Samples::from(vec![0, 1, 4, 5, 0]);
        writer.push(&samples).unwrap();
        let original = writer.finish(false, None, |_| {}).unwrap().0.unwrap();
        let capture = capture::open(original.path()).unwrap();
        let source_bytes = std::fs::read(original.path()).unwrap();
        let mut state = Session {
            title: "Bench replay".into(),
            layout: Layout::default(),
            view: View {
                first: 1.0,
                span: 3.0,
            },
            markers: [Some(1), Some(4)],
            decoders: vec![Decoder::new(crate::decode::Protocol::Uart)],
        };
        state.layout.aliases[2] = "Enable".into();
        state.layout.order = vec![2, 0];
        state.layout.buses.push(Bus {
            name: "Data".into(),
            pins: vec![2, 0],
            radix: Radix::Binary,
        });
        state.layout.bookmarks.push(Bookmark {
            name: "Match".into(),
            sample: 3,
        });
        let path = root.path().join("shared.slsession");
        write(&mut File::create(&path).unwrap(), &capture, &state).unwrap();
        drop(capture);
        drop(original);

        let (capture, restored) = open(&path).unwrap();
        assert!(capture.is_indexed());
        assert_eq!(capture.title, "Bench replay");
        assert_eq!(restored.layout.order, [2, 0]);
        assert_eq!(restored.layout.aliases[2], "Enable");
        assert_eq!(restored.layout.buses[0].value(capture.mask(2)), "10");
        assert_eq!(restored.layout.bookmarks[0].sample, 3);
        assert!(restored.view == state.view);
        assert_eq!(restored.markers, state.markers);
        assert!(restored.decoders == state.decoders);
        for index in 0..capture.len() {
            assert_eq!(capture.mask(index), samples.value(index));
        }
        let detached = root.path().join("detached.silogic");
        capture.save(&mut File::create(&detached).unwrap()).unwrap();
        assert_eq!(std::fs::read(detached).unwrap(), source_bytes);
    }
}
