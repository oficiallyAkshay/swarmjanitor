//! The bulk-work rules in Rust: the pattern matcher against the Node patterns, and each state that cannot be read
//! (a list that does not parse, no heat, no listeners, no process list, an unknown user) is a keep.

use swarmjanitor::bulk::{check, find, Marks, Pattern};
use swarmjanitor::rulejudge::{judge_process, Look};
use swarmjanitor::types::{Process, Verdict};

fn re(s: &str) -> Pattern {
    Pattern::parse(s).unwrap_or_else(|| panic!("{s} parses"))
}

#[test]
fn the_matcher_agrees_with_the_node_patterns() {
    assert!(re("^node --test").matches("node --test test/"));
    assert!(!re("^node --test").matches("/bin/zsh -c node --test"));
    assert!(re("^bun plugin test \\.$").matches("bun plugin test ."));
    assert!(!re("^bun plugin test \\.$").matches("bun plugin test --file a"));
    assert!(re("(^|/)git( |$)").matches("/usr/bin/git -C /repo status"));
    assert!(re("(^|/)git( |$)").matches("git"));
    assert!(!re("(^|/)git( |$)").matches("/usr/bin/gitk"));
    assert!(re("(^|/)(qemu|limactl|colima)( |$)").matches("/opt/bin/colima start"));
    assert!(re("com\\.apple\\.Virtualization").matches("x com.apple.Virtualization y"));
    assert!(!re("com\\.apple\\.Virtualization").matches("com-apple-Virtualization"));
    assert!(re("a[0-9]+b?c*d").matches("a12d"));
    assert!(!re("a[0-9]+d").matches("ad"));
    assert!(re("program:^node /x/run\\.mjs").matches("node /x/run.mjs --flag later"));
    assert!(!re("program:flag").matches("node /x/run.mjs --flag"));
}

#[test]
fn a_pattern_the_matcher_does_not_have_does_not_parse() {
    for bad in ["a{2}", "(?=a)", "\\1", "(a", "a)", "*a", "[a", ""] {
        assert!(Pattern::parse(bad).is_none(), "{bad} must not parse");
    }
}

const NOW: i64 = 10_000_000;

fn p(pid: i32, ppid: i32, command: &str, stopped: bool) -> Process {
    Process {
        pid,
        ppid,
        uid: 501,
        started_ms: NOW - 3_600_000 + pid as i64,
        command: command.into(),
        stopped,
        ..Process::default()
    }
}

fn marks() -> Marks {
    Marks {
        bulk: "[\"^node --test\"]".into(),
        ..Marks::default()
    }
}

fn look(hot: Option<(bool, bool)>) -> Look {
    let procs = vec![
        p(10, 1, "/sbin/zsh-parent", false),
        p(11, 10, "node --test a", false),
        p(12, 11, "node a.test.mjs", false),
    ];
    Look {
        procs: Some(procs),
        sessions_readable: true,
        user_id: Some(501),
        now_ms: NOW,
        home: "/Users/test".into(),
        bulk_marks: Some(marks()),
        heat: hot,
        listening: Some(Default::default()),
        ..Look::default()
    }
}

fn judge(rule: &str, l: &Look, pid: i32) -> Verdict {
    let proc = l
        .procs
        .as_ref()
        .unwrap()
        .iter()
        .find(|q| q.pid == pid)
        .unwrap()
        .clone();
    judge_process(rule, &proc, l)
}

#[test]
fn a_hot_mac_lowers_the_run_and_a_readable_world_says_remove() {
    let l = look(Some((false, true)));
    let found = find("lower-bulk-work", l.procs.as_ref().unwrap(), &marks(), &l);
    assert_eq!(
        found.iter().map(|q| q.pid).collect::<Vec<_>>(),
        vec![11, 12]
    );
    assert!(matches!(
        judge("lower-bulk-work", &l, 12),
        Verdict::Remove(_)
    ));
}

#[test]
fn heat_that_cannot_be_read_is_a_keep() {
    let l = look(None);
    assert!(find("lower-bulk-work", l.procs.as_ref().unwrap(), &marks(), &l).is_empty());
    assert!(judge("lower-bulk-work", &l, 12).is_keep());
    assert!(judge("resume-bulk-work", &l, 12).is_keep());
}

#[test]
fn listeners_that_cannot_be_read_are_a_keep() {
    let mut l = look(Some((true, false)));
    l.listening = None;
    assert!(find("pause-bulk-work", l.procs.as_ref().unwrap(), &marks(), &l).is_empty());
    assert!(judge("pause-bulk-work", &l, 12).is_keep());
}

#[test]
fn no_process_list_is_a_keep() {
    let mut l = look(Some((true, false)));
    let proc = l.procs.take().unwrap()[1].clone();
    assert!(judge_process("lower-bulk-work", &proc, &l).is_keep());
    assert!(check("lower-bulk-work", &proc, &marks(), &l).is_some());
}

#[test]
fn a_list_that_does_not_parse_is_a_keep() {
    let mut l = look(Some((false, true)));
    l.bulk_marks = Some(Marks {
        bulk: "[\"^node{2}\"]".into(),
        ..Marks::default()
    });
    assert!(find(
        "lower-bulk-work",
        l.procs.as_ref().unwrap(),
        l.bulk_marks.as_ref().unwrap(),
        &l
    )
    .is_empty());
    assert!(judge("lower-bulk-work", &l, 12).is_keep());
    l.bulk_marks = None;
    assert!(judge("lower-bulk-work", &l, 12).is_keep());
}

#[test]
fn an_unknown_user_is_a_keep() {
    let mut l = look(Some((false, true)));
    l.user_id = None;
    assert!(judge("lower-bulk-work", &l, 12).is_keep());
}

#[test]
fn a_cool_mac_resumes_only_a_stopped_run() {
    let mut l = look(Some((false, false)));
    assert!(find("resume-bulk-work", l.procs.as_ref().unwrap(), &marks(), &l).is_empty());
    for q in l.procs.as_mut().unwrap().iter_mut().filter(|q| q.pid >= 11) {
        q.stopped = true;
    }
    assert!(matches!(
        judge("resume-bulk-work", &l, 12),
        Verdict::Remove(_)
    ));
    assert!(judge("lower-bulk-work", &l, 12).is_keep());
}
