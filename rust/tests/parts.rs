//! The parts without a body know nothing; the judge with no look taken keeps every item (its rules: `judge_port.rs`).

use swarmjanitor::judge::{judge, kind_of};
use swarmjanitor::owners;
use swarmjanitor::types::*;

fn process() -> Process {
    Process {
        pid: 1,
        command: "tool".into(),
        ..Process::default()
    }
}

fn folder() -> Folder {
    Folder {
        path: "/tmp/x".into(),
        ..Folder::default()
    }
}

#[test]
fn the_owner_part_without_a_body_knows_nothing() {
    assert_eq!(owners::owner_of_process(&process()), OwnerAnswer::Unknown);
    assert_eq!(owners::owner_of_folder(&folder()), OwnerAnswer::Unknown);
    assert_eq!(owners::git_of_folder(&folder()), GitAnswer::Unknown);
}

#[test]
fn the_judge_with_no_look_keeps_every_item_whatever_the_other_parts_say() {
    let owners = [
        OwnerAnswer::Unknown,
        OwnerAnswer::NotMine,
        OwnerAnswer::Mine {
            who: "a session".into(),
        },
    ];
    let gits = [
        GitAnswer::Clean,
        GitAnswer::Dirty,
        GitAnswer::Unpushed,
        GitAnswer::NotARepo,
        GitAnswer::Unknown,
    ];
    let mut items = Vec::new();
    for o in &owners {
        items.push(Item::Process(process(), o.clone()));
        for g in gits {
            items.push(Item::Folder(folder(), o.clone(), g));
        }
    }
    for item in &items {
        let v = judge(item);
        assert!(v.is_keep(), "{item:?} gave {v:?}");
    }
    assert_eq!(kind_of(&items[0]), Kind::Process);
    assert_eq!(kind_of(&items[1]), Kind::Folder);
}

#[test]
fn owner_readers_pass_less_often_by_the_measured_miss() {
    // The four readers together stay under the bar of 0.03 ms each second: the desktop and board passes were widened
    // after the four were measured together on a Mac (the numbers are on the pull request, not here).
    use swarmjanitor::consts::*;
    let measured = OWNER_PASS_MEASURED_S;
    assert_eq!(DESKTOP_PASS_EVERY_S, 9 * measured);
    assert_eq!(HEADLESS_PASS_EVERY_S, 36 * measured);
    assert_eq!(TRANSCRIPTS_PASS_EVERY_S, 3 * measured);
    assert_eq!(BOARD_PASS_EVERY_S, 6 * measured);
    // The real board file costs 14 to 21 ms a pass on a Mac: at 12 minutes that is at most 0.029 ms each second.
    assert!(21.0 / (BOARD_PASS_EVERY_S as f64) < 0.03);
}
