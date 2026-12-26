//! The rule registry's data and the user's `rules.json` must give the rules part of the look print Node gives: the
//! expected prints were made by Node's `createRegistry` and `lookPrint` for the same file.

use swarmjanitor::json::parse;
use swarmjanitor::lookprint::look_print_rules;
use swarmjanitor::rules::{folder_entries, registry};

#[test]
fn the_registry_holds_the_thirty_one_rules_in_node_order() {
    let r = registry();
    assert_eq!(r.len(), 31);
    assert_eq!(r[0].name, "chrome-copies");
    let names: Vec<&str> = r.iter().map(|x| x.name.as_str()).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted);
    let (e, refused) = folder_entries(None);
    assert!(refused.is_empty());
    assert_eq!(e.len(), r.iter().filter(|x| x.folder).count());
    assert!(e.iter().all(|x| x.on));
}

#[test]
fn the_default_rules_print_equals_what_node_prints() {
    let (e, _) = folder_entries(None);
    assert_eq!(
        look_print_rules(true, true, &e, 12345, false),
        "jcIdzw5Iq4Pu"
    );
    assert_eq!(
        look_print_rules(true, true, &e, 12345, true),
        "aYT8UU_NWaXW"
    );
}

#[test]
fn a_users_switches_and_marks_equal_node_and_what_fits_nothing_is_named() {
    let user = parse(
        r#"{"idle-node-modules":{"on":false,"marks":{"idleDays":3,"nope":1}},"worktrees":{"on":"x","marks":{"repoRoots":"/a","idleDays":"7"}},"bogus":{},"protected":["Notes"],"temp-entries":{"marks":{"unlisted":false,"perPass":5}}}"#,
    )
    .unwrap();
    let (e, refused) = folder_entries(Some(&user));
    assert_eq!(
        look_print_rules(true, true, &e, 12345, false),
        "lKcN5ZSlAog4"
    );
    assert_eq!(
        refused,
        [
            "no rule named bogus",
            "idle-node-modules has no mark nope",
            "worktrees.on is not true or false",
            "worktrees.marks.idleDays is not a number"
        ]
    );
}
