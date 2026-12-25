//! Measures the owner readers on a Mac. `owners_pass gen <root> <folders>` makes a synthetic transcript history of that
//! many folders (one made-up line in each); `owners_pass process`, `owners_pass board <root> <runs>` and
//! `owners_pass transcripts <root>` run one reader and print the CPU time of each step and the footprint of this
//! process at the end. Trial program: it reads only the folders it was given (it is not the engine). Read the peak from
//! outside as well, with `/usr/bin/time -l`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use swarmjanitor::owners::board::{Board, BoardOwner};
use swarmjanitor::owners::desktop::{DesktopCache, DesktopOwner};
use swarmjanitor::owners::headless::HeadlessOwner;
use swarmjanitor::owners::process::ProcessOwner;
use swarmjanitor::owners::transcripts::Transcripts;
use swarmjanitor::owners::Item;
use swarmjanitor::{cpu_ms, footprint_bytes};

const ASKED: usize = 400;

fn step<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let c0 = cpu_ms();
    let out = f();
    println!("step {name} cpu_ms {:.2}", cpu_ms() - c0);
    out
}

fn done(what: &str) {
    let (now, peak) = footprint_bytes().unwrap_or((0, 0));
    println!(
        "{what} cpu_ms_total {:.1} footprint_bytes {now} peak_footprint_bytes {peak}",
        cpu_ms()
    );
}

fn gen(root: &Path, folders: usize) {
    for i in 0..folders {
        let dir = root
            .join(format!("g{:03}", i / 100))
            .join(format!("p{:03}", i % 100));
        fs::create_dir_all(&dir).unwrap();
        let line = format!(
            "{{\"sessionId\":\"s{i}\",\"scratchpadDirectory\":\"/var/scratch/-code-app/s/{i}/scratchpad\"}}\n"
        );
        fs::write(dir.join(format!("s{i}.jsonl")), line).unwrap();
    }
}

fn process() {
    let orphans = step("list, candidates only", || {
        swarmjanitor::readings::processes_where(&swarmjanitor::readings::orphan_of(
            swarmjanitor::current_uid(),
        ))
    });
    println!("orphan candidates {}", orphans.len());
    let procs = step("list, every process", || {
        swarmjanitor::readings::processes_where(&|_| true)
    });
    let owner = step("build", || ProcessOwner::new(&procs));
    let mut yes = 0;
    step("ask400", || {
        for p in procs.iter().take(ASKED) {
            let item = Item {
                pid: Some(p.pid),
                session_pid: Some(p.ppid),
                ..Item::default()
            };
            if owner.ask(&item).word() == "yes" {
                yes += 1;
            }
        }
    });
    println!(
        "processes {} asked {} yes {yes}",
        procs.len(),
        procs.len().min(ASKED)
    );
    done("process");
}

fn board(root: &Path, runs: usize) {
    let db = root.join("board.db");
    let work = root.join("work");
    let wt = root.join("wt");
    let b = step("read", || {
        Board::from_file(
            db.to_str().unwrap(),
            wt.to_str().unwrap(),
            Some(work.to_str().unwrap()),
        )
        .expect("the made-up board file reads")
    });
    let owner = step("build", || BoardOwner::new(std::slice::from_ref(&b)));
    let mut yes = 0;
    step("ask400", || {
        for i in 0..ASKED {
            let path = if i % 2 == 0 {
                format!("{}/run-{}", wt.display(), (i * 7) % runs)
            } else {
                format!("{}/t{}-job", work.display(), (i * 3) % 600)
            };
            let item = Item {
                path,
                ..Item::default()
            };
            if owner.ask(&item).word() == "yes" {
                yes += 1;
            }
        }
    });
    println!(
        "runs {} tickets {} asked {ASKED} yes {yes}",
        b.runs.len(),
        b.tickets.len()
    );
    done("board");
}

fn transcripts(root: &Path) {
    let hist = root.join("history");
    let store = root.join("kept.list");
    let _ = fs::remove_file(&store);
    let (h, s) = (hist.to_str().unwrap(), store.to_str().unwrap());
    let mut t = Transcripts::new(h, Some(s));
    step("first look, nothing kept", || {
        t.short_scratches_of("s19999", &[])
    });
    println!("folders_read {}", t.folders_read);
    t.end_look();
    step("second look, same engine", || {
        t.short_scratches_of("s100", &[])
    });
    println!("folders_read {}", t.folders_read);
    done("transcripts-same-engine");
    let mut fresh = Transcripts::new(h, Some(s));
    step("new engine loads the kept list", || {
        fresh.short_scratches_of("s5", &[])
    });
    println!("folders_read {}", fresh.folders_read);
    done("transcripts-new-engine");
}

/// A new engine that finds the kept list made by `transcripts` and nothing else in memory.
fn kept(root: &Path) {
    let hist = root.join("history");
    let store = root.join("kept.list");
    let mut fresh = Transcripts::new(hist.to_str().unwrap(), Some(store.to_str().unwrap()));
    step("new engine loads the kept list", || {
        fresh.short_scratches_of("s5", &[])
    });
    println!("folders_read {}", fresh.folders_read);
    done("transcripts-kept");
}

/// Makes `n` made-up desktop records and `n` made-up headless session files under `<root>/sessions`.
fn gen_sessions(root: &Path, n: usize) {
    let app = root.join("sessions").join("Claude").join("sessions");
    let head = root.join("sessions").join("headless");
    fs::create_dir_all(&app).unwrap();
    fs::create_dir_all(&head).unwrap();
    for i in 0..n {
        let rec = format!(
            "{{\"sessionId\":\"d{i}\",\"cliSessionId\":\"s{i}\",\"cwd\":\"/work/app{i}\",\"originCwd\":\"/work/app{i}\",\"isArchived\":{}}}",
            i % 3 == 0
        );
        fs::write(app.join(format!("d{i}.json")), rec).unwrap();
        let h = format!(
            "{{\"pid\":{},\"sessionId\":\"h{i}\",\"cwd\":\"/work/job{i}\",\"entrypoint\":\"sdk-cli\"}}",
            900_000 + i
        );
        fs::write(head.join(format!("{}.json", 900_000 + i)), h).unwrap();
    }
}

/// `passes` looks of the desktop and headless readers over `n` sessions, `ASKED` items asked each look.
fn sessions(root: &Path, n: usize, passes: usize) {
    let app = root.join("sessions").join("Claude").join("sessions");
    let head = root.join("sessions").join("headless");
    let hist = root.join("history");
    let store = root.join("kept.list");
    let t = Rc::new(RefCell::new(Transcripts::new(
        hist.to_str().unwrap(),
        Some(store.to_str().unwrap()),
    )));
    let mut cache = DesktopCache::default();
    let mut seen: HashMap<String, Option<String>> = HashMap::new();
    let mut files = swarmjanitor::owners::headless::HeadlessFiles::default();
    for pass in 0..passes {
        let mut d = step(&format!("pass {pass} desktop read"), || {
            DesktopOwner::new(app.to_str().unwrap(), None, &mut cache, t.clone()).expect("reads")
        });
        let mut h = step(&format!("pass {pass} headless read"), || {
            HeadlessOwner::new(
                head.to_str().unwrap(),
                &mut seen,
                &mut files,
                &|_| false,
                t.clone(),
            )
            .expect("reads")
        });
        step(&format!("pass {pass} ask {ASKED}"), || {
            for i in 0..ASKED {
                let item = Item {
                    path: format!("/work/app{}", (i * 7) % n),
                    ..Item::default()
                };
                d.ask(&item);
                let item = Item {
                    path: format!("/work/job{}", (i * 3) % n),
                    ..Item::default()
                };
                h.ask(&item);
            }
        });
    }
    done("sessions");
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
    let num = |i: usize, d: usize| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    match arg(1) {
        "gen" => gen(&Path::new(arg(2)).join("history"), num(3, 20_000)),
        "process" => process(),
        "board" => board(Path::new(arg(2)), num(3, 5_000)),
        "gensessions" => gen_sessions(Path::new(arg(2)), num(3, 500)),
        "sessions" => sessions(Path::new(arg(2)), num(3, 500), num(4, 3)),
        "kept" => kept(Path::new(arg(2))),
        "transcripts" => transcripts(Path::new(arg(2))),
        _ => eprintln!("usage: owners_pass gen <root> <folders> | process | board <root> <runs> | transcripts <root> | kept <root>"),
    }
}
