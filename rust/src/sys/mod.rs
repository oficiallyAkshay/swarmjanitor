//! Shared measuring helpers for the trial programs: CPU and memory read from the kernel.

#[cfg(target_os = "macos")]
pub mod fsevents;
pub mod mmap;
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
    cpu_ticks, for_each_socket, pid_args, pid_cpu_footprint, pid_path, pressure_level, proc_table,
};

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
    fn sysctl(
        name: *mut i32,
        namelen: u32,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut usize,
        newp: *mut std::ffi::c_void,
        newlen: usize,
    ) -> i32;
    fn sysctlbyname(
        name: *const std::ffi::c_char,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut usize,
        newp: *const std::ffi::c_void,
        newlen: usize,
    ) -> i32;
    fn getuid() -> u32;
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut std::ffi::c_void) -> i32;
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

/// What `for_each_process` hands over: pid, parent, owner, short name, start seconds and microseconds.
pub type ProcessSink<'a> = dyn FnMut(i32, i32, u32, &[u8], i64, i32) + 'a;

/// One process as `proc_pidinfo` (`PROC_PIDTBSDINFO`) gives it: the 136-byte `proc_bsdinfo` (`sys/proc_info.h`).
#[cfg(target_os = "macos")]
const BSDINFO_SIZE: usize = 136;

/// Calls `f` with the pid, parent, owner, short name and start time (seconds, microseconds) of every process, read one
/// at a time with `proc_listpids` and `proc_pidinfo`: no table of every process is held, only the pid list (4 bytes
/// each). `false` when the pid list cannot be read, and always on another system.
#[cfg(target_os = "macos")]
pub fn for_each_process(f: &mut ProcessSink) -> bool {
    const PROC_ALL_PIDS: u32 = 1;
    const PROC_PIDTBSDINFO: i32 = 3;
    // SAFETY: a null buffer with size 0 asks only for the size of the answer.
    let need = unsafe { proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return false;
    }
    let mut pids = vec![0i32; need as usize / 4 + 64]; // processes may start between the two calls
                                                       // SAFETY: `pids` holds the `size` bytes given; the kernel writes at most that many and returns what it wrote.
    let got = unsafe {
        proc_listpids(
            PROC_ALL_PIDS,
            0,
            pids.as_mut_ptr().cast(),
            (pids.len() * 4) as i32,
        )
    };
    if got <= 0 {
        return false;
    }
    let mut info = [0u8; BSDINFO_SIZE];
    for &pid in &pids[..got as usize / 4] {
        if pid <= 0 {
            continue;
        }
        // SAFETY: `info` is `BSDINFO_SIZE` writable bytes, the size given.
        let n = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDTBSDINFO,
                0,
                info.as_mut_ptr().cast(),
                BSDINFO_SIZE as i32,
            )
        };
        if n != BSDINFO_SIZE as i32 {
            continue; // it ended since the list, or cannot be read
        }
        let u32_at =
            |at: usize| u32::from_ne_bytes([info[at], info[at + 1], info[at + 2], info[at + 3]]);
        let u64_at = |at: usize| u64::from_ne_bytes(info[at..at + 8].try_into().unwrap_or([0; 8]));
        // `pbi_comm` keeps 15 characters and `pbi_name` up to 31; the table's short name has 16, so cut that one.
        let name = &info[64..80];
        let comm = if name[0] == 0 { &info[48..64] } else { name };
        let comm = &comm[..comm.iter().position(|&c| c == 0).unwrap_or(comm.len())];
        f(
            u32_at(12) as i32,
            u32_at(16) as i32,
            u32_at(20),
            comm,
            u64_at(120) as i64,
            u64_at(128) as i32,
        );
    }
    true
}

#[cfg(not(target_os = "macos"))]
pub fn for_each_process(_f: &mut ProcessSink) -> bool {
    false
}

/// How many processes there are, from the pid list alone (4 bytes each): no table of every process is read, which
/// kept the idle engine's peak over the pid list's size by the whole table. `None` when the list cannot be read, and
/// always on another system.
#[cfg(target_os = "macos")]
pub fn process_count() -> Option<usize> {
    const PROC_ALL_PIDS: u32 = 1;
    // SAFETY: a null buffer with size 0 asks only for the size of the answer.
    let need = unsafe { proc_listpids(PROC_ALL_PIDS, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return None;
    }
    let mut pids = vec![0i32; need as usize / 4 + 64]; // processes may start between the two calls
                                                       // SAFETY: `pids` holds the `size` bytes given; the kernel writes at most that many and returns what it wrote.
    let got = unsafe {
        proc_listpids(
            PROC_ALL_PIDS,
            0,
            pids.as_mut_ptr().cast(),
            (pids.len() * 4) as i32,
        )
    };
    (got > 0).then(|| pids[..got as usize / 4].iter().filter(|&&p| p > 0).count())
}

#[cfg(not(target_os = "macos"))]
pub fn process_count() -> Option<usize> {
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

/// `kern.argmax`: the most bytes the kernel keeps of one process's arguments and environment (the size of the buffer
/// `proc_args` needs). 262,144 when it cannot be read.
#[cfg(target_os = "macos")]
pub fn arg_max() -> usize {
    let mut v: i32 = 0;
    let mut n = std::mem::size_of::<i32>();
    // SAFETY: `v` holds the 4 bytes the call writes, and the name is a NUL-ended string.
    let rc = unsafe {
        sysctlbyname(
            c"kern.argmax".as_ptr(),
            (&mut v as *mut i32).cast(),
            &mut n,
            std::ptr::null(),
            0,
        )
    };
    if rc == 0 && v > 0 {
        v as usize
    } else {
        262_144
    }
}

#[cfg(not(target_os = "macos"))]
pub fn arg_max() -> usize {
    262_144
}

/// The raw `KERN_PROCARGS2` answer of one process written into `buf`: its length, or `None` when it cannot be read
/// (another owner's process, or one that has ended), and always on another system.
#[cfg(target_os = "macos")]
pub fn proc_args(pid: i32, buf: &mut [u8]) -> Option<usize> {
    let mut mib = [1, 49, pid]; // CTL_KERN, KERN_PROCARGS2, pid
    let mut len = buf.len();
    // SAFETY: `buf` holds `len` writable bytes, the most the call writes; `mib` has three entries.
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
    (rc == 0).then_some(len)
}

#[cfg(not(target_os = "macos"))]
pub fn proc_args(_pid: i32, _buf: &mut [u8]) -> Option<usize> {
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
