//! Port of `parseOwners` and the judge's question list. The cases mirror
//! `test/rules-dead-test-runs.test.mjs` ("the session marks are read from the environment only").

use swarmjanitor::judge::*;
use swarmjanitor::owners::{lstart_ms, parse_owners, SessionMarks};
use swarmjanitor::types::*;

fn list(s: &str) -> Vec<String> {
    vec![s.to_string()]
}

const T1: &str = "Thu Dec 25 10:00:05 2026";
const T3: &str = "Thu Dec 25 12:00:00 2026";

fn proc(pid: i32, command: &str, at: &str) -> Process {
    Process {
        pid,
        command: command.into(),
        started_ms: lstart_ms(at, 0).unwrap(),
        ..Process::default()
    }
}

#[test]
fn lstart_reads_a_known_date() {
    assert_eq!(lstart_ms("Thu Jan  1 00:00:00 1970", 0), Some(0));
    assert_eq!(
        lstart_ms("Fri Dec  5 10:00:05 2026", 0),
        lstart_ms("Fri Dec 5 10:00:05 2026", 0)
    );
    assert_eq!(lstart_ms("Thu Jan  1 01:00:00 1970", 3600), Some(0));
    assert_eq!(lstart_ms("garbage", 0), None);
}

#[test]
fn the_session_marks_are_read_from_the_environment_only() {
    let procs: Vec<Process> = (10..=16)
        .map(|pid| {
            proc(
                pid,
                if pid == 11 {
                    "node --test CLAUDE_PID=5"
                } else {
                    "node --test"
                },
                T1,
            )
        })
        .collect();
    let text = [
        format!(
            "   10 {T1}     node --test PATH=/bin CLAUDE_CODE_SESSION_ID=abc-1 CLAUDE_PID=42 X=1"
        ),
        format!("11 {T1} node --test CLAUDE_PID=5 PATH=/bin"),
        format!("12 {T1} node --test NOTE=see CLAUDE_PID=7 CLAUDE_PID=42"),
        format!("13 {T3} node --test CLAUDE_PID=42"),
        format!("14 {T1} node other CLAUDE_PID=42"),
        format!("15 {T1} node --test CLAUDE_CODE_SESSION_ID=xyz-2"),
        format!("16 {T1} node --test CLAUDE_PID=5 PATH=/bin"),
    ]
    .join("\n");
    let out = parse_owners(&text, &procs, 0);
    assert_eq!(
        out,
        vec![
            (
                10,
                SessionMarks {
                    pid: Some(42),
                    session: Some("abc-1".into())
                }
            ),
            (
                15,
                SessionMarks {
                    pid: None,
                    session: Some("xyz-2".into())
                }
            ),
            (
                16,
                SessionMarks {
                    pid: Some(5),
                    session: None
                }
            ),
        ]
    );
}

#[test]
fn the_questions_are_asked_in_the_node_order() {
    let names: Vec<&str> = QUESTIONS.iter().map(|s| s.name).collect();
    assert_eq!(
        names,
        [
            "owner readable",
            "owner alive",
            "changed lately",
            "in use",
            "unsaved work",
            "protected",
            "safe to touch",
            "busy",
            "idle",
            "rebuildable",
            "system flags",
            "remove"
        ]
    );
    assert_eq!(QUESTIONS[1].number, 2);
    assert_eq!(QUESTIONS[2].number, 7);
}

#[test]
fn the_pure_questions_keep_as_the_node_judge_does() {
    assert!(owner_readable(OwnerKind::Session, false).is_some());
    assert!(owner_readable(OwnerKind::Parent, false).is_some());
    assert!(owner_readable(OwnerKind::NoOwner, false).is_none());
    assert!(owner_readable(OwnerKind::Session, true).is_none());

    let f = Item::Folder(
        Folder {
            path: "/a/b/c".into(),
            ..Folder::default()
        },
        OwnerAnswer::Unknown,
        GitAnswer::Unknown,
    );
    assert!(protected(&f, None).is_some());
    assert_eq!(
        protected(&f, Some(&list("/a/b")[..])).unwrap(),
        "it is protected (/a/b)"
    );
    assert_eq!(protected(&f, Some(&list("/a/bx")[..])), None);
    assert_eq!(
        protected(&f, Some(&list("b")[..])),
        None,
        "a folder entry must be a path"
    );
    let p = Item::Process(
        Process {
            pid: 5,
            command: "tool --keep-me".into(),
            ..Process::default()
        },
        OwnerAnswer::Unknown,
    );
    assert!(protected(&p, Some(&list("--keep-me")[..])).is_some());

    assert_eq!(process_safe(1, Some(1), 1), Some("a system process"));
    assert_eq!(process_safe(9, None, 1), Some("its user cannot be read"));
    assert_eq!(
        process_safe(9, Some(2), 1),
        Some("a process of another user")
    );
    assert_eq!(process_safe(9, Some(1), 1), None);

    assert_eq!(
        rebuildable_keep(false, true, false, Kind::Folder).unwrap(),
        "it can be rebuilt, and space is not low"
    );
    assert_eq!(
        rebuildable_keep(false, true, false, Kind::Process).unwrap(),
        "it can be rebuilt, and memory is not hot"
    );
    assert!(rebuildable_keep(true, true, false, Kind::Folder).is_none());
    assert!(rebuildable_keep(false, true, true, Kind::Folder).is_none());
}

#[test]
fn the_folder_owner_is_one_no_over_any_yes_over_nothing() {
    use swarmjanitor::owners::{owner_of_folder_with, Answer, Item, OwnerError};
    use swarmjanitor::types::{Folder, OwnerAnswer};
    let folder = Folder {
        path: "/tmp/f".into(),
        ..Folder::default()
    };
    let mut yes = |_: &Item| Ok(Answer::yes());
    let mut no = |_: &Item| Ok(Answer::no("live"));
    let mut none = |_: &Item| Ok(Answer::NotMine);
    let mut bad = |_: &Item| Err(OwnerError::new("unreadable"));
    assert_eq!(
        owner_of_folder_with(&folder, None, None, &mut [("a", &mut yes), ("b", &mut no)]),
        OwnerAnswer::Mine { who: "b".into() }
    );
    assert_eq!(
        owner_of_folder_with(
            &folder,
            None,
            None,
            &mut [("a", &mut none), ("b", &mut yes)]
        ),
        OwnerAnswer::Over { who: "b".into() }
    );
    assert_eq!(
        owner_of_folder_with(&folder, None, None, &mut [("a", &mut none)]),
        OwnerAnswer::NotMine
    );
    assert_eq!(
        owner_of_folder_with(&folder, None, None, &mut [("a", &mut yes), ("b", &mut bad)]),
        OwnerAnswer::Unknown
    );
}

mod folder_owners {
    use swarmjanitor::owners::board::BoardOwner;
    use swarmjanitor::owners::{FolderOwners, OwnerError};
    use swarmjanitor::types::{Folder, OwnerAnswer};

    #[test]
    fn a_reader_that_could_not_be_built_keeps_the_folder() {
        let mut owners = FolderOwners {
            board: BoardOwner::new(&[]),
            desktop: Err(OwnerError::new("the app's records cannot be read")),
            headless: Err(OwnerError::new("the session files cannot be listed")),
            command: None,
        };
        let folder = Folder {
            path: "/tmp/x".into(),
            ..Folder::default()
        };
        assert_eq!(owners.owner_of(&folder, None, None), OwnerAnswer::Unknown);
    }
}

mod judge_folder_owners {
    use swarmjanitor::judge::{judge_folder, judge_with, Look};
    use swarmjanitor::owners::board::BoardOwner;
    use swarmjanitor::owners::{FolderOwners, OwnerError};
    use swarmjanitor::types::{Folder, GitAnswer, Item, OwnerAnswer};

    #[test]
    fn a_folder_whose_readers_fail_is_judged_as_unknown_owner() {
        let mut owners = FolderOwners {
            board: BoardOwner::new(&[]),
            desktop: Err(OwnerError::new("x")),
            headless: Err(OwnerError::new("y")),
            command: None,
        };
        let folder = Folder {
            path: "/tmp/x".into(),
            ..Folder::default()
        };
        let look = Look::default();
        let got = judge_folder(&folder, None, None, GitAnswer::Clean, &mut owners, &look);
        let want = judge_with(
            &Item::Folder(folder, OwnerAnswer::Unknown, GitAnswer::Clean),
            &look,
        );
        assert_eq!(got, want);
    }
}
