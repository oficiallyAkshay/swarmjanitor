//! The slow pass, the reader of Node's `cache.json` and the walk as a job of the run loop (OSS-5004). The fixture
//! `cache-format4.json` is written by `src/cache.mjs` itself (`openCache(...).save()`), so the reader is tested on the
//! live shape, not on a shape made by hand.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::cache::{Hit, OwnKeep, Verdicts};
use swarmjanitor::cachefile::{read_verdicts, rewrite_verdicts, Changes};
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, WalkJob};
use swarmjanitor::slow::{slow_pass, Candidate};
use swarmjanitor::walk::Pacer;

const NOW: i64 = 1_000_000;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cache-format4.json")
}

fn cand(path: &str, print: Option<&'static str>) -> Candidate<'static> {
    Candidate {
        path: path.to_string(),
        print: Box::new(move || print.map(String::from)),
    }
}

#[test]
fn the_reader_gives_every_shape_node_writes() {
    let v = read_verdicts(&fixture()).expect("a format 4 file reads");
    assert_eq!(v.len(), 7);
    let mut v = v;
    assert!(matches!(v.get_mut("/w/own"), Some(Hit::Own(o)) if o.print == "p1" && o.question == 5));
    assert!(
        matches!(v.get_mut("/w/held"), Some(Hit::Held(h)) if h.number == 3 && h.hold.is_none())
    );
    assert!(matches!(v.get_mut("/w/failed"), Some(Hit::Held(h)) if h.hold == Some(900_000)));
    assert!(matches!(v.get_mut("/w/look"), Some(Hit::Look(7))));
    // A parent of "\0" is no parent; a name with a non-ASCII letter and a quote in a keep survive.
    assert!(matches!(v.get_mut("top"), Some(Hit::Look(2))));
    assert!(matches!(v.get_mut("/w/café"), Some(Hit::Own(o)) if o.keep == "k\"q"));
}

#[test]
fn a_missing_cut_or_other_format_file_is_no_cache() {
    let dir = std::env::temp_dir().join(format!("sj-rs-cf-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    assert!(read_verdicts(&dir.join("none.json")).is_none());
    let flat = dir.join("flat.json");
    fs::write(&flat, "{\"format\":3,\"verdicts\":{}}").unwrap();
    assert!(read_verdicts(&flat).is_none());
    let cut = dir.join("cut.json");
    fs::write(&cut, "{\"format\":4}\n{\"/w\":{\"a\":").unwrap();
    assert!(read_verdicts(&cut).is_none());
    let _ = fs::remove_dir_all(&dir);
}

fn quiet<'a>(hot: &'a mut dyn FnMut() -> bool, rest: &'a mut dyn FnMut()) -> Pacer<'a> {
    Pacer::new(hot, rest)
}

#[test]
fn an_own_keep_before_its_time_holds_without_a_look_and_the_rest_are_asked() {
    let mut verdicts = read_verdicts(&fixture()).unwrap();
    let (mut hot, mut rest) = (|| false, || ());
    let mut pacer = quiet(&mut hot, &mut rest);
    let cands = vec![
        // until is far ahead: held, and its print reader is never called (it would say "other").
        cand("/w/own", Some("other")),
        // until has passed (10 < NOW) and the print matches: held, until moves.
        cand("/w/aged", Some("p2")),
        // until is far ahead: held whatever its print says.
        cand("/w/café", Some("changed")),
        // a keep held for a while and a look keep are reused only with a look: asked.
        cand("/w/held", None),
        cand("/w/look", None),
        cand("/w/new", None),
    ];
    let out = slow_pass(cands, &mut verdicts, NOW, &mut pacer);
    assert_eq!(out.candidates, 6);
    assert_eq!(out.cached, 3);
    assert_eq!(out.checked, 3);
    assert_eq!(out.asked.len(), 3);
    // Two of the three asked had a verdict in the Node cache that this pass could not reuse; the new one had none.
    assert_eq!(out.differs, 2);
    // Only the verdicts of the candidates held stay; the aged one moved its time.
    assert_eq!(verdicts.len(), 3);
    assert!(
        matches!(verdicts.get_mut("/w/aged"), Some(Hit::Own(OwnKeep { until, .. })) if *until > NOW)
    );
}

#[test]
fn an_own_keep_past_its_time_is_asked_when_its_print_changed_or_cannot_be_read() {
    let mut verdicts = read_verdicts(&fixture()).unwrap();
    let (mut hot, mut rest) = (|| false, || ());
    let mut pacer = quiet(&mut hot, &mut rest);
    let out = slow_pass(
        vec![cand("/w/aged", Some("changed"))],
        &mut verdicts,
        NOW,
        &mut pacer,
    );
    assert_eq!((out.cached, out.checked, out.differs), (0, 1, 1));
    assert!(verdicts.is_empty());
    let mut verdicts = read_verdicts(&fixture()).unwrap();
    let out = slow_pass(vec![cand("/w/aged", None)], &mut verdicts, NOW, &mut pacer);
    assert_eq!((out.cached, out.checked), (0, 1));
}

#[test]
fn a_repeat_slow_pass_over_the_same_items_asks_nothing_new() {
    let mut verdicts = Verdicts::default();
    for i in 0..1000 {
        verdicts.put(
            &format!("/w/r{i}"),
            Hit::Own(OwnKeep {
                keep: "clean".into(),
                question: 5,
                print: "p".into(),
                until: NOW + 1,
            }),
        );
    }
    let (mut hot, mut rest) = (|| false, || ());
    let mut pacer = quiet(&mut hot, &mut rest);
    let cands = (0..1000).map(|i| cand(&format!("/w/r{i}"), None));
    let out = slow_pass(cands, &mut verdicts, NOW, &mut pacer);
    assert_eq!((out.cached, out.checked), (1000, 0));
}

#[test]
fn the_slow_pass_waits_while_memory_is_hot() {
    let mut verdicts = Verdicts::default();
    let mut hot_reads = 0;
    let mut rests = 0;
    {
        // Hot for the first three questions, then cool.
        let mut hot = || {
            hot_reads += 1;
            hot_reads <= 3
        };
        let mut rest = || rests += 1;
        let mut pacer = quiet(&mut hot, &mut rest);
        slow_pass(vec![cand("/w/a", None)], &mut verdicts, NOW, &mut pacer);
    }
    assert_eq!(rests, 3, "one rest for each hot answer before the item");
}

fn tree_with_repos(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sj-rs-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for g in 0..5 {
        fs::create_dir_all(root.join(format!("g{g}/.git"))).unwrap();
        fs::create_dir_all(root.join(format!("g{g}/sub/deep"))).unwrap();
    }
    root
}

#[test]
fn the_loop_walks_first_then_every_n_turns_and_logs_each_walk() {
    let root = tree_with_repos("loop");
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 3,
        cache_file: Some(fixture()),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
    };
    let mut log = Log::new(Vec::new());
    assert_eq!(run_with(&mut log, Some(7), Duration::ZERO, Some(job)), 7);
    let text = String::from_utf8(log.into_inner()).unwrap();
    let walks: Vec<&str> = text.lines().filter(|l| l.contains("\"walk\"")).collect();
    // Turns 0, 3 and 6.
    assert_eq!(walks.len(), 3);
    // The first walk reads every folder; the repeats open nothing, as nothing changed.
    assert!(
        walks[0].contains("\"folders\":21") && walks[0].contains("\"opened\":21"),
        "{}",
        walks[0]
    );
    assert!(
        walks[1].contains("\"opened\":0") && walks[2].contains("\"opened\":0"),
        "{}",
        walks[1]
    );
    // None of the 7 verdicts of the fixture is of a repository found here, so none is held.
    assert!(walks[0].contains("\"cacheVerdicts\":0"), "{}", walks[0]);
    assert!(walks[0].contains("\"candidates\":5"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_loop_holds_only_the_cached_verdicts_of_the_repositories_it_found() {
    let root = tree_with_repos("heldonly");
    let dir = root.to_string_lossy().into_owned();
    let file = root.join("cache.json");
    let chunk = format!(
        "{{\"{dir}\":{{\"g0\":3,\"g1\":4,\"other\":5}},\"/elsewhere\":{{\"x\":6,\"y\":7}}}}"
    );
    fs::write(
        &file,
        format!("{{\"format\":4,\"records\":{{}},\"seen\":{{}},\"short\":{{}},\"mentions\":{{}}}}\n{chunk}"),
    )
    .unwrap();
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let job = WalkJob {
        roots: vec![dir.clone()],
        every_turns: 1,
        cache_file: Some(file),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    // 5 verdicts are in the file; only the 2 of repositories found (g0, g1) are kept.
    assert!(text.contains("\"cacheVerdicts\":2"), "{text}");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_loop_walk_rests_while_memory_is_hot() {
    let root = tree_with_repos("hotloop");
    let mut asked = 0;
    let mut rests = 0;
    {
        // Hot from the start for a few questions.
        let mut hot = || {
            asked += 1;
            asked <= 4
        };
        let mut rest = || rests += 1;
        let mut level = || None;
        let job = WalkJob {
            roots: vec![root.to_string_lossy().into_owned()],
            every_turns: 100,
            cache_file: None,
            hot: &mut hot,
            level: &mut level,
            rest: &mut rest,
            events: None,
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    }
    assert_eq!(rests, 4);
    let _ = fs::remove_dir_all(&root);
}

fn written_fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cache-written-by-rust.json")
}

/// The verdicts of the Node fixture, written by Rust, are the file `test/rust-cache-write.test.mjs` hands to
/// `readCache`. Run with UPDATE=1 to rewrite it.
#[test]
fn rust_writes_a_cache_file_that_reads_back_and_matches_the_pinned_bytes() {
    let dir = std::env::temp_dir().join(format!("sj-rs-cw-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let out = dir.join("cache.json");
    let v = read_verdicts(&fixture()).unwrap();
    swarmjanitor::cachefile::write_verdicts(&out, &v).unwrap();
    let mut back = read_verdicts(&out).expect("Rust reads what Rust wrote");
    assert_eq!(back.len(), 7);
    assert!(matches!(back.get_mut("/w/failed"), Some(Hit::Held(h)) if h.hold == Some(900_000)));
    assert!(matches!(back.get_mut("top"), Some(Hit::Look(2))));
    assert!(matches!(back.get_mut("/w/café"), Some(Hit::Own(o)) if o.keep == "k\"q"));
    let text = fs::read_to_string(&out).unwrap();
    if std::env::var("UPDATE").is_ok() {
        fs::write(written_fixture(), &text).unwrap();
    }
    assert_eq!(text, fs::read_to_string(written_fixture()).unwrap());
    // A second write over it keeps the head line and gives the same bytes.
    swarmjanitor::cachefile::write_verdicts(&out, &v).unwrap();
    assert_eq!(fs::read_to_string(&out).unwrap(), text);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_write_keeps_the_head_line_node_left_and_splits_lines_at_a_thousand() {
    let dir = std::env::temp_dir().join(format!("sj-rs-cw2-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let out = dir.join("cache.json");
    fs::write(
        &out,
        "{\"format\":4,\"records\":{\"a\":1},\"walkedAt\":42}\n{}",
    )
    .unwrap();
    let mut v = Verdicts::default();
    for i in 0..2500 {
        v.put(&format!("/w/d{}/x{i}", i % 3), Hit::Look(1));
    }
    swarmjanitor::cachefile::write_verdicts(&out, &v).unwrap();
    let text = fs::read_to_string(&out).unwrap();
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        "{\"format\":4,\"records\":{\"a\":1},\"walkedAt\":42}"
    );
    assert_eq!(lines.len(), 4);
    assert_eq!(read_verdicts(&out).unwrap().len(), 2500);
    let _ = fs::remove_dir_all(&dir);
}

fn temp(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sj-rs-rw-{}-{name}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_rewrite_puts_drops_and_adds_without_loading_the_cache() {
    let dir = temp("changes");
    let file = dir.join("cache.json");
    fs::copy(fixture(), &file).unwrap();
    let mut changes = Changes::new();
    changes.insert("/w/look".to_string(), Some(Hit::Look(8)));
    changes.insert("/w/held".to_string(), None);
    changes.insert("/z/new".to_string(), Some(Hit::Look(1)));
    changes.insert("/z/never-there".to_string(), None);
    rewrite_verdicts(&file, &changes).unwrap();
    let mut v = read_verdicts(&file).unwrap();
    assert_eq!(v.len(), 7);
    assert!(matches!(v.get_mut("/w/look"), Some(Hit::Look(8))));
    assert!(v.get_mut("/w/held").is_none());
    assert!(matches!(v.get_mut("/z/new"), Some(Hit::Look(1))));
    assert!(matches!(v.get_mut("/w/café"), Some(Hit::Own(o)) if o.keep == "k\"q"));
    assert!(v.get_mut("/z/never-there").is_none());
    // No temporary file is left beside it.
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_rewrite_of_no_changes_keeps_every_verdict_and_the_head_line() {
    let dir = temp("same");
    let file = dir.join("cache.json");
    fs::copy(fixture(), &file).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    let head = text.lines().next().unwrap().to_string();
    rewrite_verdicts(&file, &Changes::new()).unwrap();
    assert_eq!(
        fs::read_to_string(&file).unwrap().lines().next().unwrap(),
        head
    );
    assert_eq!(read_verdicts(&file).unwrap().len(), 7);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_rewrite_of_a_missing_file_makes_a_cache_of_the_additions() {
    let dir = temp("missing");
    let file = dir.join("cache.json");
    let mut changes = Changes::new();
    for i in 0..2500 {
        changes.insert(format!("/a/b{i}"), Some(Hit::Look(3)));
    }
    rewrite_verdicts(&file, &changes).unwrap();
    // 2,500 verdicts are three lines after the head line.
    assert_eq!(fs::read_to_string(&file).unwrap().lines().count(), 4);
    assert_eq!(read_verdicts(&file).unwrap().len(), 2500);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_loop_logs_a_pressure_change_when_one_arrives() {
    let root = tree_with_repos("pressure");
    let (mut hot, mut rest) = (|| false, || ());
    let mut readings = [1, 1, 2, 2].into_iter();
    let mut level = || readings.next();
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 100,
        cache_file: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(4), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("\"pressure\""))
        .collect();
    assert_eq!(lines.len(), 1, "{text}");
    assert!(lines[0].contains("\"level\":\"warn\""));
    let _ = fs::remove_dir_all(&root);
}
