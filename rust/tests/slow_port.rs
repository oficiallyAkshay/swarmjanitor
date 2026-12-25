//! The slow pass, the reader of Node's `cache.json` and the walk as a job of the run loop (OSS-5004). The fixture
//! `cache-format4.json` is written by `src/cache.mjs` itself (`openCache(...).save()`), so the reader is tested on the
//! live shape, not on a shape made by hand.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::cache::{Hit, OwnKeep, Verdicts};
use swarmjanitor::cachefile::{
    each_chunk, read_cache, read_cache_for, read_head, read_verdicts, rewrite_cache, write_cache,
};
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, Judge, WalkJob};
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
        owns_cache: false,
        look: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        look: None,
        owns_cache: false,
        judge: None,
        transcripts: None,
        look_rules: None,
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
            owns_cache: false,
            look: None,
            hot: &mut hot,
            level: &mut level,
            rest: &mut rest,
            events: None,
            look: None,
            owns_cache: false,
            judge: None,
            transcripts: None,
            look_rules: None,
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
        owns_cache: false,
        look: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        look: None,
        owns_cache: false,
        judge: None,
        transcripts: None,
        look_rules: None,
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

#[test]
fn only_a_judged_own_keep_with_an_unchanged_print_is_recorded() {
    use swarmjanitor::slow::record_judged;
    use swarmjanitor::types::Verdict;
    let mut verdicts = Verdicts::default();
    let kept = (Verdict::Keep("protected".to_string()), 6u8);
    assert!(record_judged(
        &mut verdicts,
        "/w/p",
        &kept,
        Some("a"),
        Some("a"),
        NOW
    ));
    assert!(!record_judged(
        &mut verdicts,
        "/w/q",
        &kept,
        Some("a"),
        Some("b"),
        NOW
    ));
    let removed = (Verdict::Remove("idle".to_string()), 0u8);
    assert!(!record_judged(
        &mut verdicts,
        "/w/r",
        &removed,
        Some("a"),
        Some("a"),
        NOW
    ));
    assert_eq!(verdicts.len(), 1);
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
fn a_rewrite_that_keeps_nine_verdicts_in_ten_keeps_each_one_and_no_line_passes_a_chunk() {
    use swarmjanitor::cachefile::rewrite_keeping;
    let dir = std::env::temp_dir().join(format!("sj-rs-rw90-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join("cache.json");
    gen_cache(&f, 45_000);
    // The loop found nine repositories in ten: 81,000 of the 90,000 verdicts are kept.
    let found: std::collections::HashSet<String> = (0..45_000)
        .filter(|r| r % 10 != 0)
        .flat_map(|r| vec![format!("/w/r{r}/v{r}"), format!("/w/r{r}/é\"q{r}")])
        .collect();
    let r = rewrite_keeping(&f, &found).unwrap();
    assert_eq!((r.kept, r.dropped), (81_000, 9_000));
    assert_eq!(read_verdicts(&f).unwrap().len(), 81_000);
    let text = fs::read_to_string(&f).unwrap();
    // 1,000 verdicts to a line: 81 lines after the head, none longer than a chunk's worth of text.
    assert_eq!(text.lines().count(), 82);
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

fn owned_run(name: &str, owns: bool, read: bool) -> (String, String, Vec<u8>) {
    let root = tree_with_repos(&format!("own-{name}-{owns}{read}"));
    let file = root.join("cache.json");
    fs::copy(fixture(), &file).unwrap();
    let before = fs::read(&file).unwrap();
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let look = swarmjanitor::judge::Look {
        read,
        now_ms: 5_000_000,
        idle_days: 7,
        ..Default::default()
    };
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 100,
        cache_file: Some(file.clone()),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        look: Some(look),
        owns_cache: owns,
        judge: None,
        transcripts: None,
        look_rules: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let after = fs::read(&file).unwrap();
    let _ = fs::remove_dir_all(&root);
    (text, String::from_utf8_lossy(&before).into_owned(), after)
}

#[test]
fn the_loop_judges_what_the_cache_could_not_answer() {
    let (text, _, _) = owned_run("judge", false, true);
    let walk = text.lines().find(|l| l.contains("\"walk\"")).unwrap();
    assert!(
        walk.contains("\"checked\":5") && walk.contains("\"ownJudged\":5"),
        "{walk}"
    );
    assert!(walk.contains("\"cacheWritten\":false"), "{walk}");
}

#[test]
fn the_cache_is_written_only_when_rust_owns_it_and_the_look_was_read() {
    // The loop still prunes the file to the repositories it found, so the file may shrink, never grow or change a line.
    let (text, _, _) = owned_run("node", false, true);
    assert!(
        text.contains("\"cacheWritten\":false"),
        "node owns the file"
    );
    let (text, _, _) = owned_run("noread", true, false);
    assert!(text.contains("\"cacheWritten\":false"), "no look was read");
    let (text, before, after) = owned_run("owns", true, true);
    assert!(text.contains("\"cacheWritten\":true"));
    assert_ne!(before.as_bytes(), &after[..]);
    let dir = std::env::temp_dir().join(format!("sj-rs-own-read-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("cache.json");
    fs::write(&file, &after).unwrap();
    let read = read_cache(&file).expect("format 4 reads back");
    assert!(read.verdicts.len() >= 5);
    assert!(String::from_utf8_lossy(&after).starts_with("{\"format\":4"));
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
fn the_loop_walk_reuses_a_look_keep_found_under_its_own_look() {
    let root = tree_with_repos("lookwalk");
    let state = std::env::temp_dir().join(format!("sj-rs-lookwalk-state-{}", std::process::id()));
    let _ = fs::remove_dir_all(&state);
    fs::create_dir_all(&state).unwrap();
    let rules = "[[],0]";
    let print = swarmjanitor::lookprint::look_print(false, false, Some(rules), false);
    let dir = root.to_string_lossy().into_owned();
    let names: Vec<String> = (0..5).map(|g| format!("\"g{g}\":0")).collect();
    let cache_text = |look: &str| {
        format!(
            "{{\"format\":4,\"keeps\":[{{\"look\":\"{look}\",\"rule\":null,\"verdict\":{{\"keep\":\"space is not low\"}}}}]}}\n{{\"{dir}\":{{{}}}}}",
            names.join(",")
        )
    };
    let walk = |look: &str, with_look: bool| {
        let cache = state.join("cache.json");
        fs::write(&cache, cache_text(look)).unwrap();
        let (mut hot, mut rest) = (|| false, || ());
        let mut level = || None;
        let mut rules_of = || rules.to_string();
        let job = WalkJob {
            roots: vec![dir.clone()],
            every_turns: 100,
            cache_file: Some(cache),
            hot: &mut hot,
            level: &mut level,
            rest: &mut rest,
            events: None,
            look: None,
            owns_cache: false,
            judge: None,
            transcripts: None,
            look_rules: if with_look { Some(&mut rules_of) } else { None },
        };
        let mut log = Log::new(Vec::new());
        run_with(&mut log, Some(1), Duration::ZERO, Some(job));
        String::from_utf8(log.into_inner()).unwrap()
    };
    // Under the walk's own look the five keeps answer; under another look, or with no look, none does.
    assert!(walk(&print, true).contains("\"cached\":5"));
    assert!(walk("other", true).contains("\"cached\":0"));
    assert!(walk(&print, false).contains("\"cached\":0"));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn the_rewrite_writes_the_keeps_the_walk_judged_and_replaces_an_old_one() {
    use swarmjanitor::cache::{record_judged, Verdicts};
    use swarmjanitor::cachefile::rewrite_keeping_with;
    use swarmjanitor::types::Verdict;
    let dir = std::env::temp_dir().join(format!("sj-rs-add-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join("cache.json");
    fs::write(&f, "{\"format\":4}\n{\"/w\":{\"old\":3,\"gone\":4}}").unwrap();
    let mut added = Verdicts::default();
    let keep = Verdict::keep("protected branch");
    assert!(record_judged(
        &mut added,
        "/w/old",
        &keep,
        Some("p".into()),
        5
    ));
    assert!(record_judged(
        &mut added,
        "/w/new",
        &keep,
        Some("q".into()),
        5
    ));
    let found: std::collections::HashSet<String> =
        ["/w/old", "/w/new"].iter().map(|s| s.to_string()).collect();
    let r = rewrite_keeping_with(&f, |p| found.contains(p), &added).unwrap();
    assert_eq!((r.kept, r.dropped), (2, 1));
    let mut v = read_verdicts(&f).unwrap();
    assert_eq!(v.len(), 2);
    assert!(matches!(v.get_mut("/w/old"), Some(Hit::Own(_))));
    assert!(matches!(v.get_mut("/w/new"), Some(Hit::Own(_))));
    assert!(v.get_mut("/w/gone").is_none());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_rewrite_can_keep_by_a_test_of_each_path_so_no_path_list_is_held() {
    use swarmjanitor::cachefile::{rewrite_keeping, rewrite_keeping_by};
    let dir = std::env::temp_dir().join(format!("sj-rs-by-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let (a, b) = (dir.join("a.json"), dir.join("b.json"));
    gen_cache(&a, 300);
    fs::copy(&a, &b).unwrap();
    let found: std::collections::HashSet<String> = (0..300)
        .step_by(3)
        .flat_map(|r| vec![format!("/w/r{r}/v{r}"), format!("/w/r{r}/é\"q{r}")])
        .collect();
    let by_set = rewrite_keeping(&a, &found).unwrap();
    let by_fn = rewrite_keeping_by(&b, |p| found.contains(p)).unwrap();
    assert_eq!(by_set, by_fn);
    assert_eq!(fs::read(&a).unwrap(), fs::read(&b).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_cache_is_read_a_line_at_a_time_and_none_for_a_file_that_is_no_cache() {
    let dir = std::env::temp_dir().join(format!("sj-rs-chunks-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join("cache.json");
    gen_cache(&f, 1_250);
    let mut sizes = Vec::new();
    assert!(each_chunk(&f, |v| sizes.push(v.len())).is_some());
    // 500 repositories, two verdicts each, in every line but the last, handed over 100 at a time.
    assert_eq!(sizes.iter().sum::<usize>(), 2_500);
    assert!(sizes.iter().all(|n| *n <= swarmjanitor::cachefile::BATCH));
    assert_eq!(sizes.len(), 25);
    // A line that is cut ends the read; the lines before it were handed over whole.
    let cut = dir.join("cut.json");
    fs::write(&cut, "{\"format\":4}\n{\"/w\":{\"a\":1}}\n{\"/w\":{\"b\":").unwrap();
    let mut seen = 0;
    assert!(each_chunk(&cut, |v| seen += v.len()).is_some());
    assert_eq!(seen, 1);
    fs::write(&cut, "{\"format\":3}\n{\"/w\":{\"a\":1}}").unwrap();
    assert!(each_chunk(&cut, |_| panic!("no chunk of a file that is no cache")).is_none());
    assert!(each_chunk(&dir.join("none.json"), |_| panic!("no file")).is_none());
    let _ = fs::remove_dir_all(&dir);
}

struct Counting {
    begun: u32,
    asked: Vec<String>,
}

impl Judge for Counting {
    fn begin(&mut self) {
        self.begun += 1;
    }
    fn ask(&mut self, path: &str) -> swarmjanitor::types::Verdict {
        self.asked.push(path.to_string());
        swarmjanitor::types::Verdict::keep("counted")
    }
}

#[test]
fn a_walk_answers_from_each_cache_line_and_judges_what_no_line_named() {
    let root = tree_with_repos("lines");
    let state = std::env::temp_dir().join(format!("sj-rs-lines-state-{}", std::process::id()));
    let _ = fs::remove_dir_all(&state);
    fs::create_dir_all(&state).unwrap();
    let cache = state.join("cache.json");
    let dir = root.to_string_lossy().into_owned();
    let own = |name: &str| {
        format!("\"{name}\":{{\"keep\":\"k\",\"print\":\"p\",\"until\":9000000000000000}}")
    };
    // The folders g0, g1, g3 and g4 are named in three different lines, with 2,000 verdicts of other folders
    // between them; g2 is named in none.
    let mut text = String::from("{\"format\":4}");
    let filler = |from: usize| {
        let body: Vec<String> = (from..from + 1_000)
            .map(|i| format!("\"/elsewhere/r{i}\":{{\"a\":1}}"))
            .collect();
        format!("\n{{{}}}", body.join(","))
    };
    text.push_str(&format!("\n{{\"{dir}\":{{{}}}}}", own("g0")));
    text.push_str(&filler(0));
    text.push_str(&format!("\n{{\"{dir}\":{{{},{}}}}}", own("g1"), own("g3")));
    text.push_str(&filler(1_000));
    text.push_str(&format!("\n{{\"{dir}\":{{{}}}}}", own("g4")));
    fs::write(&cache, text).unwrap();
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let mut judge = Counting {
        begun: 0,
        asked: Vec::new(),
    };
    let job = WalkJob {
        roots: vec![dir.clone()],
        every_turns: 1,
        cache_file: Some(cache.clone()),
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        look: None,
        owns_cache: false,
        judge: Some(&mut judge),
        transcripts: None,
        look_rules: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let walk = text.lines().find(|l| l.contains("\"walk\"")).unwrap();
    for want in [
        "\"cacheVerdicts\":2004",
        "\"candidates\":5",
        "\"cached\":4",
        "\"checked\":1",
        "\"differs\":0",
        "\"judged\":1",
        "\"keptByJudge\":1",
        "\"cacheKept\":5",
        "\"cacheDropped\":2000",
    ] {
        assert!(walk.contains(want), "{want} in {walk}");
    }
    // One look for the walk, and only the folder no line named was asked.
    assert_eq!((judge.begun, judge.asked), (1, vec![format!("{dir}/g2")]));
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}

#[test]
fn the_loop_rewrite_keeps_verdicts_of_folders_that_still_exist_beside_found_repositories() {
    let root = tree_with_repos("otherrules");
    // A folder some other rule judged: it exists, it is no repository, so the loop never finds it.
    let other = root.join("g0/sub/deep");
    let state = std::env::temp_dir().join(format!("sj-rs-other-state-{}", std::process::id()));
    let _ = fs::remove_dir_all(&state);
    fs::create_dir_all(&state).unwrap();
    let cache = state.join("cache.json");
    let gone = format!("{}/vanished", root.display());
    let body = format!(
        "{{\"format\":4}}\n{{\"{}\":{{\"deep\":3}},\"{}\":{{\"vanished\":4}}}}",
        other.parent().unwrap().display(),
        root.display()
    );
    fs::write(&cache, body).unwrap();
    let (mut hot, mut rest) = (|| false, || ());
    let mut level = || None;
    let job = WalkJob {
        roots: vec![root.to_string_lossy().into_owned()],
        every_turns: 3,
        cache_file: Some(cache.clone()),
        owns_cache: false,
        look: None,
        hot: &mut hot,
        level: &mut level,
        rest: &mut rest,
        events: None,
        judge: None,
        transcripts: None,
        look_rules: None,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(1), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let walk = text.lines().find(|l| l.contains("\"walk\"")).unwrap();
    assert!(
        walk.contains("\"cacheKept\":1") && walk.contains("\"cacheDropped\":1"),
        "{walk}"
    );
    let mut v = read_verdicts(&cache).unwrap();
    assert!(v.get_mut(&other.to_string_lossy()).is_some());
    assert!(v.get_mut(&gone).is_none());
    let _ = fs::remove_dir_all(&root);
    let _ = fs::remove_dir_all(&state);
}
