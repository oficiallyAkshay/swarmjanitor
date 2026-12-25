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
