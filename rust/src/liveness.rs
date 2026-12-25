//! Port of `src/worktree-liveness.mjs` and the lsof parse of `src/platform/darwin.mjs`: is any live process standing
//! inside a folder? Fails closed: an unknown list answers `None`, and the caller treats `None` as "in use".

use std::path::Path;

/// `p` is `root` or inside it (`within` in `src/platform/index.mjs`).
pub fn within(p: &str, root: &str) -> bool {
    p == root || (p.len() > root.len() && p.starts_with(root) && p.as_bytes()[root.len()] == b'/')
}

/// `\xNN` runs in an lsof path, read back as UTF-8 bytes.
fn unescape(path: &str) -> String {
    let b = path.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |k: usize| -> Option<u8> {
            let h = b.get(k..k + 2)?;
            u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()
        };
        if b[i] == b'\\' && b.get(i + 1).is_some_and(|c| *c == b'x' || *c == b'X') {
            if let Some(v) = hex(i + 2) {
                out.push(v);
                i += 4;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The paths in `lsof -F n` output. An escaped path is listed both as printed and as read back.
pub fn parse_lsof_cwds(stdout: &str) -> Vec<String> {
    let mut out = Vec::new();
    for l in stdout.split('\n') {
        if !l.starts_with('n') || l.len() < 2 {
            continue;
        }
        let printed = &l[1..];
        let read = unescape(printed);
        if read == printed {
            out.push(printed.to_string());
        } else {
            out.push(printed.to_string());
            out.push(read);
        }
    }
    out
}

/// `Some(true)` when any cwd is `dir` or inside it, `Some(false)` when none is, `None` when the list is unknown or a
/// process that could not be read may be inside. The path as given and its resolved form are both compared.
pub fn dir_has_live_cwd(
    cwds: Option<&[String]>,
    dir: &str,
    unreadable_may_be_in: bool,
) -> Option<bool> {
    let cwds = cwds?;
    if unreadable_may_be_in {
        return None;
    }
    let trim = |s: &str| s.trim_end_matches('/').to_string();
    let mut roots = vec![trim(dir)];
    if let Ok(real) = Path::new(dir).canonicalize() {
        let r = trim(&real.to_string_lossy());
        if !roots.contains(&r) {
            roots.push(r);
        }
    }
    Some(cwds.iter().any(|c| roots.iter().any(|r| within(c, r))))
}
