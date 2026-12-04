use crate::{capture::Capture, decode::Decoder, device::Settings};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    pub file: PathBuf,
    pub samples: usize,
    pub rate: u64,
    pub channels: usize,
    pub decoders: Vec<Decoder>,
}

impl Entry {
    pub fn from_capture(capture: &Capture, file: PathBuf) -> Self {
        Self {
            name: capture.title.clone(),
            file,
            samples: capture.len(),
            rate: capture.rate,
            channels: capture.channel_count(),
            decoders: Vec::new(),
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub history: Vec<Entry>,
    pub settings: Settings,
}

impl Library {
    pub fn folder() -> Option<PathBuf> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        if cfg!(target_os = "macos") {
            return Some(home?.join("Library/Application Support/SiLogic"));
        }
        if cfg!(windows) {
            return Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("SiLogic"));
        }
        Some(
            std::env::var_os("XDG_DATA_HOME")
                .map(PathBuf::from)
                .or_else(|| Some(home?.join(".local/share")))?
                .join("silogic"),
        )
    }

    pub fn load(folder: &Path) -> Self {
        fs::read(folder.join("library.json"))
            .ok()
            .and_then(|data| serde_json::from_slice::<Self>(&data).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, folder: &Path) -> Result<(), String> {
        use std::io::Write;
        fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        let mut writer = tempfile::NamedTempFile::new_in(folder).map_err(|e| e.to_string())?;
        serde_json::to_writer(&mut writer, self).map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
        writer
            .persist(folder.join("library.json"))
            .map_err(|e| e.to_string())?;
        Ok(())
    }
}

pub fn save_capture(capture: &Capture, file: &Path) -> Result<(), String> {
    write_atomic(file, |file| capture.save(file))
}

pub fn write_atomic(
    file: &Path,
    write: impl FnOnce(&mut fs::File) -> Result<(), String>,
) -> Result<(), String> {
    let parent = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(parent).map_err(|e| e.to_string())?;
    write(temp.as_file_mut())?;
    temp.persist(file).map_err(|e| e.to_string())?;
    Ok(())
}

pub fn archive(capture: &Capture, folder: &Path) -> Result<PathBuf, String> {
    let folder = folder.join("captures");
    fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let path = folder.join(format!("{stamp}-{}.silogic", std::process::id()));
    save_capture(capture, &path)?;
    Ok(path)
}
