//! Measures the process look on a Mac: `argsprobe <facts.json> <passes>` lists the processes, reads the full command
//! line of each with `sysctl KERN_PROCARGS2`, matches it against the protected list and prints the CPU of each pass
//! and, at the end, the footprint and the peak footprint of its own process. Trial program: it reads only.
//! Read the peak from outside as well, with `/usr/bin/time -l`.

use swarmjanitor::cpu_ms;

/// The command line of a `KERN_PROCARGS2` answer: an `i32` argc, the executable path, NUL padding, then argc strings
/// each ended by NUL (the environment after them is left out). Returns the arguments joined by single spaces.
pub fn command_line(raw: &[u8]) -> Option<String> {
    let argc = i32::from_ne_bytes(raw.get(..4)?.try_into().ok()?);
    if argc < 0 {
        return None;
    }
    let mut rest = &raw[4..];
    let exec_end = rest.iter().position(|b| *b == 0)?;
    rest = &rest[exec_end..];
    let skip = rest.iter().position(|b| *b != 0).unwrap_or(rest.len());
    rest = &rest[skip..];
    let mut out = String::new();
    for i in 0..argc {
        let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        if i > 0 {
            out.push(' ');
        }
        out.push_str(&String::from_utf8_lossy(&rest[..end]));
        if end >= rest.len() {
            break;
        }
        rest = &rest[end + 1..];
    }
    Some(out)
}

/// The names of the protected list in `facts.json`, as the judge reads them.
fn protected_list(text: &str) -> Option<Vec<String>> {
    let j = swarmjanitor::json::parse(text)?;
    let swarmjanitor::json::Json::Arr(list) = j.get("protected")? else {
        return None;
    };
    Some(
        list.iter()
            .filter_map(|e| e.get("name").and_then(|n| n.as_str()).map(String::from))
            .collect(),
    )
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_int, c_void};

    extern "C" {
        fn sysctl(
            name: *mut c_int,
            namelen: u32,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> c_int;
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> c_int;
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    }

    const CTL_KERN: c_int = 1;
    const KERN_PROCARGS2: c_int = 49;

    /// `kern.argmax`: the most bytes the kernel keeps of one process's arguments and environment.
    pub fn argmax() -> usize {
        let mut v: c_int = 0;
        let mut n = std::mem::size_of::<c_int>();
        // SAFETY: `v` holds the 4 bytes the call writes.
        let rc = unsafe {
            sysctlbyname(
                c"kern.argmax".as_ptr(),
                (&mut v as *mut c_int).cast(),
                &mut n,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc == 0 && v > 0 {
            v as usize
        } else {
            262_144
        }
    }

    /// The raw `KERN_PROCARGS2` answer of one process into `buf`; `None` when it cannot be read (another owner's, or gone).
    pub fn procargs(pid: i32, buf: &mut [u8]) -> Option<usize> {
        let mut mib = [CTL_KERN, KERN_PROCARGS2, pid];
        let mut len = buf.len();
        // SAFETY: `buf` holds `len` writable bytes, the most the call writes.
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

    /// Footprint of this process in bytes, and its lifetime peak.
    pub fn own_footprint() -> (u64, u64) {
        let mut raw = [0u64; 48];
        // SAFETY: the buffer is 384 bytes, larger than rusage_info_v4.
        let rc =
            unsafe { proc_pid_rusage(std::process::id() as c_int, 4, raw.as_mut_ptr().cast()) };
        if rc != 0 {
            return (0, 0);
        }
        (raw[72 / 8], raw[240 / 8])
    }
}

#[cfg(target_os = "macos")]
fn main() {
    use swarmjanitor::judge::protected;
    use swarmjanitor::types::{Item, OwnerAnswer};
    let args: Vec<String> = std::env::args().collect();
    let facts = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("../src/facts.json");
    let passes: usize = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1);
    let list = std::fs::read_to_string(facts)
        .ok()
        .and_then(|t| protected_list(&t));
    let mut buf = vec![0u8; if passes == 0 { 0 } else { mac::argmax() }];
    for pass in 0..passes {
        let c0 = cpu_ms();
        let procs = swarmjanitor::readings::processes_where(&|_| true);
        let c1 = cpu_ms();
        let (mut read, mut unreadable, mut hits, mut longest) = (0usize, 0usize, 0usize, 0usize);
        for p in &procs {
            let Some(n) = mac::procargs(p.pid, &mut buf) else {
                unreadable += 1;
                continue;
            };
            let Some(cmd) = command_line(&buf[..n]) else {
                unreadable += 1;
                continue;
            };
            read += 1;
            longest = longest.max(cmd.len());
            let mut q = p.clone();
            q.command = cmd;
            if protected(&Item::Process(q, OwnerAnswer::Unknown), list.as_deref()).is_some() {
                hits += 1;
            }
        }
        let c2 = cpu_ms();
        println!(
            "pass {pass} processes {} read {read} unreadable {unreadable} protected_hits {hits} longest {longest} cpu_ms list {:.2} args_and_match {:.2} total {:.2}",
            procs.len(),
            c1 - c0,
            c2 - c1,
            c2 - c0
        );
    }
    let (now, peak) = mac::own_footprint();
    println!(
        "passes {passes} cpu_ms_total {:.1} footprint_bytes {now} peak_footprint_bytes {peak}",
        cpu_ms()
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {
    let _ = (cpu_ms, protected_list);
    eprintln!("argsprobe reads the Mac's processes and runs on macOS only");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(argc: i32, exec: &str, args: &[&str], env: &[&str]) -> Vec<u8> {
        let mut v = argc.to_ne_bytes().to_vec();
        v.extend(exec.as_bytes());
        v.extend([0, 0, 0]);
        for a in args.iter().chain(env) {
            v.extend(a.as_bytes());
            v.push(0);
        }
        v
    }

    #[test]
    fn the_command_line_is_the_arguments_without_the_environment() {
        let r = raw(3, "/bin/node", &["node", "a.js", "--x"], &["HOME=/h"]);
        assert_eq!(command_line(&r).as_deref(), Some("node a.js --x"));
    }

    #[test]
    fn a_short_or_cut_answer_gives_what_it_holds_or_nothing() {
        assert_eq!(command_line(&[1, 0]), None);
        let r = raw(2, "/bin/x", &["x", "cut"], &[]);
        assert_eq!(command_line(&r[..r.len() - 1]).as_deref(), Some("x cut"));
        assert_eq!(command_line(&(-1i32).to_ne_bytes()), None);
    }

    #[test]
    fn the_protected_list_gives_the_name_of_each_entry() {
        let t = r#"{"protected":[{"name":"apps","app":"*"},{"name":"engine"}]}"#;
        assert_eq!(
            protected_list(t),
            Some(vec!["apps".to_string(), "engine".to_string()])
        );
        assert_eq!(protected_list("{}"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_live_read_gives_this_process_its_own_command_line() {
        let mut buf = vec![0u8; mac::argmax()];
        let n = mac::procargs(std::process::id() as i32, &mut buf).expect("own args");
        let cmd = command_line(&buf[..n]).expect("parsed");
        let me = std::env::args().next().unwrap();
        assert!(cmd.starts_with(&me) || cmd.contains("argsprobe"), "{cmd}");
    }
}
