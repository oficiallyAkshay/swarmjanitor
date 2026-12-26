//! The recorded readings of `test/cases/heat/readings.json` (the file the Node engine's `test/heat-cases.test.mjs`
//! judges too): for the same readings the Rust watch gives the same hot or cool changes, the same fast passes and the
//! same spell lines as Node.

mod common;

use common::json::{parse, J};
use swarmjanitor::heat::{CpuSpells, Marks, Reading, Watch};
use swarmjanitor::log::iso;
use swarmjanitor::readings::Pressure;
use swarmjanitor::spells::{MemorySpells, Seen, Tried};

const START_MS: i64 = 1_796_083_200_000;

fn pressure(name: Option<&J>) -> Option<Pressure> {
    match name?.str()? {
        "normal" => Some(Pressure::Normal),
        "warn" => Some(Pressure::Warn),
        "critical" => Some(Pressure::Critical),
        other => panic!("unknown level {other}"),
    }
}

fn tried(t: &J) -> Tried {
    let n = |k: &str| t.get(k).and_then(J::num).map(|v| v as u64);
    Tried {
        processes: n("processes"),
        candidates: n("candidates").unwrap_or(0),
        acted: n("acted").unwrap_or(0),
        named: n("named").unwrap_or(0),
        kept: t
            .get("kept")
            .map_or(&[][..], J::arr)
            .iter()
            .map(|k| k.str().unwrap().to_string())
            .collect(),
        folders: n("folders"),
        folder_candidates: n("folderCandidates"),
    }
}

/// What the Rust watch does with the scenario's readings, in the shape of `expect`.
fn run(case: &J) -> J {
    let mut watch = Watch::new(Marks::default());
    let (mut cpu, mut mem) = (CpuSpells::default(), MemorySpells::new("/data/demo"));
    let (mut lines, mut fast, mut reports) = (Vec::new(), Vec::new(), Vec::new());
    let mut t = START_MS;
    let num = |s: f64| J::Num(s);
    for step in case.get("steps").unwrap().arr() {
        for i in 0..step.get("for").and_then(J::num).unwrap() as usize {
            let at = num((t - START_MS) as f64 / 1000.0);
            let reading = Reading {
                pressure: pressure(step.get("pressure")),
                cpu_pct: step.get("cpuPct").and_then(J::num),
            };
            let tick = watch.tick(t, &reading);
            let mut push = |line: &str| {
                lines.push(J::Obj(vec![
                    ("at".into(), at.clone()),
                    ("line".into(), parse(line)),
                ]))
            };
            tick.lines.iter().for_each(|l| push(l));
            if let Some(reason) = tick.fast {
                fast.push(J::Obj(vec![
                    ("at".into(), at.clone()),
                    ("reason".into(), J::Str(reason.into())),
                ]));
            }
            if let Some(v) = tick.report {
                reports.push(J::Obj(vec![
                    ("at".into(), at.clone()),
                    ("verdict".into(), J::Str(v.name().into())),
                ]));
            }
            cpu.tick(t, watch.cpu_hot(), watch.cpu_over_since())
                .iter()
                .for_each(|l| push(l));
            mem.update(t, reading.pressure).iter().for_each(|l| push(l));
            if i == 0 {
                let list: Vec<Seen> = step
                    .get("procs")
                    .map_or(&[][..], J::arr)
                    .iter()
                    .map(|p| Seen {
                        pid: p.get("pid").and_then(J::num).unwrap() as i32,
                        start_key: p.get("startKey").and_then(J::str).unwrap().to_string(),
                        rss_kb: p.get("rssKb").and_then(J::num).unwrap() as u64,
                        command: p.get("command").and_then(J::str).unwrap().to_string(),
                    })
                    .collect();
                if step.get("procs").is_some() {
                    mem.saw_processes(&list);
                }
                if let Some(a) = step.get("tried") {
                    mem.tried(&tried(a));
                }
                if let Some(mb) = step.get("freedMb").and_then(J::num) {
                    mem.freed(mb);
                }
            }
            t += 1000;
        }
    }
    J::Obj(vec![
        ("lines".into(), J::Arr(lines)),
        ("fast".into(), J::Arr(fast)),
        ("reports".into(), J::Arr(reports)),
    ])
}

fn cases() -> J {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../test/cases/heat/readings.json");
    parse(&std::fs::read_to_string(path).unwrap())
}

#[test]
fn the_rust_watch_gives_the_lines_the_node_engine_gives_for_the_same_readings() {
    let cases = cases();
    assert!(cases.arr().len() >= 7);
    for case in cases.arr() {
        let want = case.get("expect").unwrap();
        let got = run(case);
        for key in ["fast", "reports", "lines"] {
            assert!(
                got.get(key).unwrap().same(want.get(key).unwrap()),
                "{}: {key}\n got  {:?}\n want {:?}",
                case.get("id").unwrap().str().unwrap(),
                got.get(key),
                want.get(key)
            );
        }
    }
}

#[test]
fn the_recorded_cases_hold_what_the_comparison_needs_to_catch() {
    // The comparison fails on a changed line: it is not green by construction.
    let all = cases();
    let case = &all.arr()[0];
    let mut want = case.get("expect").unwrap().clone();
    assert!(run(case).same(&want));
    if let J::Obj(fields) = &mut want {
        if let J::Arr(lines) = &mut fields.iter_mut().find(|(k, _)| k == "lines").unwrap().1 {
            lines.pop();
        }
    }
    assert!(!run(case).same(&want));
    assert_eq!(iso(START_MS), "2026-12-01T00:00:00.000Z");
}
