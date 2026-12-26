//! The registry read gives the same rules print as `src/rules.mjs` and `daemon.mjs` for the same rule files and the
//! same `rules.json`. `fixtures/registry.json` was written by Node from the live registry of `src/rules/`: the
//! manifest (30 rules), a user file, Node's print with and without it, and the faults Node named.

use swarmjanitor::json::parse;
use swarmjanitor::lookprint::look_print;
use swarmjanitor::registry::Registry;

fn fixture() -> swarmjanitor::json::Json {
    parse(include_str!("fixtures/registry.json")).expect("fixture parses")
}

#[test]
fn the_print_of_the_defaults_equals_what_node_prints() {
    let f = fixture();
    let reg = Registry::read(&f.get("manifest").unwrap().render(), None);
    assert_eq!(reg.rules.len(), 30);
    assert!(reg.refused.is_empty());
    assert_eq!(
        reg.rules_print(),
        f.get("printDefault").unwrap().as_str().unwrap()
    );
}

#[test]
fn the_user_file_changes_the_print_and_names_the_same_faults_as_node() {
    let f = fixture();
    let reg = Registry::read(
        &f.get("manifest").unwrap().render(),
        Some(&f.get("user").unwrap().render()),
    );
    assert_eq!(
        reg.rules_print(),
        f.get("printUser").unwrap().as_str().unwrap()
    );
    let Some(swarmjanitor::json::Json::Arr(list)) = f.get("refused") else {
        panic!("refused is a list")
    };
    let node: Vec<&str> = list.iter().map(|j| j.as_str().unwrap()).collect();
    assert_eq!(reg.refused, node);
    assert_ne!(
        look_print(true, true, Some(&reg.rules_print()), false),
        look_print(
            true,
            true,
            Some(f.get("printDefault").unwrap().as_str().unwrap()),
            false
        )
    );
}

#[test]
fn a_file_that_is_not_json_leaves_the_defaults_and_is_named() {
    let f = fixture();
    let reg = Registry::read(&f.get("manifest").unwrap().render(), Some("{oops"));
    assert_eq!(
        reg.rules_print(),
        f.get("printDefault").unwrap().as_str().unwrap()
    );
    assert_eq!(reg.refused.len(), 1);
}
