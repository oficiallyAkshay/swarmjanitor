//! Short, safe names for processes (`src/names.mjs`): the program, never the full command line.

use std::path::Path;

/// The program and its arguments from a command. An absolute path with a space in it ("Application Support") is
/// read as the shortest space-separated prefix that exists.
pub fn split_exe(command: &str, exists: &dyn Fn(&str) -> bool) -> Vec<String> {
    let cmd = command.trim();
    let words = |s: &str| s.split_whitespace().map(str::to_string).collect::<Vec<_>>();
    if !cmd.starts_with('/') {
        return words(cmd);
    }
    for (i, _) in cmd.match_indices(' ') {
        if exists(&cmd[..i]) {
            let mut out = vec![cmd[..i].to_string()];
            out.extend(words(cmd[i + 1..].trim()));
            return out;
        }
    }
    words(cmd)
}

fn base(p: &str) -> &str {
    Path::new(p)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
}

/// `label` of `src/names.mjs`: the program's name, with the script's name for `node`, `python`, `bash` and the like.
pub fn label(command: &str, exists: &dyn Fn(&str) -> bool) -> String {
    let t = split_exe(command, exists);
    let head = base(t.first().map_or("", String::as_str));
    let host = matches!(head, "node" | "bash" | "sh" | "zsh" | "bun" | "deno")
        || head
            .strip_prefix("python")
            .is_some_and(|r| r.chars().all(|c| c.is_ascii_digit()));
    match t.get(1) {
        Some(a) if host && !a.starts_with('-') => format!("{head} {}", base(a)),
        _ => head.to_string(),
    }
}

/// `label` with the real file system.
pub fn label_here(command: &str) -> String {
    label(command, &|p| Path::new(p).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> bool {
        false
    }

    #[test]
    fn a_label_is_the_program_and_for_a_script_host_the_script() {
        assert_eq!(
            label("/usr/bin/node /x/run.mjs --a b", &none),
            "node run.mjs"
        );
        assert_eq!(label("/usr/bin/python3.12 -m pytest", &none), "python3.12");
        assert_eq!(label("python3 tool.py", &none), "python3 tool.py");
        assert_eq!(label("/bin/zsh", &none), "zsh");
        assert_eq!(label("/Applications/Claude.app/x/claude", &none), "claude");
        assert_eq!(label("", &none), "");
    }

    #[test]
    fn a_path_with_a_space_is_cut_where_the_program_exists() {
        let exists = |p: &str| p == "/opt/u/App Support/x/claude";
        assert_eq!(
            split_exe("/opt/u/App Support/x/claude --go", &exists),
            ["/opt/u/App Support/x/claude", "--go"]
        );
        assert_eq!(
            label("/a b/node run.mjs", &|p| p == "/a b/node"),
            "node run.mjs"
        );
    }
}
