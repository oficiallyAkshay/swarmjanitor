//! A Mac with neither Rust nor Node can install and run the release binary: it links only system libraries, and it
//! runs alone from a folder of its own, with an empty environment and a path that holds only the system's programs.
//! The `mac` job of CI runs this with the rest of `cargo test`.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn bare_run(bin: &PathBuf, home: &PathBuf, args: &[&str]) -> (bool, String) {
    let out = Command::new(bin)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", home)
        .args(args)
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8(out.stdout).unwrap())
}

#[test]
fn the_binary_runs_alone_and_switches_the_engine_with_no_rust_and_no_node() {
    let root = std::env::temp_dir().join(format!("sj-bare-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let (folder, home) = (root.join("bin"), root.join("home"));
    fs::create_dir_all(&folder).unwrap();
    fs::create_dir_all(&home).unwrap();
    // The binary alone, copied to a folder that holds nothing else.
    let bin = folder.join("swarmjanitor-rs");
    fs::copy(env!("CARGO_BIN_EXE_swarmjanitor-rs"), &bin).unwrap();
    #[cfg(target_os = "macos")]
    {
        let linked = Command::new("/usr/bin/otool")
            .arg("-L")
            .arg(&bin)
            .output()
            .unwrap();
        let text = String::from_utf8(linked.stdout).unwrap();
        for line in text.lines().skip(1) {
            let lib = line.trim();
            assert!(
                lib.starts_with("/usr/lib/") || lib.starts_with("/System/Library/"),
                "a library outside the system: {lib}"
            );
        }
    }
    // Neither program is on the path the binary gets.
    for program in ["node", "cargo", "rustc"] {
        assert!(
            !["/usr/bin", "/bin"]
                .iter()
                .any(|d| std::path::Path::new(d).join(program).exists()),
            "{program} is on the bare path"
        );
    }
    let (ok, out) = bare_run(&bin, &home, &["--version"]);
    assert!(ok && out.starts_with("swarmjanitor "), "{out}");
    assert_eq!(bare_run(&bin, &home, &["engine"]), (true, "node\n".into()));
    assert_eq!(
        bare_run(&bin, &home, &["engine", "rust"]),
        (true, "rust\n".into())
    );
    let settings = fs::read_to_string(home.join(".swarmjanitor/settings.json")).unwrap();
    assert!(settings.contains("\"engine\":\"rust\""), "{settings}");
    let dir = home.join(".swarmjanitor");
    let (ok, out) = bare_run(
        &bin,
        &home,
        &["--dir", dir.to_str().unwrap(), "--turns", "2"],
    );
    assert!(ok && out.contains("\"event\":\"stop\""), "{out}");
    assert_eq!(bare_run(&bin, &home, &["engine", "node"]).1, "node\n");
    fs::remove_dir_all(&root).unwrap();
}
