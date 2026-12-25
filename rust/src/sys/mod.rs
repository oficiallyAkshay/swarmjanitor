//! Shared measuring helpers for the trial programs: CPU and memory read from the kernel.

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

#[cfg(target_os = "macos")]
extern "C" {
    fn proc_pidinfo(pid: i32, flavor: i32, arg: u64, buffer: *mut std::ffi::c_void, size: i32) -> i32;
    fn proc_pidfdinfo(pid: i32, fd: i32, flavor: i32, buffer: *mut std::ffi::c_void, size: i32) -> i32;
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u64) -> i32;
    fn getpid() -> i32;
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
    let got = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, buf.as_mut_ptr().cast(), buf.len() as i32) };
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
    let got = unsafe { proc_pidfdinfo(pid, fd, PROC_PIDFDSOCKETINFO, buf.as_mut_ptr().cast(), buf.len() as i32) };
    if got <= 0 {
        return None;
    }
    buf.truncate(got as usize);
    Some(buf)
}

/// The raw arguments block of a process (`sysctl kern.procargs2`).
#[cfg(target_os = "macos")]
pub fn procargs(pid: i32) -> Option<Vec<u8>> {
    let mib = [1i32, 49, pid]; // CTL_KERN, KERN_PROCARGS2, pid
    let mut len: usize = 0;
    // SAFETY: `mib` has 3 entries as passed; a null buffer asks only for the size.
    let rc = unsafe { sysctl(mib.as_ptr(), 3, std::ptr::null_mut(), &mut len, std::ptr::null_mut(), 0) };
    if rc != 0 || len == 0 {
        return None;
    }
    let mut buf = vec![0u8; len];
    // SAFETY: `buf` is live with `len` bytes, and `len` is its size.
    let rc = unsafe { sysctl(mib.as_ptr(), 3, buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
    if rc != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

#[cfg(target_os = "macos")]
extern "C" {
    fn sysctl(
        name: *const i32,
        namelen: u32,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut usize,
        newp: *mut std::ffi::c_void,
        newlen: usize,
    ) -> i32;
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
