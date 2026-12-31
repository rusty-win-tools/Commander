use crate::{browser::Entry, guard, work::Progress};
use anyhow::{Context, Result, bail, ensure};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    ffi::c_void,
    fs::{self, File},
    io::{self, Read},
    os::windows::io::AsRawHandle,
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{ERROR_HANDLE_EOF, ERROR_NOT_SAME_DEVICE, HANDLE, INVALID_HANDLE_VALUE},
    Storage::FileSystem::*,
    System::{SystemServices::FILE_NAMED_STREAMS, WindowsProgramming::DRIVE_FIXED},
};

pub enum Operation {
    Transfer {
        entries: Vec<Entry>,
        destination: PathBuf,
        moving: bool,
        keep_both: bool,
    },
    Rename(Entry, String),
    Folder(PathBuf, String),
    Recycle(Vec<Entry>, bool),
    Open(Entry),
}

impl Operation {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Transfer { moving: false, .. } => "Copy",
            Self::Transfer { moving: true, .. } => "Move",
            Self::Rename(..) => "Rename",
            Self::Folder(..) => "New folder",
            Self::Recycle(..) => "Recycle",
            Self::Open(_) => "Open in Windows",
        }
    }

    pub fn run(self, progress: &Progress) -> Result<Vec<PathBuf>> {
        progress.check()?;
        match self {
            Self::Transfer {
                entries,
                destination,
                moving,
                keep_both,
            } => transfer(&entries, &destination, moving, keep_both, progress),
            Self::Folder(parent, name) => {
                guard::component(&name)?;
                let _tree = guard::tree(&parent)?;
                let path = parent.join(name);
                fs::create_dir(&path)
                    .with_context(|| format!("Cannot create {}", path.display()))?;
                Ok(vec![path])
            }
            Self::Rename(item, name) => {
                guard::component(&name)?;
                let _tree = guard::tree(parent(&item.path)?)?;
                item.check()?;
                let target = item.path.with_file_name(name);
                ensure!(!guard::exists(&target)?, "That name already exists");
                guard::rename(&item.path, &target).context("Cannot rename without overwriting")?;
                Ok(vec![target])
            }
            Self::Recycle(entries, confirmed) => {
                ensure!(confirmed, "Confirm sending these items to the Recycle Bin");
                recycle(&entries, progress)?;
                Ok(vec![])
            }
            Self::Open(item) => {
                let _tree = guard::tree(parent(&item.path)?)?;
                item.check()?;
                let result = unsafe {
                    windows_sys::Win32::UI::Shell::ShellExecuteW(
                        null_mut(),
                        windows_sys::w!("open"),
                        guard::wide(&item.path).as_ptr(),
                        null(),
                        null(),
                        windows_sys::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL,
                    )
                };
                ensure!(
                    result as isize > 32,
                    "Windows could not open this file (shell result {})",
                    result as isize
                );
                Ok(vec![])
            }
        }
    }
}

fn parent(path: &Path) -> Result<&Path> {
    path.parent()
        .context("Drive and share roots cannot be modified")
}

fn batch_parent(entries: &[Entry]) -> Result<&Path> {
    let dir = parent(&entries.first().context("Select at least one item")?.path)?;
    ensure!(
        entries.iter().all(|item| item.path.parent() == Some(dir)),
        "Choose items from a single folder"
    );
    Ok(dir)
}

fn available_name(
    item: &Entry,
    destination: &Path,
    keep: bool,
    reserved: &mut HashSet<String>,
) -> Result<PathBuf> {
    let (stem, ext) = if !item.dir
        && let Some((stem, ext)) = item.name.rsplit_once('.')
        && !stem.is_empty()
    {
        (stem, format!(".{ext}"))
    } else {
        (item.name.as_str(), String::new())
    };
    for number in 1..=10_000 {
        let name = if number == 1 {
            item.name.clone()
        } else {
            format!("{stem} ({number}){ext}")
        };
        guard::component(&name)?;
        let candidate = destination.join(&name);
        if !guard::exists(&candidate)? && reserved.insert(name.to_uppercase()) {
            return Ok(candidate);
        }
        ensure!(
            keep,
            "Already exists: {}. Nothing overwritten. Select Keep both to number incoming names",
            candidate.display()
        );
    }
    bail!("No available name for {}", item.name)
}

fn transfer(
    entries: &[Entry],
    destination: &Path,
    moving: bool,
    keep: bool,
    progress: &Progress,
) -> Result<Vec<PathBuf>> {
    let base = batch_parent(entries)?;
    let source_dir = guard::tree(base)?;
    let dest_dir = guard::tree(destination)?;
    let mut targets = Vec::with_capacity(entries.len());
    let mut reserved = HashSet::new();
    progress.stats.lock().unwrap().total = entries.len();
    for item in entries {
        progress.at("Checking names", &item.path)?;
        item.check()?;
        if item.dir {
            guard::outside(&item.path, destination, &dest_dir)?;
        }
        targets.push(available_name(item, destination, keep, &mut reserved)?);
    }
    let same_volume = !moving
        || guard::identity(source_dir.last().unwrap())?.0
            == guard::identity(dest_dir.last().unwrap())?.0;
    for (item, target) in entries.iter().zip(&targets) {
        progress.at(if moving { "Moving" } else { "Copying" }, &item.path)?;
        item.check()?;
        let need_copy = if moving && same_volume {
            match guard::rename(&item.path, target) {
                Ok(()) => false,
                Err(e) if e.raw_os_error() == Some(ERROR_NOT_SAME_DEVICE as i32) => true,
                Err(e) => {
                    return Err(e).with_context(|| format!("Cannot move to {}", target.display()));
                }
            }
        } else {
            true
        };
        if need_copy {
            staged(item, target, moving, progress)
                .with_context(|| format!("{} → {}", item.path.display(), target.display()))?;
        }
        progress.stats.lock().unwrap().done += 1;
    }
    Ok(targets)
}

unsafe extern "system" fn on_copy(
    total: i64,
    done: i64,
    _: i64,
    _: i64,
    _: u32,
    _: u32,
    _: HANDLE,
    _: HANDLE,
    data: *const c_void,
) -> u32 {
    // CopyFileExW calls synchronously while the borrowed Progress is alive.
    let progress = unsafe { &*data.cast::<Progress>() };
    if progress.cancelled() {
        return PROGRESS_CANCEL;
    }
    if let Ok(mut stats) = progress.stats.lock() {
        stats.size = total.max(0) as u64;
        stats.current = done.max(0) as u64;
    }
    PROGRESS_CONTINUE
}

fn digest(file: &mut File, expected: u64, progress: &Progress) -> Result<[u8; 32]> {
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut read = 0;
    loop {
        progress.check()?;
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        read += n as u64;
        ensure!(read <= expected, "File grew during transfer");
        hash.update(&buf[..n]);
        let mut stats = progress.stats.lock().unwrap();
        stats.size = expected;
        stats.current = read;
    }
    ensure!(read == expected, "File ended early during transfer");
    Ok(hash.finalize().into())
}

fn plain_streams(file: &File, path: &Path) -> Result<()> {
    let mut flags = 0;
    let ok = unsafe {
        GetVolumeInformationByHandleW(
            file.as_raw_handle(),
            null_mut(),
            0,
            null_mut(),
            null_mut(),
            &mut flags,
            null_mut(),
            0,
        )
    };
    if ok != 0 && flags & FILE_NAMED_STREAMS == 0 {
        return Ok(());
    }
    let mut data = WIN32_FIND_STREAM_DATA::default();
    let find = unsafe {
        FindFirstStreamW(
            guard::native_path(path).as_ptr(),
            FindStreamInfoStandard,
            (&raw mut data).cast(),
            0,
        )
    };
    if find == INVALID_HANDLE_VALUE {
        let e = io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) {
            return Ok(());
        }
        return Err(e).context("Cannot verify streams; use Copy instead of moving across volumes");
    }
    let only_data = data
        .cStreamName
        .iter()
        .take_while(|&&c| c != 0)
        .copied()
        .eq("::$DATA".encode_utf16());
    let more = unsafe { FindNextStreamW(find, (&raw mut data).cast()) };
    let err = io::Error::last_os_error();
    unsafe { FindClose(find) };
    ensure!(
        only_data && more == 0 && err.raw_os_error() == Some(ERROR_HANDLE_EOF as i32),
        "Cannot safely move alternate streams across volumes. Use Copy instead: {}",
        path.display()
    );
    Ok(())
}

struct Copied {
    source: Entry,
    hash: Option<[u8; 32]>,
}

struct Copier<'a> {
    progress: &'a Progress,
    moving: bool,
    copies: Vec<Copied>,
}

impl Copier<'_> {
    fn copy(&mut self, source: Entry, target: &Path, depth: usize) -> Result<()> {
        self.progress.at("Copying", &source.path)?;
        source.check()?;
        ensure!(
            depth <= 96 && self.progress.stats.lock().unwrap().scanned < 200_000,
            "Transfer exceeds 96 levels or 200,000 entries"
        );
        self.progress.stats.lock().unwrap().scanned += 1;
        ensure!(
            source.attrs & FILE_ATTRIBUTE_ENCRYPTED == 0,
            "EFS-encrypted items are not copied"
        );
        let hash = if source.dir {
            let pin = guard::pin(&source.path)?;
            if self.moving {
                plain_streams(&pin, &source.path)?;
            }
            fs::create_dir(target)?;
            let _dst = guard::pin(target)?;
            for child in fs::read_dir(&source.path)? {
                self.progress.check()?;
                let child = child?;
                let entry = Entry::new(child.path(), &child.metadata()?);
                guard::component(&entry.name)?;
                self.copy(entry, &target.join(child.file_name()), depth + 1)?;
            }
            source.check()?;
            let attrs = source.attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
            if attrs != 0
                && unsafe { SetFileAttributesW(guard::native_path(target).as_ptr(), attrs) } == 0
            {
                return Err(io::Error::last_os_error())
                    .context("Cannot preserve folder attributes");
            }
            None
        } else {
            let mut input = guard::open(&source.path, false, false)?;
            if self.moving {
                plain_streams(&input, &source.path)?;
            }
            let ok = unsafe {
                CopyFileExW(
                    guard::native_path(&source.path).as_ptr(),
                    guard::native_path(target).as_ptr(),
                    Some(on_copy),
                    std::ptr::from_ref(self.progress).cast(),
                    null_mut(),
                    COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_COPY_SYMLINK,
                )
            };
            if ok == 0 {
                let error = io::Error::last_os_error();
                self.progress.check()?;
                return Err(error)
                    .with_context(|| format!("Cannot copy {}", source.path.display()));
            }
            self.progress.at("Hashing original", &source.path)?;
            let hash = digest(&mut input, source.bytes, self.progress)?;
            self.progress.at("Verifying copy", &source.path)?;
            let mut check = guard::open(target, false, false)?;
            ensure!(
                digest(&mut check, source.bytes, self.progress)? == hash,
                "Copy failed SHA-256 verification"
            );
            self.progress.stats.lock().unwrap().bytes += source.bytes;
            Some(hash)
        };
        if self.moving {
            self.copies.push(Copied { source, hash });
        }
        Ok(())
    }

    fn finish_move(&self, root: &Path, target: &Path) -> Result<()> {
        // Post-order, using the original manifest only. A new file is never swept up
        // by a recursive delete, and every byte is checked again under a delete lock.
        for item in &self.copies {
            let entry = &item.source;
            self.progress.at("Verifying move", &entry.path)?;
            let rel = entry.path.strip_prefix(root)?;
            let dest = if rel.as_os_str().is_empty() {
                target.to_owned()
            } else {
                target.join(rel)
            };
            let _src = guard::tree(parent(&entry.path)?)?;
            let _dst = guard::tree(parent(&dest)?)?;
            let mut original = guard::open(&entry.path, true, entry.dir)?;
            let mut published = guard::open(&dest, false, entry.dir)?;
            plain_streams(&original, &entry.path)?;
            if let Some(hash) = item.hash {
                entry.check()?;
                ensure!(
                    digest(&mut original, entry.bytes, self.progress)? == hash
                        && digest(&mut published, entry.bytes, self.progress)? == hash,
                    "A file changed during the move. Original kept: {}",
                    entry.path.display()
                );
            } else {
                ensure!(
                    original.metadata()?.created().ok() == entry.created,
                    "Folder changed during the move"
                );
            }
            self.progress.check()?;
            let info = FILE_DISPOSITION_INFO { DeleteFile: true };
            let ok = unsafe {
                SetFileInformationByHandle(
                    original.as_raw_handle(),
                    FileDispositionInfo,
                    (&raw const info).cast(),
                    size_of_val(&info) as u32,
                )
            };
            if ok == 0 {
                return Err(io::Error::last_os_error())
                    .with_context(|| format!("Original kept: {}", entry.path.display()));
            }
        }
        Ok(())
    }
}

pub(crate) fn staged(
    source: &Entry,
    target: &Path,
    moving: bool,
    progress: &Progress,
) -> Result<()> {
    let destination = parent(target)?;
    let temp = tempfile::Builder::new()
        .prefix(".rusty-commander-")
        .tempdir_in(destination)?;
    let stage = temp.path().join("payload");
    let mut copier = Copier {
        progress,
        moving,
        copies: vec![],
    };
    {
        let _lock = guard::pin(temp.path())?;
        copier.copy(source.clone(), &stage, 0)?;
        progress.at("Publishing", target)?;
        source.check()?;
        guard::rename(&stage, target).context("Cannot publish without overwriting")?;
    }
    if moving {
        copier
            .finish_move(&source.path, target)
            .context("Verified copy published; some originals may remain. Inspect both folders")?;
    }
    Ok(())
}

fn recycle(entries: &[Entry], progress: &Progress) -> Result<()> {
    use windows::{
        Win32::{
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
                CoUninitialize,
            },
            UI::Shell::{
                FOF_ALLOWUNDO, FOF_WANTNUKEWARNING, FOFX_RECYCLEONDELETE, FileOperation,
                IFileOperation, IShellItem, SHCreateItemFromParsingName, SHQUERYRBINFO,
                SHQueryRecycleBinW,
            },
        },
        core::PCWSTR,
    };
    let dir = batch_parent(entries)?;
    let _pins = guard::tree(dir)?;
    let root = dir.ancestors().last().context("Drive unavailable")?;
    let wide = guard::wide(root);
    ensure!(
        unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_FIXED,
        "Recycle is only available on local fixed drives. No permanent delete is offered"
    );
    for item in entries {
        item.check()?;
        ensure!(
            !item
                .path
                .components()
                .any(|part| part.as_os_str().eq_ignore_ascii_case("$Recycle.Bin")),
            "Items in the system Recycle Bin cannot be recycled here"
        );
    }
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() };
        }
    }
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let _apartment = Apartment;
        let mut bin = SHQUERYRBINFO {
            cbSize: size_of::<SHQUERYRBINFO>() as u32,
            ..Default::default()
        };
        SHQueryRecycleBinW(PCWSTR(wide.as_ptr()), &mut bin).context("Recycle Bin unavailable")?;
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)?;
        op.SetOperationFlags(FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO | FOF_WANTNUKEWARNING)?;
        for item in entries {
            progress.at("Sending to Recycle Bin", &item.path)?;
            let shell_item: IShellItem =
                SHCreateItemFromParsingName(PCWSTR(guard::wide(&item.path).as_ptr()), None)?;
            op.DeleteItem(&shell_item, None)?;
        }
        op.PerformOperations()?;
        ensure!(
            !op.GetAnyOperationsAborted()?.as_bool(),
            "Windows stopped the operation. Check the Recycle Bin"
        );
    }
    Ok(())
}
