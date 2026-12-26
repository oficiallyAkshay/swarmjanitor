//! The repeat full miss after the gap, in file event mode: the first full look keeps where it stopped in each lately
//! written transcript, so the repeat look reads only what the stream named as appended, not every named file from byte 0.

use std::fs;
use std::io::Write;
use std::time::Duration;
use swarmjanitor::owners::transcripts::Transcripts;

fn line(i: usize) -> String {
    format!("{{\"n\":{i},\"text\":\"{}\"}}\n", "x".repeat(200))
}

#[test]
fn the_repeat_full_miss_reads_only_what_was_appended_to_the_named_files() {
    let root = std::env::temp_dir().join(format!("sj-full-miss-repeat-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let history = root.join("history");
    let mut named = Vec::new();
    for p in 0..4 {
        let dir = history.join(format!("proj{p}"));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("s{p}.jsonl"));
        fs::write(&file, (0..5000).map(line).collect::<String>()).unwrap();
        if p < 3 {
            named.push(file.to_str().unwrap().to_string());
        }
    }
    let h = history.to_str().unwrap().to_string();
    let store = root.join("list").to_str().unwrap().to_string();
    let mut t = Transcripts::new(&h, Some(&store));
    t.attach_file_events();
    t.limit_misses(Duration::ZERO);
    let roots = vec![(h.clone(), 1usize)];
    let path = format!("{h}/zz-no-such-folder/x");

    assert!(!t.mentioned(&roots, &|_| false, &path, 0.0));
    t.end_look();
    let first = t.name_bytes;
    assert!(
        first > 3_000_000,
        "the full look reads every transcript: {first}"
    );

    for f in &named {
        let mut o = fs::OpenOptions::new().append(true).open(f).unwrap();
        o.write_all(line(9999).as_bytes()).unwrap();
    }
    t.note_dirty_files(&named);
    assert!(!t.mentioned(&roots, &|_| false, &path, 0.0));
    let repeat = t.name_bytes - first;
    assert_eq!(t.named_looks, 1);
    assert!(
        repeat < 10_000,
        "the repeat look read {repeat} bytes; it should read only the three appended lines"
    );
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn a_new_project_folder_after_the_full_look_does_not_make_the_repeat_look_walk_every_folder() {
    let root = std::env::temp_dir().join(format!("sj-full-miss-new-dir-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let history = root.join("history");
    let mut named = Vec::new();
    for p in 0..6 {
        let dir = history.join(format!("proj{p}"));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join(format!("s{p}.jsonl"));
        fs::write(&file, (0..50).map(line).collect::<String>()).unwrap();
        if p < 2 {
            named.push(file.to_str().unwrap().to_string());
        }
    }
    let h = history.to_str().unwrap().to_string();
    let store = root.join("list").to_str().unwrap().to_string();
    let mut t = Transcripts::new(&h, Some(&store));
    t.attach_file_events();
    t.limit_misses(Duration::ZERO);
    let roots = vec![(h.clone(), 1usize)];
    let path = format!("{h}/zz-no-such-folder/x");
    assert!(!t.mentioned(&roots, &|_| false, &path, 0.0));
    t.end_look();

    // A session starts in a new folder while the gap passes: the history folder's own print changes.
    let fresh = history.join("proj-new");
    fs::create_dir_all(&fresh).unwrap();
    let other = format!("{h}/zz-named-later/x");
    fs::write(fresh.join("n.jsonl"), format!("{{\"cwd\":\"{other}\"}}\n")).unwrap();
    let trusted = t.folders_trusted;
    t.note_dirty_files(&named);
    assert!(!t.mentioned(&roots, &|_| false, &path, 0.0));
    assert!(
        t.folders_trusted - trusted >= 6,
        "the folders the stream did not name were walked again: {} trusted",
        t.folders_trusted - trusted
    );
    // The new folder is in the list, so a transcript in it that names a path is found.
    t.end_look();
    assert!(t.mentioned(&roots, &|_| false, &other, 0.0));
    let _ = fs::remove_dir_all(&root);
}
