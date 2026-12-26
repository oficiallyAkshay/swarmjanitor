//! The owner readers answer what the Node engine answers for the shared cases (`test/owner-cases/owners.json`), and a second
//! look over an unchanged transcript history reads no transcript folder again.

use std::cell::RefCell;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use swarmjanitor::json::{parse, Json};
use swarmjanitor::owners::board::{file_stamp, ticket_of_folder, Board, BoardOwner};
use swarmjanitor::owners::command::{ask_command, ask_program, command_answer, run_command};
use swarmjanitor::owners::desktop::{DesktopCache, DesktopOwner};
use swarmjanitor::owners::headless::HeadlessOwner;
use swarmjanitor::owners::process::ProcessOwner;
use swarmjanitor::owners::transcripts::Transcripts;
use swarmjanitor::owners::{Answer, Item, OwnerError};
use swarmjanitor::types::Process;

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sj-owners-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn text(j: &Json, root: &str) -> String {
    match j {
        Json::Null => "null".into(),
        Json::Bool(b) => b.to_string(),
        Json::Num(n) => n.to_string(),
        Json::Str(s) => format!("{:?}", s.replace("$ROOT", root)),
        Json::Arr(a) => format!(
            "[{}]",
            a.iter()
                .map(|v| text(v, root))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Json::Obj(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{k:?}:{}", text(v, root)))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

fn plant(root: &Path, c: &Json) {
    let r = root.to_str().unwrap();
    for d in c.get("dirs").map(|d| list(d)).unwrap_or_default() {
        fs::create_dir_all(root.join(d.as_str().unwrap())).unwrap();
    }
    let Some(Json::Obj(files)) = c.get("files") else {
        return;
    };
    for (rel, body) in files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let out = match body {
            Json::Str(s) => s.replace("$ROOT", r),
            other => text(other, r),
        };
        fs::write(path, out).unwrap();
    }
}

fn list(j: &Json) -> Vec<&Json> {
    match j {
        Json::Arr(a) => a.iter().collect(),
        _ => Vec::new(),
    }
}

fn pairs(j: Option<&Json>) -> Vec<(String, String)> {
    match j {
        Some(Json::Obj(o)) => o
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect(),
        _ => Vec::new(),
    }
}

fn item(j: &Json, root: &str) -> Item {
    Item {
        path: j
            .get("path")
            .and_then(Json::as_str)
            .unwrap_or("")
            .replace("$ROOT", root),
        id: j.get("id").and_then(Json::as_str).map(str::to_string),
        short_scratch: None,
        pid: j.get("pid").and_then(Json::as_int).map(|n| n as i32),
        session_pid: j.get("sessionPid").and_then(Json::as_int).map(|n| n as i32),
    }
}

#[test]
fn every_owner_case_gives_the_answer_node_gives() {
    let cases = parse(
        &fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../test/owner-cases/owners.json"
        ))
        .unwrap(),
    )
    .unwrap();
    let mut readers: Vec<&str> = Vec::new();
    for (n, c) in list(&cases).into_iter().enumerate() {
        let reader = c.get("reader").and_then(Json::as_str).unwrap();
        readers.push(reader);
        let dir = temp(&format!("case{n}"));
        let root = dir.to_str().unwrap();
        plant(&dir, c);
        let history = Rc::new(RefCell::new(Transcripts::new(
            &format!("{root}/history"),
            None,
        )));
        let id = c.get("id").and_then(Json::as_str).unwrap();
        let mut ask: Box<dyn FnMut(&Item) -> Answer> = match reader {
            "process" => {
                let procs: Vec<Process> = list(c.get("procs").unwrap())
                    .iter()
                    .map(|p| Process {
                        pid: p.get("pid").and_then(Json::as_int).unwrap() as i32,
                        ppid: p.get("ppid").and_then(Json::as_int).unwrap() as i32,
                        ..Process::default()
                    })
                    .collect();
                let o = ProcessOwner::new(&procs);
                Box::new(move |i| o.ask(i))
            }
            "board" => {
                let tickets = pairs(c.get("tickets"));
                let board = Board {
                    worktrees: format!("{root}/worktrees"),
                    work: (!tickets.is_empty()).then(|| format!("{root}/work")),
                    runs: pairs(c.get("runs")),
                    tickets,
                };
                let o = BoardOwner::new(&[board]);
                Box::new(move |i| o.ask(i))
            }
            "desktop" => {
                let mut cache = DesktopCache::default();
                let mut o = DesktopOwner::new(
                    &format!("{root}/sessions"),
                    Some(&format!("{root}/registry.json")),
                    &mut cache,
                    history,
                )
                .unwrap();
                Box::new(move |i| o.ask(i))
            }
            "headless" => {
                let alive: Vec<i64> = list(c.get("alive").unwrap())
                    .iter()
                    .map(|v| v.as_int().unwrap())
                    .collect();
                let mut o = HeadlessOwner::new(
                    &format!("{root}/sessions"),
                    &mut HashMap::new(),
                    &|pid| alive.contains(&(pid as i64)),
                    history,
                )
                .unwrap();
                Box::new(move |i| o.ask(i))
            }
            other => panic!("no reader {other}"),
        };
        for e in list(c.get("items").unwrap()) {
            let it = item(e.get("item").unwrap(), root);
            let got = ask(&it);
            assert_eq!(
                got.word(),
                e.get("answer").and_then(Json::as_str).unwrap(),
                "{id}: {it:?}"
            );
            if let Some(why) = e.get("why").and_then(Json::as_str) {
                assert_eq!(got.why(), Some(why), "{id}: {it:?}");
            }
        }
        let _ = fs::remove_dir_all(&dir);
    }
    readers.sort();
    readers.dedup();
    assert_eq!(readers, ["board", "desktop", "headless", "process"]);
}

#[test]
fn a_ticket_is_read_from_its_folder_name_as_the_board_spells_it() {
    assert_eq!(ticket_of_folder("oss4507-job").as_deref(), Some("OSS-4507"));
    assert_eq!(ticket_of_folder("abc-1-job").as_deref(), Some("ABC-1"));
    assert_eq!(ticket_of_folder("abc9").as_deref(), Some("ABC-9"));
    assert_eq!(ticket_of_folder("notes"), None);
    assert_eq!(ticket_of_folder("abc12x"), None);
    assert_eq!(ticket_of_folder("a1"), None);
}

#[test]
fn an_owner_command_answers_only_with_one_of_three_words() {
    assert_eq!(command_answer("yes\n"), Ok(Answer::yes()));
    assert_eq!(
        command_answer(" no "),
        Ok(Answer::no("an owner command says its session is not over"))
    );
    assert_eq!(command_answer("not mine"), Ok(Answer::NotMine));
    assert_eq!(
        command_answer("maybe"),
        Err(OwnerError::new("an owner command gave no answer"))
    );
    assert_eq!(
        ask_command(&|_, _| Err("failed".into()), "/x", None),
        Err(OwnerError::new("failed"))
    );
    assert_eq!(
        ask_command(
            &|p, id| Ok(if p == "/x" && id == "s" { "yes" } else { "no" }.to_string()),
            "/x",
            Some("s")
        ),
        Ok(Answer::yes())
    );
}

fn history(root: &Path) {
    for (folder, name) in [("a/b", "s1"), ("a/c", "s2"), ("d", "s3"), ("e/f/g", "s4")] {
        let dir = root.join(folder);
        fs::create_dir_all(&dir).unwrap();
        let line = format!("{{\"sessionId\":\"{name}\",\"scratchpadDirectory\":\"/var/scratch/-code-app/s/{}/scratchpad\"}}\n", name.trim_start_matches('s'));
        fs::write(dir.join(format!("{name}.jsonl")), line).unwrap();
    }
}

#[test]
fn a_second_look_over_an_unchanged_history_reads_no_transcript_folder_again() {
    let dir = temp("second");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let store = dir.join("kept.list");
    let store = store.to_str().unwrap();

    let mut t = Transcripts::new(h, Some(store));
    let (own, all) = t.short_scratches_of("s2", &[]);
    assert_eq!((own.as_deref(), all), (Some("2"), vec!["2".to_string()]));
    let first = t.folders_read;
    assert!(first >= 8, "the first look reads every folder: {first}");

    // The same engine, a second look: its folders still hold their change print.
    t.end_look();
    assert_eq!(t.short_scratches_of("s4", &[]).1, ["4"]);
    assert_eq!(t.folders_read, first, "a second look read a folder again");

    // A new engine loads the list kept on disk and reads no folder either.
    let mut fresh = Transcripts::new(h, Some(store));
    assert_eq!(fresh.short_scratches_of("s3", &[]).1, ["3"]);
    assert_eq!(
        fresh.folders_read, 0,
        "a new engine read a folder the list holds"
    );

    // One folder changes: only it is read again.
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(hist.join("a/c/s9.jsonl"), "{}\n").unwrap();
    fresh.end_look();
    let _ = fresh.short_scratches_of("s9", &[]);
    assert_eq!(fresh.folders_read, 1, "only the changed folder is read");
}

#[test]
fn a_full_miss_question_is_not_asked_again_inside_its_gap() {
    let dir = temp("missgap");
    let hist = dir.join("history");
    history(&hist);
    fs::write(
        hist.join("d/s3.jsonl"),
        "{\"cwd\":\"/work/root/alpha/src\"}\n",
    )
    .unwrap();
    let h = hist.to_str().unwrap();
    let roots = vec![("/work/root".to_string(), 1usize)];
    let skip = |_: &str| false;

    // No limit: every question over a path nobody names looks at every transcript.
    let mut open = Transcripts::new(h, None);
    assert!(!open.mentioned(&roots, &skip, "/work/root/zeta", 0.0));
    open.end_look();
    assert!(!open.mentioned(&roots, &skip, "/work/root/zeta", 0.0));
    assert_eq!(open.full_looks, 2);

    // A gap: the second question inside it reads nothing and keeps the item.
    let mut t = Transcripts::new(h, None);
    t.limit_misses(std::time::Duration::from_secs(3600));
    assert!(!t.mentioned(&roots, &skip, "/work/root/zeta", 0.0));
    t.end_look();
    assert!(t.mentioned(&roots, &skip, "/work/root/zeta", 0.0));
    assert_eq!(
        t.full_looks, 1,
        "a question inside the gap made a full look"
    );
    // A named path is answered as before, and another path gets its own look.
    assert!(t.mentioned(&roots, &skip, "/work/root/alpha", 0.0));
    assert!(!t.mentioned(&roots, &skip, "/work/root/omega", 0.0));
    assert_eq!(t.full_looks, 3);
}

#[test]
fn a_look_fed_by_the_event_stream_trusts_every_folder_the_stream_did_not_name() {
    let dir = temp("events");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();

    let mut t = Transcripts::new(h, None);
    t.attach_events();
    assert_eq!(t.short_scratches_of("s2", &[]).1, ["2"]);
    let first = t.folders_read;
    assert!(first >= 8, "the first look reads every folder: {first}");

    // An unchanged history: no folder is opened and none is even measured.
    t.end_look();
    assert_eq!(t.short_scratches_of("s4", &[]).1, ["4"]);
    assert_eq!(t.folders_read, first);
    assert!(t.folders_trusted >= 6, "{}", t.folders_trusted);

    // A change the stream does not name is not seen; one it names is read, and only that folder.
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(hist.join("a/c/s9.jsonl"), "{}\n").unwrap();
    t.end_look();
    assert!(t.short_scratches_of("s9", &[]).1.is_empty());
    t.note_dirty(&[format!("{h}/a/c/")]);
    t.end_look();
    let _ = t.short_scratches_of("s9", &[]);
    assert_eq!(t.folders_read, first + 1);
    t.end_look();
    let _ = t.short_scratches_of("s9", &[]);
    assert_eq!(
        t.folders_read,
        first + 1,
        "the named folders are taken once"
    );

    // Lost events: the next look checks every folder, then trusts the stream again.
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(hist.join("d/s8.jsonl"), "{}\n").unwrap();
    t.events_lost();
    t.end_look();
    let trusted = t.folders_trusted;
    let _ = t.short_scratches_of("s8", &[]);
    assert_eq!(t.folders_read, first + 2);
    assert_eq!(
        t.folders_trusted, trusted,
        "a look after lost events trusts none"
    );
    t.end_look();
    let _ = t.short_scratches_of("s8", &[]);
    assert!(t.folders_trusted > trusted);
}

#[test]
fn a_refresh_the_stream_named_nothing_for_does_not_walk_the_kept_list() {
    let dir = temp("refresh-skip");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let mut t = Transcripts::new(h, None);
    t.attach_events();
    assert!(t.refresh() >= 8);
    let walks = t.kept_walks;
    let trusted = t.folders_trusted;
    assert_eq!(t.refresh(), 0);
    assert_eq!(t.kept_walks, walks, "an unnamed refresh walked the list");
    assert!(t.folders_trusted > trusted);
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(hist.join("a/c/s9.jsonl"), "{}\n").unwrap();
    t.note_dirty(&[format!("{h}/a/c")]);
    assert_eq!(t.refresh(), 1);
    assert_eq!(t.kept_walks, walks + 1);
}

#[test]
fn a_refresh_after_a_named_folder_looks_up_its_chunks_and_visits_no_other() {
    let dir = temp("refresh-lookup");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let mut t = Transcripts::new(h, None);
    t.attach_events();
    assert!(t.refresh() >= 8);
    let visited = t.chunks_visited;
    let trusted = t.folders_trusted;
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(hist.join("a/c/s9.jsonl"), "{}\n").unwrap();
    t.note_dirty(&[format!("{h}/a/c")]);
    assert_eq!(t.refresh(), 1);
    let looked = t.chunks_visited - visited;
    assert!((1..=3).contains(&looked), "visited {looked} chunks");
    assert!(t.folders_trusted > trusted);
}

#[test]
fn a_list_cut_short_or_for_another_folder_is_not_used() {
    let dir = temp("cut");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let store = dir.join("kept.list");
    let mut t = Transcripts::new(h, Some(store.to_str().unwrap()));
    let _ = t.short_scratches_of("s1", &[]);
    let kept = fs::read(&store).unwrap();
    assert!(kept.ends_with(b"end\n"));
    fs::write(&store, &kept[..kept.len() - 4]).unwrap();
    let mut cut = Transcripts::new(h, Some(store.to_str().unwrap()));
    let _ = cut.short_scratches_of("s1", &[]);
    assert!(cut.folders_read >= 8, "a list with no last line was used");
    let mut other = Transcripts::new(&format!("{h}/a"), Some(store.to_str().unwrap()));
    let _ = other.short_scratches_of("s1", &[]);
    assert!(
        other.folders_read >= 3,
        "a list kept for another folder was used"
    );
}

fn sh(script: &str) -> Vec<String> {
    ["sh", "-c", script, "owner"].map(String::from).to_vec()
}

#[test]
fn an_owner_command_is_started_with_the_path_and_the_session_id() {
    let argv = sh("printf '%s' \"$SWARMJANITOR_SESSION_ID\" >/dev/null; [ \"$1\" = /a/b ] && [ \"$SWARMJANITOR_SESSION_ID\" = s9 ] && echo yes || echo no");
    let one = std::time::Duration::from_secs(5);
    assert_eq!(
        run_command(&argv, "/a/b", "s9", one).map(|s| s.trim().to_string()),
        Ok("yes".to_string())
    );
    assert_eq!(
        ask_program(&argv, "/other", Some("s9")),
        Ok(Answer::no("an owner command says its session is not over"))
    );
}

#[test]
fn an_owner_command_that_fails_hangs_or_is_missing_keeps_the_item() {
    let t = std::time::Duration::from_millis(300);
    assert!(run_command(&sh("exit 3"), "/x", "", t).is_err());
    let started = std::time::Instant::now();
    assert_eq!(
        run_command(&sh("sleep 5"), "/x", "", t),
        Err("an owner command took too long".to_string())
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
    assert!(run_command(&["/no/such/program".to_string()], "/x", "", t).is_err());
    assert!(run_command(&[], "/x", "", t).is_err());
}

fn make_db(path: &Path, sql: &str) {
    let out = std::process::Command::new("python3")
        .args(["-I", "-c", "import sqlite3,sys; c=sqlite3.connect(sys.argv[1]); c.executescript(sys.argv[2]); c.commit()"])
        .arg(path)
        .arg(sql)
        .output()
        .expect("python3 builds the test records file");
    assert!(out.status.success(), "{:?}", out);
}

#[test]
fn a_board_is_read_from_its_records_file() {
    let dir = temp("sqlite");
    let db = dir.join("board.db");
    make_db(
        &db,
        "create table runs(id text, state text, extra text); insert into runs values('OSS-1#9-2','running',null),('OSS-2#1','done','x');
         create table tickets(id text, stage text); insert into tickets values('oss-7','done'),('oss-8','todo');",
    );
    let root = dir.to_str().unwrap();
    let b = match Board::from_file(
        db.to_str().unwrap(),
        &format!("{root}/wt"),
        Some(&format!("{root}/work")),
    ) {
        Ok(b) => b,
        // A statically linked test build (musl) cannot load a library: the Mac and a dynamic Linux build can.
        Err(e) if e.0 == "no sqlite library" => {
            eprintln!("SKIPPED: {}", e.0);
            return;
        }
        Err(e) => panic!("{e:?}"),
    };
    assert_eq!(
        b.runs,
        [
            ("OSS-1#9-2".to_string(), "running".to_string()),
            ("OSS-2#1".to_string(), "done".to_string())
        ]
    );
    let o = BoardOwner::new(&[b]);
    let item = |p: String| Item {
        path: p,
        ..Item::default()
    };
    assert_eq!(
        o.ask(&item(format!("{root}/wt/OSS-1-9-2"))),
        Answer::no("its board run is live")
    );
    assert_eq!(o.ask(&item(format!("{root}/wt/OSS-2-1/x"))), Answer::yes());
    assert_eq!(o.ask(&item(format!("{root}/work/oss7-job"))), Answer::yes());
    assert_eq!(
        o.ask(&item(format!("{root}/work/oss8"))),
        Answer::No("its ticket OSS-8 is open".into())
    );
    // The streaming read gives the same answers and keeps only hashes.
    let streamed = BoardOwner::from_files(&[(
        db.to_str().unwrap(),
        &format!("{root}/wt"),
        Some(&format!("{root}/work")),
    )])
    .unwrap();
    assert_eq!(streamed.kept_bytes(), 8 * 4);
    assert_eq!(
        streamed.ask(&item(format!("{root}/wt/OSS-2-1/x"))),
        Answer::yes()
    );
    assert_eq!(
        streamed.ask(&item(format!("{root}/work/oss7-job"))),
        Answer::yes()
    );
    // No tickets table: no ticket is closed. A missing file or runs table is an error.
    let db2 = dir.join("b2.db");
    make_db(&db2, "create table runs(id text, state text);");
    assert!(Board::from_file(db2.to_str().unwrap(), "/w", Some("/k"))
        .unwrap()
        .tickets
        .is_empty());
    let db3 = dir.join("b3.db");
    make_db(&db3, "create table other(a text);");
    assert!(Board::from_file(db3.to_str().unwrap(), "/w", None).is_err());
    assert!(Board::from_file(dir.join("none.db").to_str().unwrap(), "/w", None).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_records_file_stamp_moves_only_when_the_file_is_written() {
    let dir = temp("stamp");
    let db = dir.join("board.db");
    let path = db.to_str().unwrap();
    assert_eq!(file_stamp(path), None);
    make_db(&db, "create table runs(id text, state text);");
    let first = file_stamp(path).expect("a written file has a stamp");
    assert_eq!(file_stamp(path).as_deref(), Some(first.as_str()));
    make_db(&db, "insert into runs values('OSS-1#1','done');");
    let second = file_stamp(path).unwrap();
    assert_ne!(first, second);
    assert_eq!(file_stamp(path).as_deref(), Some(second.as_str()));
    let _ = fs::remove_dir_all(&dir);
}

fn named_commands(commands: &[&[&str]]) -> swarmjanitor::owners::NamedOwners {
    let settings = swarmjanitor::settings::OwnerSettings {
        owner_commands: commands
            .iter()
            .map(|c| c.iter().map(|s| s.to_string()).collect())
            .collect(),
        ..Default::default()
    };
    swarmjanitor::owners::NamedOwners::new(&settings)
}

#[test]
fn the_named_owner_commands_answer_for_a_folder_and_a_process() {
    use swarmjanitor::types::OwnerAnswer;
    let named = named_commands(&[&["/bin/first"], &["/bin/second"]]);
    let says = |first: &'static str, second: &'static str| {
        move |argv: &[String], _path: &str, _id: &str| -> Result<String, String> {
            match argv[0].as_str() {
                "/bin/first" => Ok(first.to_string()),
                _ => Ok(second.to_string()),
            }
        }
    };
    let item = Item {
        path: "/x/folder".into(),
        id: Some("s1".into()),
        ..Item::default()
    };
    let who = |w: &str| OwnerAnswer::Mine { who: w.into() };
    assert_eq!(named.ask(&item, &says("no", "yes")), who("command 1"));
    assert_eq!(named.ask(&item, &says("yes", "no")), who("command 2"));
    assert_eq!(
        named.ask(&item, &says("not mine", "yes")),
        OwnerAnswer::Over {
            who: "a board or owner command".into()
        }
    );
    // Nothing claims it: not mine. A command that fails or answers off keeps the item.
    assert_eq!(
        named.ask(&item, &says("not mine", "not mine")),
        OwnerAnswer::NotMine
    );
    assert_eq!(
        named.ask(&item, &says("yes", "maybe")),
        OwnerAnswer::Unknown
    );
    let fails = |_: &[String], _: &str, _: &str| -> Result<String, String> { Err("failed".into()) };
    assert_eq!(named.ask(&item, &fails), OwnerAnswer::Unknown);
    // The loop starts the program itself: a program that does not exist keeps the item.
    let missing = named_commands(&[&["/nonexistent/owner-command"]]);
    assert_eq!(
        missing.ask(&item, &swarmjanitor::owners::start),
        OwnerAnswer::Unknown
    );
}

#[test]
fn a_named_board_that_cannot_be_read_keeps_every_item() {
    use swarmjanitor::settings::{BoardSetting, OwnerSettings};
    use swarmjanitor::types::OwnerAnswer;
    let settings = OwnerSettings {
        boards: vec![BoardSetting {
            db: "/nonexistent/board.db".into(),
            worktrees: "/nonexistent/wt".into(),
            work: None,
        }],
        owner_commands: vec![vec!["/bin/ask".into()]],
        ..Default::default()
    };
    let named = swarmjanitor::owners::NamedOwners::new(&settings);
    assert_eq!(named.unreadable(), Some("no board records file"));
    let yes = |_: &[String], _: &str, _: &str| -> Result<String, String> { Ok("yes".into()) };
    let item = Item {
        path: "/x".into(),
        ..Item::default()
    };
    assert_eq!(named.ask(&item, &yes), OwnerAnswer::Unknown);
}

#[test]
fn a_look_fed_by_file_events_sizes_only_the_files_the_stream_named() {
    let dir = temp("fileevents");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let s1 = format!("{h}/a/b/s1.jsonl");

    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    assert_eq!(t.short_scratches_of("s1", &[]).1, ["1"]);
    assert_eq!(t.files_trusted, 0, "the first look sizes every file");

    // A file that only grew changes no folder: the stream names the file, and only the file is sized again.
    std::thread::sleep(std::time::Duration::from_millis(30));
    let more = "{\"sessionId\":\"s1\",\"scratchpadDirectory\":\"/var/scratch/-code-app/s/7/scratchpad\"}\n";
    let mut text = fs::read_to_string(&s1).unwrap();
    text.push_str(more);
    fs::write(&s1, text).unwrap();
    t.end_look();
    assert_eq!(
        t.short_scratches_of("s1", &[]).1,
        ["1"],
        "not named: not seen"
    );
    assert_eq!(t.files_trusted, 1);
    t.note_dirty_files(std::slice::from_ref(&s1));
    t.end_look();
    assert_eq!(t.short_scratches_of("s1", &[]).1, ["1", "7"]);
    assert_eq!(t.files_trusted, 1, "a named file is sized again");
    t.end_look();
    let _ = t.short_scratches_of("s1", &[]);
    assert_eq!(t.files_trusted, 2, "a file is named once");

    // Lost events: every file is sized again.
    t.events_lost();
    t.end_look();
    let _ = t.short_scratches_of("s1", &[]);
    assert_eq!(t.files_trusted, 2);

    // A reader fed by folders only never trusts a file, and ignores file names.
    let mut f = Transcripts::new(h, None);
    f.attach_events();
    f.note_dirty_files(std::slice::from_ref(&s1));
    let _ = f.short_scratches_of("s1", &[]);
    f.end_look();
    let _ = f.short_scratches_of("s1", &[]);
    assert_eq!(f.files_trusted, 0);
}

#[test]
fn a_look_answers_only_the_sessions_the_stream_named_and_keeps_the_other_answers() {
    let dir = temp("keptanswers");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let s1 = format!("{h}/a/b/s1.jsonl");

    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    t.keep_answers();
    assert_eq!(t.short_scratches_of("s1", &[]).1, ["1"]);
    assert_eq!(t.answers_kept, 0, "the first look answers from the files");

    std::thread::sleep(std::time::Duration::from_millis(30));
    let more = "{\"sessionId\":\"s1\",\"scratchpadDirectory\":\"/var/scratch/-code-app/s/7/scratchpad\"}\n";
    let mut text = fs::read_to_string(&s1).unwrap();
    text.push_str(more);
    fs::write(&s1, text).unwrap();
    t.end_look();
    assert_eq!(t.short_scratches_of("s1", &[]).1, ["1"], "not named: kept");
    assert_eq!(t.answers_kept, 1);
    assert_eq!(t.files_trusted, 0, "a kept answer touches no file");

    assert_eq!(t.named_sessions(), Some(vec![]));
    t.note_dirty_files(std::slice::from_ref(&s1));
    assert_eq!(t.named_sessions(), Some(vec!["s1".to_string()]));
    t.end_look();
    assert_eq!(t.short_scratches_of("s1", &[]).1, ["1", "7"]);
    assert_eq!(
        t.named_sessions(),
        Some(vec![]),
        "answered: no longer named"
    );
    assert_eq!(t.answers_kept, 1, "a named session is answered again");
    t.end_look();
    let _ = t.short_scratches_of("s1", &[]);
    assert_eq!(t.answers_kept, 2, "named once");

    // Other working folders are another question; lost events drop every kept answer.
    let _ = t.short_scratches_of("s1", &["/w".to_string()]);
    assert_eq!(t.answers_kept, 2);
    t.events_lost();
    let _ = t.short_scratches_of("s1", &["/w".to_string()]);
    assert_eq!(t.answers_kept, 2);

    // A reader with no file level stream keeps nothing.
    let mut f = Transcripts::new(h, None);
    f.attach_events();
    f.keep_answers();
    let _ = f.short_scratches_of("s1", &[]);
    let _ = f.short_scratches_of("s1", &[]);
    assert_eq!(f.answers_kept, 0);
    assert_eq!(f.named_sessions(), None);
}

#[test]
fn a_kept_answer_is_given_back_only_for_the_same_session_and_the_same_folders() {
    let dir = temp("keptkey");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    t.keep_answers();
    t.expect_sessions(4);
    let ab = ["/a".to_string(), "/b".to_string()];
    let ba = ["/b".to_string(), "/a".to_string()];
    let joined = ["/a/b".to_string()];
    let _ = t.short_scratches_of("s1", &ab);
    let _ = t.short_scratches_of("s1", &ab);
    assert_eq!(t.answers_kept, 1, "same session, same folders: kept");
    let _ = t.short_scratches_of("s1", &ba);
    let _ = t.short_scratches_of("s1", &joined);
    let _ = t.short_scratches_of("s2", &joined);
    assert_eq!(t.answers_kept, 1, "another order, split or session: asked");
}

#[test]
fn a_repeat_look_is_one_lookup_for_all_sessions_until_a_session_is_named() {
    let dir = temp("derivedkept");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let s1 = format!("{h}/a/b/s1.jsonl");
    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    t.keep_answers();
    assert!(t.derived::<Vec<u8>>("k", 1).is_none(), "nothing kept yet");
    let _ = t.short_scratches_of("s1", &[]);
    t.keep_derived("k", 1, std::rc::Rc::new(vec![1u8]));
    assert_eq!(t.derived::<Vec<u8>>("k", 1).as_deref(), Some(&vec![1u8]));
    assert_eq!(t.derived_kept, 1);
    assert!(
        t.derived::<Vec<u8>>("k", 2).is_none(),
        "another session list"
    );
    t.note_dirty_files(std::slice::from_ref(&s1));
    assert!(
        t.derived::<Vec<u8>>("k", 1).is_none(),
        "a session was named"
    );
    t.keep_derived("k", 1, std::rc::Rc::new(vec![2u8]));
    t.events_lost();
    assert!(t.derived::<Vec<u8>>("k", 1).is_none(), "events were lost");
    let mut f = Transcripts::new(h, None);
    f.attach_events();
    f.keep_answers();
    f.keep_derived("k", 1, std::rc::Rc::new(vec![1u8]));
    assert!(
        f.derived::<Vec<u8>>("k", 1).is_none(),
        "no file level stream: nothing kept"
    );
}

#[test]
fn a_kept_result_is_grown_by_asking_only_the_sessions_named_since() {
    let dir = temp("derivedgrown");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let s1 = format!("{h}/a/b/s1.jsonl");
    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    t.keep_answers();
    assert!(t.take_derived::<Vec<u8>>("k", 1).is_none(), "nothing kept");
    t.keep_derived("k", 1, std::rc::Rc::new(vec![1u8]));
    let (value, named) = t.take_derived::<Vec<u8>>("k", 1).expect("kept");
    assert_eq!(*value, vec![1u8]);
    assert!(named.is_empty(), "no session named");
    assert!(t.take_derived::<Vec<u8>>("k", 1).is_none(), "taken out");
    t.keep_derived("k", 1, value);
    t.note_dirty_files(std::slice::from_ref(&s1));
    assert!(t.derived::<Vec<u8>>("k", 1).is_none(), "named: not whole");
    assert!(
        t.take_derived::<Vec<u8>>("k", 2).is_none(),
        "another session list"
    );
    let (value, named) = t.take_derived::<Vec<u8>>("k", 1).expect("grown");
    assert_eq!(named, ["s1".to_string()].into_iter().collect());
    t.keep_derived("k", 1, value);
    let (_, named) = t.take_derived::<Vec<u8>>("k", 1).expect("kept again");
    assert!(named.is_empty(), "named sessions are asked once");
    t.keep_derived("k", 1, std::rc::Rc::new(vec![2u8]));
    t.events_lost();
    assert!(t.take_derived::<Vec<u8>>("k", 1).is_none(), "events lost");
}

#[test]
fn a_question_about_a_name_reads_only_the_transcripts_the_stream_named() {
    let dir = temp("mentions");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let s1 = format!("{h}/a/b/s1.jsonl");
    let roots = vec![("/work/proj".to_string(), 1usize)];
    let skip = |_: &str| false;
    let line = |name: &str| format!("{{\"cwd\":\"/work/proj/{name}/src\"}}\n");
    fs::write(&s1, line("alpha")).unwrap();

    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    assert!(t.mentioned(&roots, &skip, "/work/proj/alpha", 0.0));
    assert!(!t.mentioned(&roots, &skip, "/work/proj/beta", 0.0));

    std::thread::sleep(std::time::Duration::from_millis(30));
    let mut text = fs::read_to_string(&s1).unwrap();
    text.push_str(&line("beta"));
    fs::write(&s1, text).unwrap();
    t.end_look();
    assert!(!t.mentioned(&roots, &skip, "/work/proj/beta", 0.0));
    assert!(t.files_trusted >= 1);
    t.note_dirty_files(std::slice::from_ref(&s1));
    t.end_look();
    assert!(t.mentioned(&roots, &skip, "/work/proj/beta", 0.0));
}

#[test]
fn owner_commands_run_in_the_look_and_a_named_command_decides_the_folder() {
    use swarmjanitor::owners::command::owner_of_programs;
    use swarmjanitor::types::OwnerAnswer;
    // No command: nobody claims the folder.
    assert_eq!(owner_of_programs(&[], "/x", None), OwnerAnswer::NotMine);
    // A real program started: it gets the path last and the session id in its environment.
    let echo_id =
        sh(r#"[ "$1" = /w/f ] && [ "$SWARMJANITOR_SESSION_ID" = s1 ] && echo yes || echo no"#);
    assert!(matches!(
        owner_of_programs(&[echo_id], "/w/f", Some("s1")),
        OwnerAnswer::Over { .. }
    ));
    // One `no` keeps (Mine) even when another says yes; a failure or a silent command is Unknown, which keeps.
    let (yes, no, mine) = (sh("echo yes"), sh("echo no"), sh("echo 'not mine'"));
    assert!(matches!(
        owner_of_programs(&[yes.clone(), no], "/x", None),
        OwnerAnswer::Mine { .. }
    ));
    assert_eq!(
        owner_of_programs(&[mine.clone(), mine], "/x", None),
        OwnerAnswer::NotMine
    );
    assert_eq!(
        owner_of_programs(&[yes.clone(), sh("exit 3")], "/x", None),
        OwnerAnswer::Unknown
    );
    assert_eq!(
        owner_of_programs(&[sh("echo maybe")], "/x", None),
        OwnerAnswer::Unknown
    );
    assert_eq!(
        owner_of_programs(&[vec!["/no/such/program".into()]], "/x", None),
        OwnerAnswer::Unknown
    );
}

#[test]
fn the_full_miss_gap_is_one_walk_pass() {
    assert_eq!(
        swarmjanitor::consts::FULL_MISS_GAP_S,
        swarmjanitor::consts::WALK_EVERY_S
    );
}

#[test]
fn a_line_longer_than_the_read_window_still_gives_the_number_across_a_window_edge() {
    let dir = temp("longline");
    let hist = dir.join("history/a");
    fs::create_dir_all(&hist).unwrap();
    // The number sits across the edge of the first 256 KiB window, inside a line of more than 600 KB.
    let key = "\"scratchpadDirectory\":\"/var/scratch/-code-app/s/7/scratchpad\"";
    let line = format!(
        "{{\"pad\":\"{}\",{key},\"pad2\":\"{}\",\"sessionId\":\"s7\"}}\n{{\"sessionId\":\"s7\",{}}}\n",
        "x".repeat(262_144 - 40),
        "y".repeat(350_000),
        key.replace("/7/", "/8/")
    );
    fs::write(hist.join("s7.jsonl"), line).unwrap();
    let mut t = Transcripts::new(dir.join("history").to_str().unwrap(), None);
    let (own, all) = t.short_scratches_of("s7", &[]);
    assert_eq!(all, ["7", "8"]);
    assert_eq!(
        own.as_deref(),
        Some("8"),
        "the last line is the session's own, and the long one is read whole"
    );
}

#[test]
fn the_loop_reader_limits_full_misses_to_one_walk_pass() {
    let dir = temp("loopgap");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let roots = vec![("/work/root".to_string(), 1usize)];
    let skip = |_: &str| false;
    let mut t = Transcripts::for_loop(h, None);
    assert!(!t.mentioned(&roots, &skip, "/work/root/zeta", 0.0));
    t.end_look();
    assert!(
        t.mentioned(&roots, &skip, "/work/root/zeta", 0.0),
        "inside the gap the item is kept"
    );
    assert_eq!(t.full_looks, 1);
}

#[test]
fn a_session_record_with_a_large_unrelated_value_is_cut_to_what_the_reader_needs() {
    let dir = temp("bigrecord");
    let sessions = dir.join("sessions/acct");
    fs::create_dir_all(&sessions).unwrap();
    let record = format!(
        "{{\"remoteMcpServersConfig\":[{{\"a\":\"}} ] \\\" {}\"}}],\"cwd\":\"/work/done\",\"sessionId\":\"local_1\",\"isArchived\":true}}\n",
        "z".repeat(400_000)
    );
    fs::write(sessions.join("local_1.json"), record).unwrap();
    // A file that is JSON but no object names nothing; a file that is not JSON is an error.
    fs::write(sessions.join("mod-commands.json"), "[]").unwrap();
    let t = Rc::new(RefCell::new(Transcripts::new(
        dir.join("none").to_str().unwrap(),
        None,
    )));
    let mut cache = DesktopCache::default();
    let mut d = DesktopOwner::new(
        dir.join("sessions").to_str().unwrap(),
        None,
        &mut cache,
        t.clone(),
    )
    .unwrap();
    let item = Item {
        path: "/work/done".into(),
        ..Item::default()
    };
    assert_eq!(d.ask(&item), Answer::yes());
    fs::write(sessions.join("bad.json"), "{\"cwd\":").unwrap();
    assert!(
        DesktopOwner::new(dir.join("sessions").to_str().unwrap(), None, &mut cache, t).is_err()
    );
}

#[test]
fn transcripts_named_by_uuid_are_found_again_after_the_list_is_kept_and_loaded() {
    let dir = temp("uuidnames");
    let hist = dir.join("history");
    let id = "0b1c2d3e-4f50-4a6b-8c7d-9e0f1a2b3c4d";
    for folder in ["p1/s1/sub", "p2"] {
        fs::create_dir_all(hist.join(folder)).unwrap();
    }
    let line = format!("{{\"sessionId\":\"{id}\",\"scratchpadDirectory\":\"/var/scratch/-code-app/s/5/scratchpad\"}}\n");
    fs::write(hist.join("p1/s1/sub").join(format!("{id}.jsonl")), line).unwrap();
    fs::write(hist.join("p2/Upper-Case.jsonl"), "{}\n").unwrap();
    let h = hist.to_str().unwrap();
    let store = dir.join("kept.list");
    let mut t = Transcripts::new(h, Some(store.to_str().unwrap()));
    assert_eq!(t.short_scratches_of(id, &[]).1, ["5"]);
    let mut fresh = Transcripts::new(h, Some(store.to_str().unwrap()));
    assert_eq!(fresh.short_scratches_of(id, &[]).1, ["5"]);
    assert_eq!(fresh.folders_read, 0, "the kept list was not used");
}

#[test]
fn a_first_listing_goes_to_a_spill_file_and_the_list_is_written_from_it() {
    let dir = temp("spill");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let store = dir.join("kept.list");
    let store = store.to_str().unwrap();

    let mut t = Transcripts::new(h, Some(store));
    assert_eq!(t.short_scratches_of("s2", &[]).1, ["2"]);
    assert!(
        t.chunks_spilled >= 4,
        "the first listing was held in memory"
    );
    assert!(
        !Path::new(&format!("{store}.body")).exists(),
        "the spill file stays"
    );
    assert!(
        !Path::new(&format!("{store}.body.rows")).exists(),
        "the row file of the spill stays"
    );
    assert_eq!(t.short_scratches_of("s4", &[]).1, ["4"]);

    let mut fresh = Transcripts::new(h, Some(store));
    assert_eq!(fresh.short_scratches_of("s3", &[]).1, ["3"]);
    assert_eq!(
        fresh.folders_read, 0,
        "the list written from the spill was not used"
    );
    assert_eq!(fresh.chunks_spilled, 0);
}

#[test]
fn a_first_listing_that_cannot_spill_is_held_in_memory_and_still_right() {
    let dir = temp("nospill");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let store = dir.join("kept.list");
    let store = store.to_str().unwrap();
    fs::create_dir(format!("{store}.body")).unwrap();

    let mut t = Transcripts::new(h, Some(store));
    assert_eq!(t.short_scratches_of("s2", &[]).1, ["2"]);
    assert_eq!(t.chunks_spilled, 0);
    let mut fresh = Transcripts::new(h, Some(store));
    assert_eq!(fresh.short_scratches_of("s3", &[]).1, ["3"]);
    assert_eq!(fresh.folders_read, 0);
}

#[test]
fn a_quiet_event_look_over_many_folders_trusts_each_and_reads_only_the_named_one() {
    let dir = temp("many");
    let hist = dir.join("history");
    fs::create_dir_all(&hist).unwrap();
    for i in 0..2000 {
        let p = hist.join(format!("p{i:05}"));
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join(format!("s{i}.jsonl")), "{}\n").unwrap();
    }
    let h = hist.to_str().unwrap();
    let mut t = Transcripts::new(h, None);
    t.attach_events();
    let _ = t.short_scratches_of("s1", &[]);
    let (read, trusted) = (t.folders_read, t.folders_trusted);

    t.end_look();
    let began = std::time::Instant::now();
    let _ = t.short_scratches_of("s1", &[]);
    let quiet = began.elapsed();
    assert_eq!(t.folders_read, read, "a quiet look reads no folder");
    assert_eq!(t.folders_trusted - trusted, 2000, "each folder is trusted");
    eprintln!("quiet look over 2000 folders: {quiet:?}");

    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(hist.join("p01000/s9.jsonl"), "{}\n").unwrap();
    t.note_dirty(&[format!("{h}/p01000/")]);
    t.end_look();
    let before = t.folders_trusted;
    let began = std::time::Instant::now();
    assert_eq!(t.short_scratches_of("s9", &[]).1.len(), 0);
    eprintln!("look with one folder changed: {:?}", began.elapsed());
    assert_eq!(t.folders_read, read + 1, "only the named folder is read");
    assert_eq!(t.folders_trusted - before, 1999);
}

#[test]
fn a_question_that_names_only_a_session_id_walks_only_the_chunks_that_may_hold_it() {
    let dir = temp("nameindex");
    let hist = dir.join("history");
    for n in 0..40 {
        let d = hist.join(format!("p{n}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(format!("s{n}.jsonl")), format!("{{\"sessionId\":\"s{n}\",\"scratchpadDirectory\":\"/var/scratch/-code-app/s/{n}/scratchpad\"}}\n")).unwrap();
    }
    let h = hist.to_str().unwrap();
    let mut t = Transcripts::new(h, None);
    for n in 0..40 {
        assert_eq!(
            t.short_scratches_of(&format!("s{n}"), &[]).1,
            [n.to_string()]
        );
    }
    assert!(
        t.chunks_walked <= 40,
        "each question walked more than its own chunk: {}",
        t.chunks_walked
    );
    assert!(t.short_scratches_of("nope", &[]).1.is_empty());

    // A folder changes: the index is built again and the new name is found.
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(hist.join("p3/s99.jsonl"), "{\"sessionId\":\"s99\",\"scratchpadDirectory\":\"/var/scratch/-code-app/s/99/scratchpad\"}\n").unwrap();
    t.end_look();
    assert_eq!(t.short_scratches_of("s99", &[]).1, ["99"]);
}

#[test]
fn a_full_miss_after_its_gap_reads_only_the_files_the_stream_named_since() {
    let dir = temp("missnamed");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let s1 = format!("{h}/a/b/s1.jsonl");
    let roots = vec![("/work/proj".to_string(), 1usize)];
    let skip = |_: &str| false;
    let line = |name: &str| format!("{{\"cwd\":\"/work/proj/{name}/src\"}}\n");
    fs::write(&s1, line("alpha")).unwrap();

    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    // A gap of nothing: every question is a look, so the cost of the look itself shows.
    t.limit_misses(std::time::Duration::ZERO);
    assert!(!t.mentioned(&roots, &skip, "/work/proj/beta", 0.0));
    t.end_look();
    let trusted = t.files_trusted;

    // The stream named nothing: no transcript is visited, and the answer stays "not named".
    assert!(!t.mentioned(&roots, &skip, "/work/proj/beta", 0.0));
    t.end_look();
    assert_eq!(
        t.files_trusted, trusted,
        "a look after a miss visited transcripts the stream did not name"
    );

    // A transcript the stream names and that now holds the name ends the miss.
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(&s1, format!("{}{}", line("alpha"), line("beta"))).unwrap();
    t.note_dirty_files(std::slice::from_ref(&s1));
    t.end_look();
    assert!(t.mentioned(&roots, &skip, "/work/proj/beta", 0.0));

    // Lost events: nothing is known any more, so the next question looks at every transcript.
    assert!(!t.mentioned(&roots, &skip, "/work/proj/gamma", 0.0));
    t.end_look();
    t.events_lost();
    let before = t.files_trusted;
    assert!(!t.mentioned(&roots, &skip, "/work/proj/gamma", 0.0));
    assert_eq!(
        t.files_trusted, before,
        "lost events: files are sized again"
    );
}

#[test]
fn the_order_of_the_roots_does_not_turn_a_named_look_into_a_full_look() {
    let dir = temp("rootorder");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let a = ("/work/one".to_string(), 1usize);
    let b = ("/work/two".to_string(), 1usize);
    let skip = |_: &str| false;
    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    t.limit_misses(std::time::Duration::ZERO);
    let path = "/work/one/zeta";
    assert!(!t.mentioned(&[a.clone(), b.clone()], &skip, path, 0.0));
    t.end_look();
    // The loop builds its roots from a hash map, so the same roots can come in another order.
    assert!(!t.mentioned(&[b, a], &skip, path, 0.0));
    assert_eq!(
        t.named_looks, 1,
        "the same roots in another order made a full look"
    );
}

#[test]
fn a_board_owner_keeps_eight_bytes_for_each_name_and_no_rows() {
    let runs: Vec<(String, String)> = (0..20_000)
        .map(|i| {
            (
                format!("OSS-{i}#17000000{i}-1"),
                (if i % 3 == 0 { "running" } else { "done" }).to_string(),
            )
        })
        .collect();
    let tickets: Vec<(String, String)> = (0..7_000)
        .map(|i| {
            (
                format!("OSS-{i}"),
                (if i % 2 == 0 { "done" } else { "todo" }).to_string(),
            )
        })
        .collect();
    let (n_runs, n_tickets) = (runs.len(), tickets.len());
    let o = BoardOwner::new(&[Board {
        worktrees: "/wt".into(),
        work: Some("/work".into()),
        runs,
        tickets,
    }]);
    assert!(
        o.kept_bytes() <= 8 * (n_runs + n_tickets),
        "{}",
        o.kept_bytes()
    );
    let item = |p: &str| Item {
        path: p.to_string(),
        ..Item::default()
    };
    assert_eq!(o.ask(&item("/wt/OSS-3-17000000")), Answer::NotMine);
    assert_eq!(
        o.ask(&item("/wt/OSS-3-170000003-1")),
        Answer::no("its board run is live")
    );
    assert_eq!(o.ask(&item("/wt/OSS-4-170000004-1")), Answer::yes());
    assert_eq!(o.ask(&item("/work/oss6-x")), Answer::yes());
}

#[test]
fn a_repeat_look_reads_a_session_file_again_only_when_its_size_or_time_changed() {
    let dir = temp("sessionreread");
    let sessions = dir.join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let file = sessions.join("100.json");
    let write = |cwd: &str| {
        fs::write(
            &file,
            format!(r#"{{"pid":100,"sessionId":"s-one","entrypoint":"sdk-cli","cwd":"{cwd}"}}"#),
        )
        .unwrap();
    };
    let look = || {
        let history = Rc::new(RefCell::new(Transcripts::new(
            dir.join("history").to_str().unwrap(),
            None,
        )));
        HeadlessOwner::new(
            sessions.to_str().unwrap(),
            &mut HashMap::new(),
            &|pid| pid == 100,
            history,
        )
        .unwrap()
    };
    write("/work/first");
    let item_at = |p: &str| Item {
        path: p.to_string(),
        id: None,
        short_scratch: None,
        pid: None,
        session_pid: None,
    };
    assert!(look().ask(&item_at("/work/first")).why().is_some());
    // the same file looked at again gives the same answer
    assert!(look().ask(&item_at("/work/first")).why().is_some());
    // a file of another size is read again
    write("/work/second-folder");
    let mut o = look();
    assert!(o.ask(&item_at("/work/second-folder")).why().is_some());
    assert!(o.ask(&item_at("/work/first")).why().is_none());
    // a file that is gone is no session
    fs::remove_file(&file).unwrap();
    assert!(look().ask(&item_at("/work/second-folder")).why().is_none());
}

#[test]
fn kept_answers_stay_right_over_repeat_looks_and_a_grown_transcript_with_the_table_sized_first() {
    let dir = temp("sized");
    let hist = dir.join("history");
    history(&hist);
    let mut t = Transcripts::new(hist.to_str().unwrap(), None);
    t.expect_sessions(4);
    t.expect_sessions(4);
    for _ in 0..3 {
        t.end_look();
        assert_eq!(t.short_scratches_of("s2", &[]).1, ["2"]);
        assert_eq!(t.short_scratches_of("s4", &[]).1, ["4"]);
    }
    // The transcript gains a line that names another number: the kept answer grows, in place.
    let file = hist.join("a/c/s2.jsonl");
    let mut text = fs::read_to_string(&file).unwrap();
    text.push_str("{\"sessionId\":\"s2\",\"scratchpadDirectory\":\"/var/scratch/-code-app/s/7/scratchpad\"}\n");
    fs::write(&file, text).unwrap();
    t.end_look();
    let (own, all) = t.short_scratches_of("s2", &[]);
    assert_eq!(
        (own.as_deref(), all),
        (Some("7"), vec!["2".to_string(), "7".to_string()])
    );
}

#[test]
fn a_full_miss_after_its_gap_reads_a_named_file_once_for_all_the_paths_it_asks() {
    let dir = temp("missreadonce");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let s1 = format!("{h}/a/b/s1.jsonl");
    let roots = vec![("/work/proj".to_string(), 1usize)];
    let skip = |_: &str| false;
    let other = |n: usize| format!("{{\"cwd\":\"/elsewhere/{n}\"}}\n");
    fs::write(&s1, other(0)).unwrap();
    let paths: Vec<String> = (0..20).map(|i| format!("/work/proj/p{i}")).collect();

    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    t.limit_misses(std::time::Duration::ZERO);
    for p in &paths {
        assert!(!t.mentioned(&roots, &skip, p, 0.0));
    }
    t.end_look();
    // The stream names one transcript that names nothing under the roots; every path asks again.
    std::thread::sleep(std::time::Duration::from_millis(30));
    fs::write(&s1, format!("{}{}", other(0), other(1))).unwrap();
    t.note_dirty_files(std::slice::from_ref(&s1));
    t.end_look();
    let before = t.name_reads;
    for p in &paths {
        assert!(!t.mentioned(&roots, &skip, p, 0.0));
    }
    assert_eq!(
        t.name_reads - before,
        1,
        "each path read the named transcript again"
    );
}

#[test]
fn a_kept_answer_is_shared_not_copied_until_the_stream_names_the_session() {
    let dir = temp("sharedanswer");
    let hist = dir.join("history");
    history(&hist);
    let h = hist.to_str().unwrap();
    let s1 = format!("{h}/a/b/s1.jsonl");
    let mut t = Transcripts::new(h, None);
    t.attach_file_events();
    t.keep_answers();
    let first = t.short_scratches_shared("s1", &[]);
    let again = t.short_scratches_shared("s1", &[]);
    assert!(
        std::rc::Rc::ptr_eq(&first, &again),
        "the same answer, no copy"
    );
    assert_eq!(t.answers_kept, 1);
    t.note_dirty_files(std::slice::from_ref(&s1));
    let named = t.short_scratches_shared("s1", &[]);
    assert!(!std::rc::Rc::ptr_eq(&first, &named), "named: read again");
    assert_eq!(t.short_scratches_of("s1", &[]), *named);
}

fn record_text(cwd: &str, id: &str, archived: bool) -> String {
    format!("{{\"cwd\":\"{cwd}\",\"sessionId\":\"{id}\",\"isArchived\":{archived}}}\n")
}

fn desk(sessions: &Path, cache: &mut DesktopCache, t: &Rc<RefCell<Transcripts>>) -> DesktopOwner {
    DesktopOwner::new(sessions.to_str().unwrap(), None, cache, t.clone()).unwrap()
}

fn asked(d: &mut DesktopOwner, path: &str) -> Answer {
    d.ask(&Item {
        path: path.into(),
        ..Item::default()
    })
}

#[test]
fn desktop_records_in_step_with_the_stream_cost_no_walk_and_follow_the_named_files() {
    let dir = fs::canonicalize(temp("deskevents")).unwrap();
    let sessions = dir.join("sessions");
    let acct = sessions.join("acct");
    fs::create_dir_all(&acct).unwrap();
    let rec = |n: &str| acct.join(format!("{n}.json"));
    fs::write(rec("local_1"), record_text("/work/a", "local_1", false)).unwrap();
    fs::write(rec("local_2"), record_text("/work/b", "local_2", true)).unwrap();
    let t = Rc::new(RefCell::new(Transcripts::new(
        dir.join("none").to_str().unwrap(),
        None,
    )));
    let mut cache = DesktopCache::default();
    cache.attach_events(vec![sessions.to_str().unwrap().to_string()]);
    let mut d = desk(&sessions, &mut cache, &t);
    assert_eq!(cache.looks_trusted, 0, "the first look is a full one");
    assert_eq!(
        asked(&mut d, "/work/a"),
        Answer::no("an unarchived app session names it")
    );
    assert_eq!(asked(&mut d, "/work/b"), Answer::yes());

    // A quiet look touches no folder: a record changed with no event is not seen, and nothing is read.
    fs::write(rec("local_2"), record_text("/work/b", "local_2", false)).unwrap();
    let mut d = desk(&sessions, &mut cache, &t);
    assert_eq!(cache.looks_trusted, 1);
    assert_eq!(asked(&mut d, "/work/b"), Answer::yes());

    // The stream names it: the record is read again, and only it.
    cache.note_dirty_files(&[rec("local_2").to_str().unwrap().to_string()]);
    let mut d = desk(&sessions, &mut cache, &t);
    assert_eq!(cache.looks_trusted, 1);
    assert_eq!(
        asked(&mut d, "/work/b"),
        Answer::no("an unarchived app session names it")
    );

    // A new record is found by its name, and a removed one is gone (one is not several, so the reader still answers).
    fs::write(rec("local_3"), record_text("/work/c", "local_3", true)).unwrap();
    fs::remove_file(rec("local_1")).unwrap();
    cache.note_dirty_files(&[
        rec("local_3").to_str().unwrap().to_string(),
        rec("local_1").to_str().unwrap().to_string(),
    ]);
    let mut d = desk(&sessions, &mut cache, &t);
    assert_eq!(asked(&mut d, "/work/c"), Answer::yes());
    assert_eq!(asked(&mut d, "/work/a"), Answer::NotMine);

    // Lost events: the next look walks again and finds a change that was never named.
    fs::write(rec("local_3"), record_text("/work/c", "local_3", false)).unwrap();
    cache.events_lost();
    let mut d = desk(&sessions, &mut cache, &t);
    assert_eq!(
        asked(&mut d, "/work/c"),
        Answer::no("an unarchived app session names it")
    );
    let _ = desk(&sessions, &mut cache, &t);
    assert_eq!(cache.looks_trusted, 2, "back in step after the full look");
}

#[test]
fn desktop_records_outside_the_watched_folders_are_walked_on_every_look() {
    let dir = fs::canonicalize(temp("deskunwatched")).unwrap();
    let sessions = dir.join("sessions");
    fs::create_dir_all(sessions.join("acct")).unwrap();
    fs::write(
        sessions.join("acct/local_1.json"),
        record_text("/work/a", "local_1", true),
    )
    .unwrap();
    let t = Rc::new(RefCell::new(Transcripts::new(
        dir.join("none").to_str().unwrap(),
        None,
    )));
    let mut cache = DesktopCache::default();
    cache.attach_events(vec![dir.join("elsewhere").to_str().unwrap().to_string()]);
    let _ = desk(&sessions, &mut cache, &t);
    fs::write(
        sessions.join("acct/local_1.json"),
        record_text("/work/a", "local_1", false),
    )
    .unwrap();
    let mut d = desk(&sessions, &mut cache, &t);
    assert_eq!(cache.looks_trusted, 0);
    assert_eq!(
        asked(&mut d, "/work/a"),
        Answer::no("an unarchived app session names it")
    );
}

#[test]
fn the_board_reader_opens_the_file_with_a_small_page_cache_and_no_memory_map() {
    let dir = temp("sqlite-small");
    let db = dir.join("board.db");
    make_db(
        &db,
        "create table runs(id text, state text); insert into runs values('a','done');",
    );
    let ask = |sql: &str| {
        let mut got = Vec::new();
        let read =
            swarmjanitor::sys::sqlite::for_each_pair(db.to_str().unwrap(), sql, &mut |v, _| {
                got.push(v.to_string())
            });
        read.map(|()| got)
    };
    let (cache, map) = match ask("PRAGMA cache_size") {
        Err(e) if e == "no sqlite library" => return,
        other => (other.unwrap(), ask("PRAGMA mmap_size").unwrap()),
    };
    // The default cache is -2000 (2000 KiB); the default map size is not 0 on every build.
    assert_eq!(cache, ["-64"]);
    assert_eq!(map, ["0"]);
}
