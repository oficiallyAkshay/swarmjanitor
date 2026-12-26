//! Shared measuring helpers for the trial programs: CPU and memory read from the kernel.

#[cfg(target_os = "macos")]
pub mod fsevents;
pub mod mmap;
#[cfg(target_os = "macos")]
pub mod procfiles;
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

// ── readings: memory pressure, CPU ticks and processes, read from the kernel with no program started ──

#[cfg(target_os = "macos")]
mod mac;
#[cfg(target_os = "macos")]
pub use mac::{
    boot_ms, cpu_ticks, for_each_socket, pid_args, pid_cpu_footprint, pid_path, pressure_level,
    proc_table,
};

/// When the machine started, in ms since the epoch, or `None`.
#[cfg(not(target_os = "macos"))]
pub fn boot_ms() -> Option<i64> {
    None
}

/// The kernel's memory pressure level (1 normal, 2 warn, 4 critical), or `None` when it cannot be read.
#[cfg(not(target_os = "macos"))]
pub fn pressure_level() -> Option<i32> {
    None
}

/// `(idle, total)` CPU ticks of the whole machine, or `None`.
#[cfg(not(target_os = "macos"))]
pub fn cpu_ticks() -> Option<(u64, u64)> {
    None
}

/// The raw process table, one entry for each process of every owner.
#[cfg(not(target_os = "macos"))]
pub fn proc_table() -> Option<Vec<u8>> {
    None
}

/// `(cpu_ms, footprint_kb)` of one process, or `None` (the process is another user's or gone).
#[cfg(not(target_os = "macos"))]
pub fn pid_cpu_footprint(_pid: i32) -> Option<(u64, u64)> {
    None
}

/// The program path of one process, or `None`.
#[cfg(not(target_os = "macos"))]
pub fn pid_path(_pid: i32) -> Option<String> {
    None
}

/// Calls `each` with the raw socket record of every socket one process holds open; none off the Mac.
#[cfg(not(target_os = "macos"))]
pub fn for_each_socket(_pid: i32, _each: &mut dyn FnMut(&[u8])) {}

/// The raw arguments and environment of one process; none off the Mac.
#[cfg(not(target_os = "macos"))]
pub fn pid_args(_pid: i32) -> Option<Vec<u8>> {
    None
}

/// The names of the folders directly under `path`, read with `getattrlistbulk` on a Mac (many entries for each call,
/// 8 KB buffer, no per-entry stat) and with `read_dir` on any other system. A link is no folder. `None` when the
/// folder cannot be opened.
pub fn list_subfolders(path: &std::path::Path) -> Option<Vec<String>> {
    let names = list_subfolders_packed(path)?;
    Some((0..names.len()).map(|i| names.get(i).to_string()).collect())
}

/// As `list_subfolders`, kept in one packed list (in the order read) so a folder of 30,000 names holds no `String` for
/// each.
pub fn list_subfolders_packed(path: &std::path::Path) -> Option<crate::packed::Packed> {
    #[cfg(target_os = "macos")]
    {
        bulk::list_subfolders(path)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let rd = std::fs::read_dir(path).ok()?;
        let mut out = crate::packed::Packed::default();
        for e in rd.flatten() {
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                if let Some(n) = e.file_name().to_str() {
                    out.push(n);
                }
            }
        }
        Some(out)
    }
}

/// Reads the entries directly under `path` with their file flags, and hands each to `each` as (name bytes, is a
/// folder, flags). A Mac reads many entries for each call with `getattrlistbulk` and no per-entry stat; any other
/// system reads the folder and the file type of each entry (flags 0, as no flag is read there). `flags` false
/// skips the flags (the callback gets 0), which the kernel reads more cheaply. A link is no folder. `false`
/// when the folder cannot be opened, an entry cannot be read, or a record lacks its flags: the caller keeps.
pub fn each_entry(
    path: &std::path::Path,
    flags: bool,
    each: &mut dyn FnMut(&[u8], bool, u32),
) -> bool {
    #[cfg(target_os = "macos")]
    {
        bulk::each_entry(path, flags, each)
    }
    #[cfg(not(target_os = "macos"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let _ = flags;
        let Ok(rd) = std::fs::read_dir(path) else {
            return false;
        };
        for e in rd {
            let Ok(e) = e else {
                return false;
            };
            let Ok(t) = e.file_type() else {
                return false;
            };
            each(e.file_name().as_bytes(), t.is_dir(), 0);
        }
        true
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
    const ATTR_CMN_FLAGS: u32 = 0x4_0000;
    const ATTR_CMN_RETURNED_ATTRS: u32 = 0x8000_0000;
    const VDIR: u32 = 2;
    /// Record start: 4 bytes of length, then the 20 bytes of the returned attribute set.
    const NAME_REF_AT: usize = 24;
    /// After the name reference (8 bytes) comes the object type.
    const OBJTYPE_AT: usize = 32;
    /// The flags follow the object type; the returned set's common bits are at byte 4 of the record.
    const FLAGS_AT: usize = 36;
    const RETURNED_COMMON_AT: usize = 4;

    /// Each entry of the folder with its object type and file flags. `false` on any read error or a record that
    /// does not carry the flags.
    pub fn each_entry(
        path: &std::path::Path,
        flags: bool,
        each: &mut dyn FnMut(&[u8], bool, u32),
    ) -> bool {
        let want = if flags { ATTR_CMN_FLAGS } else { 0 };
        let mut c = path.as_os_str().as_bytes().to_vec();
        c.push(0);
        // SAFETY: `c` is NUL-ended and lives for the call.
        let fd = unsafe { open(c.as_ptr().cast(), O_RDONLY | O_DIRECTORY | O_CLOEXEC) };
        if fd < 0 {
            return false;
        }
        let mut al = AttrList {
            bitmapcount: ATTR_BIT_MAP_COUNT,
            reserved: 0,
            commonattr: ATTR_CMN_RETURNED_ATTRS | ATTR_CMN_NAME | ATTR_CMN_OBJTYPE | want,
            volattr: 0,
            dirattr: 0,
            fileattr: 0,
            forkattr: 0,
        };
        let mut buf = [0u64; 1024]; // 8 KB
        let mut ok = true;
        'read: loop {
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
            if n < 0 {
                ok = false;
                break;
            }
            if n == 0 {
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
                let rec_end = p + len;
                let name_at = p + NAME_REF_AT + rd(NAME_REF_AT) as i32 as usize;
                if len < OBJTYPE_AT + 4 + if flags { 4 } else { 0 }
                    || rec_end > bytes.len()
                    || rd(RETURNED_COMMON_AT) & want != want
                    || name_at >= rec_end
                {
                    ok = false;
                    break 'read;
                }
                let end = bytes[name_at..rec_end]
                    .iter()
                    .position(|&b| b == 0)
                    .map_or(rec_end, |z| name_at + z);
                each(
                    &bytes[name_at..end],
                    rd(OBJTYPE_AT) == VDIR,
                    if flags { rd(FLAGS_AT) } else { 0 },
                );
                p += len;
            }
        }
        // SAFETY: `fd` was opened above and is closed once.
        unsafe { close(fd) };
        ok
    }

    pub fn list_subfolders(path: &std::path::Path) -> Option<crate::packed::Packed> {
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
        let mut out = crate::packed::Packed::default();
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
                        out.push(&String::from_utf8_lossy(&bytes[name_at..end]));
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
    fn sysctl(
        name: *mut i32,
        namelen: u32,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut usize,
        newp: *mut std::ffi::c_void,
        newlen: usize,
    ) -> i32;
    fn getuid() -> u32;
    fn getppid() -> i32;
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut std::ffi::c_void) -> i32;
    fn getpid() -> i32;
    fn proc_listpids(kind: u32, info: u32, buffer: *mut std::ffi::c_void, size: i32) -> i32;
}

#[cfg(target_os = "macos")]
const PROC_PIDLISTFDS: i32 = 1;
#[cfg(target_os = "macos")]
const PROC_PIDFDSOCKETINFO: i32 = 3;

/// The raw descriptor list of a process (`proc_pidinfo`, `PROC_PIDLISTFDS`). `None` when the kernel refuses.
#[cfg(target_os = "macos")]
pub fn fd_list(pid: i32) -> Option<Vec<u8>> {
    // SAFETY: a null buffer asks only for the byte count; no memory is written.
    let need = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return None;
    }
    let mut buf = vec![0u8; need as usize + 64 * 8];
    // SAFETY: `buf` is live and its length in bytes is passed as the size.
    let got = unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDLISTFDS,
            0,
            buf.as_mut_ptr().cast(),
            buf.len() as i32,
        )
    };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

/// The raw `socket_fdinfo` of one descriptor (`proc_pidfdinfo`, `PROC_PIDFDSOCKETINFO`).
#[cfg(target_os = "macos")]
pub fn socket_fdinfo(pid: i32, fd: i32) -> Option<Vec<u8>> {
    let mut buf = vec![0u8; 1024];
    // SAFETY: `buf` is live and its length in bytes is passed as the size.
    let got = unsafe {
        proc_pidfdinfo(
            pid,
            fd,
            PROC_PIDFDSOCKETINFO,
            buf.as_mut_ptr().cast(),
            buf.len() as i32,
        )
    };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

/// The raw arguments block of a process (`sysctl kern.procargs2`).
#[cfg(target_os = "macos")]
pub fn procargs(pid: i32) -> Option<Vec<u8>> {
    let mut mib = [1i32, 49, pid]; // CTL_KERN, KERN_PROCARGS2, pid
    let mut len: usize = 0;
    // SAFETY: `mib` has 3 entries as passed; a null buffer asks only for the size.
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
    if rc != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    // SAFETY: `buf` is live with `len` bytes, and `len` is its size.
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
    if rc != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn fd_list(_pid: i32) -> Option<Vec<u8>> {
    None
}
#[cfg(not(target_os = "macos"))]
pub fn socket_fdinfo(_pid: i32, _fd: i32) -> Option<Vec<u8>> {
    None
}
#[cfg(not(target_os = "macos"))]
pub fn procargs(_pid: i32) -> Option<Vec<u8>> {
    None
}

/// The raw `KERN_PROCARGS2` answer for `pid` (argument count, executable path, then the arguments and the
/// environment), as the kernel filled it. `None` when the process cannot be read (it ended, or belongs to another
/// user), and always on another system.
#[cfg(target_os = "macos")]
pub fn kern_procargs(pid: i32) -> Option<Vec<u8>> {
    let mut mib = [1, 49, pid]; // CTL_KERN, KERN_PROCARGS2, pid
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
    if rc != 0 || len == 0 {
        return None;
    }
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
    if rc != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

#[cfg(not(target_os = "macos"))]
pub fn kern_procargs(_pid: i32) -> Option<Vec<u8>> {
    None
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

/// The process id of the parent of this process (0 on another system).
#[cfg(target_os = "macos")]
pub fn parent_pid() -> i64 {
    // SAFETY: `getppid` takes no argument, reads no memory and cannot fail.
    i64::from(unsafe { getppid() })
}

#[cfg(not(target_os = "macos"))]
pub fn parent_pid() -> i64 {
    0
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
    stream::take(0)
}

/// What the stream over the transcript history has named since the last call; empty on a system with no stream.
pub fn take_history_dirty() -> crate::events::Dirty {
    stream::take(1)
}

/// Starts a second event stream over the transcript history folder, with its own queue. As `start_events`.
pub fn start_history_events(dir: &str) -> bool {
    stream::start(1, &[dir.to_string()], &[])
}

/// Starts the file event stream (FSEvents, folder level, one second of coalescing) over `roots`. The system runs the
/// callback on its own dispatch queue; this process adds no thread. False when it cannot start, and always on
/// another system. Started once; a second call does nothing and gives true.
pub fn start_events(roots: &[String]) -> bool {
    stream::start(0, roots, &[])
}

/// As `start_events`, and the streams of `file_roots` (each also one of `roots`) name every transcript file written,
/// made or removed (`Dirty::files`), so a reader of those files size-checks only the ones named.
pub fn start_events_with_files(roots: &[String], file_roots: &[String]) -> bool {
    stream::start(0, roots, file_roots)
}

#[cfg(target_os = "macos")]
mod stream {
    use super::fsevents::{Stream, SINCE_NOW};
    use crate::events::{Dirty, Queue};
    use std::sync::{Mutex, OnceLock};

    /// Queue 0 is the walk roots', queue 1 the transcript history's.
    static QUEUES: [Mutex<Option<Queue>>; 2] = [Mutex::new(None), Mutex::new(None)];
    static STARTED: [OnceLock<bool>; 2] = [OnceLock::new(), OnceLock::new()];
    /// The running streams, one for each root; they live for the whole process.
    static STREAMS: Mutex<Vec<Stream>> = Mutex::new(Vec::new());

    const LATENCY_SECONDS: f64 = 1.0;

    pub fn take(which: usize) -> Dirty {
        QUEUES[which]
            .lock()
            .ok()
            .and_then(|mut q| q.as_mut().map(Queue::take))
            .unwrap_or_default()
    }

    pub fn start(which: usize, roots: &[String], file_roots: &[String]) -> bool {
        *STARTED[which].get_or_init(|| {
            let streams: Vec<Stream> = roots
                .iter()
                .filter_map(|r| {
                    Stream::start(
                        r,
                        SINCE_NOW,
                        LATENCY_SECONDS,
                        file_roots.contains(r),
                        Box::new(move |events| {
                            if let Ok(mut q) = QUEUES[which].lock() {
                                let q = q.get_or_insert_with(Queue::from_env);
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
    pub fn take(_which: usize) -> crate::events::Dirty {
        crate::events::Dirty::default()
    }
    pub fn start(_which: usize, _roots: &[String], _file_roots: &[String]) -> bool {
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

#[cfg(all(test, target_os = "macos"))]
mod tests {
    #[test]
    fn the_boot_time_is_in_the_past_and_not_after_the_first_process_started() {
        let boot = super::boot_ms().expect("kern.boottime");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        assert!(
            boot > 946_684_800_000 && boot < now,
            "boot {boot} now {now}"
        );
        let table = super::kern_proc_all().expect("process list");
        let first = table
            .as_chunks::<648>()
            .0
            .iter()
            .filter(|e| u32::from_ne_bytes([e[40], e[41], e[42], e[43]]) == 1)
            .map(|e| i64::from_ne_bytes(e[0..8].try_into().unwrap()) * 1000)
            .next()
            .expect("pid 1");
        // Some macOS builds report a placeholder start (the year 1976) for pid 1: only a real start is compared.
        if first > 946_684_800_000 {
            assert!(boot / 1000 <= first / 1000 + 1, "boot {boot} pid 1 {first}");
        }
    }
}
