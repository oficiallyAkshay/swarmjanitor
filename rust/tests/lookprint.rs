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
