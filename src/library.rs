use crate::{capture::Capture, decode::Decoder, device::Settings};
use serde::{Deserialize, Serialize};
pub use silogic_capture::write_atomic;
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
        write_atomic(&folder.join("library.json"), |file| {
            serde_json::to_writer(&mut *file, self).map_err(|e| e.to_string())?;
            file.flush().map_err(|e| e.to_string())
        })
    }
}

pub fn save_capture(capture: &Capture, file: &Path) -> Result<(), String> {
    write_atomic(file, |file| capture.save(file))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_settings_replaces_the_library_with_the_same_json_format() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("settings");
        let mut library = Library::default();
        library.save(&folder).unwrap();
        library.settings.milliseconds = 12;
        library.save(&folder).unwrap();

        let bytes = fs::read(folder.join("library.json")).unwrap();
        assert_eq!(bytes, serde_json::to_vec(&library).unwrap());
        assert_eq!(Library::load(&folder).settings.milliseconds, 12);
        assert_eq!(folder.read_dir().unwrap().count(), 1);
    }
}
