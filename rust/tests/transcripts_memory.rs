//! The kept list of transcript folders is loaded and listed without holding it twice: a counting allocator reads the
//! most memory live at one time while a new reader loads the list of a made-up history and asks one question.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use swarmjanitor::owners::transcripts::Transcripts;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// The counters are the whole process's, so the tests run one at a time.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

// SAFETY: every call goes to the system allocator unchanged; the counters only add and subtract sizes.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let now = LIVE.fetch_add(l.size(), Relaxed) + l.size();
        PEAK.fetch_max(now, Relaxed);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        System.dealloc(p, l)
    }
}

#[global_allocator]
static A: Counting = Counting;

fn made_history(tag: &str) -> (std::path::PathBuf, String, String) {
    let root = std::env::temp_dir().join(format!("sj-transcripts-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for a in 0..10 {
        for b in 0..20 {
            for c in 0..30 {
                let dir = root.join(format!("history/a{a:02}/b{b:02}/c{c:02}"));
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join(format!("{a}-{b}-{c}.jsonl")), "{}\n").unwrap();
            }
        }
    }
    let history = root.join("history").to_str().unwrap().to_string();
    let list = root.join("list").to_str().unwrap().to_string();
    (root, history, list)
}

#[test]
fn loading_the_kept_list_of_6000_folders_stays_under_the_budget() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let root = std::env::temp_dir().join(format!("sj-transcripts-mem-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for a in 0..10 {
        for b in 0..20 {
            for c in 0..30 {
                let dir = root.join(format!("history/a{a:02}/b{b:02}/c{c:02}"));
                fs::create_dir_all(&dir).unwrap();
                fs::write(dir.join(format!("{a}-{b}-{c}.jsonl")), "{}\n").unwrap();
            }
        }
    }
    let history = root.join("history").to_str().unwrap().to_string();
    let list = root.join("list").to_str().unwrap().to_string();
    // The first reader writes the list.
    let mut first = Transcripts::new(&history, Some(&list));
    first.short_scratches_of("none", &[]);
    drop(first);
    assert!(fs::metadata(&list).unwrap().len() > 100_000);

    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let mut second = Transcripts::new(&history, Some(&list));
    second.short_scratches_of("none", &[]);
    let over = PEAK.load(Relaxed) - before;
    assert_eq!(
        second.folders_read, 0,
        "the list is used, no folder is read"
    );
    assert!(
        over < BUDGET,
        "the load and the listing held {over} bytes at their highest"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn reading_every_transcript_of_6000_folders_keeps_nothing_for_those_that_named_nothing() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (root, history, list) = made_history("mentions");
    let mut first = Transcripts::new(&history, Some(&list));
    first.short_scratches_of("none", &[]);
    drop(first);

    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let mut second = Transcripts::new(&history, Some(&list));
    let roots = vec![(history.clone(), 1usize)];
    let path = format!("{history}/zz-no-such-folder/x");
    assert!(!second.mentioned(&roots, &|_| false, &path, 0.0));
    let peak = PEAK.load(Relaxed) - before;
    let kept = LIVE.load(Relaxed) - before;
    assert!(
        peak < READ_BUDGET,
        "the load, the listing and the reads held {peak} bytes at their highest"
    );
    // The tree and the times of the files stay; a list of names or one entry for each transcript does not.
    assert!(kept < READ_KEPT, "{kept} bytes stay after the reads");
    let _ = fs::remove_dir_all(&root);
}

/// Bytes the load and one listing of 6,000 folders may hold at their highest.
const BUDGET: usize = 2_000_000;

/// Bytes the load, one listing and the reads of 6,000 folders may hold at their highest.
const READ_BUDGET: usize = 900_000;
/// Bytes still held after the reads.
const READ_KEPT: usize = 800_000;

/// Bytes the kept times and sizes of 6,000 transcripts may hold after a file level look.
const FSTATS_KEPT: usize = 800_000;

#[test]
fn the_kept_time_and_size_of_6000_transcripts_are_keyed_by_a_hash_not_by_the_path() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (root, history, _list) = made_history("fstats");
    let mut reader = Transcripts::new(&history, None);
    reader.attach_file_events();
    reader.expect_sessions(6000);
    let before = LIVE.load(Relaxed);
    for a in 0..10 {
        for b in 0..20 {
            for c in 0..30 {
                reader.short_scratches_of(
                    &format!("{a}-{b}-{c}"),
                    &[format!("/nowhere/{a}/{b}/{c}")],
                );
            }
        }
    }
    let kept = LIVE.load(Relaxed) - before;
    assert!(
        kept < FSTATS_KEPT,
        "{kept} bytes stay for 6,000 transcripts"
    );
    let _ = fs::remove_dir_all(&root);
}
