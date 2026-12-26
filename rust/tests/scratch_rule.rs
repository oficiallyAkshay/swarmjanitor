//! The own checks of the `session-scratch` rule, on made-up folders and a hand-made look (a Linux run cannot read
//! processes, so the look is given). A folder whose session is over goes at once; any other waits for the idle days.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use swarmjanitor::copyrules::judge_scratch;
use swarmjanitor::judge::{Look, DAY_MS};
use swarmjanitor::lookread::{judge_scratch_asked, take_look, Kept, SessionPaths};
use swarmjanitor::types::{OwnerAnswer, Verdict};

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-scr-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(d.join("s/n1")).unwrap();
    fs::write(d.join("s/n1/f"), "x").unwrap();
    d
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn look(d: &PathBuf, later_days: i64) -> Look {
    Look {
        read: true,
        now_ms: now_ms() + later_days * DAY_MS,
        user_id: fs::metadata(d).unwrap().uid(),
        owners_readable: true,
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        procs: Some(Vec::new()),
        protected: Some(Vec::new()),
        ..Look::default()
    }
}

fn over() -> OwnerAnswer {
    OwnerAnswer::Over {
        who: "its session".into(),
    }
}

fn why(v: &Verdict) -> &str {
    match v {
        Verdict::Keep(w) | Verdict::Remove(w) | Verdict::Pause(w) => w,
    }
}

#[test]
fn a_folder_of_a_finished_session_goes_at_once() {
    let d = dir("over");
    let p = d.join("s/n1").to_string_lossy().to_string();
    let (v, _) = judge_scratch(&p, &over(), &look(&d, 0));
    assert!(
        matches!(&v, Verdict::Remove(w) if w.contains("its session is over")),
        "{v:?}"
    );
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_folder_no_session_owns_waits_for_the_idle_days() {
    let d = dir("idle");
    let p = d.join("s/n1").to_string_lossy().to_string();
    let (young, q) = judge_scratch(&p, &OwnerAnswer::NotMine, &look(&d, 0));
    assert!(young.is_keep() && q == 7, "{young:?} {q}");
    let (old, _) = judge_scratch(&p, &OwnerAnswer::NotMine, &look(&d, 30));
    assert!(matches!(old, Verdict::Remove(_)), "{old:?}");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn a_live_session_an_open_file_a_git_checkout_and_a_link_each_keep_it() {
    let d = dir("keeps");
    let p = d.join("s/n1").to_string_lossy().to_string();
    let live = OwnerAnswer::Mine {
        who: "a session".into(),
    };
    let (v, q) = judge_scratch(&p, &live, &look(&d, 0));
    assert!(why(&v).contains("its owner is alive") && q == 2, "{v:?}");
    let mut open = look(&d, 0);
    open.open_paths = Some(vec![format!("{p}/f")]);
    assert!(why(&judge_scratch(&p, &over(), &open).0).contains("file open inside"));
    let mut unread = look(&d, 0);
    unread.owners_readable = false;
    assert!(why(&judge_scratch(&p, &over(), &unread).0).contains("session records unreadable"));
    let link = d.join("s/link");
    std::os::unix::fs::symlink(&p, &link).unwrap();
    let (v, _) = judge_scratch(&link.to_string_lossy(), &over(), &look(&d, 0));
    assert!(why(&v).contains("not a plain directory"), "{v:?}");
    fs::create_dir_all(d.join("s/n1/repo/.git")).unwrap();
    let (v, q) = judge_scratch(&p, &over(), &look(&d, 0));
    assert!(why(&v).contains("not ported") && q == 4, "{v:?}");
    let _ = fs::remove_dir_all(&d);
}

#[test]
fn the_loop_asks_the_owner_with_the_folder_name_as_its_session() {
    let d = dir("owner");
    let h = d.to_string_lossy().to_string();
    let paths = SessionPaths::under(&h);
    let p = d.join("s/n1").to_string_lossy().to_string();
    let rec = format!("{}/acct/org", paths.sessions_dir);
    fs::create_dir_all(&rec).unwrap();
    fs::write(
        format!("{rec}/n1.json"),
        format!("{{\"sessionId\":\"n1\",\"cwd\":\"{p}\",\"isArchived\":false}}"),
    )
    .unwrap();
    let mut taken = take_look(&paths, &mut Kept::default(), 0, 0, 0, None);
    let (v, _) = judge_scratch_asked(&mut taken, &p);
    assert!(why(&v).contains("its owner is alive"), "{v:?}");
    let _ = fs::remove_dir_all(&d);
}
