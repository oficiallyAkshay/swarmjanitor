//! Measures the per-process command line read on a Mac: `argsread <passes>` reads the process list, then for each
//! process asks the kernel for its arguments (`sysctl` `KERN_PROCARGS2`, the call the Swift probe makes). It prints,
//! for each pass, how many reads worked, how many the kernel refused, the bytes read and the CPU time of the pass,
//! then its own footprint. Trial program: it reads only. Read the peak from outside with `/usr/bin/time -l`.

use swarmjanitor::cpu_ms;

/// The arguments in a `KERN_PROCARGS2` buffer: argc as a native `u32`, the executable path, its NUL padding, then
/// argc NUL-ended strings. None when the buffer is short or holds fewer strings than argc says.
pub fn arguments(buf: &[u8]) -> Option<Vec<String>> {
    let argc = u32::from_ne_bytes(buf.get(..4)?.try_into().ok()?) as usize;
    let mut i = 4;
    while i < buf.len() && buf[i] != 0 {
        i += 1;
    }
    while i < buf.len() && buf[i] == 0 {
        i += 1;
    }
    let mut args = Vec::new();
    while args.len() < argc && i < buf.len() {
        let start = i;
        while i < buf.len() && buf[i] != 0 {
            i += 1;
        }
        args.push(String::from_utf8_lossy(&buf[start..i]).into_owned());
        i += 1;
    }
    (args.len() == argc).then_some(args)
}

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_void;

    extern "C" {
        fn sysctl(
            name: *mut i32,
            namelen: u32,
            oldp: *mut c_void,
            oldlenp: *mut usize,
            newp: *mut c_void,
            newlen: usize,
        ) -> i32;
    }

    /// Every pid the kernel lists (`KERN_PROC_ALL`; a `kinfo_proc` is 648 bytes, the pid sits at offset 40).
    pub fn pids(buf: &mut Vec<u8>) -> Vec<i32> {
        let mut mib = [1, 14, 0, 0];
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
        if rc != 0 {
            return Vec::new();
        }
        buf[..size]
            .as_chunks::<648>()
            .0
            .iter()
            .map(|e| i32::from_ne_bytes([e[40], e[41], e[42], e[43]]))
            .collect()
    }

    /// The raw `KERN_PROCARGS2` answer for one pid into `buf`, or None when the kernel refuses (another owner,
    /// a process that ended, a kernel task).
    pub fn procargs2(pid: i32, buf: &mut Vec<u8>) -> Option<usize> {
        let mut mib = [1, 49, pid]; // CTL_KERN, KERN_PROCARGS2
        let mut size = 0usize;
        // SAFETY: the first call only asks for the size; the null buffer is allowed.
        let rc = unsafe {
            sysctl(
                mib.as_mut_ptr(),
                3,
                std::ptr::null_mut(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        if rc != 0 || size == 0 {
            return None;
        }
        buf.resize(size, 0);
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
        (rc == 0).then_some(size)
    }
}

#[cfg(target_os = "macos")]
fn main() {
    let passes: usize = std::env::args()
        .nth(1)
        .and_then(|a| a.parse().ok())
        .unwrap_or(1);
    let (mut list, mut raw) = (Vec::new(), Vec::new());
    for pass in 0..passes {
        let c0 = cpu_ms();
        let pids = mac::pids(&mut list);
        let (mut ok, mut refused, mut bytes, mut longest) = (0, 0, 0usize, 0usize);
        for pid in &pids {
            match mac::procargs2(*pid, &mut raw) {
                Some(n) if arguments(&raw[..n]).is_some() => {
                    ok += 1;
                    bytes += n;
                    longest = longest.max(n);
                }
                _ => refused += 1,
            }
        }
        println!(
            "{{\"pass\":{pass},\"processes\":{},\"read\":{ok},\"refused\":{refused},\"bytes\":{bytes},\"longest\":{longest},\"cpuMs\":{:.2}}}",
            pids.len(),
            cpu_ms() - c0
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("argsread reads the Mac kernel; run it on macOS");
}

#[cfg(test)]
mod tests {
    use super::arguments;

    fn buffer(argc: u32, exe: &str, args: &[&str]) -> Vec<u8> {
        let mut b = argc.to_ne_bytes().to_vec();
        b.extend_from_slice(exe.as_bytes());
        b.extend_from_slice(&[0, 0, 0]);
        for a in args {
            b.extend_from_slice(a.as_bytes());
            b.push(0);
        }
        b
    }

    #[test]
    fn arguments_reads_argc_strings_after_the_path_and_padding() {
        let b = buffer(2, "/usr/bin/node", &["node", "app.js"]);
        assert_eq!(arguments(&b), Some(vec!["node".into(), "app.js".into()]));
    }

    #[test]
    fn arguments_is_none_for_a_short_buffer_or_a_missing_string() {
        assert_eq!(arguments(&[1, 0]), None);
        assert_eq!(arguments(&buffer(3, "/bin/x", &["x", "y"])), None);
    }
}
