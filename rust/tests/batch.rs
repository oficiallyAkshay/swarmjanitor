//! A batch of folders named by the file event stream: the walker looks at those folders only (one `lstat` each, one
//! read of a folder whose time moved) and not at the whole tree. A change it cannot place in its cache (a new or
//! removed subfolder) is handed back as `unknown`, for one pass of that subtree.

use std::fs;
use std::path::{Path, PathBuf};
use swarmjanitor::walk::{Pacer, Walker};

fn temp(tag: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!("sj-rs-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    p
}

fn tree(root: &Path, groups: usize) {
    for g in 0..groups {
        let gp = root.join(format!("g{g:03}"));
        fs::create_dir(&gp).unwrap();
        for k in 0..3 {
            fs::create_dir(gp.join(format!("k{k}"))).unwrap();
        }
    }
}

fn first_pass(w: &mut Walker, root: &str) {
    let (mut hot, mut rest) = (|| false, || {});
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    w.pass(root, &mut pacer);
}

#[test]
fn batch_names_only_the_folders_that_changed() {
    let root = temp("batch-a");
    tree(&root, 20);
    let r = root.to_str().unwrap();
    let mut w = Walker::new();
    first_pass(&mut w, r);
    let dirs: Vec<String> = (0..10).map(|g| format!("{r}/g{g:03}/k1")).collect();
    for d in &dirs {
        fs::write(Path::new(d).join("f.txt"), "x").unwrap();
    }
    // The stream also names a folder nothing changed in.
    let mut named = dirs.clone();
    named.push(format!("{r}/g015"));
    let b = w.apply(r, &named);
    assert_eq!(b.changed, dirs);
    assert_eq!(b.opened, 10);
    assert!(b.unknown.is_empty());
    // The cache took the new times: the same batch again finds nothing, and a pass finds nothing.
    let again = w.apply(r, &named);
    assert!(again.changed.is_empty() && again.opened == 0);
    let (mut hot, mut rest) = (|| false, || {});
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    assert!(w.pass(r, &mut pacer).changed.is_empty());
}

#[test]
fn batch_hands_back_a_folder_with_a_new_subfolder() {
    let root = temp("batch-b");
    tree(&root, 3);
    let r = root.to_str().unwrap();
    let mut w = Walker::new();
    first_pass(&mut w, r);
    fs::create_dir(root.join("g001/k0/new")).unwrap();
    let b = w.apply(r, &[format!("{r}/g001/k0")]);
    assert_eq!(b.unknown, vec![format!("{r}/g001/k0")]);
    assert!(b.changed.is_empty());
    // Not taken into the cache: a pass still sees the change.
    let (mut hot, mut rest) = (|| false, || {});
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    assert_eq!(
        w.pass(r, &mut pacer).changed,
        vec![format!("{r}/g001/k0"), format!("{r}/g001/k0/new")]
    );
}

#[test]
fn batch_hands_back_a_folder_it_does_not_know() {
    let root = temp("batch-c");
    tree(&root, 2);
    let r = root.to_str().unwrap();
    let mut w = Walker::new();
    first_pass(&mut w, r);
    fs::create_dir(root.join("g000/fresh")).unwrap();
    let outside = format!("{r}/g000/fresh");
    let b = w.apply(r, &[outside.clone(), "/elsewhere/x".to_string()]);
    assert_eq!(b.unknown, vec![outside, "/elsewhere/x".to_string()]);
}

/// Measurement, run by hand: `cargo test --release --test batch -- --ignored --nocapture`. Builds 40,000 folders, writes a
/// file in 100 of them, and prints the CPU of one batch of those 100 folders.
#[test]
#[ignore]
fn batch_cpu_of_100_folders_in_40000() {
    let root = temp("batch-cpu");
    let r = root.to_str().unwrap();
    for g in 0..200 {
        let gp = root.join(format!("g{g:03}"));
        fs::create_dir(&gp).unwrap();
        for k in 0..199 {
            fs::create_dir(gp.join(format!("k{k}"))).unwrap();
        }
    }
    let mut w = Walker::new();
    first_pass(&mut w, r);
    let dirs: Vec<String> = (0..100)
        .map(|g| format!("{r}/g{:03}/k{}", g * 2, g % 199))
        .collect();
    for d in &dirs {
        fs::write(Path::new(d).join("f.txt"), "x").unwrap();
    }
    let c0 = swarmjanitor::cpu_ms();
    let b = w.apply(r, &dirs);
    let ms = swarmjanitor::cpu_ms() - c0;
    println!(
        "batch of {} folders: changed {} opened {} unknown {} cpu_ms {ms:.3}",
        dirs.len(),
        b.changed.len(),
        b.opened,
        b.unknown.len()
    );
    assert_eq!(b.changed.len(), 100);
}
