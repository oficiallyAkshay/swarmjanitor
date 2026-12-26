//! Measures the reads of the loop's look on a Mac, one part for each run so `/usr/bin/time -l` gives that part's peak:
//! `lookreads floor`, `lookreads procs <all|orphan> <passes>`, `lookreads owners <passes>`,
//! `lookreads cmdlines <passes>` (process list plus the command lines of this user's processes),
//! `lookreads print <rules> <passes>`, `lookreads gen <file> <keeps> <verdicts>`, `lookreads keeps <file> <passes>`,
//! `lookreads head <file> <passes>` (the first line only), `lookreads found <file> <folders> <passes>` (the first line
//! and the verdicts of the first `folders` made-up folders), and the owner readers on a made-up tree made by
//! `lookreads gensessions <root> <n>`: `transcripts`, `desktop` and `headless` (each `<root> <passes>`), plus
//! `events <root> <passes> <changed>` (the event-fed look: a quiet pass with `changed` 0, a changed-folder pass with that many
//! folders named and appended each pass; only the look is timed),
//! `transcriptsfed <root> <passes> [bylist]` (the same look fed by the file event stream: one full look, then only the folders
//! the stream names), `transcripts-events <root> <passes>` (one full look in event mode, then repeat looks with no folder named),
//! `transcripts-kept <root> <passes> [changed]` (file stream, answers kept; `changed` files are appended and named before
//! each pass, and only the look is timed),
//! `cmdlines <all|orphan|kept> <passes>` (full command lines through `KERN_PROCARGS2`, for every process, for the
//! candidates and their ancestors only, or for those not read in an earlier pass), `reread <passes>`,
//! plus `command <passes>`, `board <runs> <passes>` and `boardfile <db> <passes>`, and `files <passes>`: the working
//! folders and open files of this user's processes through `proc_pidinfo` (`read_processes`), and the judging of each
//! candidate: `lookreads judge <folders> <passes>` takes one look (real processes, an empty home) and asks the judge about
//! `folders` made-up folders (each with a `.git` entry) and about every process the candidate rule `orphan_of` picks.
//! Each run prints one line with the CPU time (user plus system) and the footprint. Trial program: it reads only,
//! and `gen` writes the one synthetic cache file it is given.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;
use swarmjanitor::cache::{Hit, OwnKeep};
use swarmjanitor::cachefile::{read_cache, read_cache_for, read_head, write_cache, Cache};
use swarmjanitor::json::Json;
use swarmjanitor::judge::judge_with;
use swarmjanitor::lookprint::look_print;
use swarmjanitor::lookread::{
    flagged_in, git_of_folder, judge_folder, take_look, Kept, SessionPaths,
};
use swarmjanitor::owners::board::{Board, BoardOwner};
use swarmjanitor::owners::command::ask_program;
use swarmjanitor::owners::desktop::{DesktopCache, DesktopOwner};
use swarmjanitor::owners::headless::HeadlessOwner;
use swarmjanitor::owners::process::ProcessOwner;
use swarmjanitor::owners::transcripts::{claude_scratch_name, Transcripts};
use swarmjanitor::owners::Item;
use swarmjanitor::readings::{
    command_lines_for, orphan_of, processes_where, read_command_line, CommandLines,
};
use swarmjanitor::types::{GitAnswer, Item as JudgeItem, OwnerAnswer};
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

/// With `EVENTS=1` the reader runs as the loop's does: fed by the file event stream, which names nothing here.
fn made_transcripts(root: &str) -> Rc<RefCell<Transcripts>> {
    let mut t = Transcripts::new(&format!("{root}/history"), None);
    if std::env::var_os("EVENTS").is_some() {
        t.attach_events();
        t.look();
    }
    Rc::new(RefCell::new(t))
}

/// One look at every made-up session: the short scratch name of each, as the transcript reader answers it.
///
/// With `by_name` no working directory is given, so the reader cannot find the folder at once and lists the history
/// (the look the file event stream changes); with it off, the folder is found from the working directory.
fn look_every_session(transcripts: &Rc<RefCell<Transcripts>>, n: usize, by_name: bool) -> usize {
    let mut answered = 0;
    transcripts.borrow_mut().end_look();
    transcripts.borrow_mut().expect_sessions(n);
    for i in 0..n {
        let cwds = if by_name {
            Vec::new()
        } else {
            vec![format!("/scratch/work/item-{i}")]
        };
        let (own, all) = transcripts
            .borrow_mut()
            .short_scratches_of(&format!("cli-{i:06}"), &cwds);
        answered += usize::from(own.is_some()) + all.len();
    }
    answered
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
        "cmdlines" => {
            let all = args.get(2).is_some_and(|a| a == "all");
            let kept = args.get(2).is_some_and(|a| a == "kept");
            let uid = current_uid();
            let mut keep = CommandLines::default();
            let mut n = 0;
            for _ in 0..arg(&args, 3) {
                let table = processes_where(&|_| true);
                n = if all {
                    command_lines_for(&table, &|_| true).len()
                } else if kept {
                    keep.lines_where(&table, &orphan_of(uid), &read_command_line)
                        .len()
                } else {
                    command_lines_for(&table, &orphan_of(uid)).len()
                };
            }
            done("cmdlines", &format!("{} read {n}", args[2]));
        }
        "reread" => {
            // The first read (every process new) and then `passes` steady re-reads, each timed on its own.
            let uid = current_uid();
            let mut reader = swarmjanitor::procread::LookReader::default();
            let before = cpu_ms();
            let n = swarmjanitor::lookread::read_processes(uid, &mut reader)
                .procs
                .map_or(0, |p| p.len());
            let first = cpu_ms() - before;
            let before = cpu_ms();
            let passes = arg(&args, 2);
            for _ in 0..passes {
                swarmjanitor::lookread::read_processes(uid, &mut reader);
            }
            let each = (cpu_ms() - before) / passes as f64;
            done(
                "reread",
                &format!("processes {n} first_ms {first:.2} each_ms {each:.3}"),
            );
        }
        "files" => {
            let (mut cwds, mut open, mut unreadable) = (0, 0, false);
            let mut reader = swarmjanitor::procread::LookReader::default();
            for _ in 0..arg(&args, 2) {
                let got = swarmjanitor::lookread::read_processes(current_uid(), &mut reader);
                cwds = got.cwds.map_or(0, |c| c.len());
                open = got.open_paths.map_or(0, |o| o.len());
                unreadable = got.unreadable_may_be_in;
            }
            done(
                "files",
                &format!("cwds {cwds} open {open} unreadable {unreadable}"),
            );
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
            done(
                "events",
                &format!("sessions {n} changed_each_pass {changed} answered {answered}"),
            );
        }
        "gensessions" => {
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads gensessions <root> <n>");
                std::process::exit(2);
            };
            gen_sessions(root, arg(&args, 3));
            println!("gensessions {}", arg(&args, 3));
        }
        "transcriptsfed" => {
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads transcriptsfed <root> <passes>");
                std::process::exit(2);
            };
            let n = std::fs::read_dir(format!("{root}/headless")).map_or(0, Iterator::count);
            let transcripts = made_transcripts(root);
            let history = swarmjanitor::events::real_roots(vec![format!("{root}/history")]);
            if !swarmjanitor::sys::start_events_with_files(&history, &history) {
                eprintln!("no file event stream here");
                std::process::exit(3);
            }
            if args.iter().any(|a| a == "folderlevel") {
                transcripts.borrow_mut().attach_events();
            } else {
                transcripts.borrow_mut().attach_file_events();
            }
            if args.iter().any(|a| a == "keep") {
                transcripts.borrow_mut().keep_answers();
            }
            let by_list = args.get(4).is_some_and(|a| a == "bylist");
            transcripts.borrow_mut().expect_sessions(n);
            let mut answered = 0;
            for pass in 0..arg(&args, 3) {
                let dirty = swarmjanitor::sys::take_dirty();
                if dirty.rescan || dirty.files_lost {
                    transcripts.borrow_mut().events_lost();
                }
                transcripts.borrow_mut().note_dirty(&dirty.folders);
                transcripts.borrow_mut().note_dirty_files(&dirty.files);
                transcripts.borrow_mut().end_look();
                let before = (cpu_ms(), transcripts.borrow().folders_trusted);
                let only = if pass > 0 && args.iter().any(|a| a == "named") {
                    transcripts.borrow().named_sessions()
                } else {
                    None
                };
                if let Some(ids) = only {
                    // The look holds the answer of every other session: ask only the sessions the stream named.
                    for id in ids {
                        let (own, all) = transcripts.borrow_mut().short_scratches_of(&id, &[]);
                        answered += usize::from(own.is_some()) + all.len();
                    }
                }
                for i in 0..n {
                    if pass > 0 && args.iter().any(|a| a == "named") {
                        break;
                    }
                    // `bylist` gives no working folder, so the look reads the list of folders, not one named file.
                    let cwds = if by_list {
                        Vec::new()
                    } else {
                        vec![format!("/scratch/work/item-{i}")]
                    };
                    let (own, all) = transcripts
                        .borrow_mut()
                        .short_scratches_of(&format!("cli-{i:06}"), &cwds);
                    answered += usize::from(own.is_some()) + all.len();
                }
                println!(
                    "pass {pass} look_cpu_ms {:.2} trusted {} kept {}",
                    cpu_ms() - before.0,
                    transcripts.borrow().folders_trusted - before.1,
                    transcripts.borrow().answers_kept
                );
                std::thread::sleep(std::time::Duration::from_millis(1500));
            }
            done("transcriptsfed", &format!("answered {answered}"));
        }
        "transcripts" | "desktop" | "headless" => {
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads {part} <root> <passes>");
                std::process::exit(2);
            };
            let n = std::fs::read_dir(format!("{root}/headless")).map_or(0, Iterator::count);
            let transcripts = made_transcripts(root);
            let mut desktop_cache = DesktopCache::default();
            // `desktopevents`-style run: the record folder is watched, so a quiet look walks nothing.
            let record_events = args.iter().any(|a| a == "recordevents");
            if record_events {
                let real = std::fs::canonicalize(format!("{root}/sessions")).expect("sessions");
                desktop_cache.attach_events(vec![real.to_string_lossy().into_owned()]);
            }
            let mut seen = HashMap::new();
            let mut answered = 0;
            // The asks are made once, outside the timing: the loop's own asks come from its candidates, not from this bench.
            let items: Vec<Item> = if part == "desktop" {
                (0..n).map(item_of).collect()
            } else {
                Vec::new()
            };
            // `keep`: file level answers are kept, so a repeat look over an idle history is one lookup for all sessions.
            let keep = args.iter().any(|a| a == "keep");
            if keep {
                transcripts.borrow_mut().attach_file_events();
                transcripts.borrow_mut().keep_answers();
            }
            // `limit`: the loop's own setting (`Transcripts::for_loop`): a path no transcript names is asked in full once in each gap.
            if args.iter().any(|a| a == "limit") {
                transcripts
                    .borrow_mut()
                    .limit_misses(std::time::Duration::from_secs(
                        swarmjanitor::consts::FULL_MISS_GAP_S,
                    ));
            }
            for pass in 0..arg(&args, 3) {
                let pass_start = cpu_ms();
                transcripts.borrow_mut().end_look();
                match part {
                    "transcripts" => {
                        transcripts.borrow_mut().expect_sessions(n);
                        for i in 0..n {
                            let cwd = format!("/scratch/work/item-{i}");
                            let (own, all) = transcripts
                                .borrow_mut()
                                .short_scratches_of(&format!("cli-{i:06}"), &[cwd]);
                            answered += usize::from(own.is_some()) + all.len();
                        }
                    }
                    "desktop" => {
                        let built_from = cpu_ms();
                        let mut owner = DesktopOwner::new(
                            &format!("{root}/sessions"),
                            None,
                            &mut desktop_cache,
                            transcripts.clone(),
                        )
                        .expect("desktop");
                        let built_ms = cpu_ms() - built_from;
                        let asks_from = cpu_ms();
                        answered += items
                            .iter()
                            .filter(|item| owner.ask(item).why().is_some())
                            .count();
                        if record_events {
                            println!(
                                "pass {pass} build_cpu_ms {built_ms:.3} asks_cpu_ms {:.3} look_cpu_ms {:.3} trusted {}",
                                cpu_ms() - asks_from,
                                cpu_ms() - pass_start,
                                desktop_cache.looks_trusted
                            );
                        }
                    }
                    _ => {
                        let mut owner = HeadlessOwner::new(
                            &format!("{root}/headless"),
                            &mut seen,
                            &|pid| pid % 2 == 0,
                            transcripts.clone(),
                        )
                        .expect("headless");
                        if keep {
                            println!("  built {:.3}", cpu_ms() - pass_start);
                        }
                        answered += (0..n)
                            .filter(|&i| owner.ask(&item_of(i)).why().is_some())
                            .count();
                    }
                }
                if keep {
                    println!(
                        "pass {pass} look_cpu_ms {:.3} derived_kept {}",
                        cpu_ms() - pass_start,
                        transcripts.borrow().derived_kept
                    );
                }
            }
            done(part, &format!("sessions {n} answered {answered}"));
        }
        "transcriptloop" => {
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads transcriptloop <root> <turns>");
                std::process::exit(2);
            };
            let history = format!("{root}/history");
            let streaming = swarmjanitor::start_events(std::slice::from_ref(&history));
            let mut t = Transcripts::new(&history, None);
            t.attach_events();
            let t = std::rc::Rc::new(std::cell::RefCell::new(t));
            let mut events = || {
                if streaming {
                    swarmjanitor::take_dirty()
                } else {
                    swarmjanitor::events::Dirty::default()
                }
            };
            let n = std::fs::read_dir(format!("{root}/headless")).map_or(0, Iterator::count);
            let mut ask = |t: &mut Transcripts| {
                (0..n)
                    .map(|i| {
                        let cwd = format!("/scratch/work/item-{i}");
                        let (own, all) = t.short_scratches_of(&format!("cli-{i:06}"), &[cwd]);
                        usize::from(own.is_some()) + all.len()
                    })
                    .sum()
            };
            let (mut hot, mut rest, mut level) = (|| false, || (), || None);
            let job = swarmjanitor::run::WalkJob {
                roots: vec![],
                top_names: None,
                every_turns: u64::MAX,
                cache_file: None,
                owns_cache: false,
                look: None,
                hot: &mut hot,
                level: &mut level,
                rest: &mut rest,
                events: Some(&mut events),
                judge: None,
                transcripts: Some(t),
                ask: Some(swarmjanitor::run::TranscriptAsk {
                    every_turns: 1,
                    ask: &mut ask,
                }),
                look_rules: None,
                scratch_root: None,
            };
            let mut log = swarmjanitor::log::Log::new(std::io::stdout());
            let turns = arg(&args, 3) as u64;
            swarmjanitor::run::run_with(
                &mut log,
                Some(turns),
                std::time::Duration::from_secs(1),
                Some(job),
            );
            done(
                "transcriptloop",
                &format!("streaming {streaming} turns {turns}"),
            );
        }
        "transcripts-events" => {
            // The repeat look in event mode: one full look, then looks with no folder named by the stream.
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads transcripts-events <root> <passes> [off]");
                std::process::exit(2);
            };
            let n = std::fs::read_dir(format!("{root}/headless")).map_or(0, Iterator::count);
            let history = std::fs::canonicalize(format!("{root}/history"))
                .expect("history folder")
                .to_string_lossy()
                .into_owned();
            let transcripts = Rc::new(RefCell::new(Transcripts::new(
                &history,
                Some(&format!("{root}/transcripts.list")),
            )));
            let events = args.get(4).is_none_or(|a| a != "off");
            if events {
                transcripts.borrow_mut().attach_events();
            }
            let start = cpu_ms();
            let mut answered = look_every_session(&transcripts, n, true);
            let first = cpu_ms() - start;
            let passes = arg(&args, 3);
            let again = cpu_ms();
            for _ in 0..passes {
                answered += look_every_session(&transcripts, n, true);
            }
            let repeat = cpu_ms() - again;
            let (read, trusted) = {
                let t = transcripts.borrow();
                (t.folders_read, t.folders_trusted)
            };
            done(
                part,
                &format!("sessions {n} answered {answered} first_look_cpu_ms {first:.2} repeat_looks {passes} repeat_cpu_ms {repeat:.2} folders_read {read} folders_trusted {trusted}"),
            );
        }
        "transcripts-kept" => {
            // The whole repeat look over every session from the kept answers: file stream attached, answers kept, the
            // 500 questions built once, no copy of an answer.
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads transcripts-kept <root> <passes>");
                std::process::exit(2);
            };
            let n = std::fs::read_dir(format!("{root}/headless")).map_or(0, Iterator::count);
            let history = std::fs::canonicalize(format!("{root}/history"))
                .expect("history folder")
                .to_string_lossy()
                .into_owned();
            let mut t = Transcripts::new(&history, Some(&format!("{root}/transcripts.list")));
            t.attach_file_events();
            t.keep_answers();
            t.expect_sessions(n);
            let asks: Vec<(String, Vec<String>)> = (0..n)
                .map(|i| {
                    (
                        format!("cli-{i:06}"),
                        vec![format!("/scratch/work/item-{i}")],
                    )
                })
                .collect();
            let mut answered = 0;
            for (id, cwds) in &asks {
                let a = t.short_scratches_shared(id, cwds);
                answered += usize::from(a.0.is_some()) + a.1.len();
            }
            let passes = arg(&args, 3);
            // `changed` files are appended to and named by the stream before each pass; only the look is timed.
            let changed: usize = args.get(4).and_then(|a| a.parse().ok()).unwrap_or(0);
            let mut look_ms = 0.0;
            for pass in 0..passes {
                let named: Vec<String> = (0..changed.min(n))
                    .map(|k| {
                        let i = (pass * changed + k) % n;
                        let dir = std::path::Path::new(&history)
                            .join(claude_scratch_name(&format!("/scratch/work/item-{i}")));
                        let file = dir.join(format!("cli-{i:06}.jsonl"));
                        let line = format!(
                            "{{\"sessionId\":\"cli-{i:06}\",\"scratchpadDirectory\":\"/tmp/s/{}/scratchpad\"}}\n",
                            1000 + i
                        );
                        let mut f = std::fs::OpenOptions::new()
                            .append(true)
                            .open(&file)
                            .expect("transcript");
                        std::io::Write::write_all(&mut f, line.as_bytes()).expect("append");
                        file.to_string_lossy().into_owned()
                    })
                    .collect();
                let before = cpu_ms();
                t.note_dirty_files(&named);
                t.end_look();
                for (id, cwds) in &asks {
                    let a = t.short_scratches_shared(id, cwds);
                    answered += usize::from(a.0.is_some()) + a.1.len();
                }
                look_ms += cpu_ms() - before;
            }
            done(
                part,
                &format!("sessions {n} answered {answered} repeat_looks {passes} changed_each_pass {changed} look_cpu_ms_each_pass {:.3} kept {}", look_ms / passes.max(1) as f64, t.answers_kept),
            );
        }
        "command" => {
            let argv = sh_yes();
            let mut yes = 0;
            for _ in 0..arg(&args, 2) {
                yes += usize::from(ask_program(&argv, "/scratch/work/item-1", Some("s")).is_ok());
            }
            done("command", &format!("answered {yes}"));
        }
        "gitflags" => {
            // git and file flags for each folder directly under <root>, as the judge asks them
            let Some(root) = args.get(2) else {
                eprintln!("usage: lookreads gitflags <root> <passes>");
                std::process::exit(2);
            };
            let folders: Vec<String> = std::fs::read_dir(root)
                .map(|rd| {
                    rd.flatten()
                        .filter(|e| e.path().is_dir())
                        .map(|e| e.path().to_string_lossy().into_owned())
                        .collect()
                })
                .unwrap_or_default();
            let (mut unknown, mut flagged) = (0, 0);
            for _ in 0..arg(&args, 3) {
                unknown = folders
                    .iter()
                    .filter(|f| matches!(git_of_folder(f), GitAnswer::Unknown))
                    .count();
                flagged = folders.iter().map(|f| flagged_in(f).len()).sum();
            }
            done(
                "gitflags",
                &format!(
                    "folders {} gitUnknown {unknown} flagged {flagged}",
                    folders.len()
                ),
            );
        }
        "registry" => {
            // the rule registry read from the manifest the program carries, with and without a user rules.json
            let manifest = include_str!("../rules-registry.json");
            let user = args.get(3).and_then(|f| std::fs::read_to_string(f).ok());
            let mut rules = 0;
            for _ in 0..arg(&args, 2) {
                let reg = swarmjanitor::registry::Registry::read(manifest, user.as_deref());
                rules = reg.rules.len();
                std::hint::black_box(reg.rules_print());
            }
            done("registry", &format!("rules {rules}"));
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
        "judge" => {
            let folders = arg(&args, 2);
            let root = std::env::temp_dir().join(format!("lookreads-judge-{}", std::process::id()));
            let home = root.join("home");
            std::fs::create_dir_all(&home).expect("home");
            let paths: Vec<String> = (0..folders)
                .map(|i| {
                    let d = root.join(format!("repo-{i}"));
                    std::fs::create_dir_all(d.join(".git")).expect("folder");
                    d.to_string_lossy().into_owned()
                })
                .collect();
            let uid = current_uid();
            let sp = SessionPaths::under(&home.to_string_lossy());
            let mut verdicts = 0;
            let mut procs = 0;
            let t = std::time::Instant::now();
            let mut taken = take_look(&sp, &mut Kept::default(), 0, 0, uid, None);
            let look_ms = t.elapsed().as_secs_f64() * 1000.0;
            let cpu_start = cpu_ms();
            for _ in 0..arg(&args, 3) {
                for p in &paths {
                    let _ = judge_folder(&mut taken, p);
                    verdicts += 1;
                }
                let list = processes_where(&orphan_of(uid));
                procs = list.len();
                for p in list {
                    let item = JudgeItem::Process(p, OwnerAnswer::Unknown);
                    let _ = judge_with(&item, &taken.look);
                    verdicts += 1;
                }
            }
            let judge_cpu = cpu_ms() - cpu_start;
            let _ = std::fs::remove_dir_all(&root);
            done(
                "judge",
                &format!(
                    "folders {folders} processes {procs} verdicts {verdicts} look_wall_ms {look_ms:.2} judging_cpu_ms {judge_cpu:.2}"
                ),
            );
        }
        _ => {
            eprintln!("usage: lookreads floor|procs|owners|gitflags|print|gen|keeps|head|found|events|gensessions|transcripts|transcriptsfed|transcripts-events|transcripts-kept|transcriptloop|desktop|headless|command|board|boardfile");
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
    fn a_repeat_look_in_event_mode_opens_no_folder() {
        let root = std::env::temp_dir().join(format!("lookreads-e-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        let root = root.to_str().unwrap().to_string();
        gen_sessions(&root, 6);
        let transcripts = Rc::new(RefCell::new(Transcripts::new(
            &format!("{root}/history"),
            None,
        )));
        transcripts.borrow_mut().attach_events();
        let first = look_every_session(&transcripts, 6, true);
        let opened = transcripts.borrow().folders_read;
        assert!(opened > 0);
        assert_eq!(look_every_session(&transcripts, 6, true), first);
        assert_eq!(transcripts.borrow().folders_read, opened);
        assert!(transcripts.borrow().folders_trusted > 0);
        std::fs::remove_dir_all(&root).unwrap();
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
        let root = std::env::temp_dir().join(format!("lookreads-ev-{}", std::process::id()));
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
