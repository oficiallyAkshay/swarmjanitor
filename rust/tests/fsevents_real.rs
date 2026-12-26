//! The real macOS file event stream, run on the test machine, and the repeat pass it feeds.
#![cfg(target_os = "macos")]

use std::fs;
use std::io::Write;
use std::sync::{mpsc, Mutex};
use std::time::Duration;
use swarmjanitor::sys::fsevents::{Stream, SINCE_NOW};
use swarmjanitor::walk::{Pacer, Walker};

fn tree(tag: &str) -> std::path::PathBuf {
    let root = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!("sj-fsev-{tag}-{}", std::process::id()));
    for d in ["a", "b", "c/d"] {
        fs::create_dir_all(root.join(d)).unwrap();
    }
    root
}

fn add_file(dir: &std::path::Path) {
    let mut f = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("f.txt"))
        .unwrap();
    f.write_all(b"x").unwrap();
}

#[test]
fn the_real_stream_names_the_folder_that_changed_and_the_event_pass_reads_only_it() {
    let root = tree("real");
    let (tx, rx) = mpsc::channel::<String>();
    let tx = Mutex::new(tx);
    let stream = Stream::start(
        root.to_str().unwrap(),
        SINCE_NOW,
        0.1,
        false,
        Box::new(move |evs| {
            for e in evs {
                let _ = tx
                    .lock()
                    .unwrap()
                    .send(e.path.trim_end_matches('/').to_string());
            }
        }),
    )
    .expect("stream starts");
    std::thread::sleep(Duration::from_millis(300));
    let mut hot = || false;
    let mut rest = || {};
    let mut walker = Walker::new();
    let first = walker.pass(root.to_str().unwrap(), &mut Pacer::new(&mut hot, &mut rest));
    assert_eq!(first.folders, 5);
    let changed = root.join("c").join("d");
    add_file(&changed);
    let want = changed.to_str().unwrap().to_string();
    let mut named = Vec::new();
    while let Ok(p) = rx.recv_timeout(Duration::from_secs(5)) {
        named.push(p.clone());
        if p == want {
            break;
        }
    }
    assert!(named.contains(&want), "no event named {want}: {named:?}");
    assert!(stream.latest_id() > 0);
    let refs: Vec<&str> = named.iter().map(String::as_str).collect();
    let pass = walker.pass_events(&refs);
    assert!(pass.changed.contains(&want));
    assert!(!pass
        .changed
        .contains(&root.join("a").to_str().unwrap().to_string()));
    drop(stream);
    fs::remove_dir_all(&root).unwrap();
}

#[test]
fn the_event_pass_skips_a_folder_that_is_gone() {
    let root = tree("gone");
    let walker = Walker::new();
    let gone = root.join("nope");
    let here = root.join("a");
    let pass = walker.pass_events(&[gone.to_str().unwrap(), here.to_str().unwrap()]);
    assert_eq!(pass.changed, vec![here.to_str().unwrap().to_string()]);
    assert_eq!(pass.opened, 1);
    fs::remove_dir_all(&root).unwrap();
}
