//! The pids that serve other programs: those that listen on a TCP port or hold a local socket with a path of its
//! own and no peer (`listenerPids` of `src/heat.mjs`). Node runs `lsof` twice for it; this reads each process's
//! sockets from the kernel (libproc) and starts no program. Like `lsof` run by an ordinary user, it sees the sockets
//! of the processes that user owns.

use crate::sys;
use crate::types::Process;
use std::collections::HashSet;

// Offsets in `struct socket_fdinfo`: `proc_fileinfo` (24 bytes), then `socket_info`, which starts with its
// `vinfo_stat` (136 bytes) and holds `soi_kind` at 96 and `soi_proto` at 104 after that. Checked against real
// sockets by `tests/listeners.rs`.
const SOCKET_INFO: usize = 24 + 136;
const OFF_KIND: usize = SOCKET_INFO + 96;
const OFF_PROTO: usize = SOCKET_INFO + 104;
const SOCKINFO_TCP: i32 = 2;
const SOCKINFO_UN: i32 = 3;
/// `tcp_sockinfo`: `in_sockinfo` is 80 bytes, then `tcpsi_state`.
const OFF_TCP_STATE: usize = OFF_PROTO + 80;
const TSI_S_LISTEN: i32 = 1;
/// `un_sockinfo`: the peer socket (8), the peer's pcb (8), then the bound `sockaddr_un` (length, family, path).
const OFF_UN_PEER: usize = OFF_PROTO;
const OFF_UN_PATH: usize = OFF_PROTO + 16 + 2;

fn int_at(b: &[u8], at: usize) -> Option<i32> {
    Some(i32::from_ne_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// True when this raw socket record is a TCP socket in the listen state, or a local socket bound to a path
/// (starting with `/`) with no peer: a connected end is not a listener.
pub fn listens(socket: &[u8]) -> bool {
    match int_at(socket, OFF_KIND) {
        Some(SOCKINFO_TCP) => int_at(socket, OFF_TCP_STATE) == Some(TSI_S_LISTEN),
        Some(SOCKINFO_UN) => {
            let peer = socket.get(OFF_UN_PEER..OFF_UN_PEER + 8);
            peer.is_some_and(|p| p.iter().all(|&b| b == 0))
                && socket.get(OFF_UN_PATH) == Some(&b'/')
        }
        _ => false,
    }
}

/// The pids among `procs` that listen. Empty where the sockets cannot be read.
pub fn listener_pids(procs: &[Process]) -> HashSet<i32> {
    let mut out = HashSet::new();
    for p in procs {
        let mut found = false;
        sys::for_each_socket(p.pid, &mut |s| found = found || listens(s));
        if found {
            out.insert(p.pid);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(kind: i32) -> Vec<u8> {
        let mut b = vec![0u8; 792];
        b[OFF_KIND..OFF_KIND + 4].copy_from_slice(&kind.to_ne_bytes());
        b
    }

    #[test]
    fn a_tcp_socket_listens_only_in_the_listen_state() {
        let mut b = record(SOCKINFO_TCP);
        assert!(!listens(&b));
        b[OFF_TCP_STATE..OFF_TCP_STATE + 4].copy_from_slice(&TSI_S_LISTEN.to_ne_bytes());
        assert!(listens(&b));
        b[OFF_TCP_STATE..OFF_TCP_STATE + 4].copy_from_slice(&4i32.to_ne_bytes());
        assert!(!listens(&b));
    }

    #[test]
    fn a_local_socket_listens_when_it_has_a_path_and_no_peer() {
        let mut b = record(SOCKINFO_UN);
        assert!(!listens(&b), "no path");
        b[OFF_UN_PATH..OFF_UN_PATH + 6].copy_from_slice(b"/tmp/x");
        assert!(listens(&b));
        b[OFF_UN_PEER] = 7;
        assert!(!listens(&b), "a connected end");
        let mut relative = record(SOCKINFO_UN);
        relative[OFF_UN_PATH..OFF_UN_PATH + 3].copy_from_slice(b"x/y");
        assert!(!listens(&relative), "lsof names only paths from /");
    }

    #[test]
    fn other_kinds_and_short_records_never_listen() {
        assert!(!listens(&record(1)));
        assert!(!listens(&record(0)));
        assert!(!listens(&[0u8; 10]));
        assert!(!listens(&[]));
    }
}
