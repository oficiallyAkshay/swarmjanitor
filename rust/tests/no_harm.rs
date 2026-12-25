//! The preview build has no code path that ends a process or removes a folder, writes the verdict or status
//! file, or starts a program. The source scan fails the build when such a call appears; the run test shows the
//! binary leaves nothing in the settings folder but its own lock and `rust-report.json`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const FORBIDDEN: &[&str] = &[
    "remove_dir",
    "remove_file",
    "fs::remove",
    "unlink",
    "rmdir",
    "kill",
    "SIGTERM",
    "SIGKILL",
    "SIGSTOP",
    "libc::",
    "process::Command",
    "Command::new",
    "fs::write",
    "File::create",
    "fs::rename",
    "fs::copy",
    "set_permissions",
    "exit_group",
];

/// The words of `FORBIDDEN` that only writing a file needs. `src/cachefile.rs` alone may use them, to write the Node
/// `cache.json` through a temporary file and a rename; every other source file is scanned for all of them.
const WRITING: &[&str] = &["fs::write", "File::create", "fs::rename"];
const CACHE_WRITER: &str = "cachefile.rs";

fn forbidden_in(text: &str) -> Option<&'static str> {
    FORBIDDEN.iter().find(|w| text.contains(**w)).copied()
}

fn forbidden_in_file(file: &Path, text: &str) -> Option<&'static str> {
    let writer = file.file_name().is_some_and(|n| n == CACHE_WRITER);
    FORBIDDEN
        .iter()
        .filter(|w| !(writer && WRITING.contains(w)))
        .find(|w| text.contains(**w))
        .copied()
}

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

#[test]
fn no_source_file_can_end_a_process_or_remove_a_folder() {
    let mut files = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut files,
    );
    // The trial programs under src/bin measure and are not the engine.
    files.retain(|f| !f.components().any(|c| c.as_os_str() == "bin"));
    assert!(files.len() >= 10, "the scan found too few files: {files:?}");
    for file in files {
        let text = fs::read_to_string(&file).unwrap();
        // A unit-test module is not shipped; it cleans its own temp folders.
        let shipped = text.split("#[cfg(test)]").next().unwrap();
        assert_eq!(
            forbidden_in_file(&file, shipped),
            None,
            "{} holds a forbidden call",
            file.display()
        );
    }
}

#[test]
fn the_scan_sees_a_planted_call() {
    // The scan is only worth something if it fires: the same check on a planted line.
    let planted = "fn f() { std::fs::remove_dir_all(\"/x\"); }";
    assert_eq!(forbidden_in(planted), Some("remove_dir"));
    assert_eq!(forbidden_in("unsafe { libc::kill(1, 9) }"), Some("kill"));
    assert_eq!(forbidden_in("fn f() { let _ = 1 + 1; }"), None);
}

#[test]
fn the_crate_has_no_dependency() {
    let manifest =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml")).unwrap();
    let deps = manifest
        .split("[dependencies]")
        .nth(1)
        .unwrap()
        .split("\n[")
        .next()
        .unwrap();
    let live: Vec<&str> = deps
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .collect();
    assert!(
        live.is_empty(),
        "docs/rust.md allows `libc` only, with a measured gain: {live:?}"
    );
}

#[test]
fn a_run_leaves_only_its_lock_and_its_report_in_the_settings_folder() {
    let dir = std::env::temp_dir().join(format!("sj-rs-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("verdict"), "cool\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .args(["--dir", dir.to_str().unwrap(), "--turns", "1"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("\"event\":\"start\"") && text.contains("\"event\":\"stop\""),
        "{text}"
    );
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["rust-report.json", "rust.lock", "verdict"]);
    let report = fs::read_to_string(dir.join("rust-report.json")).unwrap();
    for key in [
        "\"footprintBytes\":",
        "\"cpuMs\":",
        "\"programsStarted\":0",
        "\"acts\":0",
        "\"differs\":0",
        "\"turns\":1",
    ] {
        assert!(report.contains(key), "{key} missing in {report}");
    }
    assert_eq!(report.lines().count(), 1);
    assert_eq!(fs::read_to_string(dir.join("verdict")).unwrap(), "cool\n");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_second_engine_exits_while_the_first_holds_the_lock() {
    let dir = std::env::temp_dir().join(format!("sj-rs-lock-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut first = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .args(["--dir", dir.to_str().unwrap(), "--turns", "3"])
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    // Wait for the first to take the lock: the lock file appears when it does.
    for _ in 0..100 {
        if dir.join("rust.lock").exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let second = Command::new(env!("CARGO_BIN_EXE_swarmjanitor-rs"))
        .args(["--dir", dir.to_str().unwrap(), "--turns", "1"])
        .output()
        .unwrap();
    assert!(String::from_utf8(second.stdout)
        .unwrap()
        .contains("already running"));
    first.wait().unwrap();
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn only_the_cache_part_writes_and_it_writes_only_the_cache_file() {
    let planted = "fn f() { std::fs::write(\"/x\", b\"\"); }";
    assert_eq!(
        forbidden_in_file(Path::new("src/walk.rs"), planted),
        Some("fs::write")
    );
    assert_eq!(
        forbidden_in_file(Path::new("src/cachefile.rs"), planted),
        None
    );
    let src =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("src/cachefile.rs")).unwrap();
    let code = src.split("#[cfg(test)]").next().unwrap();
    // Every path it opens or renames to is the cache file or its temporary copy.
    assert!(code.contains("cache.json.tmp-") && code.contains("fs::rename(&tmp, file)"));
    assert!(!code.contains("status.json") && !code.contains("hot.json"));
}
