use super::{error, storage};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::path::Path;
use swu_core::{ErrorCategory, SwuError};
use tempfile::NamedTempFile;
use zeroize::Zeroizing;

#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};

fn link(meta: &Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    }
    #[cfg(not(windows))]
    {
        meta.is_symlink()
    }
}

pub(crate) fn directory(path: &Path) -> Result<(), SwuError> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    builder.mode(0o700);
    builder
        .recursive(true)
        .create(path)
        .map_err(|_| storage())?;
    let meta = fs::symlink_metadata(path).map_err(|_| storage())?;
    if link(&meta) || !meta.is_dir() {
        return Err(storage());
    }
    #[cfg(unix)]
    if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(storage());
    }
    Ok(())
}

fn checked(meta: &Metadata) -> Result<(), SwuError> {
    if link(meta) || !meta.is_file() {
        return Err(storage());
    }
    #[cfg(unix)]
    if meta.mode() & 0o077 != 0 || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(storage());
    }
    Ok(())
}

fn inspect(path: &Path) -> Result<Option<Metadata>, SwuError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            checked(&meta)?;
            Ok(Some(meta))
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(storage()),
    }
}

fn open(path: &Path, create: bool) -> Result<Option<File>, SwuError> {
    inspect(path)?;
    let mut opts = OpenOptions::new();
    opts.read(true).write(create).create(create);
    #[cfg(unix)]
    opts.mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT);
    }
    let file = match opts.open(path) {
        Ok(f) => f,
        Err(e) if !create && e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(storage()),
    };
    let meta = file.metadata().map_err(|_| storage())?;
    checked(&meta)?;
    let named = inspect(path)?.ok_or_else(storage)?;
    #[cfg(unix)]
    if (named.dev(), named.ino()) != (meta.dev(), meta.ino()) {
        return Err(storage());
    }
    #[cfg(not(unix))]
    let _ = named;
    Ok(Some(file))
}

pub(crate) fn read(path: &Path) -> Result<Option<Zeroizing<Vec<u8>>>, SwuError> {
    let Some(file) = open(path, false)? else {
        return Ok(None);
    };
    let mut bytes = Zeroizing::new(Vec::new());
    file.take(8 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| storage())?;
    if bytes.len() > 8 * 1024 * 1024 {
        return Err(storage());
    }
    Ok(Some(bytes))
}

pub(crate) fn write(path: &Path, bytes: &[u8]) -> Result<(), SwuError> {
    let parent = path.parent().ok_or_else(storage)?;
    inspect(path)?;
    let mut temp = NamedTempFile::new_in(parent).map_err(|_| storage())?;
    temp.write_all(bytes)
        .and_then(|()| temp.flush())
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|_| storage())?;
    inspect(path)?;
    temp.persist(path).map_err(|_| storage())?;
    #[cfg(unix)]
    File::open(parent)
        .and_then(|file| file.sync_all())
        .map_err(|_| storage())?;
    Ok(())
}

pub(crate) fn remove(path: &Path) -> Result<(), SwuError> {
    if inspect(path)?.is_some() {
        fs::remove_file(path).map_err(|_| storage())?;
    }
    Ok(())
}

pub(crate) struct Guard(File);

impl Drop for Guard {
    fn drop(&mut self) {
        // A concurrent spawn can briefly retain a duplicate descriptor on Unix.
        // Release the lock with the guard instead of waiting for the last close.
        let _ = self.0.unlock();
    }
}

impl swu_core::RuntimeLockGuard for Guard {}
pub(crate) fn lock(path: &Path, blocking: bool) -> Result<Guard, SwuError> {
    let failure = || error(ErrorCategory::LockError, "无法访问运行锁");
    let file = open(path, true)
        .map_err(|_| failure())?
        .ok_or_else(failure)?;
    if blocking {
        file.lock().map_err(|_| failure())?;
    } else {
        file.try_lock().map_err(|err| match err {
            std::fs::TryLockError::WouldBlock => error(ErrorCategory::LockBusy, "任务正在运行"),
            std::fs::TryLockError::Error(_) => failure(),
        })?;
    }
    Ok(Guard(file))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn dropping_guard_unlocks_even_with_a_duplicate_descriptor() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("run.lock");
        for blocking in [false, true] {
            let guard = lock(&path, blocking).unwrap();
            // Model a concurrent process spawn retaining the same open file description.
            let duplicate = guard.0.try_clone().unwrap();
            assert!(matches!(lock(&path, false), Err(e) if e.category == ErrorCategory::LockBusy));
            drop(guard);

            let next = lock(&path, false).unwrap();
            drop(duplicate);
            assert!(matches!(lock(&path, false), Err(e) if e.category == ErrorCategory::LockBusy));
            drop(next);
        }
    }
}
