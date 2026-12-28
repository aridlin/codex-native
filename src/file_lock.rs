//! Exclusive, non-blocking locks shared across application windows.
use std::fs::{File, TryLockError};

pub(crate) struct FileLock(File);

impl FileLock {
    pub fn acquire(file: File) -> Result<Self, TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }

    #[cfg(test)]
    pub fn duplicate(&self) -> File {
        self.0.try_clone().unwrap()
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        // A child between fork and exec can briefly share this descriptor.
        // Release the lock even if our close isn't the last one.
        let _ = self.0.unlock();
    }
}
