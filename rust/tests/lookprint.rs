//! The look print must equal Node's `lookPrint` (`src/slow.mjs`). The expected values were printed by Node itself for
//! the same inputs, so a look keep written by one engine is reused by the other.

use swarmjanitor::lookprint::{look_print, sha256};

#[test]
fn the_look_print_equals_what_node_prints() {
    assert_eq!(
        look_print(true, true, Some("[\"a\",1]"), false),
        "JVULe-9-Ykgt"
    );
    assert_eq!(look_print(true, false, None, false), "TQ8Y3iEzEYJJ");
    assert_eq!(
        look_print(true, true, Some("[\"a\",1]"), true),
        "pL6_ROZiyTCK"
    );
    assert_eq!(look_print(false, false, None, false), "qv2hQON9SAI8");
}

#[test]
fn sha256_matches_the_standard_vectors() {
    let hex = |d: &[u8]| {
        sha256(d)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    };
    assert_eq!(
        hex(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hex(b"abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn the_rules_print_and_boot_minute_equal_what_node_prints() {
    use swarmjanitor::json::parse;
    use swarmjanitor::lookprint::{boot_minute, look_print_rules, RuleEntry};
    let marks = parse("{\"k\":[1,\"b\"]}").unwrap();
    let rules = [
        RuleEntry {
            name: "worktrees".into(),
            on: true,
            owner: Some("session".into()),
            judge: Some("a".into()),
            marks: None,
        },
        RuleEntry {
            name: "x".into(),
            on: false,
            owner: None,
            judge: None,
            marks: Some(marks),
        },
    ];
    // Node: lookPrint({owners:[],procs:[]}, [rulesPrint, 28888000], low)
    assert_eq!(
        look_print_rules(true, true, &rules, 28_888_000, false),
        "fcHw9vc5Y_IC"
    );
    assert_eq!(
        look_print_rules(true, true, &rules, 28_888_000, true),
        "qP-wHJiUOefv"
    );
    // Date.now() - uptime*1000, in ten-minute units, rounded as Math.round does
    assert_eq!(boot_minute(1_798_000_000_000, 86_400.0), 2_996_523);
}
