//! Exclusive, non-blocking locks shared across application windows.
use std::{
    fs::{self, File, TryLockError},
    io::{self, ErrorKind, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
    path::Path,
};

pub(crate) struct FileLock(File);

impl FileLock {
    /// Lock the directory, since atomic saves replace the data file's inode.
    pub fn private_parent(path: &Path) -> io::Result<Self> {
        let dir = path.parent().ok_or(ErrorKind::InvalidInput)?;
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let handle = File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(dir)?;
        if handle.metadata()?.mode() & 0o077 != 0 {
            return Err(ErrorKind::PermissionDenied.into());
        }
        Self::acquire(handle).map_err(Into::into)
    }

    pub fn acquire(file: File) -> Result<Self, TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }

    #[cfg(test)]
    pub fn duplicate(&self) -> File {
        self.0.try_clone().unwrap()
    }
}

/// Read only bounded, private regular files. A missing file means no saved data.
pub fn read_private(path: &Path, max: u64) -> io::Result<Option<Vec<u8>>> {
    let file = match File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
    {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 || meta.len() > max {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut bytes = vec![];
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(Some(bytes))
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // A child between fork and exec can briefly share this descriptor.
        // Release the lock even if our close isn't the last one.
        let _ = self.0.unlock();
    }
}
