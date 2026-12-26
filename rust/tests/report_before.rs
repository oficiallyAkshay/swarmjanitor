//! `report --before` of the Rust build against the Node build: the same text and the same JSON for the same old logs.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use swarmjanitor::cli::{dispatch, Ctx};

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-before-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn put(home: &Path, rel: &str, lines: &[&str]) {
    let p = home.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, lines.join("\n") + "\n").unwrap();
}

fn plant(home: &Path) {
    put(
        home,
        ".virama/log.jsonl",
        &[
            r#"{"at":"2026-12-10T08:00:00.000Z","action":"verdict","verdict":"hot","cause":"memory"}"#,
            r#"{"at":"2026-12-10T08:05:00.000Z","action":"verdict","verdict":"cool","cause":null}"#,
            r#"{"at":"2026-12-15T10:00:00.000Z","action":"verdict","verdict":"hot","cause":"memory"}"#,
            r#"{"at":"2026-12-15T10:00:01.000Z","action":"pause-bulk","result":"paused","processes":3}"#,
            r#"{"at":"2026-12-15T10:00:02.000Z","action":"end-dead-work","result":"ended orphan","processes":2}"#,
            r#"{"at":"2026-12-15T10:00:03.000Z","action":"end-idle-tool-servers","result":"ended","processes":4}"#,
            r#"{"at":"2026-12-15T10:00:04.000Z","action":"end-leftover-tests","result":"dry-run","processes":9}"#,
            r#"{"at":"2026-12-15T10:04:10.000Z","action":"verdict","verdict":"cool","cause":null}"#,
            "null",
            "not json",
            r#"{"at":"2026-12-16T09:00:00.000Z","action":"verdict","verdict":"hot","cause":"cpu"}"#,
            r#"{"at":"2026-12-16T09:00:02.000Z","action":"safety-check","alert":true}"#,
            r#"{"at":"2026-12-16T11:00:00.000Z","action":"start"}"#,
            r#"{"at":"2026-12-17T12:00:00.000Z","action":"verdict","verdict":"hot","cause":"memory"}"#,
            r#"{"at":"2026-12-17T12:00:30.000Z","action":"verdict","verdict":"cool","cause":null}"#,
            r#"{"at":"2026-12-21T01:00:00.000Z","action":"reading"}"#,
        ],
    );
    put(
        home,
        ".trash-panda/removals.jsonl",
        &[
            r#"{"at":"2026-12-15T10:00:00.000Z","kind":"cache","bytes":1073741824}"#,
            r#"{"at":"2026-12-15T11:00:00.000Z","kind":"cache","bytes":2147483648}"#,
            r#"{"at":"2026-12-16T11:00:00.000Z","kind":"build","bytes":"x"}"#,
            r#"{"at":"2026-12-16T12:00:00.000Z","kind":"temp","bytes":5}"#,
        ],
    );
    put(
        home,
        ".trash-panda/history.jsonl",
        &[
            r#"{"startedAt":"2026-12-15T10:00:00.000Z","freeBefore":9000000000,"freeAfter":12000000000,"warnings":[]}"#,
            r#"{"finishedAt":"2026-12-16T10:00:00.000Z","freeBefore":5000000000,"freeAfter":6000000000,"warnings":["low"]}"#,
        ],
    );
    put(
        home,
        ".trash-panda/events.jsonl",
        &[r#"{"at":"2026-12-17T10:00:00.000Z","freeBytes":4000000000}"#],
    );
}

fn rust(home: &Path, args: &[&str]) -> (i32, String, String) {
    let dir = home.join(".swarmjanitor");
    let c = Ctx {
        dir: &dir,
        now_ms: 1_798_000_000_000,
        metrics_env_off: false,
        ppid: 1,
    };
    let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut o, mut e) = (String::new(), String::new());
    let code = dispatch(&a, &c, &mut o, &mut e);
    (code, o, e)
}

fn node(home: &Path, args: &[&str]) -> Option<(i32, String, String)> {
    let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../bin/swarmjanitor.mjs");
    let r = Command::new("node")
        .arg(bin)
        .args(args)
        .env("HOME", home)
        .env("SWARMJANITOR_PLATFORM", "darwin")
        .output()
        .ok()?;
    Some((
        r.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&r.stdout).into_owned(),
        String::from_utf8_lossy(&r.stderr).into_owned(),
    ))
}

#[test]
fn the_before_report_equals_nodes_text_and_json() {
    let home = temp("parity");
    plant(&home);
    let cases: [&[&str]; 8] = [
        &[
            "report",
            "--before",
            "--from",
            "2026-12-14",
            "--to",
            "2026-12-21",
        ],
        &[
            "report",
            "--before",
            "--from",
            "2026-12-14",
            "--to",
            "2026-12-21",
            "--json",
        ],
        &["report", "--before", "--from", "2026-12-14"],
        &[
            "report",
            "--before",
            "--to",
            "2026-12-21T09:00:00-05:00",
            "--json",
        ],
        &[
            "report",
            "--before",
            "--from",
            "2026-12-16T00:00:00Z",
            "--to",
            "2026-12-17T00:00:00Z",
        ],
        &[
            "report",
            "--before",
            "--from",
            "2026-01-01",
            "--to",
            "2026-01-08",
        ],
        &[
            "report",
            "--before",
            "--from",
            "2026-12-20",
            "--to",
            "2026-12-14",
        ],
        &["report", "--before", "--from", "nope"],
    ];
    for args in cases {
        let Some(n) = node(&home, args) else {
            eprintln!("no node here: parity not compared");
            return;
        };
        let r = rust(&home, args);
        assert_eq!((&r.0, &r.1, &r.2), (&n.0, &n.1, &n.2), "args {args:?}");
    }
    // No logs at all, and no flag.
    let empty = temp("empty");
    for args in [
        &["report", "--before", "--from", "2026-12-14"][..],
        &["report"][..],
    ] {
        if let Some(n) = node(&empty, args) {
            assert_eq!(rust(&empty, args), n, "{args:?}");
        }
    }
}
