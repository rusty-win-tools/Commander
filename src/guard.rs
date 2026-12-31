use anyhow::{Context, Result, bail, ensure};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::{Component, Path, PathBuf, Prefix},
};
use windows_sys::Win32::Storage::FileSystem::*;

pub fn component(name: &str) -> Result<()> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_uppercase();
    let port = ["LPT", "COM"].iter().any(|p| {
        stem.strip_prefix(p)
            .is_some_and(|suffix| suffix.chars().count() == 1 && "0123456789¹²³".contains(suffix))
    });
    ensure!(
        !name.is_empty()
            && name.encode_utf16().count() <= 255
            && !name.ends_with([' ', '.'])
            && !name.contains(['\\', '/', ':', '"', '?', '*', '<', '>', '|'])
            && !name.chars().any(char::is_control)
            && !matches!(
                stem.as_str(),
                "NUL" | "CON" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
            )
            && !port,
        "Use one valid Windows name, not a path, device, stream or name ending in a dot or space: {name:?}"
    );
    Ok(())
}

pub fn validate(path: &Path) -> Result<()> {
    let text = path.to_str().context("Only Unicode paths are supported")?;
    ensure!(
        path.is_absolute()
            && !text.contains('/')
            && !text.split('\\').any(|p| matches!(p, "." | "..")),
        "Use an absolute drive or UNC path without . or .. segments"
    );
    let mut parts = path.components();
    let Some(Component::Prefix(p)) = parts.next() else {
        bail!("Choose a drive or UNC folder")
    };
    match p.kind() {
        Prefix::Disk(_) => {}
        Prefix::UNC(server, share) => {
            component(server.to_str().context("Invalid server name")?)?;
            component(share.to_str().context("Invalid share name")?)?;
        }
        _ => bail!("Device and verbatim paths are not supported"),
    }
    for part in parts {
        if let Component::Normal(name) = part {
            component(name.to_str().context("Use a Unicode name")?)?;
        }
    }
    Ok(())
}

pub fn blocked(attrs: u32) -> bool {
    attrs
        & (FILE_ATTRIBUTE_REPARSE_POINT
            | FILE_ATTRIBUTE_OFFLINE
            | FILE_ATTRIBUTE_RECALL_ON_OPEN
            | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
        != 0
}

pub fn ordinary(meta: &Metadata) -> Result<()> {
    ensure!(
        !blocked(meta.file_attributes()),
        "Links, junctions and offline placeholders are not followed"
    );
    Ok(())
}

pub fn pin(path: &Path) -> Result<File> {
    let dir = OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(
            FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL,
        )
        .open(path)
        .with_context(|| format!("Cannot open {}", path.display()))?;
    let meta = dir.metadata()?;
    ordinary(&meta).with_context(|| path.display().to_string())?;
    ensure!(meta.is_dir(), "Not a folder: {}", path.display());
    Ok(dir)
}

// Open from the drive/share down, denying delete sharing until the operation ends.
pub fn tree(path: &Path) -> Result<Vec<File>> {
    validate(path)?;
    let mut parts: Vec<_> = path.ancestors().filter(|p| p.is_absolute()).collect();
    parts.reverse();
    parts.into_iter().map(pin).collect()
}

pub fn open(path: &Path, deleting: bool, dir: bool) -> Result<File> {
    let access = if dir {
        FILE_READ_ATTRIBUTES
    } else {
        FILE_GENERIC_READ
    };
    let flags = if dir {
        FILE_FLAG_BACKUP_SEMANTICS
    } else {
        FILE_FLAG_SEQUENTIAL_SCAN
    };
    let file = OpenOptions::new()
        .access_mode(access | if deleting { DELETE } else { 0 })
        .share_mode(FILE_SHARE_READ)
        .custom_flags(flags | FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_OPEN_NO_RECALL)
        .open(path)
        .with_context(|| format!("Cannot lock {}", path.display()))?;
    let meta = file.metadata()?;
    ordinary(&meta)?;
    ensure!(meta.is_dir() == dir, "Kind changed at {}", path.display());
    Ok(file)
}

pub fn exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e).with_context(|| path.display().to_string()),
    }
}

pub fn identity(file: &File) -> Result<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error()).context("Cannot identify folder");
    }
    let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
    ensure!(index != 0, "Volume does not provide a usable folder ID");
    Ok((info.dwVolumeSerialNumber, index))
}

pub fn outside(source: &Path, dest: &Path, dest_parents: &[File]) -> Result<()> {
    let id = identity(&pin(source)?)?;
    for dir in dest_parents {
        ensure!(identity(dir)? != id, "Cannot put a folder inside itself");
    }
    let canonical = |p: &Path| -> Result<PathBuf> {
        Ok(PathBuf::from(
            fs::canonicalize(p)?.to_string_lossy().to_uppercase(),
        ))
    };
    ensure!(
        !canonical(dest)?.starts_with(canonical(source)?),
        "Cannot put a folder inside itself"
    );
    Ok(())
}

pub fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str().encode_wide().chain([0]).collect()
}

pub fn native_path(path: &Path) -> Vec<u16> {
    let s = path.to_string_lossy();
    let text = if let Some(rest) = s.strip_prefix(r"\\") {
        format!(r"\\?\UNC\{rest}")
    } else {
        format!(r"\\?\{s}")
    };
    text.encode_utf16().chain([0]).collect()
}

pub fn rename(source: &Path, target: &Path) -> io::Result<()> {
    // Neither REPLACE_EXISTING nor COPY_ALLOWED: collisions and cross-device moves are explicit.
    if unsafe {
        MoveFileExW(
            native_path(source).as_ptr(),
            native_path(target).as_ptr(),
            MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn drives() -> Vec<PathBuf> {
    let mask = unsafe { GetLogicalDrives() };
    (b'A'..=b'Z')
        .filter(|letter| mask & (1 << (letter - b'A')) != 0)
        .map(|letter| PathBuf::from(format!("{}:\\", char::from(letter))))
        .collect()
}

pub fn available(path: &Path) -> Option<u64> {
    let mut bytes = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide(path).as_ptr(),
            &mut bytes,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (ok != 0).then_some(bytes)
}
