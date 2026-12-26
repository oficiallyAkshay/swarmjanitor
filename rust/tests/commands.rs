//! The commands of the Rust build against the Node build: the table has every command Node dispatches, `help`
//! and the other prints equal Node's byte for byte on the same settings folder, and with metrics off nothing is sent.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use swarmjanitor::cli::{dispatch, help, metrics_on, parse_iso, Ctx, COMMANDS};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn temp(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-cmd-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn node_bin() -> String {
    fs::read_to_string(root().join("bin/swarmjanitor.mjs")).unwrap()
}

/// The rows of `COMMANDS` in the Node file: (name, usage, description).
fn node_rows() -> Vec<(String, String, String)> {
    let text = node_bin();
    let mut rows = Vec::new();
    for line in text
        .lines()
        .filter(|l| l.trim_start().starts_with("{ name: \""))
    {
        let f = |key: &str| -> String {
            let at = line.find(&format!("{key}: \"")).unwrap() + key.len() + 3;
            line[at..].split('"').next().unwrap().to_string()
        };
        rows.push((f("name"), f("usage"), f("description")));
    }
    rows
}

#[test]
fn every_command_of_the_node_build_has_a_row_here() {
    let node = node_rows();
    assert!(
        node.len() >= 15,
        "the scan found too few Node commands: {node:?}"
    );
    for (name, usage, description) in &node {
        let row = COMMANDS.iter().find(|c| c.name == name);
        let row = row.unwrap_or_else(|| panic!("the Rust build lacks the command {name}"));
        assert_eq!(&row.usage, usage, "{name}: usage");
        assert_eq!(&row.description, description, "{name}: description");
    }
    assert_eq!(
        COMMANDS.len(),
        node.len(),
        "the Rust build has a command Node lacks"
    );
}

#[test]
fn every_command_the_node_file_dispatches_is_in_the_table() {
    let text = node_bin();
    let mut seen = 0;
    for part in text.split("command === \"").skip(1) {
        let name = part.split('"').next().unwrap();
        assert!(
            COMMANDS.iter().any(|c| c.name == name),
            "dispatched but not in the Rust table: {name}"
        );
        seen += 1;
    }
    assert!(seen >= 10, "{seen}");
}

fn ctx<'a>(dir: &'a Path, now: i64) -> Ctx<'a> {
    Ctx {
        dir,
        now_ms: now,
        metrics_env_off: false,
        ppid: 4242,
    }
}

fn go(args: &[&str], c: &Ctx) -> (i32, String, String) {
    let a: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    let (mut o, mut e) = (String::new(), String::new());
    let code = dispatch(&a, c, &mut o, &mut e);
    (code, o, e)
}

#[test]
fn a_command_not_ported_says_so_and_an_unknown_one_is_refused() {
    let d = temp("unported");
    let c = ctx(&d, 0);
    for name in [
        "explain",
        "preview",
        "setup",
        "retire",
        "update",
        "api-standin",
        "load-check",
    ] {
        let (code, out, err) = go(&[name], &c);
        assert_eq!((code, out.as_str()), (69, ""), "{name}");
        assert!(err.contains("not in the Rust build yet"), "{err}");
    }
    // `report` with no window flag is refused as Node refuses it; `--before` is answered.
    let (code, _, err) = go(&["report"], &c);
    assert_eq!(code, 64);
    assert!(err.contains("report needs --since"), "{err}");
    let (code, _, err) = go(&["nope"], &c);
    assert_eq!(code, 64);
    assert!(err.contains("unknown command nope"));
}

#[test]
fn with_metrics_off_nothing_is_sent_and_the_switch_is_kept() {
    let d = temp("metrics");
    let c = ctx(&d, 0);
    assert!(!metrics_on(&d, false), "off until a person turns it on");
    let (_, out, _) = go(&["metrics"], &c);
    assert!(out.starts_with("Metrics are off."), "{out}");
    go(&["metrics", "on"], &c);
    assert!(metrics_on(&d, false));
    assert!(!metrics_on(&d, true), "SWARMJANITOR_METRICS=off wins");
    fs::write(d.join("metrics-id"), "x").unwrap();
    let (_, out, _) = go(&["metrics", "off"], &c);
    assert!(out.starts_with("Metrics are off."));
    assert!(!d.join("metrics-id").exists());
    assert_eq!(go(&["metrics", "maybe"], &c).0, 64);
    // This build holds no way to send: the source names no network call, so off and on alike send nothing.
    for name in ["cli.rs", "clifiles.rs"] {
        let src = fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(name))
            .unwrap();
        let shipped = src.split("#[cfg(test)]").next().unwrap();
        for w in ["TcpStream", "UdpSocket", "curl", "TcpListener"] {
            assert!(!shipped.contains(w), "{name} names {w}");
        }
    }
}

#[test]
fn session_end_and_resume_write_what_node_writes() {
    let d = temp("files");
    let c = ctx(&d, 0);
    assert_eq!(go(&["session-end", "--pid", "77"], &c).0, 0);
    assert!(d.join("ended/77").exists());
    assert_eq!(go(&["session-end"], &c).0, 0);
    assert!(d.join("ended/4242").exists(), "the default is the parent");
    assert_eq!(go(&["session-end", "--pid", "x"], &c).0, 64);
    let (_, out, _) = go(&["resume"], &c);
    assert!(out.contains("nothing to resume"));
    fs::write(d.join("halt"), "t").unwrap();
    let (_, out, _) = go(&["resume"], &c);
    assert_eq!(out, "Removals are no longer stopped.\n");
    assert!(!d.join("halt").exists());
}

#[test]
fn the_iso_reader_agrees_with_the_writer() {
    for ms in [0_i64, 1_700_000_123_456, 1_798_284_031_545, 951_782_400_000] {
        assert_eq!(parse_iso(&swarmjanitor::log::iso(ms)), Some(ms));
    }
    assert_eq!(parse_iso("2026-12-26"), None);
}

/// Node's answer to the same command on the same settings folder (HOME), or `None` with no node here.
fn node(home: &Path, args: &[&str]) -> Option<(i32, String, String)> {
    let r = Command::new("node")
        .arg(root().join("bin/swarmjanitor.mjs"))
        .args(args)
        .env("HOME", home)
        .env("SWARMJANITOR_PLATFORM", "darwin")
        .env_remove("SWARMJANITOR_METRICS")
        .output()
        .ok()?;
    Some((
        r.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&r.stdout).into_owned(),
        String::from_utf8_lossy(&r.stderr).into_owned(),
    ))
}

#[test]
fn the_prints_equal_nodes_on_the_same_settings_folder() {
    let home = temp("parity");
    let dir = home.join(".swarmjanitor");
    fs::create_dir_all(&dir).unwrap();
    let now = swarmjanitor::log::now_ms();
    let at = |ago_h: i64| swarmjanitor::log::iso(now - ago_h * 3_600_000);
    let hist = [
        format!("{{\"at\":\"{}\",\"loop\":\"slow\",\"rules\":{{\"temp\":{{\"candidates\":3,\"goes\":2}},\"zed\":{{\"candidates\":0,\"goes\":0}}}}}}", at(5)),
        format!("{{\"at\":\"{}\",\"loop\":\"fast\",\"rules\":{{\"idle\":{{\"candidates\":1,\"goes\":1}}}}}}", at(3)),
        "not json".to_string(),
        format!("{{\"at\":\"{}\",\"loop\":\"slow\",\"rules\":{{\"temp\":{{\"candidates\":5,\"goes\":0}}}}}}", at(1)),
        format!("{{\"at\":\"{}\",\"loop\":\"slow\",\"rules\":{{\"old\":{{\"candidates\":9,\"goes\":9}}}}}}", at(24 * 30)),
    ];
    fs::write(dir.join("history.jsonl"), hist.join("\n") + "\n").unwrap();
    fs::write(dir.join("services-acted.json"), "{\"at\":\"2026-12-01T00:00:00.000Z\",\"off\":[{\"label\":\"a\",\"ran\":true}],\"paused\":[],\"slowed\":[],\"system\":[\"x\",\"y\"]}\n").unwrap();
    let c = Ctx {
        dir: &dir,
        now_ms: now,
        metrics_env_off: false,
        ppid: 1,
    };
    let cases: [&[&str]; 12] = [
        &[],
        &["help"],
        &["--help"],
        &["-h"],
        &["--version"],
        &["stats"],
        &["stats", "--days", "1"],
        &["stats", "--days", "0"],
        &["services"],
        &["services", "bogus"],
        &["metrics"],
        &["bogus"],
    ];
    let mut compared = 0;
    for args in cases {
        let Some(n) = node(&home, args) else {
            eprintln!("no node here: parity not compared");
            return;
        };
        let (code, out, err) = go(args, &c);
        assert_eq!((code, &out, &err), (n.0, &n.1, &n.2), "args {args:?}");
        compared += 1;
    }
    assert_eq!(compared, 12);
    assert!(help().starts_with("swarmjanitor "));
}

#[test]
fn the_engine_command_shows_and_sets_the_setting_and_keeps_the_other_settings() {
    let d = temp("engine");
    let c = ctx(&d, 0);
    assert_eq!(
        go(&["engine"], &c),
        (0, "node\n".to_string(), String::new())
    );
    fs::write(d.join("settings.json"), r#"{"autoUpdate":true}"#).unwrap();
    assert_eq!(go(&["engine", "rust"], &c).1, "rust\n");
    assert_eq!(go(&["engine"], &c).1, "rust\n");
    let text = fs::read_to_string(d.join("settings.json")).unwrap();
    assert!(
        text.contains("\"autoUpdate\":true") && text.contains("\"engine\":\"rust\""),
        "{text}"
    );
    assert_eq!(go(&["engine", "node"], &c).1, "node\n");
    let (code, _, err) = go(&["engine", "both"], &c);
    assert_eq!(code, 64);
    assert!(err.contains("node, rust or nothing"));
    assert!(!d.join("act.lease").exists());
}
