//! `folder_print` writes the Node engine's print of a folder: `mtimeMs:ctimeMs:ino`.

use std::os::unix::fs::MetadataExt;
use swarmjanitor::find::folder_print;

fn temp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sj-print-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_folder_print_is_its_times_in_milliseconds_and_its_inode() {
    let d = temp("dir");
    let m = std::fs::symlink_metadata(&d).unwrap();
    let print = folder_print(d.to_str().unwrap()).unwrap();
    let parts: Vec<&str> = print.split(':').collect();
    assert_eq!(parts.len(), 3);
    let mtime: f64 = parts[0].parse().unwrap();
    assert!((mtime - m.mtime() as f64 * 1000.0).abs() < 1000.0);
    assert_eq!(parts[2], m.ino().to_string());
    std::fs::remove_dir_all(&d).unwrap();
}

#[test]
fn a_whole_millisecond_has_no_trailing_fraction() {
    // Rust and JS both write 1500 as `1500`, never `1500.0`.
    assert_eq!(format!("{}", 1500.0f64), "1500");
}

#[test]
fn a_file_or_a_missing_path_has_no_print() {
    let d = temp("file");
    let f = d.join("a.txt");
    std::fs::write(&f, "x").unwrap();
    assert_eq!(folder_print(f.to_str().unwrap()), None);
    assert_eq!(folder_print(d.join("none").to_str().unwrap()), None);
    std::fs::remove_dir_all(&d).unwrap();
}
