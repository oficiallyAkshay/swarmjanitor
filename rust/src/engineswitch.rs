//! The `engine` setting: which engine cleans, "node" or "rust" (default "node"). Port of `src/engine-switch.mjs`; the
//! two follow one protocol. Both read `settings.json` again at the moment of each act, under one lease (`act.lease`,
//! made with an exclusive create and holding the process id of its holder), and act only when the setting names them.
//! The switch writes the setting under the same lease, so it waits for the act in progress, and once it returns the
//! other engine starts no act. This file and `act.rs` are the only ones that remove, signal or write outside the
//! settings files the other modules keep (`tests/no_harm.rs` scans for it).

use crate::json::{parse, Json};
use crate::settings::SETTINGS_FILE;
use crate::sys;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

pub const LEASE_FILE: &str = "act.lease";
/// A lease older than this is stale, whatever process id it holds.
pub const LEASE_STALE: Duration = Duration::from_secs(5 * 60);
pub const LEASE_WAIT: Duration = Duration::from_secs(30);
const POLL: Duration = Duration::from_millis(25);

/// The engines the setting names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Node,
    Rust,
}

impl Engine {
    pub fn name(self) -> &'static str {
        match self {
            Engine::Node => "node",
            Engine::Rust => "rust",
        }
    }

    pub fn parse(name: &str) -> Option<Engine> {
        match name {
            "node" => Some(Engine::Node),
            "rust" => Some(Engine::Rust),
            _ => None,
        }
    }
}

/// The engine named in the text of `settings.json`: Rust only when it says so exactly; anything else is Node.
pub fn engine_in(text: &str) -> Engine {
    match parse(text)
        .as_ref()
        .and_then(|j| j.get("engine"))
        .and_then(Json::as_str)
    {
        Some("rust") => Engine::Rust,
        _ => Engine::Node,
    }
}

/// The engine named in `settings.json` of `dir`, read now; a missing or unreadable file is Node.
pub fn read_engine(dir: &Path) -> Engine {
    std::fs::read_to_string(dir.join(SETTINGS_FILE)).map_or(Engine::Node, |t| engine_in(&t))
}

/// Why an act did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refused {
    /// The setting names the other engine.
    OtherEngine(Engine),
    /// The lease stayed held for the whole wait.
    LeaseHeld,
    Io(String),
}

impl Refused {
    pub fn why(&self) -> String {
        match self {
            Refused::OtherEngine(e) => format!("the engine setting names {}", e.name()),
            Refused::LeaseHeld => "another act holds the lease".to_string(),
            Refused::Io(e) => format!("the lease cannot be taken: {e}"),
        }
    }
}

fn take_lease(dir: &Path) -> Result<bool, std::io::Error> {
    use std::io::Write;
    let file = dir.join(LEASE_FILE);
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&file)
    {
        Ok(mut f) => {
            writeln!(f, "{}", std::process::id())?;
            return Ok(true);
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    // A lease whose holder is gone, or that is too old to be one act, is dropped.
    let holder = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| t.trim().parse::<i32>().ok());
    let old = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age > LEASE_STALE);
    let own = std::process::id() as i32;
    if old || holder.is_some_and(|h| h != own && !sys::signal_alive(h)) {
        let _ = std::fs::remove_file(&file);
    }
    Ok(false)
}

/// Runs `f` under the lease when `settings.json` of `dir` names `engine` now (`None` asks for no such check).
pub fn with_lease<T>(
    dir: &Path,
    engine: Option<Engine>,
    wait: Duration,
    f: impl FnOnce() -> T,
) -> Result<T, Refused> {
    let start = Instant::now();
    loop {
        match take_lease(dir) {
            Ok(true) => break,
            Ok(false) if start.elapsed() >= wait => return Err(Refused::LeaseHeld),
            Ok(false) => std::thread::sleep(POLL),
            Err(e) => return Err(Refused::Io(e.to_string())),
        }
    }
    let named = read_engine(dir);
    let out = match engine {
        Some(e) if e != named => Err(Refused::OtherEngine(named)),
        _ => Ok(f()),
    };
    let _ = std::fs::remove_file(dir.join(LEASE_FILE));
    out
}

/// Sets `engine` in `settings.json` of `dir`, keeping every other key, under the lease. Gives whether it changed.
/// A settings file that is not a JSON object is never overwritten.
pub fn set_engine(dir: &Path, to: Engine, wait: Duration) -> Result<bool, String> {
    let file = dir.join(SETTINGS_FILE);
    with_lease(dir, None, wait, || {
        let mut members = match std::fs::read_to_string(&file) {
            Ok(text) => match parse(&text) {
                Some(Json::Obj(m)) => m,
                _ => {
                    return Err(
                        "settings.json is not a JSON object: it is left as it is".to_string()
                    )
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("settings.json is not read: {e}")),
        };
        let before = members
            .iter()
            .find(|(k, _)| k == "engine")
            .map_or(Engine::Node, |(_, v)| {
                if v.as_str() == Some("rust") {
                    Engine::Rust
                } else {
                    Engine::Node
                }
            });
        let value = Json::Str(to.name().to_string());
        match members.iter_mut().find(|(k, _)| k == "engine") {
            Some(slot) => slot.1 = value,
            None => members.push(("engine".to_string(), value)),
        }
        let tmp = dir.join(format!("{SETTINGS_FILE}.tmp-{}", std::process::id()));
        std::fs::write(&tmp, format!("{}\n", Json::Obj(members).render()))
            .and_then(|()| std::fs::rename(&tmp, &file))
            .map_err(|e| {
                let _ = std::fs::remove_file(&tmp);
                e.to_string()
            })?;
        Ok(before != to)
    })
    .map_err(|r| r.why())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sj-es-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn no_file_a_bad_value_or_bad_json_all_mean_node() {
        let d = scratch("read");
        assert_eq!(read_engine(&d), Engine::Node);
        for (text, want) in [
            (r#"{"engine":"Rust"}"#, Engine::Node),
            ("{", Engine::Node),
            (r#"{"engine":3}"#, Engine::Node),
            (r#"{"engine":"rust"}"#, Engine::Rust),
        ] {
            std::fs::write(d.join(SETTINGS_FILE), text).unwrap();
            assert_eq!(read_engine(&d), want, "{text}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn an_act_runs_only_while_the_setting_names_its_engine_and_lets_go_of_the_lease() {
        let d = scratch("gate");
        std::fs::write(d.join(SETTINGS_FILE), r#"{"engine":"node"}"#).unwrap();
        let refused = with_lease(&d, Some(Engine::Rust), Duration::from_millis(50), || 1);
        assert_eq!(refused, Err(Refused::OtherEngine(Engine::Node)));
        assert_eq!(set_engine(&d, Engine::Rust, LEASE_WAIT), Ok(true));
        assert_eq!(
            with_lease(&d, Some(Engine::Rust), Duration::from_millis(50), || 7),
            Ok(7)
        );
        assert!(!d.join(LEASE_FILE).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_stale_lease_is_dropped_and_a_live_one_is_waited_for_then_refused() {
        let d = scratch("lease");
        std::fs::write(d.join(LEASE_FILE), "999999999\n").unwrap();
        assert_eq!(with_lease(&d, None, Duration::from_millis(50), || 1), Ok(1));
        // The parent of the test process is alive and is not this process.
        std::fs::write(d.join(LEASE_FILE), format!("{}\n", sys::parent_pid())).unwrap();
        assert_eq!(
            with_lease(&d, None, Duration::from_millis(60), || 1),
            Err(Refused::LeaseHeld)
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn two_acts_never_overlap_while_the_setting_changes() {
        use std::sync::atomic::{AtomicI32, Ordering};
        use std::sync::Arc;
        let d = scratch("overlap");
        std::fs::write(d.join(SETTINGS_FILE), r#"{"engine":"rust"}"#).unwrap();
        let inside = Arc::new(AtomicI32::new(0));
        let worst = Arc::new(AtomicI32::new(0));
        let mut threads = Vec::new();
        for i in 0..6 {
            let (d, inside, worst) = (d.clone(), inside.clone(), worst.clone());
            threads.push(std::thread::spawn(move || {
                if i == 3 {
                    let _ = set_engine(&d, Engine::Node, LEASE_WAIT);
                    return;
                }
                let _ = with_lease(&d, Some(Engine::Rust), LEASE_WAIT, || {
                    let now = inside.fetch_add(1, Ordering::SeqCst) + 1;
                    worst.fetch_max(now, Ordering::SeqCst);
                    std::thread::sleep(Duration::from_millis(15));
                    inside.fetch_sub(1, Ordering::SeqCst);
                });
            }));
        }
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(worst.load(Ordering::SeqCst), 1);
        assert_eq!(read_engine(&d), Engine::Node);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_switch_keeps_every_other_key_and_never_overwrites_a_file_that_is_not_an_object() {
        let d = scratch("keep");
        let text = r#"{"boards":[{"db":"/b/x.db","worktrees":"/b/wt"}],"autoUpdate":true}"#;
        std::fs::write(d.join(SETTINGS_FILE), text).unwrap();
        std::fs::write(d.join("engine.log"), "line\n").unwrap();
        assert_eq!(set_engine(&d, Engine::Rust, LEASE_WAIT), Ok(true));
        assert_eq!(set_engine(&d, Engine::Rust, LEASE_WAIT), Ok(false));
        let got = parse(&std::fs::read_to_string(d.join(SETTINGS_FILE)).unwrap()).unwrap();
        assert_eq!(got.get("autoUpdate").and_then(Json::as_bool), Some(true));
        assert!(got.get("boards").is_some());
        assert_eq!(got.get("engine").and_then(Json::as_str), Some("rust"));
        assert_eq!(
            std::fs::read_to_string(d.join("engine.log")).unwrap(),
            "line\n"
        );
        let mut names: Vec<_> = std::fs::read_dir(&d)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["engine.log", "settings.json"]);
        std::fs::write(d.join(SETTINGS_FILE), "{ not json").unwrap();
        assert!(set_engine(&d, Engine::Node, LEASE_WAIT).is_err());
        assert_eq!(
            std::fs::read_to_string(d.join(SETTINGS_FILE)).unwrap(),
            "{ not json"
        );
        std::fs::remove_dir_all(&d).unwrap();
    }
}
