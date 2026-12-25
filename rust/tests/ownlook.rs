//! The loop's own look prints what Node's `lookPrint` prints for the same registry. The expected values were printed
//! by Node itself (`lookPrint({owners, procs}, [rulesPrint, bootMinute], low)`).

use swarmjanitor::json::Json;
use swarmjanitor::ownlook::{boot_minute, OwnLook, Registry, RuleEntry};

fn registry() -> Registry {
    Registry {
        rules: vec![
            RuleEntry {
                name: "temp-entries".into(),
                on: true,
                owner: Some("parent".into()),
                judge: None,
                marks: None,
            },
            RuleEntry {
                name: "worktrees".into(),
                on: false,
                owner: None,
                judge: Some("git".into()),
                marks: Some(Json::Arr(vec![Json::Str("a\"b".into()), Json::Num(1.0)])),
            },
        ],
    }
}

fn look(owners: bool, procs: bool) -> OwnLook {
    OwnLook {
        registry: registry(),
        owners: owners.then(Vec::new),
        procs: procs.then(Vec::new),
        // 12345 tens of minutes after the epoch.
        boot_ms: 12_345 * 600_000,
        low_space: false,
    }
}

#[test]
fn the_registry_prints_as_node_stringifies_it() {
    assert_eq!(
        registry().print_json(),
        r#"[["temp-entries",true,"parent",null,null],["worktrees",false,null,"git",["a\"b",1]]]"#
    );
}

#[test]
fn the_own_look_print_equals_what_node_prints() {
    assert_eq!(look(true, true).print(false), "NUy0TDuoz5Rg");
    assert_eq!(look(true, true).print(true), "F1-KJ45fK-C8");
    // Owners unreadable: another print, so no look keep of a walk that read them answers.
    assert_eq!(look(false, true).print(false), "W5m3i1NXZ0-R");
}

#[test]
fn the_boot_minute_rounds_as_javascript_does() {
    assert_eq!(boot_minute(1_798_199_304_719), 2_996_999);
    assert_eq!(boot_minute(1_500_000), 3); // 2.5 rounds up
}

#[test]
fn a_rule_the_registry_does_not_hold_asks_as_no_rule() {
    let l = look(true, true);
    let for_rule = |p: &str| {
        Some(
            if p.contains("tmp") {
                "temp-entries"
            } else {
                "gone"
            }
            .to_string(),
        )
    };
    assert_eq!(
        l.rule_of("/tmp/x", &for_rule).as_deref(),
        Some("temp-entries")
    );
    assert_eq!(l.rule_of("/w/y", &for_rule), None);
}

#[test]
fn the_process_list_gives_the_boot_time_from_process_one() {
    use swarmjanitor::ownlook::read_processes;
    use swarmjanitor::types::Process;
    let p = |pid, started_ms| Process {
        pid,
        started_ms,
        command: format!("c{pid}"),
        ..Default::default()
    };
    let (list, boot) = read_processes(|| Some(vec![p(7, 90), p(1, 40)]));
    assert_eq!((list.map(|l| l.len()), boot), (Some(2), 40));
    assert_eq!(read_processes(|| None), (None, 0));
}

#[test]
fn a_folder_directly_in_a_root_is_asked_by_the_no_rule_folder_rule() {
    use swarmjanitor::ownlook::rule_of_root_folder;
    let roots = vec!["/w".to_string()];
    assert_eq!(
        rule_of_root_folder("/w/app", &roots).as_deref(),
        Some("no-rule-folder")
    );
    assert_eq!(rule_of_root_folder("/w/a/b", &roots), None);
    assert_eq!(rule_of_root_folder("/x/app", &roots), None);
}
