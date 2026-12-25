//! A look taken by `look::assemble` is enough for the judge to remove, and it still keeps what a process holds.

use std::fs;
use swarmjanitor::judge::judge_with;
use swarmjanitor::look::{assemble, Inputs};
use swarmjanitor::sys::procfiles::Peek;
use swarmjanitor::types::*;

const DAY: i64 = 24 * 60 * 60_000;

fn folder(name: &str) -> Folder {
    let p = std::env::temp_dir().join(format!("sj-look-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&p);
    fs::create_dir_all(&p).unwrap();
    Folder {
        path: p.to_string_lossy().into_owned(),
        ..Folder::default()
    }
}

fn verdict(f: &Folder, cwd: &str, open: &str) -> Verdict {
    use std::os::unix::fs::MetadataExt;
    let uid = fs::metadata(&f.path).unwrap().uid();
    let procs = vec![Process {
        pid: 42,
        ppid: 1,
        uid,
        command: "worker".into(),
        ..Process::default()
    }];
    let (cwd, open) = (cwd.to_string(), open.to_string());
    let cwd_of = move |_: i32| Peek::Got(cwd.clone());
    let open_of = move |_: i32| Peek::Got(vec![open.clone()]);
    let mut look = assemble(Inputs {
        now_ms: 0,
        boot_ms: 0,
        idle_days: 7,
        low_space: false,
        user_id: uid,
        owners_readable: true,
        home: "/nowhere",
        claude_dir: None,
        procs: Some(procs),
        cwd_of: &cwd_of,
        open_of: &open_of,
    });
    look.now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 30 * DAY;
    judge_with(
        &Item::Folder(f.clone(), OwnerAnswer::NotMine, GitAnswer::NotARepo),
        &look,
    )
}

#[test]
fn a_real_look_lets_the_judge_remove_an_idle_folder_nothing_holds() {
    let f = folder("free");
    let v = verdict(&f, "/elsewhere", "/elsewhere/file");
    assert!(matches!(v, Verdict::Remove(_)), "{v:?}");
}

#[test]
fn a_real_look_keeps_a_folder_a_process_is_inside() {
    let f = folder("cwd");
    let v = verdict(&f, &format!("{}/sub", f.path), "/elsewhere/file");
    assert!(matches!(v, Verdict::Keep(_)), "{v:?}");
}

#[test]
fn a_real_look_keeps_a_folder_with_a_file_open_inside() {
    let f = folder("open");
    let v = verdict(&f, "/elsewhere", &format!("{}/a.txt", f.path));
    assert!(matches!(v, Verdict::Keep(_)), "{v:?}");
}
