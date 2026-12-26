//! Kernel readers for the owner and listener functions: the listening sockets of a process, the launchd job a
//! process belongs to, and the `CLAUDE_*` marks in its environment. Nothing here starts `lsof`, `launchctl` or `ps`.
//!
//! The parsers are pure: each takes the bytes the kernel returned and gives a safe value, so they run and are tested
//! on any system. The calls that fill them live in `sys` (macOS only). Offsets of the libproc structs are from
//! `sys/proc_info.h` and are checked on a Mac by `tests/kernel.rs` (a test bound to macOS).
//!
//! launchd has no kernel table of jobs a program may read without XPC. It does put the job label in the
//! environment of every process it starts (`XPC_SERVICE_NAME`), so the label is read from the process, the same
//! read that gives the `CLAUDE_*` marks.

/// The `CLAUDE_*` marks of a process and its launchd job label, read from the arguments block of the process.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ProcMarks {
    /// Each `CLAUDE_*` variable as (name, value), in the order the environment holds them.
    pub claude: Vec<(String, String)>,
    /// `XPC_SERVICE_NAME`: the label of the launchd job that started the process. `None` when unset or `0`.
    pub launchd_label: Option<String>,
}

impl ProcMarks {
    /// The value of one `CLAUDE_*` mark.
    pub fn claude_mark(&self, name: &str) -> Option<&str> {
        self.claude
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

fn cstr_end(buf: &[u8], from: usize) -> usize {
    buf[from..]
        .iter()
        .position(|b| *b == 0)
        .map_or(buf.len(), |p| from + p)
}

/// Parses the buffer of `sysctl kern.procargs2.<pid>`: a 4-byte argument count, the executable path, NUL padding,
/// `argc` arguments, then the environment as `NAME=value` strings, each NUL-ended, until an empty string or the end.
/// A buffer too short to hold the count gives no marks.
pub fn parse_procargs2(buf: &[u8]) -> ProcMarks {
    let mut marks = ProcMarks::default();
    if buf.len() < 4 {
        return marks;
    }
    let argc = u32::from_ne_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
    let mut i = cstr_end(buf, 4);
    while i < buf.len() && buf[i] == 0 {
        i += 1;
    }
    for _ in 0..argc {
        if i >= buf.len() {
            return marks;
        }
        i = cstr_end(buf, i) + 1;
    }
    while i < buf.len() {
        let end = cstr_end(buf, i);
        if end == i {
            break;
        }
        let entry = String::from_utf8_lossy(&buf[i..end]);
        if let Some((name, value)) = entry.split_once('=') {
            if name.starts_with("CLAUDE_") {
                marks.claude.push((name.to_string(), value.to_string()));
            } else if name == "XPC_SERVICE_NAME" && value != "0" && !value.is_empty() {
                marks.launchd_label = Some(value.to_string());
            }
        }
        i = end + 1;
    }
    marks
}

/// `struct proc_fdinfo`: an `i32` descriptor and a `u32` type.
pub const PROC_FDINFO_SIZE: usize = 8;
/// `PROX_FDTYPE_SOCKET`.
pub const FDTYPE_SOCKET: u32 = 2;

/// The descriptors of a process that are sockets, from the buffer of `proc_pidinfo(PROC_PIDLISTFDS)`.
pub fn parse_socket_fds(buf: &[u8]) -> Vec<i32> {
    buf.as_chunks::<PROC_FDINFO_SIZE>()
        .0
        .iter()
        .filter_map(|c| {
            let fd = i32::from_ne_bytes([c[0], c[1], c[2], c[3]]);
            let kind = u32::from_ne_bytes([c[4], c[5], c[6], c[7]]);
            (kind == FDTYPE_SOCKET).then_some(fd)
        })
        .collect()
}

// Offsets inside `struct socket_fdinfo` (proc_fileinfo 24 bytes, then socket_info).
const SI_FAMILY: usize = 184;
const SI_KIND: usize = 256;
const SI_UNION: usize = 264;
const IN_LPORT: usize = SI_UNION + 4;
const TCP_STATE: usize = SI_UNION + 80;
/// Smallest buffer that holds every field read above.
pub const SOCKET_FDINFO_MIN: usize = TCP_STATE + 4;
const AF_INET: i32 = 2;
const AF_INET6: i32 = 30;
const SOCKINFO_TCP: i32 = 2;
const TCPS_LISTEN: i32 = 1;

fn i32_at(buf: &[u8], at: usize) -> i32 {
    i32::from_ne_bytes([buf[at], buf[at + 1], buf[at + 2], buf[at + 3]])
}

/// The local port when the buffer of `proc_pidfdinfo(PROC_PIDFDSOCKETINFO)` is a TCP socket in the listen state.
/// Any other socket, or a buffer too short, gives `None`. The port is stored in network order.
pub fn parse_listen_port(buf: &[u8]) -> Option<u16> {
    if buf.len() < SOCKET_FDINFO_MIN {
        return None;
    }
    let family = i32_at(buf, SI_FAMILY);
    if (family != AF_INET && family != AF_INET6)
        || i32_at(buf, SI_KIND) != SOCKINFO_TCP
        || i32_at(buf, TCP_STATE) != TCPS_LISTEN
    {
        return None;
    }
    Some(u16::from_be((i32_at(buf, IN_LPORT) & 0xffff) as u16))
}

/// The ports a process listens on, sorted, with no repeat. Empty on another system or when the kernel refuses.
pub fn listening_ports(pid: i32) -> Vec<u16> {
    let Some(fds) = crate::sys::fd_list(pid) else {
        return Vec::new();
    };
    let mut ports: Vec<u16> = parse_socket_fds(&fds)
        .into_iter()
        .filter_map(|fd| crate::sys::socket_fdinfo(pid, fd))
        .filter_map(|b| parse_listen_port(&b))
        .collect();
    ports.sort_unstable();
    ports.dedup();
    ports
}

/// The marks of a process, or `None` when the kernel refuses (another owner's process, or another system).
pub fn proc_marks(pid: i32) -> Option<ProcMarks> {
    crate::sys::procargs(pid).map(|b| parse_procargs2(&b))
}
