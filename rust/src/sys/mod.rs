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
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u8) -> i32;
    fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
    fn getpid() -> i32;
    fn proc_listpids(kind: u32, info: u32, buffer: *mut std::ffi::c_void, size: i32) -> i32;
    fn proc_pidinfo(
        pid: i32,
        flavor: i32,
        arg: u64,
        buffer: *mut std::ffi::c_void,
        size: i32,
    ) -> i32;
    fn proc_pidfdinfo(
        pid: i32,
        fd: i32,
        flavor: i32,
        buffer: *mut std::ffi::c_void,
        size: i32,
    ) -> i32;
}

/// One `sysctl` read of a `kern.proc` or `kern.procargs2` name into a fresh buffer. The size is asked first and a
/// little extra is kept, since the table can grow between the two calls; a read that is still too small is tried
/// again with more room, three times at most. `None` when the kernel refuses (another owner's process, or a process
/// that ended).
#[cfg(target_os = "macos")]
fn sysctl_bytes(mib: &mut [i32], first: usize) -> Option<Vec<u8>> {
    let mut size = first;
    if size == 0 {
        // SAFETY: a null buffer asks only for the size; `mib` and `size` are live for the call.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 {
            return None;
        }
        size += size / 4 + 4096;
    }
    for _ in 0..3 {
        let mut buf = vec![0u8; size];
        let mut len = size;
        // SAFETY: `buf` holds `len` writable bytes and `mib` names the read; the kernel writes at most `len` bytes.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                mib.len() as u32,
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
        size *= 4;
    }
    None
}

/// The raw `kinfo_proc` table of every process of every owner (`sysctl KERN_PROC_ALL`). `None` when the kernel
/// refuses, and always on another system.
#[cfg(target_os = "macos")]
pub fn kern_proc_all() -> Option<Vec<u8>> {
    sysctl_bytes(&mut [1, 14, 0], 0)
}

#[cfg(target_os = "macos")]
pub fn kern_proc_all_raw() -> Option<Vec<u8>> {
    kern_proc_all()
}

/// The raw `kinfo_proc` of one process (`sysctl kern.proc.pid`), or `None` when it is gone.
#[cfg(target_os = "macos")]
pub fn kern_proc_pid_raw(pid: i32) -> Option<Vec<u8>> {
    sysctl_bytes(&mut [1, 14, 1, pid], 1024).filter(|b| !b.is_empty())
}

/// The raw `kern.procargs2` of one process: argument count, program path, arguments, then environment. The kernel
/// answers only for processes of the caller's own user.
#[cfg(target_os = "macos")]
pub fn procargs2_raw(pid: i32) -> Option<Vec<u8>> {
    sysctl_bytes(&mut [1, 49, pid], 128 * 1024)
}

/// Footprint in bytes and CPU time in nanoseconds of one process (`proc_pid_rusage`, `ri_phys_footprint`, user plus
/// system). The kernel answers only for the caller's own user's processes.
#[cfg(target_os = "macos")]
pub fn pid_usage_raw(pid: i32) -> Option<(u64, u64)> {
    let mut buf = [0u8; 512];
    // SAFETY: flavor 4 is `RUSAGE_INFO_V4`, whose struct is under 512 bytes; `buf` is writable for that long.
    if unsafe { proc_pid_rusage(pid, 4, buf.as_mut_ptr()) } != 0 {
        return None;
    }
    let at = |o: usize| u64::from_ne_bytes(buf[o..o + 8].try_into().unwrap_or([0; 8]));
    let mut tb = [0u32; 2];
    // SAFETY: `tb` is the two `u32` of `mach_timebase_info_data_t`.
    if unsafe { mach_timebase_info(&mut tb) } != 0 || tb[1] == 0 {
        return None;
    }
    let ticks = at(16).saturating_add(at(24));
    let ns = (u128::from(ticks) * u128::from(tb[0]) / u128::from(tb[1])).min(u128::from(u64::MAX));
    Some((at(72), ns as u64))
}

#[cfg(not(target_os = "macos"))]
pub fn kern_proc_all() -> Option<Vec<u8>> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn kern_proc_all_raw() -> Option<Vec<u8>> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn kern_proc_pid_raw(_pid: i32) -> Option<Vec<u8>> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn procargs2_raw(_pid: i32) -> Option<Vec<u8>> {
    None
}

#[cfg(not(target_os = "macos"))]
pub fn pid_usage_raw(_pid: i32) -> Option<(u64, u64)> {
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
    let rc = unsafe { proc_pid_rusage(getpid(), RUSAGE_INFO_V4, buf.as_mut_ptr().cast()) };
    (rc == 0).then(|| (buf[2 + 7], buf[2 + 28]))
}

#[cfg(not(target_os = "macos"))]
pub fn footprint_bytes() -> Option<(u64, u64)> {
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

/// The ids of every process the caller may list (`proc_listpids`, all). `None` when it cannot be read, and always on
/// another system.
#[cfg(target_os = "macos")]
pub fn proc_pids() -> Option<Vec<i32>> {
    // SAFETY: a null buffer asks only for the size in bytes.
    let need = unsafe { proc_listpids(1, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return None;
    }
    let mut buf = vec![0i32; need as usize / 4 + 64];
    // SAFETY: `buf` is live and the size given is its size in bytes.
    let got = unsafe { proc_listpids(1, 0, buf.as_mut_ptr().cast(), (buf.len() * 4) as i32) };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize / 4);
    buf.retain(|p| *p > 0);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_pids() -> Option<Vec<i32>> {
    None
}

/// One `proc_pidinfo` answer (`flavor`, `arg`) for `pid`, as the bytes the kernel filled: `size` is the buffer size
/// to give, and a flavor that lists (file descriptors) gets `size` 0 first to learn the size. `None` when the process
/// cannot be read (it ended, or belongs to another user), and always on another system.
#[cfg(target_os = "macos")]
pub fn proc_info(pid: i32, flavor: i32, arg: u64, size: usize) -> Option<Vec<u8>> {
    let size = if size == 0 {
        // SAFETY: a null buffer asks only for the size in bytes.
        let need = unsafe { proc_pidinfo(pid, flavor, arg, std::ptr::null_mut(), 0) };
        if need <= 0 {
            return None;
        }
        need as usize + 8 * 16
    } else {
        size
    };
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` is live and the size given is its length.
    let got = unsafe { proc_pidinfo(pid, flavor, arg, buf.as_mut_ptr().cast(), size as i32) };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_info(_pid: i32, _flavor: i32, _arg: u64, _size: usize) -> Option<Vec<u8>> {
    None
}

/// The vnode path information of one open file (`proc_pidfdinfo`, flavor 2) as the bytes the kernel filled.
#[cfg(target_os = "macos")]
pub fn proc_fd_path_info(pid: i32, fd: i32, size: usize) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; size];
    // SAFETY: `buf` is live and the size given is its length.
    let got = unsafe { proc_pidfdinfo(pid, fd, 2, buf.as_mut_ptr().cast(), size as i32) };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_fd_path_info(_pid: i32, _fd: i32, _size: usize) -> Option<Vec<u8>> {
    None
}
