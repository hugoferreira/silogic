use crate::{
    capture::{self, Capture, channel_enabled, channel_indices},
    decode::Decoder,
    waveform::{Navigation, View},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
    ops::Range,
    path::Path,
    sync::Arc,
};
use zerocopy::{
    FromBytes, Immutable, IntoBytes, Unaligned,
    byteorder::little_endian::{U32, U64},
};

pub const EXTENSION: &str = "slsession";
const MAGIC: [u8; 8] = *b"SILOGICS";
const PAIR_MAGIC: [u8; 8] = *b"SILOSSN2";
const MAX_METADATA: usize = 1024 * 1024;

#[derive(FromBytes, IntoBytes, Immutable, Unaligned)]
#[repr(C)]
struct SessionHeader {
    magic: [u8; 8],
    metadata_bytes: U32,
}

const _: () = assert!(size_of::<SessionHeader>() == 12);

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
    #[serde(default)]
    pub zero_at_trigger: bool,
}

impl Session {
    pub fn snapshot(capture: &Capture, nav: &Navigation, decoders: &[Decoder]) -> Self {
        Self {
            title: capture.title.clone(),
            layout: nav.layout.clone(),
            view: nav.view,
            markers: [nav.a, nav.b],
            decoders: decoders.to_vec(),
            zero_at_trigger: nav.zero_at_trigger,
        }
    }

    pub fn restore(self, nav: &mut Navigation) -> Vec<Decoder> {
        nav.restore(self.view, self.layout, self.markers);
        nav.zero_at_trigger = self.zero_at_trigger;
        self.decoders
    }
}

pub struct Reference {
    pub capture: Arc<Capture>,
    pub state: Session,
    pub linked: bool,
}

pub struct Workspace {
    pub primary: Session,
    pub reference: Option<Reference>,
}

#[derive(Serialize, Deserialize)]
struct Pair<T> {
    primary: T,
    reference: T,
    linked: bool,
}

pub fn write(file: &mut File, capture: &Capture, state: &Workspace) -> Result<(), String> {
    let (magic, metadata) = if let Some(reference) = &state.reference {
        (
            PAIR_MAGIC,
            serde_json::to_vec(&Pair {
                primary: &state.primary,
                reference: &reference.state,
                linked: reference.linked,
            }),
        )
    } else {
        (MAGIC, serde_json::to_vec(&state.primary))
    };
    let metadata = metadata.map_err(|err| err.to_string())?;
    if metadata.len() > MAX_METADATA {
        return Err("Analysis metadata is too large.".into());
    }
    let header = SessionHeader {
        magic,
        metadata_bytes: (metadata.len() as u32).into(),
    };
    file.write_all(header.as_bytes())
        .and_then(|()| file.write_all(&metadata))
        .map_err(|err| err.to_string())?;
    let Some(reference) = &state.reference else {
        return capture.save(file);
    };
    let size_offset = file.stream_position().map_err(|err| err.to_string())?;
    file.write_all(U64::ZERO.as_bytes())
        .map_err(|err| err.to_string())?;
    capture.save(file)?;
    let end = file.stream_position().map_err(|err| err.to_string())?;
    reference.capture.save(file)?;
    let primary_size = end - (size_offset + size_of::<U64>() as u64);
    file.seek(SeekFrom::Start(size_offset))
        .and_then(|_| file.write_all(U64::new(primary_size).as_bytes()))
        .and_then(|()| file.seek(SeekFrom::End(0)))
        .map(|_| ())
        .map_err(|err| err.to_string())
}

pub fn open(path: &Path) -> Result<(Arc<Capture>, Workspace), String> {
    let mut file = File::open(path).map_err(|err| err.to_string())?;
    let end = file.metadata().map_err(|err| err.to_string())?.len();
    let header = SessionHeader::read_from_io(&mut file).map_err(|err| err.to_string())?;
    let size = header.metadata_bytes.get() as usize;
    let pair = header.magic == PAIR_MAGIC;
    if (!pair && header.magic != MAGIC) || size > MAX_METADATA {
        return Err("Invalid SiLogic session header.".into());
    }
    let mut metadata = vec![0; size];
    file.read_exact(&mut metadata)
        .map_err(|err| err.to_string())?;
    let base = (size_of::<SessionHeader>() + metadata.len()) as u64;
    if !pair {
        let mut primary: Session =
            serde_json::from_slice(&metadata).map_err(|err| err.to_string())?;
        let capture = open_section(file, base..end, &mut primary).map_err(|err| err.to_string())?;
        return Ok((
            capture,
            Workspace {
                primary,
                reference: None,
            },
        ));
    }
    let Pair {
        mut primary,
        reference: mut state,
        linked,
    } = serde_json::from_slice(&metadata).map_err(|err| err.to_string())?;
    let size = U64::read_from_io(&mut file).map_err(|err| err.to_string())?;
    let start = base + size_of::<U64>() as u64;
    let middle = start
        .checked_add(size.get())
        .filter(|&middle| middle < end)
        .ok_or("Invalid comparison capture extent.")?;
    let first = file.try_clone().map_err(|err| err.to_string())?;
    let capture =
        open_section(first, start..middle, &mut primary).map_err(|err| err.to_string())?;
    let second = open_section(file, middle..end, &mut state).map_err(|err| err.to_string())?;
    Ok((
        capture,
        Workspace {
            primary,
            reference: Some(Reference {
                capture: second,
                state,
                linked,
            }),
        },
    ))
}

fn open_section(file: File, range: Range<u64>, state: &mut Session) -> io::Result<Arc<Capture>> {
    let capture = capture::open_native(file, state.title.clone(), range)?;
    state.layout.normalize(&capture);
    state.markers.iter_mut().for_each(|marker| {
        *marker = marker.filter(|&sample| sample <= capture.len());
    });
    Ok(Arc::new(capture))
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
            zero_at_trigger: false,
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
        let workspace = Workspace {
            primary: state,
            reference: None,
        };
        write(&mut File::create(&path).unwrap(), &capture, &workspace).unwrap();
        drop(capture);
        drop(original);

        let (capture, restored) = open(&path).unwrap();
        assert!(restored.reference.is_none());
        let restored = restored.primary;
        let state = workspace.primary;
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

    #[test]
    fn linked_session_keeps_both_native_extents_and_trigger_relative_views() {
        let root = tempfile::tempdir().unwrap();
        let mut first = Capture::new(
            "First".into(),
            100_000_000,
            vec!["D0".into()],
            vec![1, 0, 0, 1],
        );
        first.trigger_sample = Some(2);
        let mut writer =
            indexed::Writer::new(root.path(), SampleWidth::Nibble, 50_000_000, 1).unwrap();
        writer.push(&Samples::from(vec![0, 1, 1, 0])).unwrap();
        let source = writer.finish(false, None, |_| {}).unwrap().0.unwrap();
        let native_bytes = std::fs::read(source.path()).unwrap();
        let second = capture::open(source.path()).unwrap();
        let mut nav = Navigation::new(first.len());
        nav.zero_at_trigger = true;
        let state = Workspace {
            primary: Session::snapshot(&first, &nav, &[]),
            reference: Some(Reference {
                state: Session::snapshot(&second, &Navigation::new(second.len()), &[]),
                capture: second,
                linked: true,
            }),
        };
        let path = root.path().join("comparison.slsession");
        write(&mut File::create(&path).unwrap(), &first, &state).unwrap();
        drop(state);
        drop(source);
        let (primary, restored) = open(&path).unwrap();
        assert_eq!(primary.trigger_sample, Some(2));
        assert_eq!(primary.mask(0), 1);
        assert!(restored.primary.zero_at_trigger);
        let reference = restored.reference.unwrap();
        assert!(reference.linked);
        assert!(reference.capture.is_indexed());
        assert_eq!(reference.capture.mask(2), 1);
        let detached = root.path().join("reference.silogic");
        reference
            .capture
            .save(&mut File::create(&detached).unwrap())
            .unwrap();
        assert_eq!(std::fs::read(detached).unwrap(), native_bytes);
        let mut bytes = std::fs::read(&path).unwrap();
        let size = u32::from_le_bytes(bytes[8..12].try_into().unwrap()) as usize;
        bytes[12 + size..20 + size].copy_from_slice(&u64::MAX.to_le_bytes());
        std::fs::write(&path, bytes).unwrap();
        assert!(open(&path).err().unwrap().contains("extent"));
    }
}
