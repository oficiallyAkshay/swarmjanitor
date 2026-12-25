//! Measures the loop's look on a Mac: `lookprobe <facts.json> <passes>` reads the four inputs the judge's `Look` holds
//! (working folders of live processes, open file paths, the process list, the protected list), builds the `Look`, asks
//! the judge about each process with it, and prints the CPU time of each pass and the footprint at the end.
//! Trial program: it reads only (it is not the engine). Read the peak from outside as well, with `/usr/bin/time -l`.

use swarmjanitor::cpu_ms;

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::{c_char, c_int, c_void, CStr};

    extern "C" {
        fn proc_pidinfo(
            pid: c_int,
            flavor: c_int,
            arg: u64,
            buffer: *mut c_void,
            size: c_int,
        ) -> c_int;
        fn proc_pidfdinfo(
            pid: c_int,
            fd: c_int,
            flavor: c_int,
            buffer: *mut c_void,
            size: c_int,
        ) -> c_int;
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut c_void) -> c_int;
    }

    const PROC_PIDLISTFDS: c_int = 1;
    const PROC_PIDVNODEPATHINFO: c_int = 9;
    const PROC_PIDFDVNODEPATHINFO: c_int = 2;
    const FD_VNODE: u32 = 1;
    /// `proc_vnodepathinfo`: the cwd's `vnode_info` (152 bytes), then its 1,024-byte path, then the root's.
    const VNODEPATHINFO_SIZE: usize = 2352;
    const CWD_PATH_AT: usize = 152;
    /// `vnode_fdinfowithpath`: `proc_fileinfo` (24 bytes), `vnode_info` (152 bytes), then the path.
    const FDPATH_SIZE: usize = 1200;
    const FD_PATH_AT: usize = 176;
    const PATH_LEN: usize = 1024;

    fn path_at(buf: &[u8], at: usize) -> Option<String> {
        let b = &buf[at..at + PATH_LEN];
        let c = CStr::from_bytes_until_nul(b).ok()?;
        let s = c.to_string_lossy();
        if s.is_empty() {
            None
        } else {
            Some(s.into_owned())
        }
    }

    /// The working folder of one process, or `None` when it cannot be read (another owner's, or gone).
    pub fn cwd(pid: i32, buf: &mut [u8]) -> Option<String> {
        // SAFETY: `buf` holds VNODEPATHINFO_SIZE writable bytes, the most the call writes.
        let n = unsafe {
            proc_pidinfo(
                pid,
                PROC_PIDVNODEPATHINFO,
                0,
                buf.as_mut_ptr().cast(),
                VNODEPATHINFO_SIZE as c_int,
            )
        };
        if n < (CWD_PATH_AT + PATH_LEN) as c_int {
            return None;
        }
        path_at(buf, CWD_PATH_AT)
    }

    /// The paths of the files one process holds open; `None` when its list cannot be read.
    pub fn open_paths(
        pid: i32,
        fds: &mut Vec<u8>,
        buf: &mut [u8],
        out: &mut Vec<String>,
    ) -> Option<()> {
        // SAFETY: the first call only asks for the size.
        let need = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
        if need <= 0 {
            return None;
        }
        fds.resize(need as usize + 64, 0);
        // SAFETY: `fds` holds the bytes given.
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
            return None;
        }
        for e in fds[..got as usize].as_chunks::<8>().0.iter() {
            let fd = i32::from_ne_bytes([e[0], e[1], e[2], e[3]]);
            let ty = u32::from_ne_bytes([e[4], e[5], e[6], e[7]]);
            if ty != FD_VNODE {
                continue;
            }
            // SAFETY: `buf` holds FDPATH_SIZE writable bytes.
            let n = unsafe {
                proc_pidfdinfo(
                    pid,
                    fd,
                    PROC_PIDFDVNODEPATHINFO,
                    buf.as_mut_ptr().cast(),
                    FDPATH_SIZE as c_int,
                )
            };
            if n >= (FD_PATH_AT + 1) as c_int {
                if let Some(p) = path_at(buf, FD_PATH_AT) {
                    out.push(p);
                }
            }
        }
        Some(())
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

    pub const CWD_BUF: usize = VNODEPATHINFO_SIZE;
    pub const FD_BUF: usize = FDPATH_SIZE;
    #[allow(dead_code)]
    pub type Name = *const c_char;
}

/// The names and `app`, `program` or `command` words of the protected list in `facts.json`, as the judge reads them.
fn protected_list(text: &str) -> Option<Vec<String>> {
    let j = swarmjanitor::json::parse(text)?;
    let swarmjanitor::json::Json::Arr(list) = j.get("protected")? else {
        return None;
    };
    let mut out = Vec::new();
    for e in list {
        if let Some(n) = e.get("name").and_then(|n| n.as_str()) {
            out.push(n.to_string());
        }
    }
    Some(out)
}

#[cfg(target_os = "macos")]
fn main() {
    use swarmjanitor::judge::{judge_with, Look};
    use swarmjanitor::types::{Item, OwnerAnswer, ProcRef};
    let args: Vec<String> = std::env::args().collect();
    let facts = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("../src/facts.json");
    let passes: usize = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1);
    let mut cbuf = vec![0u8; mac::CWD_BUF];
    let mut fbuf = vec![0u8; mac::FD_BUF];
    let mut fds = Vec::new();
    for pass in 0..passes {
        let c0 = cpu_ms();
        let procs = swarmjanitor::readings::processes_where(&|_| true);
        let c1 = cpu_ms();
        let (mut cwds, mut open, mut unreadable) = (Vec::new(), Vec::new(), 0usize);
        for p in &procs {
            match mac::cwd(p.pid, &mut cbuf) {
                Some(c) => cwds.push(c),
                None => unreadable += 1,
            }
            if mac::open_paths(p.pid, &mut fds, &mut fbuf, &mut open).is_none() {
                unreadable += 1;
            }
        }
        let c2 = cpu_ms();
        let protected = std::fs::read_to_string(facts)
            .ok()
            .and_then(|t| protected_list(&t));
        let c3 = cpu_ms();
        let refs: Vec<ProcRef> = procs
            .iter()
            .map(|p| ProcRef {
                pid: p.pid,
                ppid: p.ppid,
                uid: p.uid,
                command: p.command.clone(),
            })
            .collect();
        let look = Look {
            read: true,
            user_id: swarmjanitor::current_uid(),
            cwds: Some(cwds.clone()),
            open_paths: Some(open.clone()),
            unreadable_may_be_in: unreadable > 0,
            procs: Some(refs),
            protected: protected.clone(),
            ..Look::default()
        };
        let mut kept = 0usize;
        for p in &procs {
            if judge_with(&Item::Process(p.clone(), OwnerAnswer::Unknown), &look).is_keep() {
                kept += 1;
            }
        }
        let c4 = cpu_ms();
        println!(
            "pass {pass} processes {} cwds {} open_paths {} unreadable {unreadable} protected {} kept {kept} cpu_ms list {:.1} cwds_and_open {:.1} protected {:.1} judge {:.1} total {:.1}",
            procs.len(),
            cwds.len(),
            open.len(),
            protected.map_or(0, |p| p.len()),
            c1 - c0,
            c2 - c1,
            c3 - c2,
            c4 - c3,
            c4 - c0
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
    eprintln!("lookprobe reads the Mac's processes and runs on macOS only");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_protected_list_gives_the_name_of_each_entry() {
        let t =
            r#"{"rules":[],"protected":[{"name":"apps","app":"*"},{"name":"engine","tree":true}]}"#;
        assert_eq!(
            protected_list(t),
            Some(vec!["apps".to_string(), "engine".to_string()])
        );
        assert_eq!(protected_list("{}"), None);
        assert_eq!(protected_list("nope"), None);
    }
}
