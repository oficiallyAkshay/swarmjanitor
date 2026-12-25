//! The file event stream as the walk's source (OSS-5600): the sink, the stored event id, and the loop that feeds the
//! walk from the stream. The macOS stream itself is not run here (it needs a Mac).

use std::fs;
use std::sync::Arc;
use std::time::Duration;
use swarmjanitor::events::*;
use swarmjanitor::log::Log;
use swarmjanitor::run::{run_with, WalkJob};

fn ev(p: &str, flags: u32, id: u64) -> (String, u32, u64) {
    (p.to_string(), flags, id)
}

#[test]
fn the_sink_gathers_sorted_unique_folders_and_keeps_the_highest_id() {
    let s = EventSink::new();
    s.push(&[ev("/r/b/", 0, 5), ev("/r/a", 0, 9)]);
    s.push(&[ev("/r/b", 0, 7)]);
    let t = s.take();
    assert_eq!(t.dirty, ["/r/a", "/r/b"]);
    assert_eq!((t.rescan, t.last_id), (false, 9));
    // Taken once: the next take is empty, and the id never goes back.
    let t = s.take();
    assert_eq!((t.dirty.len(), t.rescan, t.last_id), (0, false, 9));
}

#[test]
fn a_dropped_event_or_a_rescan_request_asks_for_the_full_pass() {
    for flag in [MUST_SCAN_SUB_DIRS, 0x02, 0x04, 0x20] {
        let s = EventSink::new();
        s.push(&[ev("/r", flag, 1)]);
        assert!(s.take().rescan, "flag {flag}");
    }
}

#[test]
fn the_event_id_is_stored_and_read_back() {
    let dir = std::env::temp_dir().join(format!("sj-ev-id-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let f = dir.join("rust-event-id");
    assert_eq!(read_event_id(&f), None);
    write_event_id(&f, 43054093).unwrap();
    assert_eq!(read_event_id(&f), Some(43054093));
    write_event_id(&f, 7).unwrap();
    assert_eq!(read_event_id(&f), Some(7));
    fs::write(&f, "junk").unwrap();
    assert_eq!(read_event_id(&f), None);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_loop_feeds_the_walk_from_the_stream_and_stores_the_event_id() {
    let dir = std::env::temp_dir().join(format!("sj-ev-loop-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("tree");
    for g in 0..4 {
        fs::create_dir_all(root.join(format!("g{g}/sub"))).unwrap();
    }
    let root_s = root.to_string_lossy().into_owned();
    let sink = Arc::new(EventSink::new());
    let id_file = dir.join("rust-event-id");
    let mut calls = 0;
    let (s2, r2) = (sink.clone(), root.clone());
    // At the last folder of the first walk (nine in all), a folder appears and the stream names its parent (as the stream would).
    let mut hot = move || {
        calls += 1;
        if calls == 9 {
            fs::create_dir_all(r2.join("g1/new/deeper")).unwrap();
            s2.push(&[ev(&r2.join("g1").to_string_lossy(), 0, 42)]);
        }
        false
    };
    let mut rest = || ();
    let job = WalkJob {
        roots: vec![root_s],
        every_turns: 1,
        cache_file: None,
        events: Some(sink),
        event_id_file: Some(id_file.clone()),
        hot: &mut hot,
        rest: &mut rest,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(3), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let walks: Vec<&str> = text.lines().filter(|l| l.contains("\"walk\"")).collect();
    assert_eq!(walks.len(), 3);
    // Turn 0 is the full pass (no cache yet); turn 1 reads only the named folder and finds the new subtree; turn 2
    // has no event and opens nothing.
    assert!(walks[0].contains("\"fed\":false"), "{}", walks[0]);
    assert!(
        walks[1].contains("\"fed\":true") && walks[1].contains("\"opened\":3"),
        "{}",
        walks[1]
    );
    assert!(
        walks[2].contains("\"fed\":true") && walks[2].contains("\"opened\":0"),
        "{}",
        walks[2]
    );
    assert_eq!(read_event_id(&id_file), Some(42));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_rescan_request_takes_the_full_pass() {
    let dir = std::env::temp_dir().join(format!("sj-ev-rescan-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("a")).unwrap();
    let sink = Arc::new(EventSink::new());
    let (s2, d2) = (sink.clone(), dir.to_string_lossy().into_owned());
    let mut calls = 0;
    let mut hot = move || {
        calls += 1;
        if calls == 1 {
            s2.push(&[ev(&d2, MUST_SCAN_SUB_DIRS, 5)]);
        }
        false
    };
    let mut rest = || ();
    let job = WalkJob {
        roots: vec![dir.to_string_lossy().into_owned()],
        every_turns: 1,
        cache_file: None,
        events: Some(sink),
        event_id_file: None,
        hot: &mut hot,
        rest: &mut rest,
    };
    let mut log = Log::new(Vec::new());
    run_with(&mut log, Some(2), Duration::ZERO, Some(job));
    let text = String::from_utf8(log.into_inner()).unwrap();
    let walks: Vec<&str> = text.lines().filter(|l| l.contains("\"walk\"")).collect();
    assert!(walks[1].contains("\"fed\":false"), "{}", walks[1]);
    let _ = fs::remove_dir_all(&dir);
}

/// The real macOS stream: a folder made under the root makes the stream name its parent, and the event-fed pass then finds it.
#[cfg(target_os = "macos")]
#[test]
fn the_real_stream_names_a_new_folder_and_the_event_fed_pass_finds_it() {
    use swarmjanitor::walk::{Pacer, Walker};
    let root = std::env::temp_dir().join(format!("sj-fsevents-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("seed")).unwrap();
    let root_s = fs::canonicalize(&root)
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let sink = Arc::new(EventSink::new());
    assert!(swarmjanitor::sys::fsevents::start(
        &root_s,
        None,
        sink.clone()
    ));
    let (mut hot, mut rest) = (|| false, || {});
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    pacer.slice_ms = u64::MAX;
    let mut w = Walker::new();
    w.pass_with(&root_s, &mut pacer, &mut |_| {});
    let _ = sink.take();
    fs::create_dir_all(format!("{root_s}/seed/fresh")).unwrap();
    let mut named = Vec::new();
    let mut last_id = 0;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(100));
        let t = sink.take();
        last_id = last_id.max(t.last_id);
        named.extend(t.dirty);
        if named.iter().any(|p| p.ends_with("/seed")) {
            break;
        }
    }
    assert!(named.iter().any(|p| p.ends_with("/seed")), "{named:?}");
    assert!(last_id > 0);
    let p = w.pass_events(&root_s, &named, &mut pacer);
    assert_eq!(p.folders, 3);
    let _ = fs::remove_dir_all(&root);
}
