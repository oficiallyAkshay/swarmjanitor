//! Measures one process pass on a Mac: `pass400 <count> <passes>` reads the process list, then for the first `count`
//! processes reads the owner, the footprint and the CPU time, asks the judge for a verdict and logs one line for each
//! pass. It prints the CPU time of each pass and, at the end, the footprint and the peak footprint of its own process.
//! Trial program: it reads only (it is not the engine). Read the peak from outside as well, with `/usr/bin/time -l`.

#[cfg(target_os = "macos")]
use swarmjanitor::cpu_ms;
#[cfg(target_os = "macos")]
use swarmjanitor::judge::judge;
#[cfg(target_os = "macos")]
use swarmjanitor::log::{Log, Value};
use swarmjanitor::types::Process;
#[cfg(target_os = "macos")]
use swarmjanitor::types::{Item, OwnerAnswer};

/// Bytes of one `kinfo_proc` on macOS (arm64 and x86_64), and the offsets of the fields read from it.
const KINFO_SIZE: usize = 648;
const OFF_STARTED_SEC: usize = 0;
const OFF_PID: usize = 40;
const OFF_COMM: usize = 243;
const COMM_LEN: usize = 17;
const OFF_PPID: usize = 560;
const OFF_UID: usize = 420;

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_ne_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// One process of the list read by `sysctl` (`KERN_PROC_ALL`): pid, parent, owner, start second and short name.
pub fn parse_kinfo(entry: &[u8]) -> Process {
    let comm = &entry[OFF_COMM..OFF_COMM + COMM_LEN];
    let end = comm.iter().position(|c| *c == 0).unwrap_or(COMM_LEN);
    let sec = i64::from_ne_bytes(
        entry[OFF_STARTED_SEC..OFF_STARTED_SEC + 8]
            .try_into()
            .unwrap(),
    );
    Process {
        pid: u32_at(entry, OFF_PID) as i32,
        ppid: u32_at(entry, OFF_PPID) as i32,
        uid: u32_at(entry, OFF_UID),
        started_ms: sec * 1000,
        command: String::from_utf8_lossy(&comm[..end]).into_owned(),
        ..Process::default()
    }
}

/// Every complete entry of a `sysctl` answer, capped at `limit`.
pub fn parse_list(buf: &[u8], limit: usize) -> Vec<Process> {
    buf.as_chunks::<KINFO_SIZE>()
        .0
        .iter()
        .take(limit)
        .map(|entry| parse_kinfo(entry))
        .collect()
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_void, CStr};

    #[repr(C)]
    struct Timebase {
        numer: u32,
        denom: u32,
    }

    extern "C" {
        fn sysctl(
            name: *mut i32,
            namelen: u32,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> i32;
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut c_void) -> i32;
        fn mach_timebase_info(info: *mut Timebase) -> i32;
        fn getpwuid(uid: u32) -> *const *const c_char;
    }

    const RUSAGE_INFO_V4: i32 = 4;
    // rusage_info_v4 is 296 bytes; the fields below are read by offset.
    const R_USER_TIME: usize = 16;
    const R_SYSTEM_TIME: usize = 24;
    const R_FOOTPRINT: usize = 72;
    const R_LIFETIME_MAX_FOOTPRINT: usize = 240;

    /// The list of every process, as bytes of `kinfo_proc` entries.
    pub fn list(buf: &mut Vec<u8>) -> usize {
        let mut mib = [1, 14, 0, 0]; // CTL_KERN, KERN_PROC, KERN_PROC_ALL
        let mut size = 0usize;
        // SAFETY: the first call only asks for the size; the null buffer is allowed.
        unsafe {
            sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            );
        }
        buf.resize(size + size / 8, 0);
        size = buf.len();
        // SAFETY: `buf` holds `size` writable bytes and the call writes at most that many.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                3,
                buf.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 {
            size
        } else {
            0
        }
    }

    /// Footprint in bytes, CPU time in nanoseconds and lifetime peak footprint in bytes of one pid.
    pub fn rusage(pid: i32, tb: (u64, u64)) -> Option<(u64, u64, u64)> {
        let mut raw = [0u64; 48];
        // SAFETY: the buffer is 384 bytes, larger than the 296 bytes of rusage_info_v4.
        let rc = unsafe { proc_pid_rusage(pid, RUSAGE_INFO_V4, raw.as_mut_ptr().cast()) };
        if rc != 0 {
            return None;
        }
        let at = |off: usize| raw[off / 8];
        let ticks = at(R_USER_TIME) + at(R_SYSTEM_TIME);
        Some((
            at(R_FOOTPRINT),
            ticks * tb.0 / tb.1,
            at(R_LIFETIME_MAX_FOOTPRINT),
        ))
    }

    pub fn timebase() -> (u64, u64) {
        let mut t = Timebase { numer: 0, denom: 0 };
        // SAFETY: `t` is a live struct of the layout the call fills.
        unsafe { mach_timebase_info(&mut t) };
        (u64::from(t.numer.max(1)), u64::from(t.denom.max(1)))
    }

    /// The account name of an owner, or the number when no name is known.
    pub fn owner_name(uid: u32) -> String {
        // SAFETY: `getpwuid` gives null or a record whose first field is the NUL-ended name; it is copied at once.
        unsafe {
            let p = getpwuid(uid);
            if p.is_null() || (*p).is_null() {
                return uid.to_string();
            }
            CStr::from_ptr(*p).to_string_lossy().into_owned()
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    use std::collections::HashMap;
    let args: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let (count, passes) = (
        args.first().copied().unwrap_or(400),
        args.get(1).copied().unwrap_or(1),
    );
    let tb = mac::timebase();
    let mut log = Log::new(std::io::stdout().lock());
    let mut owners: HashMap<u32, String> = HashMap::new();
    let mut buf = Vec::new();
    for pass in 0..passes {
        let c0 = cpu_ms();
        let size = mac::list(&mut buf);
        let mut procs = parse_list(&buf[..size], count);
        let (mut foot, mut kept) = (0u64, 0i64);
        for p in &mut procs {
            if let Some((fp, cpu_ns, _)) = mac::rusage(p.pid, tb) {
                p.footprint_kb = fp / 1024;
                p.cpu_ms = cpu_ns / 1_000_000;
                foot += p.footprint_kb;
            }
            owners
                .entry(p.uid)
                .or_insert_with(|| mac::owner_name(p.uid));
            if judge(&Item::Process(p.clone(), OwnerAnswer::Unknown)).is_keep() {
                kept += 1;
            }
        }
        log.write(&[
            ("engine", Value::Str("rust")),
            ("event", Value::Str("pass")),
            ("pass", Value::Int(pass as i64)),
            ("processes", Value::Int(procs.len() as i64)),
            ("kept", Value::Int(kept)),
            ("footprintKb", Value::Int(foot as i64)),
            ("cpuMs", Value::Int((cpu_ms() - c0) as i64)),
        ]);
    }
    let me = mac::rusage(std::process::id() as i32, tb).unwrap_or((0, 0, 0));
    println!(
        "passes {passes} processes {count} owners {} cpu_ms_total {:.1} footprint_bytes {} peak_footprint_bytes {}",
        owners.len(),
        cpu_ms(),
        me.0,
        me.2
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("pass400 reads the Mac's process list and runs on macOS only");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(pid: u32, ppid: u32, uid: u32, sec: i64, name: &str) -> Vec<u8> {
        let mut e = vec![0u8; KINFO_SIZE];
        e[OFF_STARTED_SEC..OFF_STARTED_SEC + 8].copy_from_slice(&sec.to_ne_bytes());
        e[OFF_PID..OFF_PID + 4].copy_from_slice(&pid.to_ne_bytes());
        e[OFF_PPID..OFF_PPID + 4].copy_from_slice(&ppid.to_ne_bytes());
        e[OFF_UID..OFF_UID + 4].copy_from_slice(&uid.to_ne_bytes());
        e[OFF_COMM..OFF_COMM + name.len()].copy_from_slice(name.as_bytes());
        e
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_live_list_gives_this_process_its_own_parent_owner_and_footprint() {
        extern "C" {
            fn getuid() -> u32;
        }
        let mut buf = Vec::new();
        let size = mac::list(&mut buf);
        let list = parse_list(&buf[..size], usize::MAX);
        let me = list
            .iter()
            .find(|p| p.pid == std::process::id() as i32)
            .expect("this process is in the live list");
        assert_eq!(me.ppid as u32, std::os::unix::process::parent_id());
        // SAFETY: `getuid` takes no argument and reads no memory.
        assert_eq!(me.uid, unsafe { getuid() });
        let (footprint, _, _) =
            mac::rusage(me.pid, mac::timebase()).expect("own usage is readable");
        assert!(
            footprint > 100_000 && footprint < 1_000_000_000,
            "footprint {footprint}"
        );
    }

    #[test]
    fn a_list_is_cut_at_the_limit_and_each_field_is_read() {
        let mut buf = Vec::new();
        for i in 0..5u32 {
            buf.extend(entry(100 + i, 1, 501, 1_700_000_000, "worker"));
        }
        buf.extend([0u8; 100]); // a partial entry at the end is ignored
        let all = parse_list(&buf, 400);
        assert_eq!(all.len(), 5);
        let three = parse_list(&buf, 3);
        assert_eq!(three.len(), 3);
        assert_eq!(three[2].pid, 102);
        assert_eq!(three[2].ppid, 1);
        assert_eq!(three[2].uid, 501);
        assert_eq!(three[2].started_ms, 1_700_000_000_000);
        assert_eq!(three[2].command, "worker");
    }
}
