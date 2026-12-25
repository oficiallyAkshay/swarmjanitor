//! Shared measuring helpers for the trial programs: CPU and memory read from the kernel.

#[cfg(target_os = "macos")]
pub mod fsevents;
pub mod sqlite;

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Timeval {
    sec: i64,
    usec: i32,
}

#[repr(C)]
#[derive(Default)]
struct Rusage {
    utime: Timeval,
    stime: Timeval,
    maxrss: i64,
    rest: [i64; 13],
}

extern "C" {
    fn getrusage(who: i32, usage: *mut Rusage) -> i32;
}

/// CPU time used by this process so far, in milliseconds (user plus system).
pub fn cpu_ms() -> f64 {
    let mut u = Rusage::default();
    // SAFETY: Rusage matches the macOS struct rusage layout; 0 is RUSAGE_SELF.
    unsafe { getrusage(0, &mut u) };
    let t = |v: Timeval| v.sec as f64 * 1000.0 + v.usec as f64 / 1000.0;
    t(u.utime) + t(u.stime)
}

/// Peak resident memory of this process so far, in bytes (macOS reports bytes).
pub fn peak_rss_bytes() -> i64 {
    let mut u = Rusage::default();
    // SAFETY: as above.
    unsafe { getrusage(0, &mut u) };
    u.maxrss
}

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;

/// Takes an exclusive lock on an open file without waiting. True when taken, false when another holder has it.
/// The kernel drops the lock when the process ends, so a crash never leaves a stale lock.
pub fn try_lock_exclusive(fd: i32) -> bool {
    // SAFETY: `flock` takes a file descriptor the caller owns and two flags; it reads no memory.
    unsafe { flock(fd, LOCK_EX | LOCK_NB) == 0 }
}

#[cfg(target_os = "macos")]
extern "C" {
    fn sysctlbyname(
        name: *const std::ffi::c_char,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut usize,
        newp: *mut std::ffi::c_void,
        newlen: usize,
    ) -> i32;
}

/// The memory pressure level of the Mac: 1 normal, 2 warn, 4 critical (`kern.memorystatus_vm_pressure_level`, as the
/// Swift probe reads it). `None` when it cannot be read, and always on another system.
#[cfg(target_os = "macos")]
pub fn pressure_level() -> Option<i32> {
    let mut level: i32 = 0;
    let mut len = std::mem::size_of::<i32>();
    // SAFETY: the name is a NUL-ended literal; `level` and `len` are live and `len` is its size in bytes.
    let rc = unsafe {
        sysctlbyname(
            c"kern.memorystatus_vm_pressure_level".as_ptr(),
            (&mut level as *mut i32).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0).then_some(level)
}

#[cfg(not(target_os = "macos"))]
pub fn pressure_level() -> Option<i32> {
    None
}

/// The names of the folders directly under `path`, read with `getattrlistbulk` on a Mac (many entries for each call,
/// 8 KB buffer, no per-entry stat) and with `read_dir` on any other system. A link is no folder. `None` when the
/// folder cannot be opened.
pub fn list_subfolders(path: &std::path::Path) -> Option<Vec<String>> {
    #[cfg(target_os = "macos")]
    {
        bulk::list_subfolders(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let rd = std::fs::read_dir(path).ok()?;
        let mut out = Vec::new();
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if let Some(n) = e.file_name().to_str() {
                    out.push(n.to_string());
                }
            }
        }
        Some(out)
    }
}

#[cfg(target_os = "macos")]
mod bulk {
    use std::ffi::{c_char, c_int, c_void};
    use std::os::unix::ffi::OsStrExt;

    #[repr(C)]
    struct AttrList {
        bitmapcount: u16,
        reserved: u16,
        commonattr: u32,
        volattr: u32,
        dirattr: u32,
        fileattr: u32,
        forkattr: u32,
    }

    extern "C" {
        fn open(path: *const c_char, flags: c_int, ...) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn getattrlistbulk(
            dirfd: c_int,
            alist: *mut AttrList,
            buf: *mut c_void,
            size: usize,
            options: u64,
        ) -> c_int;
    }

    const O_RDONLY: c_int = 0;
    const O_DIRECTORY: c_int = 0x0010_0000;
    const O_CLOEXEC: c_int = 0x0100_0000;
    const ATTR_BIT_MAP_COUNT: u16 = 5;
    const ATTR_CMN_NAME: u32 = 0x1;
    const ATTR_CMN_OBJTYPE: u32 = 0x8;
    const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
    const VDIR: u32 = 2;
    /// Record start: 4 bytes of length, then the 20 bytes of the returned attribute set.
    const NAME_REF_AT: usize = 24;
    /// After the name reference (8 bytes) comes the object type.
    const OBJTYPE_AT: usize = 32;

    pub fn list_subfolders(path: &std::path::Path) -> Option<Vec<String>> {
        let mut c = path.as_os_str().as_bytes().to_vec();
        c.push(0);
        // SAFETY: `c` is NUL-ended and lives for the call.
        let fd = unsafe { open(c.as_ptr().cast(), O_RDONLY | O_DIRECTORY | O_CLOEXEC) };
        if fd < 0 {
            return None;
        }
        let mut al = AttrList {
            bitmapcount: ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_NAME | ATTR_CMN_OBJTYPE,
            volattr: 0,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut buf = [0u64; 1024]; // 8 KB
        let mut out = Vec::new();
        loop {
            // SAFETY: `al` and `buf` are live; the size passed is the buffer's size in bytes.
            let n = unsafe {
                getattrlistbulk(
                    fd,
                    &mut al,
                    buf.as_mut_ptr().cast(),
                    std::mem::size_of_val(&buf),
                    0,
                )
            };
            if n <= 0 {
                break;
            }
            // SAFETY: the buffer is live and holds `size_of_val` bytes; the kernel filled `n` records in it.
            let bytes = unsafe {
                std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), std::mem::size_of_val(&buf))
            };
            let mut p = 0usize;
            for _ in 0..n {
                let rd = |at: usize| {
                    bytes
                        .get(p + at..p + at + 4)
                        .and_then(|s| <[u8; 4]>::try_from(s).ok())
                        .map_or(0, u32::from_ne_bytes)
                };
                let len = rd(0) as usize;
                if len < OBJTYPE_AT + 4 || p + len > bytes.len() {
                    break;
                }
                let name_at = p + NAME_REF_AT + rd(NAME_REF_AT) as i32 as usize;
                let rec_end = p + len;
                if name_at < rec_end {
                    let end = bytes[name_at..rec_end]
                        .iter()
                        .position(|&b| b == 0)
                        .map_or(rec_end, |z| name_at + z);
                    if rd(OBJTYPE_AT) == VDIR {
                        out.push(String::from_utf8_lossy(&bytes[name_at..end]).into_owned());
                    }
                }
                p += len;
            }
        }
        // SAFETY: `fd` was opened above and is closed once.
        unsafe { close(fd) };
        Some(out)
    }
}
#[cfg(target_os = "macos")]
extern "C" {
    fn sysctl(
        name: *mut i32,
        namelen: u32,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut usize,
        newp: *mut std::ffi::c_void,
        newlen: usize,
    ) -> i32;
    fn getuid() -> u32;
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    fn getpid() -> i32;
}

/// The raw `kinfo_proc` table of every process of every owner (`sysctl KERN_PROC_ALL`), one call to size it and one to
/// fill it. `None` when the kernel refuses, and always on another system.
#[cfg(target_os = "macos")]
pub fn kern_proc_all() -> Option<Vec<u8>> {
    let mut mib = [1, 14, 0]; // CTL_KERN, KERN_PROC, KERN_PROC_ALL
    for _ in 0..3 {
        let mut len = 0usize;
        // SAFETY: `mib` has three entries; a null buffer asks only for the size, written to `len`.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        len += len / 8 + 4096; // processes may start between the two calls
        let mut buf = vec![0u8; len];
        // SAFETY: `buf` is `len` bytes and live; the kernel writes at most `len` and sets `len` to what it wrote.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut len,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            buf.truncate(len);
            return Some(buf);
        }
    }
    None
}

#[cfg(not(target_os = "macos"))]
pub fn kern_proc_all() -> Option<Vec<u8>> {
    None
}

/// The user id of this process.
#[cfg(target_os = "macos")]
pub fn current_uid() -> u32 {
    // SAFETY: `getuid` takes no argument, reads no memory and cannot fail.
    unsafe { getuid() }
}

#[cfg(not(target_os = "macos"))]
pub fn current_uid() -> u32 {
    u32::MAX
}

/// Physical footprint of this process now and at its highest, in bytes, read with `proc_pid_rusage` as
/// `docs/rust.md` ("How to measure") says. `None` when it cannot be read, and always on another system.
#[cfg(target_os = "macos")]
pub fn footprint_bytes() -> Option<(u64, u64)> {
    // `rusage_info_v4` is a 16-byte uuid then 8-byte fields: `ri_phys_footprint` is field 7 and
    // `ri_lifetime_max_phys_footprint` field 28 after the uuid. The buffer is larger than the 296-byte struct.
    const RUSAGE_INFO_V4: i32 = 4;
    let mut buf = [0u64; 64];
    // SAFETY: `buf` is live, 8-byte aligned and 512 bytes, more than the struct the kernel fills for flavor 4.
    let rc = unsafe { proc_pid_rusage(getpid(), RUSAGE_INFO_V4, buf.as_mut_ptr()) };
    (rc == 0).then(|| (buf[2 + 7], buf[2 + 28]))
}

#[cfg(not(target_os = "macos"))]
pub fn footprint_bytes() -> Option<(u64, u64)> {
    None
}

/// The pids of the vnode entries of a `PROC_PIDLISTFDS` buffer: each entry is 8 bytes, the descriptor (`i32`) then its
/// type (`u32`); type 1 is a vnode (`PROX_FDTYPE_VNODE`). A short tail is ignored.
pub fn vnode_fds(buf: &[u8]) -> Vec<i32> {
    buf.as_chunks::<8>()
        .0
        .iter()
        .filter(|e| u32::from_le_bytes([e[4], e[5], e[6], e[7]]) == 1)
        .map(|e| i32::from_le_bytes([e[0], e[1], e[2], e[3]]))
        .collect()
}

/// The NUL-ended path that starts at `at` in `buf`; `None` when it is empty, not whole or outside the buffer.
pub fn path_at(buf: &[u8], at: usize) -> Option<String> {
    let tail = buf.get(at..)?;
    let end = tail.iter().position(|&c| c == 0)?;
    (end > 0).then(|| String::from_utf8_lossy(&tail[..end]).into_owned())
}

/// `proc_vnodepathinfo`: `vip_cdir` first, a `vnode_info` of 152 bytes then the path.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const CWD_PATH_AT: usize = 152;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const VNODE_PATH_INFO_SIZE: usize = 2352;
/// `vnode_fdinfowithpath`: a `proc_fileinfo` of 24 bytes, a `vnode_info` of 152, then the path.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const FD_PATH_AT: usize = 176;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
const FD_PATH_INFO_SIZE: usize = 1200;

#[cfg(target_os = "macos")]
extern "C" {
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut u8, size: i32) -> i32;
    fn proc_pidfdinfo(pid: i32, fd: i32, flavor: i32, buffer: *mut u8, size: i32) -> i32;
}

/// The working folder of process `pid`, read with `proc_pidinfo` (`PROC_PIDVNODEPATHINFO`). `None` when the process
/// is gone or may not be read (the kernel answers only for the caller's own processes), and always on another system.
#[cfg(target_os = "macos")]
pub fn proc_cwd(pid: i32) -> Option<String> {
    const PROC_PIDVNODEPATHINFO: i32 = 9;
    let mut buf = vec![0u8; VNODE_PATH_INFO_SIZE];
    // SAFETY: `buf` is live and `VNODE_PATH_INFO_SIZE` bytes, the size of `proc_vnodepathinfo`; the kernel writes at
    // most that many.
    let n = unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDVNODEPATHINFO,
            0,
            buf.as_mut_ptr(),
            VNODE_PATH_INFO_SIZE as i32,
        )
    };
    if n < VNODE_PATH_INFO_SIZE as i32 {
        return None;
    }
    path_at(&buf, CWD_PATH_AT)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_cwd(_pid: i32) -> Option<String> {
    None
}

/// The paths of the files process `pid` holds open (`PROC_PIDLISTFDS`, then `PROC_PIDFDVNODEPATHINFO` for each vnode).
/// A descriptor that closes between the two calls is skipped. `None` when the list cannot be read, and always on
/// another system.
#[cfg(target_os = "macos")]
pub fn proc_open_paths(pid: i32) -> Option<Vec<String>> {
    const PROC_PIDLISTFDS: i32 = 1;
    const PROC_PIDFDVNODEPATHINFO: i32 = 2;
    // SAFETY: a null buffer with size 0 asks only for the size of the list.
    let size = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if size <= 0 {
        return None;
    }
    let mut list = vec![0u8; size as usize + 64 * 8];
    // SAFETY: `list` is live and `list.len()` bytes; the kernel writes at most that many.
    let n = unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDLISTFDS,
            0,
            list.as_mut_ptr(),
            list.len() as i32,
        )
    };
    if n < 0 {
        return None;
    }
    list.truncate(n as usize);
    let mut out = Vec::new();
    let mut buf = vec![0u8; FD_PATH_INFO_SIZE];
    for fd in vnode_fds(&list) {
        // SAFETY: `buf` is live and `FD_PATH_INFO_SIZE` bytes, the size of `vnode_fdinfowithpath`.
        let got = unsafe {
            proc_pidfdinfo(
                pid,
                fd,
                PROC_PIDFDVNODEPATHINFO,
                buf.as_mut_ptr(),
                FD_PATH_INFO_SIZE as i32,
            )
        };
        if got >= FD_PATH_INFO_SIZE as i32 {
            out.extend(path_at(&buf, FD_PATH_AT));
        }
    }
    Some(out)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_open_paths(_pid: i32) -> Option<Vec<String>> {
    None
}

/// When the Mac started, in ms since the epoch (`sysctl kern.boottime`). `None` when it cannot be read, and always on
/// another system.
#[cfg(target_os = "macos")]
pub fn boot_ms() -> Option<i64> {
    let mut mib = [1, 21]; // CTL_KERN, KERN_BOOTTIME
    let mut tv = [0u8; 16]; // struct timeval: i64 seconds, i32 microseconds, 4 bytes of padding
    let mut len = tv.len();
    // SAFETY: `mib` has two entries; `tv` is live and `len` bytes, and the kernel sets `len` to what it wrote.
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
    if rc != 0 || len < 12 {
        return None;
    }
    let sec = i64::from_le_bytes(tv[..8].try_into().ok()?);
    let usec = i32::from_le_bytes(tv[8..12].try_into().ok()?) as i64;
    Some(sec * 1000 + usec / 1000)
}

#[cfg(not(target_os = "macos"))]
pub fn boot_ms() -> Option<i64> {
    None
}

/// What the file event stream has named since the last call; empty on a system with no stream.
pub fn take_dirty() -> crate::events::Dirty {
    stream::take()
}

/// Starts the file event stream (FSEvents, folder level, one second of coalescing) over `roots`. The system runs the
/// callback on its own dispatch queue; this process adds no thread. False when it cannot start, and always on
/// another system. Started once; a second call does nothing and gives true.
pub fn start_events(roots: &[String]) -> bool {
    stream::start(roots)
}

#[cfg(target_os = "macos")]
mod stream {
    use super::fsevents::{Stream, SINCE_NOW};
    use crate::events::{Dirty, Queue};
    use std::sync::{Mutex, OnceLock};

    static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);
    static STARTED: OnceLock<bool> = OnceLock::new();
    /// The running streams, one for each root; they live for the whole process.
    static STREAMS: Mutex<Vec<Stream>> = Mutex::new(Vec::new());

    const LATENCY_SECONDS: f64 = 1.0;

    pub fn take() -> Dirty {
        QUEUE
            .lock()
            .ok()
            .and_then(|mut q| q.as_mut().map(Queue::take))
            .unwrap_or_default()
    }

    pub fn start(roots: &[String]) -> bool {
        *STARTED.get_or_init(|| {
            let streams: Vec<Stream> = roots
                .iter()
                .filter_map(|r| {
                    Stream::start(
                        r,
                        SINCE_NOW,
                        LATENCY_SECONDS,
                        Box::new(|events| {
                            if let Ok(mut q) = QUEUE.lock() {
                                let q = q.get_or_insert_with(Queue::default);
                                for e in events {
                                    q.push(e.path, e.flags);
                                }
                            }
                        }),
                    )
                })
                .collect();
            let any = !streams.is_empty();
            if let Ok(mut all) = STREAMS.lock() {
                all.extend(streams);
            }
            any
        })
    }
}

#[cfg(not(target_os = "macos"))]
mod stream {
    pub fn take() -> crate::events::Dirty {
        crate::events::Dirty::default()
    }
    pub fn start(_roots: &[String]) -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(fd: i32, kind: u32) -> Vec<u8> {
        let mut e = fd.to_le_bytes().to_vec();
        e.extend(kind.to_le_bytes());
        e
    }

    #[test]
    fn only_the_vnode_descriptors_of_a_listed_buffer_are_named() {
        let mut buf = entry(0, 1);
        buf.extend(entry(3, 2)); // a socket
        buf.extend(entry(7, 1));
        buf.extend([0u8; 5]); // a short tail is ignored
        assert_eq!(vnode_fds(&buf), vec![0, 7]);
    }

    #[test]
    fn a_path_is_read_up_to_its_nul_and_an_empty_or_open_one_is_none() {
        let mut buf = vec![0u8; 4];
        buf.extend(b"/work/a b\0junk");
        assert_eq!(path_at(&buf, 4).as_deref(), Some("/work/a b"));
        assert_eq!(path_at(&buf, 3), None); // starts at a NUL: empty
        assert_eq!(path_at(b"/no/end", 0), None);
        assert_eq!(path_at(&buf, 99), None);
    }

    #[test]
    fn this_process_has_a_folder_and_files_open_when_read_on_a_mac() {
        let me = std::process::id() as i32;
        if cfg!(target_os = "macos") {
            let cwd = proc_cwd(me).unwrap();
            let here = std::env::current_dir().unwrap().canonicalize().unwrap();
            assert_eq!(std::path::Path::new(&cwd).canonicalize().unwrap(), here);
            // CI gives a test process no regular files, so hold one open here.
            let held = std::env::current_exe().unwrap();
            let _file = std::fs::File::open(&held).unwrap();
            let want = held.canonicalize().unwrap();
            let seen = proc_open_paths(me).unwrap();
            let found = seen.iter().any(|p| {
                let p = std::path::Path::new(p);
                p.canonicalize().ok().as_deref() == Some(want.as_path())
            });
            assert!(found, "the held file is not in the open list");
            assert!(boot_ms().unwrap() > 0);
        } else {
            assert!(proc_cwd(me).is_none() && proc_open_paths(me).is_none() && boot_ms().is_none());
        }
    }
}
