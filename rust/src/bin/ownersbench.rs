//! Measures the process, command, desktop, headless and transcript owner readers on a Mac:
//! `ownersbench <reader> <passes> [args]`. Trial program: it reads the user's own session records and history
//! (read only; the transcript list goes to the file given) and never ends a process or removes a folder.
//! Read the peak from outside with `/usr/bin/time -l`, the CPU inside by `getrusage`.
//!
//!   process <passes> <count>                 a list of `count` processes, `count` asks
//!   command <passes> <asks>                  `asks` runs of `/bin/sh -c "echo no"`
//!   desktop <passes> <sessions dir> <registry file>
//!   headless <passes> <sessions dir> <history dir>
//!   transcripts <passes> <history dir> <list file> <since ms ago>
//!   all <passes> <history dir> <list file> <sessions dir> <registry file> <headless dir> <board file>
//!       every reader above in one process, one pass after another, the peak footprint printed at the end

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use swarmjanitor::cpu_ms;
use swarmjanitor::owners::board::{Board, BoardOwner};
use swarmjanitor::owners::command::ask_program;
use swarmjanitor::owners::desktop::{DesktopCache, DesktopOwner};
use swarmjanitor::owners::headless::HeadlessOwner;
use swarmjanitor::owners::process::ProcessOwner;
use swarmjanitor::owners::transcripts::Transcripts;
use swarmjanitor::owners::Item;
use swarmjanitor::types::Process;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |i: usize| a.get(i).cloned().unwrap_or_default();
    let passes: usize = arg(2).parse().unwrap_or(1);
    let kind = arg(1);
    let (mut build_ms, mut ask_ms, mut asked, mut yes) = (0.0, 0.0, 0usize, 0usize);
    let wall = Instant::now();
    let mut extra = String::new();
    match kind.as_str() {
        "process" => {
            let n: i32 = arg(3).parse().unwrap_or(400);
            for _ in 0..passes {
                let c0 = cpu_ms();
                let procs: Vec<Process> = (0..n)
                    .map(|i| Process {
                        pid: 100 + i,
                        ppid: if i % 7 == 0 { 1 } else { 100 + i / 2 },
                        command: format!("proc{i}"),
                        ..Process::default()
                    })
                    .collect();
                let owner = ProcessOwner::new(&procs);
                let c1 = cpu_ms();
                for i in 0..n {
                    let item = Item {
                        pid: Some(100 + i),
                        session_pid: Some(100 + i / 3),
                        ..Item::default()
                    };
                    asked += 1;
                    yes += (owner.ask(&item).word() == "yes") as usize;
                }
                build_ms += c1 - c0;
                ask_ms += cpu_ms() - c1;
            }
        }
        "command" => {
            let n: usize = arg(3).parse().unwrap_or(20);
            let argv: Vec<String> = ["/bin/sh", "-c", "echo no"].map(String::from).to_vec();
            for _ in 0..passes {
                let c1 = cpu_ms();
                for i in 0..n {
                    asked += 1;
                    yes += ask_program(&argv, &format!("/wt/x{i}"), Some("s")).is_ok() as usize;
                }
                ask_ms += cpu_ms() - c1;
            }
        }
        "desktop" => {
            let mut cache = DesktopCache::default();
            let t = Rc::new(RefCell::new(Transcripts::new("/nonexistent", None)));
            for _ in 0..passes {
                let c0 = cpu_ms();
                let reg = (!arg(4).is_empty()).then(|| arg(4));
                let owner = DesktopOwner::new(&arg(3), reg.as_deref(), &mut cache, t.clone());
                build_ms += cpu_ms() - c0;
                let Ok(mut owner) = owner else {
                    eprintln!("desktop records not read");
                    std::process::exit(1);
                };
                let c1 = cpu_ms();
                for i in 0..400 {
                    let item = Item {
                        path: format!("/wt/none-{i}"),
                        id: Some(format!("local_{i}")),
                        ..Item::default()
                    };
                    asked += 1;
                    yes += (owner.ask(&item).word() != "not mine") as usize;
                }
                ask_ms += cpu_ms() - c1;
            }
        }
        "headless" => {
            let mut seen: HashMap<String, Option<String>> = HashMap::new();
            let t = Rc::new(RefCell::new(Transcripts::new(&arg(4), None)));
            for _ in 0..passes {
                let c0 = cpu_ms();
                let owner = HeadlessOwner::new(&arg(3), &mut seen, &|_| false, t.clone());
                build_ms += cpu_ms() - c0;
                let Ok(mut owner) = owner else {
                    eprintln!("headless records not read");
                    std::process::exit(1);
                };
                let c1 = cpu_ms();
                for i in 0..400 {
                    let item = Item {
                        path: format!("/wt/none-{i}"),
                        id: Some(format!("none-{i}")),
                        ..Item::default()
                    };
                    asked += 1;
                    yes += (owner.ask(&item).word() != "not mine") as usize;
                }
                ask_ms += cpu_ms() - c1;
            }
        }
        "transcripts" => {
            let ago: f64 = arg(5).parse().unwrap_or(86_400_000.0);
            let mut t = Transcripts::new(&arg(3), Some(&arg(4)));
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
            let roots = vec![(arg(3), 1usize)];
            let path = format!("{}/zz-no-such-folder/x", arg(3));
            for p in 0..passes {
                let c0 = cpu_ms();
                let named = t.mentioned(&roots, &|_| false, &path, now - ago);
                let spent = cpu_ms() - c0;
                ask_ms += spent;
                asked += 1;
                yes += named as usize;
                extra += &format!(" pass{p}_cpu_ms {spent:.1} folders_read {}", t.folders_read);
                t.end_look();
            }
        }
        "all" => {
            let ago = 86_400_000.0;
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
            let t = Rc::new(RefCell::new(Transcripts::new(&arg(3), Some(&arg(4)))));
            let mut cache = DesktopCache::default();
            let mut seen: HashMap<String, Option<String>> = HashMap::new();
            let roots = vec![(arg(3), 1usize)];
            let path = format!("{}/zz-no-such-folder/x", arg(3));
            let item = |i: usize| Item {
                path: format!("/wt/none-{i}"),
                id: Some(format!("none-{i}")),
                pid: Some(100 + i as i32),
                session_pid: Some(100 + i as i32 / 3),
                ..Item::default()
            };
            for p in 0..passes {
                let c0 = cpu_ms();
                let procs = swarmjanitor::readings::processes();
                let proc_owner = ProcessOwner::new(&procs);
                let board = Board::from_file(&arg(8), "/wt", Some("/work")).ok();
                let board_owner = board
                    .as_ref()
                    .map(|b| BoardOwner::new(std::slice::from_ref(b)));
                let reg = (!arg(6).is_empty()).then(|| arg(6));
                let desktop = DesktopOwner::new(&arg(5), reg.as_deref(), &mut cache, t.clone());
                let headless = HeadlessOwner::new(&arg(7), &mut seen, &|_| false, t.clone());
                let named = t
                    .borrow_mut()
                    .mentioned(&roots, &|_| false, &path, now - ago);
                let mut yes_now = named as usize;
                for i in 0..400 {
                    let it = item(i);
                    asked += 1;
                    yes_now += (proc_owner.ask(&it).word() == "yes") as usize;
                    if let Some(b) = &board_owner {
                        yes_now += (b.ask(&it).word() == "yes") as usize;
                    }
                }
                if let Ok(mut d) = desktop {
                    for i in 0..400 {
                        yes_now += (d.ask(&item(i)).word() == "yes") as usize;
                    }
                }
                if let Ok(mut h) = headless {
                    for i in 0..400 {
                        yes_now += (h.ask(&item(i)).word() == "yes") as usize;
                    }
                }
                yes += yes_now;
                t.borrow_mut().end_look();
                let spent = cpu_ms() - c0;
                ask_ms += spent;
                let fp = swarmjanitor::footprint_bytes()
                    .map_or(0.0, |(_, max)| max as f64 / 1_048_576.0);
                extra += &format!(" pass{p}_cpu_ms {spent:.1} peak_footprint_mb {fp:.2}");
            }
        }
        _ => {
            eprintln!(
                "usage: ownersbench process|command|desktop|headless|transcripts|all <passes> ..."
            );
            std::process::exit(2);
        }
    }
    let _ = Duration::ZERO;
    println!(
        "{kind} passes {passes} asked {asked} not-mine-or-no-answer-differs {yes} build_cpu_ms {build_ms:.1} ask_cpu_ms {ask_ms:.1} wall_ms {:.0} cpu_ms_total {:.1}{extra}",
        wall.elapsed().as_secs_f64() * 1000.0,
        cpu_ms()
    );
}
