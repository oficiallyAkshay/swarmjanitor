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
//!   transcripts-events <passes> <history dir> <list file> <since ms ago> <settle s>   (macOS; looks fed by the stream)

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};
use swarmjanitor::cpu_ms;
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
        #[cfg(target_os = "macos")]
        "transcripts-events" => {
            // The engine's path: one stream on the history folder feeds `note_dirty`; a look trusts every
            // folder the stream did not name. `arg(6)` is the seconds to wait before each repeat look, so
            // real sessions write meanwhile. The stream's own CPU is counted in `cpu_ms_total`.
            use std::sync::{Arc, Mutex};
            use swarmjanitor::events::Queue;
            use swarmjanitor::sys::fsevents::{Stream, SINCE_NOW};
            let ago: f64 = arg(5).parse().unwrap_or(86_400_000.0);
            let settle: u64 = arg(6).parse().unwrap_or(2);
            let history = swarmjanitor::events::real_roots(vec![arg(3)]).remove(0);
            let queue = Arc::new(Mutex::new(Queue::default()));
            let q = Arc::clone(&queue);
            let stream = Stream::start(
                &history,
                SINCE_NOW,
                1.0,
                false,
                Box::new(move |evs| {
                    let mut q = q.lock().unwrap();
                    for e in evs {
                        q.push(e.path, e.flags);
                    }
                }),
            )
            .expect("the stream starts");
            let mut t = Transcripts::new(&history, Some(&arg(4)));
            t.attach_events();
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0.0, |d| d.as_secs_f64() * 1000.0);
            let roots = vec![(history.clone(), 1usize)];
            let path = format!("{history}/zz-no-such-folder/x");
            let mut named_total = 0usize;
            for p in 0..passes {
                std::thread::sleep(Duration::from_secs(if p == 0 { 0 } else { settle }));
                let c0 = cpu_ms();
                let dirty = queue.lock().unwrap().take();
                named_total += dirty.folders.len();
                if dirty.rescan {
                    t.events_lost();
                } else {
                    t.note_dirty(&dirty.folders);
                }
                let before = (t.folders_read, t.folders_trusted);
                let named = t.mentioned(&roots, &|_| false, &path, now - ago);
                let spent = cpu_ms() - c0;
                if p > 0 {
                    ask_ms += spent;
                }
                asked += 1;
                yes += named as usize;
                extra += &format!(
                    " pass{p}_cpu_ms {spent:.1} named {} rescan {} opened {} trusted {}",
                    dirty.folders.len(),
                    dirty.rescan,
                    t.folders_read - before.0,
                    t.folders_trusted - before.1
                );
                t.end_look();
            }
            extra += &format!(
                " named_total {named_total} stream_id {}",
                stream.latest_id()
            );
        }
        _ => {
            eprintln!(
                "usage: ownersbench process|command|desktop|headless|transcripts <passes> ..."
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
