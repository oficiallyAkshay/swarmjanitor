//! The slow pass, the reader of Node's `cache.json` and the walk as a job of the run loop (OSS-5004). The fixture
//! `cache-format4.json` is written by `src/cache.mjs` itself (`openCache(...).save()`), so the reader is tested on the
//! live shape, not on a shape made by hand.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;
use swarmjanitor::cache::{Hit, OwnKeep, Verdicts};
use swarmjanitor::cachefile::read_verdicts;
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
    // The cache file lives beside the walked tree, as the settings folder does: a rename inside the tree would change
    // the folder the walk watches.
    let cache = root.with_extension("cache.json");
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
