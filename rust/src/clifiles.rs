//! The files the commands write: the metrics switch, a session-end notice and the lifting of the canary halt. They
//! are the same files the Node build writes (`metrics`, `metrics-id`, `ended/<pid>`, `halt`). Nothing here ends a
//! process or touches a folder outside the settings folder.

use std::path::Path;

/// Saves the metrics choice; off also deletes the install id.
pub fn set_metrics(dir: &Path, on: bool) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join("metrics"), if on { "on\n" } else { "off\n" });
    if !on {
        let _ = std::fs::remove_file(dir.join("metrics-id"));
    }
}

/// Leaves the notice that the session process `pid` is ending.
pub fn note_session_end(dir: &Path, pid: i64) {
    let notices = dir.join("ended");
    let _ = std::fs::create_dir_all(&notices);
    let _ = std::fs::write(notices.join(pid.to_string()), "");
}

/// Lifts the stop a lost canary put on removals; true when there was one.
pub fn resume(dir: &Path) -> bool {
    let halt = dir.join(crate::canary::HALT_FILE);
    let was = halt.exists();
    let _ = std::fs::remove_file(halt);
    was
}
