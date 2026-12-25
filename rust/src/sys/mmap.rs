//! A file mapped read only into memory. The pages are clean file pages: the system takes them back at any time and
//! does not charge them to the footprint of the process the way it charges heap memory.
//!
//! The file must not be changed in place while it is mapped (a write that shortens it can end the process with a bus
//! error). Callers replace such a file with a new one and a rename.

use std::ffi::c_void;
use std::os::unix::io::AsRawFd;

extern "C" {
    fn mmap(addr: *mut c_void, len: usize, prot: i32, flags: i32, fd: i32, off: i64)
        -> *mut c_void;
    fn munmap(addr: *mut c_void, len: usize) -> i32;
}

const PROT_READ: i32 = 1;
const MAP_PRIVATE: i32 = 2;

pub struct Mapped {
    ptr: *const u8,
    len: usize,
}

impl Mapped {
    /// Maps the whole of `path`. `None` when it cannot be opened, is empty or cannot be mapped.
    pub fn open(path: &str) -> Option<Mapped> {
        let file = std::fs::File::open(path).ok()?;
        let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
        if len == 0 {
            return None;
        }
        // SAFETY: a null address lets the system choose; `len` is the file's size; the descriptor is open for the
        // call and the mapping outlives it; the result is checked against MAP_FAILED (-1) before use.
        let p = unsafe {
            mmap(
                std::ptr::null_mut(),
                len,
                PROT_READ,
                MAP_PRIVATE,
                file.as_raw_fd(),
                0,
            )
        };
        if p as isize == -1 || p.is_null() {
            return None;
        }
        Some(Mapped {
            ptr: p.cast::<u8>().cast_const(),
            len,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        // SAFETY: `ptr` and `len` are a live read only mapping made in `open`; it is unmapped only in `drop`, and
        // the slice cannot outlive `self`.
        unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        // SAFETY: the same address and length `mmap` returned, unmapped once.
        unsafe { munmap(self.ptr.cast_mut().cast(), self.len) };
    }
}
