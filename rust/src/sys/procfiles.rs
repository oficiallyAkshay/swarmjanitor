//! What a process holds on disk, read from the kernel with no program started: its working folder, the files it has
//! open, and when the machine started. Macs read them with `proc_pidinfo` and `sysctl`; Linux reads `/proc`, so the
//! parts that use these run in tests on both. Each call answers `Got`, `Gone` (the process ended) or `Denied`.

/// The answer of one read about one process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Peek<T> {
    Got(T),
    /// The process ended before it was read: nothing is held, and nothing is unknown.
    Gone,
    /// The kernel refused: the process may be anywhere.
    Denied,
}

#[cfg(target_os = "macos")]
mod mac {
    use super::Peek;

    extern "C" {
        fn proc_pidinfo(
            pid: i32,
            flavor: i32,
            arg: u64,
            buffer: *mut std::ffi::c_void,
            size: i32,
        ) -> i32;
        fn sysctl(
            name: *mut i32,
            namelen: u32,
            oldp: *mut std::ffi::c_void,
            oldlenp: *mut usize,
            newp: *mut std::ffi::c_void,
            newlen: usize,
        ) -> i32;
    }

    const PROC_PIDLISTFDS: i32 = 1;
    const PROC_PIDFDVNODEPATHINFO: i32 = 2;
    const PROC_PIDVNODEPATHINFO: i32 = 9;
    const FD_VNODE: u32 = 1;
    /// `struct vnode_info` is 152 bytes, then `vip_path[1024]`; `proc_vnodepathinfo` holds the working folder then the
    /// root folder (2 x 1176 bytes); `vnode_fdinfowithpath` is a 24-byte `proc_fileinfo` then one such path.
    const PATH_AT: usize = 152;
    const PATH_LEN: usize = 1024;
    const CWD_INFO: usize = 2 * (PATH_AT + PATH_LEN);
    const FD_INFO: usize = 24 + PATH_AT + PATH_LEN;
    const FD_ENTRY: usize = 8;

    fn refused() -> Peek<()> {
        match std::io::Error::last_os_error().raw_os_error() {
            Some(3) => Peek::Gone, // ESRCH
            _ => Peek::Denied,
        }
    }

    fn path_at(buf: &[u8], at: usize) -> String {
        let b = &buf[at..at + PATH_LEN];
        let n = b.iter().position(|&c| c == 0).unwrap_or(PATH_LEN);
        String::from_utf8_lossy(&b[..n]).into_owned()
    }

    pub fn proc_cwd(pid: i32) -> Peek<String> {
        let mut buf = vec![0u8; CWD_INFO];
        // SAFETY: `buf` is live and `CWD_INFO` bytes, the size of `proc_vnodepathinfo` the kernel fills.
        let n = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDVNODEPATHINFO,
                0,
                buf.as_mut_ptr().cast(),
                CWD_INFO as i32,
            )
        };
        if n < (PATH_AT + PATH_LEN) as i32 {
            return match refused() {
                Peek::Gone => Peek::Gone,
                _ => Peek::Denied,
            };
        }
        Peek::Got(path_at(&buf, PATH_AT))
    }

    pub fn proc_open_paths(pid: i32) -> Peek<Vec<String>> {
        for _ in 0..3 {
            // SAFETY: a null buffer asks only for the size of the descriptor list.
            let size = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
            if size <= 0 {
                return match refused() {
                    Peek::Gone => Peek::Gone,
                    _ => Peek::Denied,
                };
            }
            let mut list = vec![0u8; size as usize + 16 * FD_ENTRY];
            // SAFETY: `list` is live and as long as the size passed.
            let got = unsafe {
                proc_pidinfo(
                    pid,
                    PROC_PIDLISTFDS,
                    0,
                    list.as_mut_ptr().cast(),
                    list.len() as i32,
                )
            };
            if got < 0 {
                continue;
            }
            let mut out = Vec::new();
            for e in list[..got as usize]
                .chunks(FD_ENTRY)
                .filter(|e| e.len() == FD_ENTRY)
            {
                let fd = i32::from_le_bytes([e[0], e[1], e[2], e[3]]);
                let ty = u32::from_le_bytes([e[4], e[5], e[6], e[7]]);
                if ty != FD_VNODE {
                    continue;
                }
                let mut info = vec![0u8; FD_INFO];
                // SAFETY: `info` is live and `FD_INFO` bytes, the size of `vnode_fdinfowithpath`.
                let n = unsafe {
                    proc_pidinfo(
                        pid,
                        PROC_PIDFDVNODEPATHINFO,
                        fd as u64,
                        info.as_mut_ptr().cast(),
                        FD_INFO as i32,
                    )
                };
                // A descriptor closed since the list was read is skipped; the rest of the list still counts.
                if n >= FD_INFO as i32 {
                    let p = path_at(&info, 24 + PATH_AT);
                    if !p.is_empty() {
                        out.push(p);
                    }
                }
            }
            return Peek::Got(out);
        }
        Peek::Denied
    }

    pub fn boot_ms() -> Option<i64> {
        let mut mib = [1, 21]; // CTL_KERN, KERN_BOOTTIME
        let mut tv = [0i64; 2]; // struct timeval: seconds, then microseconds in the next 8 bytes
        let mut len = 16usize;
        // SAFETY: `tv` is 16 live bytes, the size of `struct timeval` on this system; `len` says so.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                2,
                tv.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        (rc == 0 && tv[0] > 0).then(|| tv[0] * 1000 + (tv[1] & 0xffff_ffff) / 1000)
    }
}

#[cfg(target_os = "macos")]
pub use mac::{boot_ms, proc_cwd, proc_open_paths};

#[cfg(not(target_os = "macos"))]
fn peek_err<T>(e: &std::io::Error) -> Peek<T> {
    if e.kind() == std::io::ErrorKind::NotFound {
        Peek::Gone
    } else {
        Peek::Denied
    }
}

/// The working folder of `pid`.
#[cfg(not(target_os = "macos"))]
pub fn proc_cwd(pid: i32) -> Peek<String> {
    match std::fs::read_link(format!("/proc/{pid}/cwd")) {
        Ok(p) => Peek::Got(p.to_string_lossy().into_owned()),
        Err(e) => peek_err(&e),
    }
}

/// The files `pid` has open, as paths (sockets and pipes are not paths and are left out).
#[cfg(not(target_os = "macos"))]
pub fn proc_open_paths(pid: i32) -> Peek<Vec<String>> {
    let dir = match std::fs::read_dir(format!("/proc/{pid}/fd")) {
        Ok(d) => d,
        Err(e) => return peek_err(&e),
    };
    let mut out = Vec::new();
    for entry in dir.flatten() {
        if let Ok(p) = std::fs::read_link(entry.path()) {
            let p = p.to_string_lossy().into_owned();
            if p.starts_with('/') {
                out.push(p);
            }
        }
    }
    Peek::Got(out)
}

/// When the machine started, in ms since the epoch.
#[cfg(not(target_os = "macos"))]
pub fn boot_ms() -> Option<i64> {
    let stat = std::fs::read_to_string("/proc/stat").ok()?;
    let line = stat.lines().find_map(|l| l.strip_prefix("btime "))?;
    Some(line.trim().parse::<i64>().ok()? * 1000)
}
