//! The Rust engine's lock: one file in the settings folder, held with `flock` while the process lives.
//! It is its own file (`rust.lock`), so it never touches the Node engine's `engine.pid`.

use crate::consts::LOCK_FILE;
use crate::sys;
use std::fs::{File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::Path;

#[derive(Debug)]
pub enum LockError {
    /// Another Rust engine holds the lock.
    Held,
    Io(std::io::Error),
}

/// The lock; it is released when this value drops or the process ends.
#[derive(Debug)]
pub struct Lock {
    _file: File,
}

impl Lock {
    /// Takes the lock in `dir`, which must exist.
    pub fn take(dir: &Path) -> Result<Lock, LockError> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK_FILE))
            .map_err(LockError::Io)?;
        if sys::try_lock_exclusive(file.as_raw_fd()) {
            Ok(Lock { _file: file })
        } else {
            Err(LockError::Held)
        }
    }
}
