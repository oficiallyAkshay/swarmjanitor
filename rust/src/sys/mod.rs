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
    fn sysctl(
        name: *mut i32,
        namelen: u32,
        oldp: *mut std::ffi::c_void,
        oldlenp: *mut usize,
        newp: *mut std::ffi::c_void,
        newlen: usize,
    ) -> i32;
    fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut u8) -> i32;
    fn mach_timebase_info(info: *mut [u32; 2]) -> i32;
    fn getpid() -> i32;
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

/// The raw `kinfo_proc` table of every process of every owner (`sysctl kern.proc.all`), 648 bytes each.
#[cfg(target_os = "macos")]
pub fn kern_proc_all_raw() -> Option<Vec<u8>> {
    sysctl_bytes(&mut [1, 14, 0], 0)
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
