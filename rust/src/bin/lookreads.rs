//! Measures the reads of the loop's look on a Mac, one part for each run so `/usr/bin/time -l` gives that part's peak:
//! `lookreads floor`, `lookreads procs <all|orphan> <passes>`, `lookreads owners <passes>`,
//! `lookreads print <rules> <passes>`, `lookreads gen <file> <keeps> <verdicts>`, `lookreads keeps <file> <passes>`,
//! `lookreads head <file> <passes>` (the first line only), `lookreads found <file> <folders> <passes>` (the first line
//! and the verdicts of the first `folders` made-up folders), and the owner readers on a made-up tree made by
//! `lookreads gensessions <root> <n>`: `transcripts`, `desktop` and `headless` (each `<root> <passes>`), plus
//! `events <root> <passes> <changed>` (the event-fed look: a quiet pass with `changed` 0, a changed-folder pass with that many
//! folders named and appended each pass; only the look is timed), `command <passes>`, `board <runs> <passes>` and `boardfile <db> <passes>`.
//! Each run prints one line with the CPU time (user plus system) and the footprint. Trial program: it reads only,
//! and `gen` writes the one synthetic cache file it is given.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use swarmjanitor::cache::{Hit, OwnKeep};
use swarmjanitor::cachefile::{read_cache, read_cache_for, read_head, write_cache, Cache};
use swarmjanitor::json::Json;
use swarmjanitor::lookprint::look_print;
use swarmjanitor::owners::board::{Board, BoardOwner};
use swarmjanitor::owners::command::ask_program;
use swarmjanitor::owners::desktop::{DesktopCache, DesktopOwner};
use swarmjanitor::owners::headless::HeadlessOwner;
use swarmjanitor::owners::process::ProcessOwner;
use swarmjanitor::owners::transcripts::{claude_scratch_name, Transcripts};
use swarmjanitor::owners::Item;
use swarmjanitor::readings::{orphan_of, processes_where};
use swarmjanitor::{cpu_ms, current_uid, footprint_bytes, peak_rss_bytes};

fn arg(args: &[String], i: usize) -> usize {
    args.get(i).and_then(|a| a.parse().ok()).unwrap_or(1)
}

fn done(part: &str, what: &str) {
    let (now, peak) = footprint_bytes().unwrap_or((0, 0));
    println!(
        "{part} {what} cpu_ms {:.2} footprint {now} peak_footprint {peak} peak_rss {}",
        cpu_ms(),
        peak_rss_bytes()
    );
}

/// A cache with `keeps` look keeps in its first line and `verdicts` keeps of the item's own, made up.
fn synthetic(keeps: usize, verdicts: usize) -> Cache {
    let mut cache = Cache::default();
    let list = (0..keeps)
        .map(|i| {
            Json::Obj(vec![
                ("look".into(), Json::Str(format!("look{i:08}"))),
                ("rule".into(), Json::Str(format!("rule-{}", i % 40))),
                ("verdict".into(), Json::Str("keep".into())),
                ("low".into(), Json::Bool(i % 7 == 0)),
            ])
        })
        .collect();
    cache.head.push(("keeps".into(), Json::Arr(list)));
    for i in 0..verdicts {
        cache.verdicts.put(
            &format!("/scratch/dir-{}/item-{i}", i % 500),
            Hit::Own(OwnKeep {
                keep: "in use".into(),
                question: 3,
                print: format!("p{i:010}"),
                until: 1_700_000_000_000,
                extra: Vec::new(),
            }),
        );
    }
    cache
}

/// The made-up sessions under `root`: `n` app records in `sessions/acct/`, `n` headless files in `headless/` and one
/// transcript for each in `history/<working folder>/`, each with a few lines and one scratch number.
fn gen_sessions(root: &str, n: usize) {
    for sub in ["sessions/acct", "headless", "history"] {
        std::fs::create_dir_all(format!("{root}/{sub}")).expect("mkdir");
    }
    for i in 0..n {
        let (id, cli, cwd) = (
            format!("local_{i:06}"),
            format!("cli-{i:06}"),
            format!("/scratch/work/item-{i}"),
        );
        let record = format!(
            "{{\"sessionId\":\"{id}\",\"cliSessionId\":\"{cli}\",\"cwd\":\"{cwd}\",\"isArchived\":{}}}",
            i % 2 == 0
        );
        std::fs::write(format!("{root}/sessions/acct/{id}.json"), record).expect("record");
        let head = format!(
            "{{\"pid\":{},\"sessionId\":\"h-{i:06}\",\"cwd\":\"{cwd}\",\"entrypoint\":\"sdk-cli\"}}",
            i + 1
        );
        std::fs::write(format!("{root}/headless/{i}.json"), head).expect("headless");
        let dir = format!("{root}/history/{}", claude_scratch_name(&cwd));
        std::fs::create_dir_all(&dir).expect("history");
        let line = format!(
            "{{\"sessionId\":\"{cli}\",\"scratchpadDirectory\":\"/tmp/s/{}/scratchpad\"}}\n",
            1000 + i
        );
        let text = line.repeat(20);
        std::fs::write(format!("{dir}/{cli}.jsonl"), &text).expect("transcript");
        std::fs::write(format!("{dir}/h-{i:06}.jsonl"), &text).expect("transcript");
    }
}

/// A command that prints `yes` and takes the path as its last argument (the shell sees it as `$1`).
fn sh_yes() -> Vec<String> {
    ["/bin/sh", "-c", "echo yes", "sh"]
        .map(String::from)
        .to_vec()
}

fn made_transcripts(root: &str) -> Rc<RefCell<Transcripts>> {
    Rc::new(RefCell::new(Transcripts::new(
        &format!("{root}/history"),
        None,
    )))
}

fn item_of(i: usize) -> Item {
    Item {
        path: format!("/scratch/work/item-{i}"),
        id: Some(format!("local_{i:06}")),
        short_scratch: Some((1000 + i).to_string()),
        ..Item::default()
    }
}

fn board_rows(runs: usize) -> Board {
    Board {
        worktrees: "/scratch/wt".into(),
        work: Some("/scratch/work".into()),
        runs: (0..runs)
            .map(|i| {
                (
                    format!("T-{i}#{i}-1"),
                    ["done", "running", "failed"][i % 3].into(),
                )
            })
            .collect(),
        tickets: (0..runs)
            .map(|i| (format!("T-{i}"), ["done", "open"][i % 2].into()))
            .collect(),
    }
}

fn ask_board(board: &Board, runs: usize) -> usize {
    let owner = BoardOwner::new(std::slice::from_ref(board));
    (0..runs)
        .filter(|i| {
            let item = Item {
                path: format!(
                    "/scratch/wt/{}",
                    swarmjanitor::owners::board::run_folder(&format!("T-{i}#{i}-1"))
                ),
                ..Item::default()
            };
            owner.ask(&item).why().is_some()
        })
        .count()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let part = args.get(1).map_or("", String::as_str);
    match part {
        "floor" => done("floor", ""),
        "procs" => {
            let all = args.get(2).is_some_and(|a| a == "all");
            let uid = current_uid();
            let mut n = 0;
            for _ in 0..arg(&args, 3) {
                n = if all {
                    processes_where(&|_| true).len()
                } else {
                    processes_where(&orphan_of(uid)).len()
                };
            }
            done("procs", &format!("{} built {n}", args[2]));
        }
        "owners" => {
            let list = processes_where(&|_| true);
            let mut answered = 0;
            for _ in 0..arg(&args, 2) {
                let owner = ProcessOwner::new(&list);
                for p in &list {
                    let item = Item {
                        pid: Some(p.pid),
                        ..Item::default()
                    };
                    if owner.ask(&item).why().is_some() {
                        answered += 1;
                    }
                }
            }
            done(
                "owners",
                &format!("processes {} answered {answered}", list.len()),
            );
        }
        "print" => {
            let rules = format!(
                "[{}]",
                (0..arg(&args, 2))
                    .map(|i| format!(
                        "{{\"name\":\"rule-{i}\",\"kind\":\"folder\",\"match\":\"scratch-{i}\"}}"
                    ))
                    .collect::<Vec<_>>()
                    .join(",")
            );
            let mut p = String::new();
            for _ in 0..arg(&args, 3) {
                p = look_print(true, true, Some(&rules), false);
            }
            done("print", &format!("rules_bytes {} print {p}", rules.len()));
        }
        "gen" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: lookreads gen <file> <keeps> <verdicts>");
                std::process::exit(2);
            };
            let (keeps, verdicts) = (arg(&args, 3), arg(&args, 4));
            let cache = synthetic(keeps, verdicts);
            write_cache(Path::new(file), &cache).expect("write");
            println!("gen keeps {keeps} verdicts {verdicts}");
        }
        "keeps" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: lookreads keeps <file> <passes>");
                std::process::exit(2);
            };
            let (mut k, mut v) = (0, 0);
            for _ in 0..arg(&args, 3) {
                let Some(cache) = read_cache(Path::new(file)) else {
                    eprintln!("lookreads: {file} is not a format 4 cache file");
                    std::process::exit(1);
                };
                k = cache.keeps().len();
                v = cache.verdicts.len();
            }
            done("keeps", &format!("keeps {k} verdicts {v}"));
        }
        "head" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: lookreads head <file> <passes>");
                std::process::exit(2);
            };
            let (mut k, mut v) = (0, 0);
            for _ in 0..arg(&args, 3) {
                let Some(cache) = read_head(Path::new(file)) else {
                    eprintln!("lookreads: {file} is not a format 4 cache file");
                    std::process::exit(1);
                };
                k = cache.keeps().len();
                v = cache.verdicts.len();
            }
            done("head", &format!("keeps {k} verdicts {v}"));
        }
        "found" => {
            let Some(file) = args.get(2) else {
                eprintln!("usage: lookreads found <file> <folders> <passes>");
                std::process::exit(2);
            };
            let found: Vec<String> = (0..arg(&args, 3))
                .map(|i| format!("/scratch/dir-{i}"))
                .collect();
            let (mut k, mut v) = (0, 0);
            for _ in 0..arg(&args, 4) {
                let Some(cache) = read_cache_for(Path::new(file), &found) else {
                    eprintln!("lookreads: {file} is not a format 4 cache file");
                    std::process::exit(1);
                };
                k = cache.keeps().len();
                v = cache.verdicts.len();
            }
            done("found", &format!("keeps {k} verdicts {v}"));
        }
        "events" => {
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads events <root> <passes> <changed folders each pass>");
                std::process::exit(2);
            };
            let passes = arg(&args, 3);
            let changed: usize = args.get(4).and_then(|a| a.parse().ok()).unwrap_or(0);
            let real = std::fs::canonicalize(format!("{root}/history")).expect("history folder");
            let n = std::fs::read_dir(&real).map_or(0, Iterator::count);
            let mut transcripts = Transcripts::new(real.to_str().expect("utf8"), None);
            transcripts.attach_events();
            // The first look is the full one that syncs the reader; the passes below are the repeat looks.
            let ask = |t: &mut Transcripts, i: usize| {
                let (own, all) = t.short_scratches_of(
                    &format!("cli-{i:06}"),
                    &[format!("/scratch/work/item-{i}")],
                );
                usize::from(own.is_some()) + all.len()
            };
            transcripts.end_look();
            let mut answered = (0..n).map(|i| ask(&mut transcripts, i)).sum::<usize>();
            let first = cpu_ms();
            let mut look_ms = 0.0;
            for pass in 0..passes {
                let named: Vec<String> = (0..changed.min(n))
                    .map(|k| {
                        let i = (pass * changed + k) % n;
                        let cwd = format!("/scratch/work/item-{i}");
                        let dir = real.join(claude_scratch_name(&cwd));
                        let line = format!(
                            "{{\"sessionId\":\"cli-{i:06}\",\"scratchpadDirectory\":\"/tmp/s/{}/scratchpad\"}}\n",
                            1000 + i
                        );
                        let mut f = std::fs::OpenOptions::new()
                            .append(true)
                            .open(dir.join(format!("cli-{i:06}.jsonl")))
                            .expect("transcript");
                        std::io::Write::write_all(&mut f, line.as_bytes()).expect("append");
                        dir.to_str().expect("utf8").to_string()
                    })
                    .collect();
                // Only the look is timed: the appends above stand for the writer, not for this reader.
                let before = cpu_ms();
                transcripts.note_dirty(&named);
                transcripts.end_look();
                answered += (0..n).map(|i| ask(&mut transcripts, i)).sum::<usize>();
                look_ms += cpu_ms() - before;
            }
            let each = look_ms / passes.max(1) as f64;
            println!(
                "events look_cpu_ms_each_pass {each:.3} first_look_cpu_ms {first:.2} ms_per_second_at_120s {:.4}",
                each / 120.0
            );
            done("events", &format!("sessions {n} changed_each_pass {changed} answered {answered}"));
        }
        "gensessions" => {
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads gensessions <root> <n>");
                std::process::exit(2);
            };
            gen_sessions(root, arg(&args, 3));
            println!("gensessions {}", arg(&args, 3));
        }
        "transcripts" | "desktop" | "headless" => {
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads {part} <root> <passes>");
                std::process::exit(2);
            };
            let n = std::fs::read_dir(format!("{root}/headless")).map_or(0, Iterator::count);
            let transcripts = made_transcripts(root);
            let mut desktop_cache = DesktopCache::default();
            let mut seen = HashMap::new();
            let mut answered = 0;
            for _ in 0..arg(&args, 3) {
                transcripts.borrow_mut().end_look();
                match part {
                    "transcripts" => {
                        for i in 0..n {
                            let cwd = format!("/scratch/work/item-{i}");
                            let (own, all) = transcripts
                                .borrow_mut()
                                .short_scratches_of(&format!("cli-{i:06}"), &[cwd]);
                            answered += usize::from(own.is_some()) + all.len();
                        }
                    }
                    "desktop" => {
                        let mut owner = DesktopOwner::new(
                            &format!("{root}/sessions"),
                            None,
                            &mut desktop_cache,
                            transcripts.clone(),
                        )
                        .expect("desktop");
                        answered += (0..n)
                            .filter(|&i| owner.ask(&item_of(i)).why().is_some())
                            .count();
                    }
                    _ => {
                        let mut owner = HeadlessOwner::new(
                            &format!("{root}/headless"),
                            &mut seen,
                            &|pid| pid % 2 == 0,
                            transcripts.clone(),
                        )
                        .expect("headless");
                        answered += (0..n)
                            .filter(|&i| owner.ask(&item_of(i)).why().is_some())
                            .count();
                    }
                }
            }
            done(part, &format!("sessions {n} answered {answered}"));
        }
        "command" => {
            let argv = sh_yes();
            let mut yes = 0;
            for _ in 0..arg(&args, 2) {
                yes += usize::from(ask_program(&argv, "/scratch/work/item-1", Some("s")).is_ok());
            }
            done("command", &format!("answered {yes}"));
        }
        "board" => {
            let runs = arg(&args, 2);
            let board = board_rows(runs);
            let mut n = 0;
            for _ in 0..arg(&args, 3) {
                n = ask_board(&board, runs);
            }
            done("board", &format!("runs {runs} answered {n}"));
        }
        "boardfile" => {
            let Some(db) = args.get(2) else {
                eprintln!("usage: lookreads boardfile <db> <passes>");
                std::process::exit(2);
            };
            let mut runs = 0;
            for _ in 0..arg(&args, 3) {
                let Ok(b) = Board::from_file(db, "/scratch/wt", Some("/scratch/work")) else {
                    eprintln!("lookreads: {db} cannot be read as a board file");
                    std::process::exit(1);
                };
                runs = b.runs.len();
            }
            done("boardfile", &format!("runs {runs}"));
        }
        _ => {
            eprintln!("usage: lookreads floor|procs|owners|print|gen|keeps|head|found|events|gensessions|transcripts|desktop|headless|command|board|boardfile");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_made_up_cache_reads_back_with_its_keeps_and_verdicts() {
        let dir = std::env::temp_dir().join(format!("lookreads-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("cache.json");
        write_cache(&file, &synthetic(30, 250)).unwrap();
        let back = read_cache(&file).unwrap();
        assert_eq!((back.keeps().len(), back.verdicts.len()), (30, 250));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_made_up_sessions_are_read_by_each_owner() {
        let root = std::env::temp_dir().join(format!("lookreads-s-{}", std::process::id()));
        let root = root.to_str().unwrap().to_string();
        gen_sessions(&root, 6);
        let transcripts = made_transcripts(&root);
        let (own, all) = transcripts
            .borrow_mut()
            .short_scratches_of("cli-000002", &["/scratch/work/item-2".to_string()]);
        assert_eq!((own.as_deref(), all.len()), (Some("1002"), 1));
        let mut cache = DesktopCache::default();
        let mut desktop = DesktopOwner::new(
            &format!("{root}/sessions"),
            None,
            &mut cache,
            transcripts.clone(),
        )
        .unwrap();
        // record 1 is not archived: it names the folder; record 2 is archived: its session is over
        assert!(desktop.ask(&item_of(1)).why().is_some());
        assert!(desktop.ask(&item_of(2)).why().is_none());
        let mut seen = HashMap::new();
        let mut headless = HeadlessOwner::new(
            &format!("{root}/headless"),
            &mut seen,
            &|p| p % 2 == 0,
            transcripts,
        )
        .unwrap();
        // file 1 holds pid 2 (alive): it runs in the folder
        assert!(headless.ask(&item_of(1)).why().is_some());
        let board = board_rows(9);
        assert_eq!(ask_board(&board, 9), 3);
        assert!(ask_program(&sh_yes(), "/x", None).is_ok());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_event_fed_look_trusts_quiet_folders_and_reads_a_named_one() {
        let root = std::env::temp_dir().join(format!("lookreads-e-{}", std::process::id()));
        let root = root.to_str().unwrap().to_string();
        gen_sessions(&root, 4);
        let real = std::fs::canonicalize(format!("{root}/history")).unwrap();
        let mut t = Transcripts::new(real.to_str().unwrap(), None);
        t.attach_events();
        let cwd = ["/scratch/work/item-1".to_string()];
        let first = t.short_scratches_of("cli-000001", &cwd).0;
        assert_eq!(first.as_deref(), Some("1001"));
        t.end_look();
        let dir = real.join(claude_scratch_name(&cwd[0]));
        let line = "{\"sessionId\":\"cli-000001\",\"scratchpadDirectory\":\"/tmp/s/7777/x\"}\n";
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .open(dir.join("cli-000001.jsonl"))
            .unwrap();
        std::io::Write::write_all(&mut f, line.as_bytes()).unwrap();
        t.note_dirty(&[dir.to_str().unwrap().to_string()]);
        assert!(t.short_scratches_of("cli-000001", &cwd).0.is_some());
        std::fs::remove_dir_all(&root).unwrap();
    }
}
