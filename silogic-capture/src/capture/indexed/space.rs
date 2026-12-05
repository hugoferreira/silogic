use std::{fs::File, io};

#[cfg(unix)]
const STAT_BLOCK_BYTES: u64 = 512;

#[derive(Clone, Copy)]
pub struct Space {
    pub file_bytes: u64,
    pub allocated_bytes: Option<u64>,
}

impl Default for Space {
    fn default() -> Self {
        Self {
            file_bytes: 0,
            allocated_bytes: Some(0),
        }
    }
}

impl Space {
    pub fn inspect(file: &File) -> io::Result<Self> {
        let metadata = file.metadata()?;
        #[cfg(unix)]
        let allocated_bytes = {
            use std::os::unix::fs::MetadataExt;
            Some(metadata.blocks().saturating_mul(STAT_BLOCK_BYTES))
        };
        #[cfg(windows)]
        let allocated_bytes = allocated_bytes(file);
        #[cfg(not(any(unix, windows)))]
        let allocated_bytes = None;
        Ok(Self {
            file_bytes: metadata.len(),
            allocated_bytes,
        })
    }
}

#[cfg(windows)]
fn allocated_bytes(file: &File) -> Option<u64> {
    use std::{mem::MaybeUninit, os::windows::io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_STANDARD_INFO, FileStandardInfo, GetFileInformationByHandleEx,
    };

    let mut info = MaybeUninit::<FILE_STANDARD_INFO>::uninit();
    // SAFETY: The file is open and the writable result has the documented layout and size.
    let success = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle(),
            FileStandardInfo,
            info.as_mut_ptr().cast(),
            std::mem::size_of::<FILE_STANDARD_INFO>() as u32,
        )
    };
    if success == 0 {
        return None;
    }
    // SAFETY: A successful FileStandardInfo query initialized the result.
    u64::try_from(unsafe { info.assume_init() }.AllocationSize).ok()
}
