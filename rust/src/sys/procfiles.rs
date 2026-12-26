//! What a process holds on a Mac, read with no program started: its working folder (`proc_pidinfo`
//! `PROC_PIDVNODEPATHINFO`) and the paths of the files it has open (`PROC_PIDLISTFDS`, then `proc_pidfdinfo`
//! `PROC_PIDFDVNODEPATHINFO` for each vnode). Both read only the process asked about; a process of another owner, or one
//! that is gone, gives `None`.

use std::ffi::{c_int, c_void, CStr};

extern "C" {
    fn proc_pidinfo(pid: c_int, flavor: c_int, arg: u64, buffer: *mut c_void, size: c_int)
        -> c_int;
    fn proc_pidfdinfo(
        pid: c_int,
        fd: c_int,
        flavor: c_int,
        buffer: *mut c_void,
        size: c_int,
    ) -> c_int;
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
    let c = CStr::from_bytes_until_nul(&buf[at..at + PATH_LEN]).ok()?;
    let s = c.to_string_lossy();
    (!s.is_empty()).then(|| s.into_owned())
}

/// The working folder of one process, or `None` when it cannot be read.
pub fn cwd(pid: i32) -> Option<String> {
    let mut buf = vec![0u8; VNODEPATHINFO_SIZE];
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
    path_at(&buf, CWD_PATH_AT)
}

/// The paths of the files one process holds open, or `None` when its list cannot be read.
pub fn open_paths(pid: i32) -> Option<Vec<String>> {
    // SAFETY: the first call only asks for the size.
    let need = unsafe { proc_pidinfo(pid, PROC_PIDLISTFDS, 0, std::ptr::null_mut(), 0) };
    if need <= 0 {
        return None;
    }
    let mut fds = vec![0u8; need as usize + 64];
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
    let mut buf = vec![0u8; FDPATH_SIZE];
    let mut out = Vec::new();
    for e in fds[..got as usize].as_chunks::<8>().0.iter() {
        let fd = i32::from_ne_bytes([e[0], e[1], e[2], e[3]]);
        if u32::from_ne_bytes([e[4], e[5], e[6], e[7]]) != FD_VNODE {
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
            out.extend(path_at(&buf, FD_PATH_AT));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_gives_its_working_folder_and_an_open_file() {
        let me = std::process::id() as i32;
        let cwd = cwd(me).expect("own cwd");
        assert!(cwd.starts_with('/'));
        let dir = std::env::temp_dir().join(format!("sj-procfiles-{me}"));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("held");
        let held = std::fs::File::create(&file).unwrap();
        let open = open_paths(me).expect("own fds");
        let real = std::fs::canonicalize(&file).unwrap();
        assert!(open.iter().any(|p| p == real.to_str().unwrap()));
        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
