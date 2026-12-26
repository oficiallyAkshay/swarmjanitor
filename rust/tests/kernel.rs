//! The kernel readers: pure parsers fed captured-shape buffers, and (on macOS only) the real calls on this process.

use swarmjanitor::kernel::*;

fn procargs(argc: u32, exe: &str, args: &[&str], env: &[&str]) -> Vec<u8> {
    let mut b = argc.to_ne_bytes().to_vec();
    b.extend_from_slice(exe.as_bytes());
    b.extend_from_slice(&[0, 0, 0]);
    for a in args.iter().chain(env) {
        b.extend_from_slice(a.as_bytes());
        b.push(0);
    }
    b
}

#[test]
fn procargs_gives_claude_marks_and_the_launchd_label() {
    let b = procargs(
        2,
        "/bin/tool",
        &["tool", "--x=CLAUDE_NOT=1"],
        &[
            "PATH=/bin",
            "CLAUDE_PID=4242",
            "CLAUDE_CODE_SESSION_ID=abc-1",
            "XPC_SERVICE_NAME=job.example.sweep",
        ],
    );
    let m = parse_procargs2(&b);
    assert_eq!(m.claude_mark("CLAUDE_PID"), Some("4242"));
    assert_eq!(m.claude_mark("CLAUDE_CODE_SESSION_ID"), Some("abc-1"));
    assert_eq!(
        m.claude.len(),
        2,
        "an argument that looks like a mark is not one"
    );
    assert_eq!(m.launchd_label.as_deref(), Some("job.example.sweep"));
}

#[test]
fn procargs_edge_cases_give_nothing() {
    assert_eq!(parse_procargs2(&[1, 0]), ProcMarks::default());
    let none = parse_procargs2(&procargs(
        1,
        "/bin/t",
        &["t"],
        &["XPC_SERVICE_NAME=0", "A=B"],
    ));
    assert_eq!(none, ProcMarks::default());
    // argc larger than the arguments present: stops without reading past the end.
    assert_eq!(
        parse_procargs2(&procargs(9, "/bin/t", &["t"], &[])),
        ProcMarks::default()
    );
}

fn socket_buf(family: i32, kind: i32, state: i32, port_net: u16) -> Vec<u8> {
    let mut b = vec![0u8; SOCKET_FDINFO_MIN + 8];
    b[184..188].copy_from_slice(&family.to_ne_bytes());
    b[256..260].copy_from_slice(&kind.to_ne_bytes());
    b[268..272].copy_from_slice(&(port_net as i32).to_ne_bytes());
    b[344..348].copy_from_slice(&state.to_ne_bytes());
    b
}

#[test]
fn only_a_tcp_socket_in_listen_state_gives_a_port() {
    let port = 8080u16;
    assert_eq!(
        parse_listen_port(&socket_buf(2, 2, 1, port.to_be())),
        Some(8080)
    );
    assert_eq!(
        parse_listen_port(&socket_buf(30, 2, 1, port.to_be())),
        Some(8080)
    );
    assert_eq!(
        parse_listen_port(&socket_buf(2, 2, 4, port.to_be())),
        None,
        "established"
    );
    assert_eq!(
        parse_listen_port(&socket_buf(2, 1, 1, port.to_be())),
        None,
        "not tcp"
    );
    assert_eq!(
        parse_listen_port(&socket_buf(1, 2, 1, port.to_be())),
        None,
        "unix socket"
    );
    assert_eq!(parse_listen_port(&[0u8; 10]), None);
}

#[test]
fn fd_list_keeps_the_sockets() {
    let mut b = Vec::new();
    for (fd, kind) in [(0i32, 1u32), (5, 2), (6, 1), (7, 2)] {
        b.extend_from_slice(&fd.to_ne_bytes());
        b.extend_from_slice(&kind.to_ne_bytes());
    }
    b.push(9); // a trailing partial record is ignored
    assert_eq!(parse_socket_fds(&b), vec![5, 7]);
}

#[cfg(target_os = "macos")]
#[test]
fn this_process_listener_and_marks_are_read_from_the_kernel() {
    let l = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = std::net::TcpListener::local_addr(&l).unwrap().port();
    let pid = std::process::id() as i32;
    assert!(listening_ports(pid).contains(&port));
    assert!(proc_marks(pid).is_some());
}

#[cfg(not(target_os = "macos"))]
#[test]
fn off_macos_the_readers_answer_nothing() {
    assert!(listening_ports(1).is_empty());
    assert_eq!(proc_marks(1), None);
}
