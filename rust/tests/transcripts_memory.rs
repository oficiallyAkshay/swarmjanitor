//! Loading the kept list of transcript folders holds the list and little else: the file is read a piece at a time, so
//! the peak of the load is close to what stays. A counting allocator measures bytes in use (a Linux number, not a Mac one).

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use swarmjanitor::owners::transcripts::Transcripts;

struct Counting;
static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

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
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        let now = LIVE.fetch_add(new, Relaxed) + new;
        PEAK.fetch_max(now, Relaxed);
        let q = System.realloc(p, l, new);
        LIVE.fetch_sub(l.size(), Relaxed);
        q
    }
}

#[global_allocator]
static A: Counting = Counting;

#[test]
fn loading_the_kept_list_peaks_close_to_what_it_keeps() {
    let dir = std::env::temp_dir().join(format!("sj-tmem-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let hist = dir.join("history");
    for i in 0..20_000 {
        let d = hist.join(format!("-scratch-clone-worktrees-folder-{i:05}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join(format!("s{i}.jsonl")), "{}\n").unwrap();
    }
    let h = hist.to_str().unwrap();
    let store = dir.join("kept.list");
    let store = store.to_str().unwrap();
    {
        let mut first = Transcripts::new(h, Some(store));
        let _ = first.short_scratches_of("none", &[]);
    }
    let size = fs::metadata(store).unwrap().len() as usize;

    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let mut fresh = Transcripts::new(h, Some(store));
    let _ = fresh.short_scratches_of("none", &[]);
    assert_eq!(fresh.folders_read, 0, "the list held every folder");
    let kept = LIVE.load(Relaxed) - before;
    let peak = PEAK.load(Relaxed) - before;
    println!("file {size}, kept {kept}, peak {peak}");
    // The list file is not held whole, and no copy of its rows is held beside the tree.
    assert!(
        peak < kept + size / 2,
        "the load peaked at {peak} bytes for {kept} kept (file {size})"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_folder_with_very_many_transcripts_is_not_held_twice_while_loading() {
    let dir = std::env::temp_dir().join(format!("sj-tmem-big-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let hist = dir.join("history");
    let big = hist.join("-scratch-big");
    fs::create_dir_all(&big).unwrap();
    for i in 0..20_000 {
        fs::write(
            big.join(format!("{i:08}-aaaa-bbbb-cccc-dddddddddddd.jsonl")),
            "",
        )
        .unwrap();
    }
    let h = hist.to_str().unwrap();
    let store = dir.join("kept.list");
    let store = store.to_str().unwrap();
    {
        let mut first = Transcripts::new(h, Some(store));
        let _ = first.short_scratches_of("none", &[]);
    }
    let size = fs::metadata(store).unwrap().len() as usize;
    let before = LIVE.load(Relaxed);
    PEAK.store(before, Relaxed);
    let mut fresh = Transcripts::new(h, Some(store));
    let _ = fresh.short_scratches_of("none", &[]);
    assert_eq!(fresh.folders_read, 0);
    let peak = PEAK.load(Relaxed) - before;
    println!("file {size}, peak {peak}");
    // The names are kept joined, not one string each (a string and its block cost 72 bytes, twice over in the tree
    // and the listing, and again in a map by name): under 200 bytes for each of the 20,000 names.
    assert!(
        peak < 200 * 20_000,
        "the load peaked at {peak} bytes for {size} bytes of list"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_look_over_many_folders_holds_each_folder_once() {
    let dir = std::env::temp_dir().join(format!("sj-tmem-many-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let hist = dir.join("history");
    for i in 0..20_000 {
        let d = hist.join(format!("-scratch-work-folder-{i:05}"));
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join(format!("s{i}-aaaa-bbbb-cccc-dddddddddddd.jsonl")),
            "",
        )
        .unwrap();
    }
    let h = hist.to_str().unwrap();
    let before = LIVE.load(Relaxed);
    let mut t = Transcripts::new(h, None);
    let _ = t.short_scratches_of("none", &[]);
    let held = LIVE.load(Relaxed) - before;
    println!("held {held}");
    // The tree holds a folder's name, print and transcript name; the listing copies none of them.
    assert!(
        held < 20_000 * 140,
        "the look held {held} bytes for 20,000 folders"
    );
    drop(t);
    let _ = fs::remove_dir_all(&dir);
}
