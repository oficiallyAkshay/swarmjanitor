//! The slow pass, the reader of Node's `cache.json` and the walk as a job of the run loop (OSS-5004). The fixture
//! `cache-format4.json` is written by `src/cache.mjs` itself (`openCache(...).save()`), so the reader is tested on the
//! live shape, not on a shape made by hand.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::cache::{Hit, OwnKeep, Verdicts};
use swarmjanitor::cachefile::{
    read_cache, read_cache_for, read_head, read_verdicts, rewrite_cache, write_cache,
};
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, WalkJob};
use swarmjanitor::slow::{slow_pass, slow_pass_with, Candidate, Look};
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
                ..Default::default()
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
    // The cache lives beside the walked tree, as the state folder does: a rewrite inside the tree would change a
    // folder time and make the next walk open that folder.
    let state = std::env::temp_dir().join(format!("sj-rs-loop-state-{}", std::process::id()));
    let _ = fs::remove_dir_all(&state);
    fs::create_dir_all(&state).unwrap();
    let cache = state.join("cache.json");
    fs::copy(fixture(), &cache).unwrap();
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 3,
        cache_file: Some(cache.clone()),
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
    assert!(walks[0].contains("\"cacheVerdicts\":7"));
    assert!(walks[0].contains("\"candidates\":5"));
    // The loop rewrote the cache file with only the verdicts of the repositories it found: none of the fixture's
    // seven paths is under the made-up tree, so all seven are dropped, and the head line is kept.
    assert!(
        walks[0].contains("\"cacheKept\":0") && walks[0].contains("\"cacheDropped\":7"),
        "{}",
        walks[0]
    );
    let after = fs::read_to_string(&cache).unwrap();
    assert_eq!(after.lines().count(), 1, "{after}");
    assert!(read_verdicts(&cache).is_some_and(|v| v.is_empty()));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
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

#[test]
fn a_written_cache_reads_back_the_same_and_keeps_the_rest_of_the_first_line() {
    let dir = std::env::temp_dir().join(format!("sj-rs-cw-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cache.json");
    let mut cache = read_cache(&fixture()).unwrap();
    cache.head.push((
        "walkedAt".into(),
        swarmjanitor::json::parse("1790000000000").unwrap(),
    ));
    write_cache(&file, &cache).unwrap();
    let text = fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("{\"format\":4,\"records\":{}"));
    assert!(text
        .lines()
        .next()
        .unwrap()
        .contains("\"walkedAt\":1790000000000"));
    // The fields Node keeps beside a keep (`at`) are written back, and no temporary file stays.
    assert!(text.contains("\"at\":1000"));
    assert!(text.contains("\"/w\":{") && text.contains("\"\\u0000\":{\"top\":2}"));
    let names: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 1);
    let mut back = read_cache(&file).unwrap();
    assert_eq!(back.verdicts.len(), 7);
    assert!(
        matches!(back.verdicts.get_mut("/w/own"), Some(Hit::Own(o)) if o.print == "p1" && o.extra.len() == 1)
    );
    assert!(
        matches!(back.verdicts.get_mut("/w/failed"), Some(Hit::Held(h)) if h.hold == Some(900_000))
    );
    assert!(matches!(back.verdicts.get_mut("top"), Some(Hit::Look(2))));
    assert!(matches!(back.verdicts.get_mut("/w/café"), Some(Hit::Own(o)) if o.keep == "k\"q"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn look_keeps_answer_only_under_the_walks_look_and_rule_and_before_their_time() {
    let dir = std::env::temp_dir().join(format!("sj-rs-lk-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cache.json");
    fs::write(
        &file,
        "{\"format\":4,\"keeps\":[{\"look\":\"L1\",\"rule\":\"temp\",\"verdict\":{\"keep\":\"session records unreadable\"}},{\"look\":\"L1\",\"rule\":null,\"verdict\":{\"keep\":\"space is not low\"},\"low\":true},{\"look\":\"L1\"}]}\n{\"/w\":{\"a\":0,\"b\":[0,5000000,1],\"c\":[0,10],\"d\":0,\"e\":2,\"f\":9}}",
    )
    .unwrap();
    let cache = read_cache(&file).unwrap();
    let keeps = cache.keeps();
    assert_eq!(keeps.len(), 3);
    assert!(keeps[2].is_none());
    let rule = |p: &str| {
        if p == "/w/d" {
            None
        } else {
            Some("temp".to_string())
        }
    };
    let run = |look: &str, low: bool| {
        let mut verdicts = read_cache(&file).unwrap().verdicts;
        let (mut hot, mut rest) = (|| false, || ());
        let mut pacer = quiet(&mut hot, &mut rest);
        let l = Look {
            look,
            keeps: &keeps,
            low,
            rule_of: &rule,
        };
        let cands = ["a", "b", "c", "d", "e", "f"].map(|n| cand(&format!("/w/{n}"), None));
        let out = slow_pass_with(cands, &mut verdicts, NOW, &mut pacer, Some(&l));
        (out.cached, out.asked)
    };
    // a: look and rule match. b: held, before its time. c: held, past its time. d: the rule is none, the keep's is "temp".
    // e: the keep is not whole. f: no such keep.
    let (cached, asked) = run("L1", false);
    assert_eq!(cached, 2);
    assert_eq!(asked, ["/w/c", "/w/d", "/w/e", "/w/f"]);
    // Another look answers nothing.
    assert_eq!(run("L2", false).0, 0);
    // Space is low: a keep found with room (a, b) is asked again.
    assert_eq!(run("L1", true).0, 0);
    // With no look the pass reuses no look keep.
    let mut verdicts = read_cache(&file).unwrap().verdicts;
    let (mut hot, mut rest) = (|| false, || ());
    let mut pacer = quiet(&mut hot, &mut rest);
    let out = slow_pass(vec![cand("/w/a", None)], &mut verdicts, NOW, &mut pacer);
    assert_eq!(out.cached, 0);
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

fn gen_cache(file: &Path, repos: usize) {
    let mut s = String::from("{\"format\":4,\"seen\":{\"x\":1},\"note\":\"head stays\"}");
    for start in (0..repos).step_by(500) {
        s.push_str("\n{");
        for r in start..(start + 500).min(repos) {
            if r > start {
                s.push(',');
            }
            s.push_str(&format!(
                "\"/w/r{r}\":{{\"v{r}\":{},\"é\\\"q{r}\":{{\"keep\":\"k\",\"print\":\"p\",\"until\":5}}}}",
                r % 9
            ));
        }
        s.push('}');
    }
    fs::write(file, s).unwrap();
}

#[test]
fn the_rewrite_keeps_only_found_repositories_a_chunk_at_a_time() {
    use swarmjanitor::cachefile::rewrite_keeping;
    let dir = std::env::temp_dir().join(format!("sj-rs-rw-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join("cache.json");
    // 45,000 repositories, two verdicts each, 90,000 in all; the loop found every third.
    gen_cache(&f, 45_000);
    let found: std::collections::HashSet<String> = (0..45_000)
        .step_by(3)
        .flat_map(|r| vec![format!("/w/r{r}/v{r}"), format!("/w/r{r}/é\"q{r}")])
        .collect();
    let before = read_verdicts(&f).unwrap().len();
    assert_eq!(before, 90_000);
    let r = rewrite_keeping(&f, &found);
    assert!(r.is_some());
    let r = r.unwrap();
    assert_eq!(r.kept + r.dropped, 90_000);
    let text = fs::read_to_string(&f).unwrap();
    assert!(text.starts_with("{\"format\":4,\"seen\":{\"x\":1},\"note\":\"head stays\"}\n"));
    assert!(text.lines().skip(1).all(|l| l.len() > 2));
    let mut v = read_verdicts(&f).unwrap();
    assert_eq!(v.len(), r.kept);
    assert_eq!(v.len(), 30_000);
    assert!(matches!(v.get_mut("/w/r3/v3"), Some(Hit::Look(3))));
    assert!(v.get_mut("/w/r1/v1").is_none());
    assert!(v.get_mut("/w/r3/é\"q3").is_some());
    // No line holds more than a chunk.
    assert!(text.lines().count() >= 31);
    // A missing file and a cut file are left alone.
    assert!(rewrite_keeping(&dir.join("none.json"), &found).is_none());
    let cut = dir.join("cut.json");
    fs::write(&cut, "{\"format\":4}\n{\"/w\":{\"a\":").unwrap();
    assert!(rewrite_keeping(&cut, &found).is_none());
    assert_eq!(
        fs::read_to_string(&cut).unwrap(),
        "{\"format\":4}\n{\"/w\":{\"a\":"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_cache_file_rust_writes_is_the_pinned_fixture_node_reads() {
    let dir = std::env::temp_dir().join(format!("sj-rs-fx-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cache.json");
    write_cache(&file, &read_cache(&fixture()).unwrap()).unwrap();
    let pinned =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cache-written-by-rust.json");
    assert_eq!(fs::read(&file).unwrap(), fs::read(pinned).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_look_reads_the_first_line_and_only_the_verdicts_it_asks_for() {
    let dir = std::env::temp_dir().join(format!("sj-head-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cache.json");
    let mut cache = read_cache(&fixture()).unwrap();
    for i in 0..2_500 {
        cache.verdicts.put(
            &format!("/scratch/repo-{}/item-{i}", i % 5),
            Hit::Own(OwnKeep {
                keep: "in use".into(),
                question: 1,
                print: format!("p{i}"),
                until: 7,
                extra: Vec::new(),
            }),
        );
    }
    write_cache(&file, &cache).unwrap();
    let whole = read_cache(&file).unwrap();
    let head = read_head(&file).unwrap();
    assert_eq!(head.verdicts.len(), 0);
    assert_eq!(head.keeps().len(), whole.keeps().len());
    assert_eq!(head.head.len(), whole.head.len());
    let one = read_cache_for(&file, &["/scratch/repo-3".to_string()]).unwrap();
    assert_eq!(one.verdicts.len(), 500);
    assert!(one
        .verdicts
        .iter()
        .all(|(p, _)| p.starts_with("/scratch/repo-3/")));
    assert_eq!(one.keeps().len(), whole.keeps().len());
    // a folder whose name Node escapes is still found, and one that is not in the file gives nothing
    let odd = "/scratch/q\"é\\x".to_string();
    cache.verdicts.put(
        &format!("{odd}/item"),
        Hit::Own(OwnKeep {
            keep: "k".into(),
            question: 1,
            print: "p".into(),
            until: 7,
            extra: Vec::new(),
        }),
    );
    write_cache(&file, &cache).unwrap();
    assert_eq!(read_cache_for(&file, &[odd]).unwrap().verdicts.len(), 1);
    assert_eq!(
        read_cache_for(&file, &["/nope".to_string()])
            .unwrap()
            .verdicts
            .len(),
        0
    );
    assert!(read_head(&dir.join("missing.json")).is_none());
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_streamed_rewrite_keeps_only_the_verdicts_asked_for_and_each_as_it_was() {
    let dir = std::env::temp_dir().join(format!("sj-rs-rwc-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (all, some) = (dir.join("all.json"), dir.join("some.json"));
    let kept = rewrite_cache(&fixture(), &all, &mut |_| true).unwrap();
    assert_eq!(kept, Some(7));
    let whole = fs::read_to_string(&all).unwrap();
    let node = fs::read_to_string(fixture()).unwrap();
    assert_eq!(whole.trim_end(), node.trim_end());
    let kept = rewrite_cache(&all, &some, &mut |p| p.starts_with("/w/") && p != "/w/own").unwrap();
    assert_eq!(kept, Some(5));
    let mut back = read_cache(&some).unwrap();
    assert_eq!(back.verdicts.len(), 5);
    assert!(back.verdicts.get_mut("/w/own").is_none());
    assert!(back.verdicts.get_mut("top").is_none());
    assert!(back.verdicts.get_mut("/w/failed").is_some());
    // A file that is no format 4 cache is no cache, and nothing is written.
    let flat = dir.join("flat.json");
    fs::write(&flat, "{}").unwrap();
    let none = dir.join("none.json");
    assert_eq!(rewrite_cache(&flat, &none, &mut |_| true).unwrap(), None);
    assert_eq!(
        rewrite_cache(&dir.join("gone.json"), &none, &mut |_| true).unwrap(),
        None
    );
    assert!(!none.exists());
    // A broken line fails and leaves the old file and no temporary file.
    let cut = dir.join("cut.json");
    fs::write(&cut, "{\"format\":4}\n{\"/w\":").unwrap();
    assert!(rewrite_cache(&cut, &some, &mut |_| true).is_err());
    assert_eq!(read_cache(&some).unwrap().verdicts.len(), 5);
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 4);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_cache_file_the_loop_rewrites_is_the_pinned_fixture_node_reads() {
    use swarmjanitor::cachefile::rewrite_keeping;
    let dir = std::env::temp_dir().join(format!("sj-rs-fxr-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cache.json");
    fs::copy(fixture(), &file).unwrap();
    let found: std::collections::HashSet<String> = ["/w/own", "/w/held", "/w/failed", "/w/café"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let r = rewrite_keeping(&file, &found).unwrap();
    assert_eq!((r.kept, r.dropped), (4, 3));
    let pinned =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/cache-rewritten-by-rust.json");
    if std::env::var("SJ_WRITE_FIXTURE").is_ok() {
        fs::copy(&file, &pinned).unwrap();
    }
    assert_eq!(fs::read(&file).unwrap(), fs::read(pinned).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_found_set_keeps_hashes_of_paths_and_answers_like_a_set_of_paths() {
    use swarmjanitor::cachefile::{rewrite_keeping, FoundSet};
    let dir = std::env::temp_dir().join(format!("sj-rs-fs-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join("cache.json");
    gen_cache(&f, 4_500);
    let mut set = FoundSet::default();
    for r in (0..4_500).step_by(3) {
        set.add(&format!("/w/r{r}/v{r}"));
        set.add(&format!("/w/r{r}/é\"q{r}"));
        // A path added twice counts once.
        set.add(&format!("/w/r{r}/v{r}"));
    }
    set.seal();
    assert_eq!(set.len(), 3_000);
    // The set holds 8 bytes for each path, never the path: no list of strings is kept.
    assert_eq!(std::mem::size_of::<FoundSet>(), 32);
    let r = rewrite_keeping(&f, &set).unwrap();
    assert_eq!((r.kept, r.dropped), (3_000, 6_000));
    let mut v = read_verdicts(&f).unwrap();
    assert!(matches!(v.get_mut("/w/r3/v3"), Some(Hit::Look(3))));
    assert!(v.get_mut("/w/r1/v1").is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_finder_hands_each_repository_over_and_keeps_none() {
    use swarmjanitor::find::{find_code_repos, find_each};
    let root = std::env::temp_dir().join(format!("sj-rs-fe-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for n in ["a", "b", "c"] {
        fs::create_dir_all(root.join(n).join(".git")).unwrap();
    }
    fs::create_dir_all(root.join("plain/x")).unwrap();
    let r = root.to_string_lossy().into_owned();
    let (mut found, mut plain) = (Vec::new(), Vec::new());
    let refused = find_each(
        std::slice::from_ref(&r),
        &mut |p| found.push(p.to_string()),
        &mut |p| plain.push(p.to_string()),
    );
    let old = find_code_repos(std::slice::from_ref(&r));
    found.sort();
    let mut old_found = old.found.clone();
    old_found.sort();
    assert_eq!(found, old_found);
    assert_eq!(found.len(), 3);
    assert_eq!(plain.len(), old.plain.len());
    assert!(refused.is_empty() && old.refused.is_empty());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn the_cache_is_read_a_line_at_a_time_and_only_found_verdicts_are_handed_over() {
    use swarmjanitor::cachefile::{each_found, FoundSet};
    use swarmjanitor::slow::SlowRun;
    let dir = std::env::temp_dir().join(format!("sj-rs-ef-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join("cache.json");
    gen_cache(&f, 4_500);
    let mut set = FoundSet::default();
    for r in (0..4_500).step_by(3) {
        set.add(&format!("/w/r{r}/v{r}"));
    }
    // A found repository the cache holds nothing for.
    set.add("/w/new/one");
    set.seal();
    let all = read_verdicts(&f).unwrap().len();
    let mut got: Vec<String> = Vec::new();
    let known = each_found(&f, &set, &mut |p, _| got.push(p)).unwrap();
    assert_eq!(known, all);
    assert_eq!(got.len(), 1_500);
    assert!(got
        .iter()
        .all(|p| p.starts_with("/w/r") && p.contains("/v")));
    assert!(each_found(&dir.join("none.json"), &set, &mut |_, _| {}).is_none());
    // A counting run counts what it is given and keeps nothing.
    let mut run = SlowRun::counting();
    let mut one = Verdicts::default();
    one.put("/w/a", Hit::Look(1));
    run.step(cand("/w/a", None), &mut one, NOW, None);
    run.unknown(2);
    let mut kept = Verdicts::default();
    let out = run.finish(&mut kept);
    assert_eq!((out.candidates, out.checked, out.differs), (3, 3, 1));
    assert!(out.asked.is_empty() && kept.is_empty());
    let _ = fs::remove_dir_all(&dir);
}
