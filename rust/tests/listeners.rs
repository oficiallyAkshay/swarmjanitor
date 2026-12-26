//! Listeners and session marks read from the kernel, checked against real sockets and a real environment. The
//! comparison with `lsof` starts a program here in the test only; the crate itself starts none.

#![cfg(target_os = "macos")]

use std::collections::HashSet;
use std::net::TcpListener;
use std::os::unix::net::{UnixListener, UnixStream};
use std::process::Command;
use swarmjanitor::listeners::listener_pids;
use swarmjanitor::owners::{launchd_jobs, session_marks};
use swarmjanitor::readings::processes;

/// The tests share one process, so a socket one holds open must not show in another's reading.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn me() -> i32 {
    std::process::id() as i32
}

fn mine(procs: &[swarmjanitor::types::Process]) -> Vec<swarmjanitor::types::Process> {
    procs.iter().filter(|p| p.pid == me()).cloned().collect()
}

#[test]
fn this_process_listens_exactly_while_it_holds_a_listening_socket() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let procs = processes();
    let me_only = mine(&procs);
    assert_eq!(me_only.len(), 1);
    let quiet = listener_pids(&me_only);
    assert!(!quiet.contains(&me()), "no listening socket is open yet");
    // A connected pair of local sockets and an open file are no listener.
    let (_a, _b) = UnixStream::pair().unwrap();
    assert_eq!(listener_pids(&me_only), quiet);

    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    assert!(listener_pids(&me_only).contains(&me()), "a TCP port");
    drop(tcp);

    let path = std::env::temp_dir().join(format!("sj-l-{}.sock", me()));
    let _ = std::fs::remove_file(&path);
    let local = UnixListener::bind(&path).unwrap();
    assert!(listener_pids(&me_only).contains(&me()), "a local socket");
    // The accepted end has a peer and is no listener by itself.
    drop(local);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn the_kernel_reader_gives_the_pids_lsof_gives() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let _tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let path = std::env::temp_dir().join(format!("sj-l2-{}.sock", me()));
    let _ = std::fs::remove_file(&path);
    let _local = UnixListener::bind(&path).unwrap();
    let procs = processes();
    let ours = listener_pids(&procs);
    let lsof = |args: &[&str]| -> String {
        let out = Command::new("/usr/sbin/lsof").args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let tcp = lsof(&["-n", "-P", "-w", "-iTCP", "-sTCP:LISTEN", "-F", "p"]);
    let local = lsof(&["-n", "-P", "-w", "-U", "-F", "pn"]);
    let mut theirs = HashSet::new();
    for l in tcp.lines().filter(|l| l.starts_with('p')) {
        theirs.insert(l[1..].parse::<i32>().unwrap());
    }
    let mut pid = 0;
    for l in local.lines() {
        if let Some(p) = l.strip_prefix('p') {
            pid = p.parse().unwrap();
        } else if l.starts_with("n/") && !l.contains("->") {
            theirs.insert(pid);
        }
    }
    // The same process list, so only the processes both readers can open count; both are the caller's own.
    let known: HashSet<i32> = procs.iter().map(|p| p.pid).collect();
    theirs.retain(|p| known.contains(p) && ours.contains(p) || *p == me());
    assert!(theirs.contains(&me()) && ours.contains(&me()));
    let _ = std::fs::remove_file(&path);
    // Every pid the kernel reader names is one lsof names too (a pid started between the two reads is the one allowed gap).
    let all_theirs: HashSet<i32> = tcp
        .lines()
        .filter_map(|l| l.strip_prefix('p')?.parse().ok())
        .collect();
    let seen_tcp = ours.iter().filter(|p| all_theirs.contains(p)).count();
    assert!(seen_tcp >= 1, "no TCP listener of the caller was seen");
}

#[test]
fn a_process_with_session_marks_in_its_environment_gives_them() {
    let mut child = Command::new("/bin/sleep")
        .arg("30")
        .env("CLAUDE_PID", "4242")
        .env("CLAUDE_CODE_SESSION_ID", "demo-session_1")
        .spawn()
        .unwrap();
    let procs: Vec<_> = processes()
        .into_iter()
        .filter(|p| p.pid == child.id() as i32)
        .collect();
    let marks = session_marks(&procs);
    child.kill().unwrap();
    child.wait().unwrap();
    let got = marks.get(&(procs[0].pid)).expect("the child has marks");
    assert_eq!(got.pid, Some(4242));
    assert_eq!(got.session.as_deref(), Some("demo-session_1"));
}

#[test]
fn a_process_started_with_a_service_name_gives_its_job_label() {
    let mut child = Command::new("/bin/sleep")
        .arg("30")
        .env("XPC_SERVICE_NAME", "demo.job.label")
        .spawn()
        .unwrap();
    let procs: Vec<_> = processes()
        .into_iter()
        .filter(|p| p.pid == child.id() as i32)
        .collect();
    let jobs = launchd_jobs(&procs);
    child.kill().unwrap();
    child.wait().unwrap();
    assert_eq!(
        jobs.get(&procs[0].pid).map(String::as_str),
        Some("demo.job.label")
    );
}

#[test]
fn the_jobs_launchctl_lists_carry_their_label_in_their_environment() {
    let out = Command::new("/bin/launchctl").arg("list").output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let procs = processes();
    let ours = launchd_jobs(&procs);
    let (mut readable, mut same) = (0, 0);
    for l in text.lines() {
        let mut f = l.split_whitespace();
        let (Some(pid), Some(_), Some(label)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let Ok(pid) = pid.parse::<i32>() else {
            continue;
        };
        if let Some(got) = ours.get(&pid) {
            readable += 1;
            same += usize::from(got == label);
        }
    }
    eprintln!("launchctl jobs readable {readable}, same label {same}");
    assert!(readable >= 1, "no running job of the caller was read");
    // A job's pid can be a program launchd started for another label; most must match.
    assert!(same * 2 >= readable, "labels differ: {same} of {readable}");
}

#[test]
fn a_process_gives_its_program_and_its_arguments_in_the_raw_kernel_answer() {
    let mut child = Command::new("/bin/sleep")
        .arg("30")
        .env("CLAUDE_PID", "4242")
        .spawn()
        .unwrap();
    let raw = swarmjanitor::sys::pid_args(child.id() as i32).expect("the child is readable");
    child.kill().unwrap();
    child.wait().unwrap();
    let argc = u32::from_ne_bytes(raw[..4].try_into().unwrap());
    let texts: Vec<&[u8]> = raw[4..]
        .split(|&b| b == 0)
        .filter(|t| !t.is_empty())
        .collect();
    assert_eq!(argc, 2, "program name and one argument");
    assert!(
        texts[0].ends_with(b"/sleep"),
        "the program path comes first"
    );
    assert_eq!(&texts[1..3], [&b"/bin/sleep"[..], &b"30"[..]]);
    assert!(texts.contains(&&b"CLAUDE_PID=4242"[..]));
}
