//! The macOS readers: each one small system call, with its `// SAFETY:` note, returning a safe type. No program is
//! started: `sysctl`, `host_statistics` and libproc answer from the kernel.

use std::ffi::CString;
use std::os::raw::{c_char, c_int, c_void};

extern "C" {
    fn sysctlbyname(
        name: *const c_char,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *const c_void,
        newlen: usize,
    ) -> c_int;
    fn sysctl(
        name: *mut c_int,
        namelen: u32,
        oldp: *mut c_void,
        oldlenp: *mut usize,
        newp: *mut c_void,
        newlen: usize,
    ) -> c_int;
    fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    fn proc_pidpath(pid: c_int, buffer: *mut c_void, size: u32) -> c_int;
    fn proc_pidinfo(pid: c_int, flavor: c_int, arg: u64, buffer: *mut c_void, size: c_int)
        -> c_int;
    fn proc_pidfdinfo(
        pid: c_int,
        fd: c_int,
        flavor: c_int,
        buffer: *mut c_void,
        size: c_int,
    ) -> c_int;
    fn mach_host_self() -> u32;
    fn host_statistics(host: u32, flavor: c_int, info: *mut c_int, count: *mut u32) -> c_int;
    fn mach_timebase_info(info: *mut Timebase) -> c_int;
}

#[repr(C)]
#[derive(Default)]
struct Timebase {
    numer: u32,
    denom: u32,
}

const CTL_KERN: c_int = 1;
const KERN_PROC: c_int = 14;
const KERN_PROC_ALL: c_int = 0;
const KERN_PROCARGS2: c_int = 49;
const RUSAGE_INFO_V4: c_int = 4;
const HOST_CPU_LOAD_INFO: c_int = 3;
const HOST_CPU_LOAD_INFO_COUNT: u32 = 4;
const PROC_PIDPATHINFO_MAXSIZE: usize = 4096;
const PROC_PIDLISTFDS: c_int = 1;
const PROC_PIDFDSOCKETINFO: c_int = 3;
const PROX_FDTYPE_SOCKET: u32 = 2;
/// `struct proc_fdinfo`: a descriptor number and its type, 8 bytes.
const PROC_FDINFO_SIZE: usize = 8;
/// `struct socket_fdinfo` is 792 bytes (`proc_fileinfo` 24, `socket_info` 768).
const SOCKET_FDINFO_MAX: usize = 1024;

/// The kernel's memory pressure level: 1 normal, 2 warn, 4 critical.
pub fn pressure_level() -> Option<i32> {
    let name = CString::new("kern.memorystatus_vm_pressure_level").ok()?;
    let mut level: c_int = 0;
    let mut len = std::mem::size_of::<c_int>();
    // SAFETY: `name` is a NUL-terminated string; `level` and `len` are valid for `len` bytes; no new value is set.
    let rc = unsafe {
        sysctlbyname(
            name.as_ptr(),
            (&mut level as *mut c_int).cast(),
            &mut len,
            std::ptr::null(),
            0,
        )
    };
    (rc == 0 && len == std::mem::size_of::<c_int>()).then_some(level)
}

/// `(idle, total)` CPU ticks of the whole machine: the counters `os.cpus()` sums in Node.
pub fn cpu_ticks() -> Option<(u64, u64)> {
    let mut ticks = [0 as c_int; HOST_CPU_LOAD_INFO_COUNT as usize];
    let mut count = HOST_CPU_LOAD_INFO_COUNT;
    // SAFETY: `ticks` holds the four integers `HOST_CPU_LOAD_INFO` writes and `count` says so; the host port is the
    // caller's own and needs no release.
    let rc = unsafe {
        host_statistics(
            mach_host_self(),
            HOST_CPU_LOAD_INFO,
            ticks.as_mut_ptr(),
            &mut count,
        )
    };
    if rc != 0 {
        return None;
    }
    // Order of the kernel: user, system, idle, nice. The counters wrap as unsigned 32-bit numbers.
    let t: Vec<u64> = ticks.iter().map(|&x| u64::from(x as u32)).collect();
    Some((t[2], t.iter().sum()))
}

/// The raw process table: `struct kinfo_proc` of every process of every owner, back to back.
pub fn proc_table() -> Option<Vec<u8>> {
    let mut mib = [CTL_KERN, KERN_PROC, KERN_PROC_ALL];
    for _ in 0..4 {
        let mut len = 0usize;
        // SAFETY: a size query: no buffer is given and `len` is valid for writing.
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
        // Room for processes that start between the two calls.
        let mut buf = vec![0u8; len + len / 4 + 4096];
        let mut have = buf.len();
        // SAFETY: `buf` is valid for `have` bytes and the call writes at most that many.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut have,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            buf.truncate(have);
            return Some(buf);
        }
    }
    None
}

/// `(cpu_ms, footprint_kb)` of one process: CPU time so far (user plus system) and the physical footprint.
pub fn pid_cpu_footprint(pid: i32) -> Option<(u64, u64)> {
    // `struct rusage_info_v4` is 464 bytes; the fields read are at 16 (user time), 24 (system time) and 72 (footprint).
    let mut buf = [0u64; 128];
    // SAFETY: `buf` is 1,024 bytes, more than `rusage_info_v4` (464 bytes), and the call writes no more.
    let rc = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V4, buf.as_mut_ptr().cast()) };
    if rc != 0 {
        return None;
    }
    let mut base = Timebase::default();
    // SAFETY: `base` is a valid `mach_timebase_info_data_t`.
    unsafe { mach_timebase_info(&mut base) };
    let (numer, denom) = (u64::from(base.numer.max(1)), u64::from(base.denom.max(1)));
    let ticks = buf[2].saturating_add(buf[3]);
    let cpu_ms = (u128::from(ticks) * u128::from(numer) / u128::from(denom) / 1_000_000) as u64;
    Some((cpu_ms, buf[9] / 1024))
}

/// The program path of one process (not its arguments).
pub fn pid_path(pid: i32) -> Option<String> {
    // On the stack, and the string is copied out at its own length: a list of 700 paths holds the paths, not 700 buffers.
    let mut buf = [0u8; PROC_PIDPATHINFO_MAXSIZE];
    // SAFETY: `buf` is valid for the size given.
    let n = unsafe { proc_pidpath(pid, buf.as_mut_ptr().cast(), buf.len() as u32) };
    if n <= 0 {
        return None;
    }
    std::str::from_utf8(&buf[..n as usize])
        .ok()
        .map(str::to_owned)
}

/// Calls `each` with the raw `struct socket_fdinfo` of every socket this process holds open. A process of another
/// owner, or one that has gone, gives none (the kernel refuses it), as `lsof` shows an ordinary user only their own.
pub fn for_each_socket(pid: i32, each: &mut dyn FnMut(&[u8])) {
    // SAFETY: a size query: a null buffer of size 0 asks how many bytes the list needs.
    let need = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return;
    }
    // Room for descriptors opened between the two calls.
    let mut fds = vec![0u8; need as usize + 16 * PROC_FDINFO_SIZE];
    // SAFETY: `fds` is valid for the size given and the call writes at most that many bytes.
    let got = unsafe {
        proc_pidinfo(
            pid,
            PROC_PIDLISTFDS,
            0,
            fds.as_mut_ptr().cast(),
            fds.len() as c_int,
        )
    };
    if got <= 0 {
        return;
    }
    let mut info = [0u64; SOCKET_FDINFO_MAX / 8];
    for entry in fds[..got as usize].as_chunks::<PROC_FDINFO_SIZE>().0 {
        let fd = i32::from_ne_bytes([entry[0], entry[1], entry[2], entry[3]]);
        let kind = u32::from_ne_bytes([entry[4], entry[5], entry[6], entry[7]]);
        if kind != PROX_FDTYPE_SOCKET {
            continue;
        }
        // SAFETY: `info` is 1,024 bytes, more than `socket_fdinfo` (792 bytes), and the call writes no more than the size given.
        let n = unsafe {
            proc_pidfdinfo(
                pid,
                fd,
                PROC_PIDFDSOCKETINFO,
                info.as_mut_ptr().cast(),
                SOCKET_FDINFO_MAX as c_int,
            )
        };
        if n > 0 {
            // SAFETY: `info` holds `n` initialised bytes and a `u64` array may be viewed as bytes.
            let bytes =
                unsafe { std::slice::from_raw_parts(info.as_ptr().cast::<u8>(), n as usize) };
            each(bytes);
        }
    }
}

/// The raw `KERN_PROCARGS2` answer of one process: the argument count, the program path, the arguments, then the
/// environment, each text ended by a zero byte. Only a process of the caller's own owner can be read.
pub fn pid_args(pid: i32) -> Option<Vec<u8>> {
    let mut mib = [CTL_KERN, KERN_PROCARGS2, pid];
    let mut len = 0usize;
    // SAFETY: a size query: no buffer is given and `len` is valid for writing.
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
    let mut buf = vec![0u8; len + len / 4 + 1024];
    let mut have = buf.len();
    // SAFETY: `buf` is valid for `have` bytes and the call writes at most that many.
    let rc = unsafe {
        sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &mut have,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    buf.truncate(have);
    Some(buf)
}

/// When the Mac last started, in ms since the epoch (`kern.boottime`, a `timeval` of seconds and microseconds). `None`
/// when it cannot be read, and always on another system.
pub fn boot_ms() -> Option<i64> {
    let mut tv = [0i64; 2]; // tv_sec, then tv_usec in the low 32 bits
    let mut len = std::mem::size_of_val(&tv);
    // SAFETY: the name is a NUL-ended literal; `tv` is 16 live bytes, the size of a `timeval`, and `len` says so.
    let rc = unsafe {
        sysctlbyname(
            c"kern.boottime".as_ptr(),
            tv.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (rc == 0 && len == 16 && tv[0] > 0).then(|| tv[0] * 1000 + (tv[1] as i32 as i64) / 1000)
}

