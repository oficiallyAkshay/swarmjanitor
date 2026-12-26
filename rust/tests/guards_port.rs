//! The guards on the recorded cases of `test/guard-cases/guards.json` (the Node engine passes the same file): for the
//! same recorded state each guard gives the same acts. Also: a lost canary stops removals, and in preview no guard
//! changes a service or a Spotlight setting.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;

use swarmjanitor::canary::{self, Planted};
use swarmjanitor::fseventsd::{Cfg, Fseventsd, Verdict};
use swarmjanitor::guards::{Guards, Marks, World};
use swarmjanitor::jsonv::{self, Value};
use swarmjanitor::services::{self, Reading, Settings, Svc};
use swarmjanitor::spotlight;

fn cases() -> Vec<Value> {
    let file = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../test/guard-cases/guards.json"
    );
    jsonv::parse(&fs::read_to_string(file).unwrap())
        .unwrap()
        .arr()
        .to_vec()
}

fn of_kind(kind: &str) -> Vec<Value> {
    cases()
        .into_iter()
        .filter(|c| c.get("kind").and_then(Value::str) == Some(kind))
        .collect()
}

fn id(c: &Value) -> &str {
    c.get("id").and_then(Value::str).unwrap()
}

fn strs(v: Option<&Value>) -> Vec<String> {
    v.map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .map(|s| s.str().unwrap().to_string())
        .collect()
}

fn int(v: &Value, key: &str) -> i64 {
    v.get(key).and_then(Value::num).unwrap() as i64
}

fn verdict(name: &str) -> Verdict {
    match name {
        "remove" => Verdict::Remove,
        "keep" => Verdict::Keep,
        _ => Verdict::Unanswered,
    }
}

#[test]
fn fseventsd_gives_the_acts_of_node() {
    let cases = of_kind("fseventsd");
    assert!(cases.len() >= 4);
    for c in cases {
        let app = c.get("app").and_then(Value::bool).unwrap();
        let v = verdict(c.get("verdict").and_then(Value::str).unwrap());
        let mut f = Fseventsd::new(Cfg::default(), None);
        for s in c.get("steps").unwrap().arr() {
            let mb = s.get("mb").and_then(Value::num);
            let got = f.sample(mb, int(s, "t"), app, &v);
            assert_eq!(got, strs(s.get("acts")), "{} at {}", id(&c), int(s, "t"));
        }
    }
}

#[test]
fn the_guards_together_give_the_acts_of_node() {
    let st = Settings {
        on: false,
        ..Settings::default()
    };
    let cases = of_kind("guards");
    assert!(cases.len() >= 4);
    for c in cases {
        let start = int(&c, "start");
        let at = c.get("spotlightAt").and_then(Value::num).map(|n| n as i64);
        let phase = c.get("phaseMs").and_then(Value::num).unwrap_or(0.0) as i64;
        let mut g = Guards::new(start, Marks::default(), at, false, phase);
        for s in c.get("steps").unwrap().arr() {
            let t = int(s, "t");
            let mb = s.get("mb").and_then(Value::num);
            let world = World {
                reading: Reading::default(),
                settings: &st,
                record_present: false,
                app: true,
                verdict: Verdict::Remove,
            };
            let got = g.tick(t, &world, &mut || mb);
            assert_eq!(got, strs(s.get("acts")), "{} at {t}", id(&c));
            let paused = s.get("paused").and_then(Value::bool).unwrap();
            assert_eq!(g.deletes_paused(t), paused, "{} paused at {t}", id(&c));
        }
    }
}

fn settings_of(c: &Value) -> Settings {
    let text = c.get("settings").map(render);
    services::settings(text.as_deref(), false)
}

/// Writes a case's settings object back as JSON text.
fn render(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Num(n) => n.to_string(),
        Value::Str(s) => format!("{s:?}"),
        Value::Arr(a) => format!("[{}]", a.iter().map(render).collect::<Vec<_>>().join(",")),
        Value::Obj(m) => format!(
            "{{{}}}",
            m.iter()
                .map(|(k, v)| format!("{k:?}:{}", render(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

#[test]
fn the_services_tick_gives_the_switches_of_node() {
    let cases = of_kind("services-tick");
    assert!(cases.len() >= 5);
    for c in cases {
        let st = settings_of(&c);
        let mut record = c.get("record").and_then(Value::bool).unwrap_or(false);
        let mut g = services::Guard::new(record);
        for s in c.get("steps").unwrap().arr() {
            if s.get("dropRecord").and_then(Value::bool) == Some(true) {
                record = false;
            }
            let t = int(s, "t");
            let pressure = s.get("pressure").and_then(Value::str).unwrap();
            let reading = Reading {
                cpu_pct: s.get("cpu").and_then(Value::num),
                pressure,
            };
            let sw = g.tick(t, &reading, &st, record);
            match sw {
                Some(services::Switch::Off) => record = true,
                Some(services::Switch::RestoreCool | services::Switch::RestoreStart) => {
                    record = false
                }
                _ => {}
            }
            // A reapply is seen only in the state it leaves (Node logs none).
            let act = sw
                .filter(|w| *w != services::Switch::Reapply)
                .map(|w| w.name().to_string());
            assert_eq!(
                act.as_deref(),
                s.get("act").and_then(Value::str),
                "{} at {t}",
                id(&c)
            );
            assert_eq!(
                g.acted(),
                s.get("acted").and_then(Value::bool).unwrap(),
                "{} acted at {t}",
                id(&c)
            );
        }
    }
}

fn running(c: &Value) -> HashMap<String, i32> {
    match c.get("running") {
        Some(Value::Obj(m)) => m
            .iter()
            .map(|(k, v)| (k.clone(), v.num().unwrap() as i32))
            .collect(),
        _ => HashMap::new(),
    }
}

fn busy_of(c: &Value, pids: &HashMap<String, i32>) -> HashSet<i32> {
    let cpu = |label: &str| {
        c.get("cpu")
            .and_then(|m| m.get(label))
            .and_then(Value::num)
            .unwrap_or(50.0)
    };
    pids.iter()
        .filter(|(l, _)| cpu(l) > 5.0)
        .map(|(_, p)| *p)
        .collect()
}

fn list_of<'a>(c: &Value, st: &Settings) -> Vec<&'a Svc> {
    let only = strs(c.get("onlyFor"));
    services::service_list(st)
        .into_iter()
        .filter(|s| only.is_empty() || only.iter().any(|o| o == s.label))
        .collect()
}

#[test]
fn a_switch_off_gives_the_acts_of_node() {
    let cases = of_kind("services-off");
    assert!(cases.len() >= 4);
    for c in cases {
        let st = settings_of(&c);
        let pids = running(&c);
        let busy = busy_of(&c, &pids);
        let deny = strs(c.get("deny"));
        let fails = strs(c.get("disableFails"));
        let app = c.get("app").and_then(Value::bool).unwrap();
        let allowed = |s: &Svc, _pid: Option<i32>| !deny.iter().any(|d| d == s.label);
        let got = services::plan_off(
            &list_of(&c, &st),
            &pids,
            &busy,
            &allowed,
            &|l| !fails.iter().any(|f| f == l),
            app,
        );
        assert_eq!(got, strs(c.get("expect")), "{}", id(&c));
    }
}

fn record_of(c: &Value) -> services::Record {
    let r = c.get("record").unwrap();
    let pairs = |name: &str| -> Vec<(String, i32)> {
        r.get(name)
            .map(Value::arr)
            .unwrap_or(&[])
            .iter()
            .map(|e| {
                (
                    e.get("label").and_then(Value::str).unwrap().to_string(),
                    int(e, "pid") as i32,
                )
            })
            .collect()
    };
    services::Record {
        off: r
            .get("off")
            .map(Value::arr)
            .unwrap_or(&[])
            .iter()
            .map(|e| {
                (
                    e.get("label").and_then(Value::str).unwrap().to_string(),
                    e.get("ran").and_then(Value::bool).unwrap(),
                )
            })
            .collect(),
        paused: pairs("paused"),
        slowed: pairs("slowed"),
        system: strs(r.get("system")),
    }
}

#[test]
fn a_reapply_gives_the_acts_of_node() {
    for c in of_kind("services-reapply") {
        let st = settings_of(&c);
        let pids = running(&c);
        let busy = busy_of(&c, &pids);
        let rec = record_of(&c);
        let held: Vec<(String, i32)> = rec.paused.iter().chain(&rec.slowed).cloned().collect();
        let got = services::plan_reapply(
            &services::service_list(&st),
            &pids,
            &busy,
            &|_, _| true,
            &held,
        );
        assert_eq!(got, strs(c.get("expect")), "{}", id(&c));
    }
}

#[test]
fn a_restore_gives_the_acts_of_node() {
    for c in of_kind("services-restore") {
        let got = services::plan_restore(
            &record_of(&c),
            &running(&c),
            c.get("app").and_then(Value::bool).unwrap(),
        );
        assert_eq!(got, strs(c.get("expect")), "{}", id(&c));
    }
}

#[test]
fn the_record_of_node_reads_back() {
    let text = r#"{"at":"x","off":[{"label":"a","ran":true}],"paused":[{"label":"b","pid":7}],"slowed":[],"system":["c"],"helper":null}"#;
    let rec = services::read_record(text).unwrap();
    assert_eq!(rec.off, [("a".to_string(), true)]);
    assert_eq!(rec.paused, [("b".to_string(), 7)]);
    assert_eq!(rec.system, ["c"]);
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sj-guard-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    fs::canonicalize(&dir).unwrap()
}

#[test]
fn the_code_folders_and_the_check_give_the_acts_of_node() {
    let cases = of_kind("spotlight");
    assert!(cases.len() >= 3);
    for c in cases {
        let home = scratch("home");
        for entry in strs(c.get("tree")) {
            if entry.ends_with('/') || entry.ends_with(".git") {
                fs::create_dir_all(home.join(&entry)).unwrap();
            } else {
                let p = home.join(&entry);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, "x").unwrap();
            }
        }
        let exclude = c.get("exclude").map(|_| strs(c.get("exclude")));
        let got: Vec<String> = spotlight::exclude_list(&home, exclude.as_deref())
            .iter()
            .map(|p| {
                p.strip_prefix(&format!("{}/", home.display()))
                    .unwrap()
                    .to_string()
            })
            .collect();
        let mut want = strs(c.get("folders"));
        want.sort();
        assert_eq!(got, want, "{}: folders", id(&c));
        let indexed: Vec<String> = strs(c.get("indexed"));
        let acts = spotlight::check_plan(&indexed, c.get("app").and_then(Value::bool).unwrap());
        assert_eq!(acts, strs(c.get("acts")), "{}: acts", id(&c));
        fs::remove_dir_all(&home).unwrap();
    }
}

#[test]
fn the_app_is_found_in_the_own_applications_folder_first() {
    let home = PathBuf::from("/h");
    let own = home.join("Applications/Swarm Janitor.app");
    let has = |p: &std::path::Path| p.starts_with(&own) || p.starts_with("/Applications");
    assert_eq!(spotlight::find_app(&home, &has), Some(own));
    assert_eq!(spotlight::find_app(&home, &|_| false), None);
}

#[test]
fn a_canary_run_gives_the_lost_and_the_halt_of_node() {
    let cases = of_kind("canary-after");
    assert!(cases.len() >= 4);
    for c in cases {
        let goes = strs(c.get("goes"));
        let gone = strs(c.get("gone"));
        let ended = strs(c.get("ended"));
        let path = |n: &str| format!("/canary/{n}");
        let list: Vec<Planted> = ["unsaved", "in-use", "process"]
            .iter()
            .map(|n| Planted {
                name: n.to_string(),
                path: (*n != "process").then(|| path(n)),
                present: !gone.iter().any(|g| g == n) && !ended.iter().any(|e| e == n),
            })
            .collect();
        let goes: Vec<String> = goes.iter().map(|n| path(n)).collect();
        let halted = c.get("halted").and_then(Value::bool).unwrap_or(false);
        let retest = c.get("retest").and_then(Value::bool).unwrap_or(false);
        let out = canary::after_run(&list, &goes, retest, halted.then_some("halt text\n"));
        let want = c.get("expect").unwrap();
        assert_eq!(out.lost, strs(want.get("lost")), "{}: lost", id(&c));
        let after = out.halt || (halted && out.cleared.is_none());
        assert_eq!(
            after,
            want.get("halted").and_then(Value::bool).unwrap(),
            "{}: halted",
            id(&c)
        );
        assert_eq!(
            out.cleared.is_some(),
            want.get("cleared").and_then(Value::bool).unwrap(),
            "{}: cleared",
            id(&c)
        );
    }
}

#[test]
fn the_canary_clock_gives_the_plants_of_node() {
    for c in of_kind("canary-tick") {
        let phase = c.get("phaseMs").and_then(Value::num).unwrap_or(0.0) as i64;
        let mut last = c.get("lastAt").and_then(Value::num).map(|n| n as i64);
        for s in c.get("steps").unwrap().arr() {
            let t = int(s, "t");
            let halted = s.get("halted").and_then(Value::bool).unwrap_or(false);
            let retest = s.get("retest").and_then(Value::bool).unwrap_or(false);
            let got = canary::should_plant(
                t,
                last,
                false,
                retest,
                halted,
                canary::CANARY_EVERY_MS,
                phase,
            );
            assert_eq!(
                got,
                s.get("plant").and_then(Value::bool).unwrap(),
                "{} at {t}",
                id(&c)
            );
            if got {
                last = Some(t);
            }
        }
    }
}

#[test]
fn a_lost_canary_stops_removals() {
    use swarmjanitor::relief::{plan, Item, State};
    let dir = scratch("halt");
    let goes = vec![Item {
        key: "/w/old".into(),
        folder: true,
        bytes: 10,
        waste: true,
        act: "remove".into(),
    }];
    let before = canary::gate(
        plan(&goes, &State::default(), 1, false),
        canary::removals_allowed(&dir),
    );
    assert_eq!(before.acts, ["/w/old"]);
    // The run loses the folder with unsaved work: the Node engine writes the halt file, and removals stop.
    let list = [Planted {
        name: "unsaved".into(),
        path: Some("/c/u".into()),
        present: true,
    }];
    let out = canary::after_run(&list, &["/c/u".to_string()], false, None);
    assert!(out.halt);
    fs::write(dir.join(canary::HALT_FILE), "halt\n").unwrap();
    assert!(canary::halted(&dir));
    let after = canary::gate(
        plan(&goes, &State::default(), 1, false),
        canary::removals_allowed(&dir),
    );
    assert!(after.acts.is_empty());
    assert_eq!(after.left, ["/w/old"]);
    // A person runs resume: the file goes and removals run again.
    fs::remove_file(dir.join(canary::HALT_FILE)).unwrap();
    assert!(canary::removals_allowed(&dir));
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn in_preview_no_guard_changes_a_service_or_a_spotlight_setting() {
    // Warm for a long time with an app, a record and fseventsd far over its mark: every guard has something to do.
    let dir = scratch("preview");
    fs::write(
        dir.join("services-acted.json"),
        "{\"off\":[],\"paused\":[],\"slowed\":[],\"system\":[]}\n",
    )
    .unwrap();
    let before: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| {
            (
                e.as_ref().unwrap().file_name(),
                fs::read(e.unwrap().path()).unwrap(),
            )
        })
        .collect();
    let st = Settings::default();
    let mut g = Guards::new(0, Marks::default(), None, true, 0);
    let mut named = HashSet::new();
    for sec in 0..3600 {
        let world = World {
            reading: Reading {
                cpu_pct: Some(95.0),
                pressure: "critical",
            },
            settings: &st,
            record_present: true,
            app: true,
            verdict: Verdict::Remove,
        };
        named.extend(g.tick(sec * 1000, &world, &mut || Some(900.0)));
    }
    for want in [
        "services:restore:start",
        "services:off",
        "fseventsd:restart-app",
        "spotlight:check",
    ] {
        assert!(named.contains(want), "{want} not named in {named:?}");
    }
    // Nothing on disk changed, and the services planners hold no way to run a program or send a signal.
    let after: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| {
            (
                e.as_ref().unwrap().file_name(),
                fs::read(e.unwrap().path()).unwrap(),
            )
        })
        .collect();
    assert_eq!(before, after);
    fs::remove_dir_all(&dir).unwrap();
}

struct Hot {
    t: i64,
}

impl swarmjanitor::readings::Source for Hot {
    fn now_ms(&mut self) -> i64 {
        self.t += 1_000;
        self.t
    }
    fn pressure(&mut self) -> Option<swarmjanitor::readings::Pressure> {
        Some(swarmjanitor::readings::Pressure::Warn)
    }
    fn cpu_pct(&mut self) -> Option<f64> {
        Some(95.0)
    }
    fn processes(&mut self) -> Vec<swarmjanitor::types::Process> {
        Vec::new()
    }
}

#[test]
fn the_run_loop_logs_what_the_guards_would_do_and_changes_nothing() {
    use std::time::Duration;
    use swarmjanitor::log::Log;
    use swarmjanitor::run::{run_jobs, GuardJob, WatchJob};
    let dir = std::env::temp_dir().join(format!("sj-guard-loop-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let mut source = Hot { t: 0 };
    let mut mb = || Some(250.0);
    let guards = GuardJob {
        guards: Guards::new(0, Marks::default(), None, false, 0),
        settings: Settings::default(),
        dir: dir.clone(),
        app: false,
        verdict: Verdict::Keep,
        mb: &mut mb,
    };
    let mut log = Log::new(Vec::new());
    run_jobs(
        &mut log,
        Some(5),
        Duration::ZERO,
        None,
        None,
        None,
        None,
        Some(WatchJob {
            source: &mut source,
            guards: Some(guards),
        }),
    );
    let text = String::from_utf8(log.into_inner()).unwrap();
    for would in ["off", "save-log", "kept"] {
        assert_eq!(
            text.matches(&format!("\"preview\":true,\"would\":\"{would}\""))
                .count(),
            1,
            "{would}: {text}"
        );
    }
    // The Spotlight check is not due for hours after the start.
    assert!(!text.contains("\"guard\":\"spotlight\""), "{text}");
    // Preview writes no services record, no halt file and no other file.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
    fs::remove_dir_all(&dir).unwrap();
}
