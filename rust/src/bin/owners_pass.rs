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
use swarmjanitor::owners::command::ask_program;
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

/// The command reader: each ask starts one made-up program (`sh`) that prints a word. Only this process is counted (a
/// child's CPU is read by `/usr/bin/time -l` as a whole, in the lines it prints at the end).
fn command(asks: usize) {
    let argv: Vec<String> = ["/bin/sh", "-c", "echo no", "owner"]
        .iter()
        .map(|a| a.to_string())
        .collect();
    let mut no = 0;
    step("ask", || {
        for i in 0..asks {
            let item = format!("/var/made-up/folder-{i}");
            if ask_program(&argv, &item, Some("s1")).is_ok_and(|a| a.word() == "no") {
                no += 1;
            }
        }
    });
    println!("asked {asks} no {no}");
    done("command");
}

/// Made-up session files for the headless and desktop readers: `n` records in `<root>/sessions`.
fn gen_sessions(root: &Path, n: usize) {
    let dir = root.join("sessions");
    fs::create_dir_all(&dir).unwrap();
    for i in 0..n {
        // Odd ones have a process that is gone (an unused pid above 4,000,000), even ones the pid of this process.
        let pid = if i % 2 == 0 {
            std::process::id()
        } else {
            4_000_000 + i as u32
        };
        let rec = format!(
            "{{\"pid\":{pid},\"sessionId\":\"s{i}\",\"cwd\":\"/var/made-up/work/p{i}\",\"entrypoint\":\"sdk-cli\",\"worktreePath\":\"/var/made-up/wt/p{i}\",\"isArchived\":{}}}",
            i % 3 == 0
        );
        fs::write(dir.join(format!("s{i}.json")), rec).unwrap();
    }
    let reg: Vec<String> = (0..n)
        .map(|i| format!("\"w{i}\":{{\"path\":\"/var/made-up/wt/p{i}\"}}"))
        .collect();
    fs::write(
        root.join("registry.json"),
        format!(
            "{{\"schemaVersion\":2,\"worktrees\":{{{}}}}}",
            reg.join(",")
        ),
    )
    .unwrap();
}

fn sessions_reader(root: &Path, desktop: bool, n: usize) {
    let hist = root.join("history");
    let store = root.join("kept.list");
    let t = Rc::new(RefCell::new(Transcripts::new(
        hist.to_str().unwrap(),
        Some(store.to_str().unwrap()),
    )));
    let sessions = root.join("sessions");
    let s = sessions.to_str().unwrap();
    let mut asked = Vec::new();
    let mut ask: Box<dyn FnMut(&Item) -> &'static str> = if desktop {
        let reg = root.join("registry.json");
        let mut cache = DesktopCache::default();
        let mut o = step("read and build", || {
            DesktopOwner::new(s, Some(reg.to_str().unwrap()), &mut cache, t.clone())
                .expect("the made-up records read")
        });
        Box::new(move |i| Box::leak(o.ask(i).word().to_string().into_boxed_str()))
    } else {
        let mut o = step("read and build", || {
            HeadlessOwner::new(s, &mut HashMap::new(), &|pid| pid < 4_000_000, t.clone())
                .expect("the made-up sessions read")
        });
        Box::new(move |i| Box::leak(o.ask(i).word().to_string().into_boxed_str()))
    };
    step("ask400", || {
        for i in 0..ASKED {
            let item = Item {
                path: format!("/var/made-up/work/p{}", (i * 5) % n),
                id: Some(format!("s{}", (i * 5) % n)),
                ..Item::default()
            };
            asked.push(ask(&item));
        }
    });
    let words = |w: &str| asked.iter().filter(|a| **a == w).count();
    println!(
        "records {n} asked {ASKED} yes {} no {} not-mine {}",
        words("yes"),
        words("no"),
        words("not mine")
    );
    done(if desktop { "desktop" } else { "headless" });
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
    let num = |i: usize, d: usize| a.get(i).and_then(|v| v.parse().ok()).unwrap_or(d);
    match arg(1) {
        "gen" => gen(&Path::new(arg(2)).join("history"), num(3, 20_000)),
        "gen-sessions" => gen_sessions(Path::new(arg(2)), num(3, 400)),
        "command" => command(num(2, 20)),
        "headless" => sessions_reader(Path::new(arg(2)), false, num(3, 400)),
        "desktop" => sessions_reader(Path::new(arg(2)), true, num(3, 400)),
        "process" => process(),
        "board" => board(Path::new(arg(2)), num(3, 5_000)),
        "kept" => kept(Path::new(arg(2))),
        "transcripts" => transcripts(Path::new(arg(2))),
        _ => eprintln!("usage: owners_pass gen <root> <folders> | gen-sessions <root> <n> | command <asks> | headless <root> <n> | desktop <root> <n> | process | board <root> <runs> | transcripts <root> | kept <root>"),
    }
}
