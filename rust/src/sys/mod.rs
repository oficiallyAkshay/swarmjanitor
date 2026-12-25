//! Shared measuring helpers for the trial programs: CPU and memory read from the kernel.

#[cfg(target_os = "macos")]
pub mod fsevents;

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
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    fn getpid() -> i32;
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
    use crate::events::{Dirty, Queue};
    use std::ffi::{c_char, c_void, CStr, CString};
    use std::sync::{Mutex, OnceLock};

    static QUEUE: Mutex<Option<Queue>> = Mutex::new(None);
    static STARTED: OnceLock<bool> = OnceLock::new();

    #[repr(C)]
    struct StreamContext {
        version: isize,
        info: *mut c_void,
        retain: *const c_void,
        release: *const c_void,
        copy_description: *const c_void,
    }

    type Callback =
        extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFTypeArrayCallBacks: u8;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            s: *const c_char,
            enc: u32,
        ) -> *const c_void;
        fn CFArrayCreate(
            alloc: *const c_void,
            vals: *const *const c_void,
            n: isize,
            cb: *const u8,
        ) -> *const c_void;
    }

    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn FSEventStreamCreate(
            alloc: *const c_void,
            cb: Callback,
            ctx: *mut StreamContext,
            paths: *const c_void,
            since: u64,
            latency: f64,
            flags: u32,
        ) -> *mut c_void;
        fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *const c_void);
        fn FSEventStreamStart(stream: *mut c_void) -> u8;
    }

    extern "C" {
        fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *const c_void;
    }

    const UTF8: u32 = 0x0800_0100;
    const NO_DEFER: u32 = 0x02;
    const SINCE_NOW: u64 = u64::MAX;
    const LATENCY_SECONDS: f64 = 1.0;

    extern "C" fn on_events(
        _s: *const c_void,
        _info: *mut c_void,
        n: usize,
        paths: *mut c_void,
        flags: *const u32,
        _ids: *const u64,
    ) {
        // SAFETY: without the CFTypes flag the stream hands over `n` NUL-ended C strings and `n` flags.
        let (paths, flags) = unsafe {
            (
                std::slice::from_raw_parts(paths as *const *const c_char, n),
                std::slice::from_raw_parts(flags, n),
            )
        };
        if let Ok(mut q) = QUEUE.lock() {
            let q = q.get_or_insert_with(Queue::default);
            for (p, f) in paths.iter().zip(flags) {
                // SAFETY: each path is a live NUL-ended string for the length of this call.
                let text = unsafe { CStr::from_ptr(*p) }.to_string_lossy();
                q.push(&text, *f);
            }
        }
    }

    pub fn take() -> Dirty {
        QUEUE
            .lock()
            .ok()
            .and_then(|mut q| q.as_mut().map(Queue::take))
            .unwrap_or_default()
    }

    pub fn start(roots: &[String]) -> bool {
        *STARTED.get_or_init(|| {
            let cs: Vec<CString> = roots
                .iter()
                .filter_map(|r| CString::new(r.as_str()).ok())
                .collect();
            if cs.is_empty() {
                return false;
            }
            // SAFETY: plain CoreFoundation and FSEvents calls; the strings, the array, the queue and the stream
            // live for the whole process, and the stream copies the context.
            unsafe {
                let strs: Vec<*const c_void> = cs
                    .iter()
                    .map(|c| CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8))
                    .collect();
                let arr = CFArrayCreate(
                    std::ptr::null(),
                    strs.as_ptr(),
                    strs.len() as isize,
                    &kCFTypeArrayCallBacks,
                );
                let mut ctx = StreamContext {
                    version: 0,
                    info: std::ptr::null_mut(),
                    retain: std::ptr::null(),
                    release: std::ptr::null(),
                    copy_description: std::ptr::null(),
                };
                let stream = FSEventStreamCreate(
                    std::ptr::null(),
                    on_events,
                    &mut ctx,
                    arr,
                    SINCE_NOW,
                    LATENCY_SECONDS,
                    NO_DEFER,
                );
                if stream.is_null() {
                    return false;
                }
                let queue =
                    dispatch_queue_create(c"swarmjanitor.events".as_ptr(), std::ptr::null());
                FSEventStreamSetDispatchQueue(stream, queue);
                FSEventStreamStart(stream) != 0
            }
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
