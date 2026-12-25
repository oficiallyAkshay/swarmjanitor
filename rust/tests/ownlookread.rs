//! The loop's own look reads what Node reads. The expected texts were printed by Node itself: `rulesPrint` of
//! `src/daemon.mjs` over the shipped rules (`fixtures/rules-print.json`), and `lookPrint` of `src/slow.mjs`.

use swarmjanitor::ownlook::OwnLook;
use swarmjanitor::ownlookread::{is_low, read_owners, registry, OwnerPaths};
use swarmjanitor::sys::parse_statfs;
use swarmjanitor::types::ProcRef;

#[test]
fn the_shipped_registry_prints_as_node_prints_it() {
    let want = include_str!("fixtures/rules-print.json");
    assert_eq!(registry(None).print_json(), want);
}

#[test]
fn the_look_print_over_the_shipped_registry_equals_nodes() {
    let look = OwnLook {
        registry: registry(None),
        owners: Some(Vec::new()),
        procs: Some(Vec::new()),
        boot_ms: 12_345 * 600_000,
        low_space: false,
    };
    assert_eq!(look.print(false), "jcIdzw5Iq4Pu");
}

#[test]
fn the_users_rules_file_sets_a_switch_and_a_mark_of_its_type_and_nothing_else() {
    // Node: worktrees off, idleDays 3; `nope` is no mark, `worktreesAnywhere` is a string for a boolean, a rule given
    // as a number and a rule that does not exist are left out.
    let user = r#"{"worktrees":{"on":false,"marks":{"idleDays":3,"nope":1,"worktreesAnywhere":"x"}},"temp-entries":5,"ghost":{}}"#;
    let reg = registry(Some(user));
    assert_eq!(reg.rules.len(), 17);
    assert_eq!(
        reg.find("worktrees")
            .unwrap()
            .marks
            .as_ref()
            .unwrap()
            .render(),
        r#"{"idleDays":3,"worktreesAnywhere":true,"repoRoots":""}"#
    );
    assert!(!reg.find("worktrees").unwrap().on);
    assert!(reg.find("temp-entries").unwrap().on);
    assert!(reg.find("ghost").is_none());
}

#[test]
fn a_rules_file_that_is_no_object_changes_nothing() {
    assert_eq!(registry(Some("[1]")), registry(None));
    assert_eq!(registry(Some("{")), registry(None));
}

#[test]
fn space_is_low_under_twenty_percent_and_unknown_space_is_not_low() {
    assert!(is_low(Some(19.9)));
    assert!(!is_low(Some(20.0)));
    assert!(!is_low(None));
}

#[test]
fn free_percent_is_read_from_a_statfs_head() {
    // f_bsize 4096, f_iosize 1048576, f_blocks 1000, f_bfree 300, f_bavail 255.
    let mut head = Vec::new();
    head.extend_from_slice(&4096u32.to_ne_bytes());
    head.extend_from_slice(&1_048_576i32.to_ne_bytes());
    for n in [1000u64, 300, 255] {
        head.extend_from_slice(&n.to_ne_bytes());
    }
    assert_eq!(parse_statfs(&head), Some(25.5));
    assert_eq!(parse_statfs(&head[..20]), None);
    assert_eq!(parse_statfs(&[0u8; 32]), None);
}

fn write(path: &std::path::Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn the_owner_list_is_read_when_the_records_are_there_and_kept_unread_when_they_are_not() {
    let home = std::env::temp_dir().join(format!("sj-lookread-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let h = home.to_str().unwrap();
    let settings = home.join("settings");
    let paths = OwnerPaths::under(h, settings.to_str().unwrap());
    let procs = vec![ProcRef::default()];
    // No records at all: the readers have nothing to read, which is a whole (empty) list.
    assert_eq!(
        read_owners(&paths, Some(&procs)),
        Some(vec!["desktop".to_string(), "headless".to_string()])
    );
    // No process list: unread.
    assert_eq!(read_owners(&paths, None), None);
    // A board whose records file cannot be read leaves the list unread, so every item that asks its session is kept.
    write(
        &settings.join("settings.json"),
        r#"{"boards":[{"db":"/a","worktrees":"/b"}]}"#,
    );
    assert_eq!(read_owners(&paths, Some(&procs)), None);
    write(&settings.join("settings.json"), r#"{"boards":[]}"#);
    assert!(read_owners(&paths, Some(&procs)).is_some());
    // An owner command is named, not run, for the list; a board that is not two absolute paths is dropped, as in Node.
    write(
        &settings.join("settings.json"),
        r#"{"boards":[{"db":"a","worktrees":"b"}],"ownerCommands":[["/bin/true"],["relative"]]}"#,
    );
    assert_eq!(
        read_owners(&paths, Some(&procs)),
        Some(vec![
            "desktop".to_string(),
            "headless".to_string(),
            "command 1".to_string()
        ])
    );
    // A session file that cannot be read as JSON makes the list unread.
    write(&home.join(".claude/sessions/bad.json"), "{");
    assert_eq!(read_owners(&paths, Some(&procs)), None);
    let _ = std::fs::remove_dir_all(&home);
}
