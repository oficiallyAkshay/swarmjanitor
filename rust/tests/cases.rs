//! The recorded cases of `test/cases/*.json`: what the Node engine judges, as data. Each process case whose rule is
//! ported must give the same verdict, act and reason here. A rule not ported must keep every item it is given.

use std::fs;

use swarmjanitor::bulk::{self, Marks};
use swarmjanitor::jsonv::{self, Value};
use swarmjanitor::owners::board::Board;
use swarmjanitor::owners::SessionMarks;
use swarmjanitor::rulejudge::{judge_process, not_ported, rule, HeadlessJob, Look};
use swarmjanitor::shapes::{find, FindCtx, OpenFile, PORTED};
use swarmjanitor::types::{Process, Verdict};

const NOW: i64 = 1_800_000_000_000;
const MINUTE: i64 = 60_000;
const USER: u32 = 501;

fn cases() -> Vec<Value> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../test/cases");
    let mut files: Vec<_> = fs::read_dir(dir)
        .expect("test/cases")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    files
        .iter()
        .flat_map(|f| {
            jsonv::parse(&fs::read_to_string(f).expect("read"))
                .expect("valid json")
                .arr()
                .to_vec()
        })
        .collect()
}

fn world(c: &Value) -> Vec<Process> {
    let now = c.get("now").and_then(Value::num).map_or(NOW, |n| n as i64);
    c.get("processes")
        .map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .map(|p| {
            let age = p.get("ageMinutes").and_then(Value::num).unwrap_or(120.0);
            let other = p.get("other").and_then(Value::bool).unwrap_or(false);
            Process {
                pid: p.get("pid").and_then(Value::num).unwrap_or(0.0) as i32,
                ppid: p.get("ppid").and_then(Value::num).unwrap_or(0.0) as i32,
                uid: if other { USER + 1 } else { USER },
                started_ms: now - (age * MINUTE as f64) as i64,
                stopped: p
                    .get("state")
                    .and_then(Value::str)
                    .is_some_and(|s| s.starts_with('T')),
                command: p
                    .get("command")
                    .and_then(Value::str)
                    .unwrap_or("")
                    .to_string(),
                ..Process::default()
            }
        })
        .collect()
}

fn heat(c: &Value, key: &str) -> bool {
    c.get("heat")
        .and_then(|h| h.get(key))
        .and_then(Value::bool)
        .unwrap_or(false)
}

/// The recorded open files of each process; a case that records none leaves them unread.
fn open_files(c: &Value) -> Option<std::collections::HashMap<i32, Vec<OpenFile>>> {
    let Value::Obj(m) = c.get("openFiles")? else {
        return None;
    };
    Some(
        m.iter()
            .map(|(k, v)| {
                let s =
                    |f: &Value, n: &str| f.get(n).and_then(Value::str).unwrap_or("").to_string();
                let files = v
                    .arr()
                    .iter()
                    .map(|f| OpenFile {
                        kind: s(f, "type"),
                        dev: s(f, "dev"),
                        name: s(f, "name"),
                    })
                    .collect();
                (k.parse().unwrap(), files)
            })
            .collect(),
    )
}

/// The recorded session marks of each process.
fn marks(c: &Value) -> std::collections::HashMap<i32, SessionMarks> {
    let Some(Value::Obj(m)) = c.get("owners") else {
        return Default::default();
    };
    m.iter()
        .map(|(k, v)| {
            (
                k.parse().unwrap(),
                SessionMarks {
                    pid: v.get("pid").and_then(Value::num).map(|n| n as i32),
                    session: v.get("session").and_then(Value::str).map(str::to_string),
                },
            )
        })
        .collect()
}

fn look(c: &Value, procs: Vec<Process>) -> Look {
    let mut tcp = std::collections::HashMap::new();
    if let Some(Value::Obj(m)) = c.get("tcp") {
        for (k, v) in m {
            let flag = |n: &str| v.get(n).and_then(Value::num).unwrap_or(0.0) != 0.0;
            tcp.insert(k.parse().unwrap(), (flag("listening"), flag("connected")));
        }
    }
    let quiet = c.get("quietMinutes").and_then(Value::num).unwrap_or(0.0);
    let quiet_ms = procs
        .iter()
        .map(|p| (p.pid, (quiet * MINUTE as f64) as i64))
        .collect();
    let boards = c
        .get("boards")
        .map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .map(|b| Board {
            worktrees: b.get("worktrees").and_then(Value::str).unwrap_or("").into(),
            work: None,
            runs: b
                .get("runs")
                .map(Value::arr)
                .unwrap_or(&[])
                .iter()
                .map(|r| {
                    (
                        r.get("id").and_then(Value::str).unwrap_or("").to_string(),
                        r.get("state")
                            .and_then(Value::str)
                            .unwrap_or("")
                            .to_string(),
                    )
                })
                .collect(),
            tickets: Vec::new(),
        })
        .collect();
    let headless = c
        .get("headless")
        .map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .map(|h| {
            let pid = h.get("pid").and_then(Value::num).unwrap() as i32;
            let wrote = h.get("wroteMinutesAgo").and_then(Value::num).unwrap_or(0.0);
            let started = procs
                .iter()
                .find(|p| p.pid == pid)
                .map_or(0, |p| p.started_ms);
            let now = c.get("now").and_then(Value::num).map_or(NOW, |n| n as i64);
            let quiet_ms = (now - started).min((wrote * MINUTE as f64) as i64);
            let cwd = h.get("cwd").and_then(Value::str).map(str::to_string);
            (pid, HeadlessJob { cwd, quiet_ms })
        })
        .collect();
    let watched = procs
        .iter()
        .filter(|p| {
            c.get("processes")
                .map(Value::arr)
                .unwrap_or(&[])
                .iter()
                .any(|q| {
                    q.get("pid").and_then(Value::num) == Some(p.pid as f64)
                        && q.get("state")
                            .and_then(Value::str)
                            .is_some_and(|s| s.contains('+'))
                })
                || c.get("foreground")
                    .map(Value::arr)
                    .unwrap_or(&[])
                    .iter()
                    .any(|f| f.num() == Some(p.pid as f64))
        })
        .map(|p| p.pid)
        .collect();
    let text = |n: &str| {
        c.get("marks")
            .and_then(|m| m.get(n))
            .and_then(Value::str)
            .unwrap_or("")
            .to_string()
    };
    Look {
        bulk_marks: Some(Marks {
            bulk: text("bulk"),
            never_touch: text("neverTouch"),
            lower_only: None,
            lower_only_under: text("lowerOnlyUnder"),
            pause_foreground: false,
        }),
        heat: Some((heat(c, "memHot"), heat(c, "cpuHot"))),
        listening: Some(Default::default()),
        watched,
        boards,
        headless,
        tcp,
        quiet_ms,
        procs: Some(procs),
        marks: Some(marks(c)),
        launchd_pids: Some(Default::default()),
        sessions_readable: true,
        mem_long: c.get("memSpell").and_then(Value::bool).unwrap_or(false),
        user_id: Some(USER),
        now_ms: c.get("now").and_then(Value::num).map_or(NOW, |n| n as i64),
        home: "/Users/test".into(),
        ..Look::default()
    }
}

#[test]
fn every_ported_process_case_gives_the_verdict_rule_and_reason_of_node() {
    let mut ran = 0;
    for c in cases().iter().filter(|c| c.get("tree").is_none()) {
        let name = c.get("rule").and_then(Value::str).unwrap();
        if !PORTED.contains(&name) {
            continue;
        }
        let id = c.get("id").and_then(Value::str).unwrap();
        let procs = world(c);
        let l = look(c, procs.clone());
        let ctx = FindCtx {
            scratch_root: Some("/var/scratch/claude-501".into()),
            temp_roots: vec!["/tmp".into()],
            boards: l.boards.clone(),
            headless_pids: l.headless.keys().copied().collect(),
            hot: heat(c, "memHot") || heat(c, "cpuHot"),
            now_ms: l.now_ms,
            idle_minutes: 10.0,
            open_files: open_files(c),
            never_touch_set: false,
            mem_hot: heat(c, "memHot"),
            marks: l.marks.clone(),
            launchd_pids: l.launchd_pids.clone(),
        };
        let found = if name.ends_with("-bulk-work") {
            bulk::find(name, &procs, l.bulk_marks.as_ref().unwrap(), &l)
        } else {
            find(name, &procs, &ctx)
        };
        for e in c.get("expect").unwrap().arr() {
            let pid = e.get("pid").and_then(Value::num).unwrap() as i32;
            let p = found
                .iter()
                .find(|p| p.pid == pid)
                .unwrap_or_else(|| panic!("{id}: {pid} is not found"));
            let got = judge_process(name, p, &l);
            match e.get("verdict").and_then(Value::str).unwrap() {
                "go" => {
                    assert!(
                        matches!(got, Verdict::Remove(_)),
                        "{id}: {pid} gave {got:?}"
                    );
                    assert_eq!(
                        e.get("act").and_then(Value::str),
                        Some(rule(name).unwrap().act.as_str()),
                        "{id}"
                    );
                }
                _ => assert_eq!(
                    got,
                    Verdict::Keep(e.get("reason").and_then(Value::str).unwrap().to_string()),
                    "{id}: {pid}"
                ),
            }
            ran += 1;
        }
        let mut left: Vec<i32> = procs
            .iter()
            .map(|p| p.pid)
            .filter(|pid| !found.iter().any(|f| f.pid == *pid))
            .collect();
        left.sort();
        let want: Vec<i32> = c
            .get("left")
            .unwrap()
            .arr()
            .iter()
            .map(|v| v.num().unwrap() as i32)
            .collect();
        assert_eq!(left, want, "{id}: the processes the rule leaves");
    }
    assert!(ran >= 30, "the cases ran: {ran}");
}

#[test]
fn a_rule_not_ported_keeps_every_process_it_is_given() {
    let names = not_ported();
    assert!(!names.contains(&"worktrees") && !names.contains(&"dead-test-runs"));
    for c in cases().iter().filter(|c| c.get("tree").is_none()) {
        let name = c.get("rule").and_then(Value::str).unwrap();
        if PORTED.contains(&name) {
            continue;
        }
        let procs = world(c);
        let l = look(c, procs.clone());
        for p in &procs {
            assert!(
                judge_process(name, p, &l).is_keep(),
                "{name}: {} must stay",
                p.pid
            );
        }
    }
}
