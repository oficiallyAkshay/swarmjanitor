//! The git of the plain-copy judge: the three answers `plaincopy::GitSource` asks, read by starting `git` in a known
//! repository. It is the second place the crate starts a program (`tests/no_harm.rs` allows `command.rs` and this file
//! only). Every call is a read: `rev-parse`, `log`, `remote`, `for-each-ref` and `rev-list`, in a folder anyone may
//! have written (`GIT_SAFE`, no pointer variable, no prompt). The judge asks git only when every cheaper question of a
//! copy has passed, so a turn that finds no copy starts none.

use crate::consts::{GIT_POINTERS, GIT_SAFE};
use crate::plaincopy::{commit_of_tree_line, Algo, GitSource};
use std::cell::Cell;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};

/// Git in one known repository; `starts` counts the programs started.
pub struct GitCli {
    repo: String,
    pub starts: Cell<u32>,
}

impl GitCli {
    pub fn new(repo: &str) -> GitCli {
        GitCli {
            repo: repo.to_string(),
            starts: Cell::new(0),
        }
    }

    fn cmd(&self, args: &[&str]) -> Command {
        self.starts.set(self.starts.get() + 1);
        let mut c = Command::new("git");
        c.args(GIT_SAFE).arg("-C").arg(&self.repo).args(args);
        for n in GIT_POINTERS {
            c.env_remove(n);
        }
        c.env("GIT_TERMINAL_PROMPT", "0")
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        c
    }

    fn text(&self, args: &[&str]) -> Option<String> {
        let o = self.cmd(args).output().ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
    }
}

impl GitSource for GitCli {
    fn algo(&self) -> Algo {
        match self.text(&["rev-parse", "--show-object-format"]).as_deref() {
            Some("sha256") => Algo::Sha256,
            _ => Algo::Sha1,
        }
    }

    fn commit_of_tree(&self, tree: &str) -> Result<Option<String>, String> {
        let mut child = self
            .cmd(&["log", "--remotes", "--format=%T %H"])
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        let out = child.stdout.take().ok_or("no output")?;
        let mut found = None;
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if let Some(c) = commit_of_tree_line(&line, tree) {
                found = Some(c);
                break;
            }
        }
        let read_all = found.is_none();
        // Dropping the pipe ends git with a broken pipe once the match is found.
        let status = child.wait().map_err(|e| e.to_string())?;
        if found.is_some() || (read_all && status.success()) {
            Ok(found)
        } else {
            Err("git log failed".into())
        }
    }

    fn remote_holds(&self, commit: &str) -> Option<bool> {
        let remotes = self.text(&["remote"])?;
        let mut shas = Vec::new();
        for r in remotes.lines().filter(|r| !r.is_empty()) {
            let url = self.text(&["remote", "get-url", r])?;
            let local = url.starts_with("file://") || !url.contains(':');
            if local && !std::path::Path::new(url.trim_start_matches("file://")).exists() {
                continue;
            }
            let refs = self.text(&[
                "for-each-ref",
                "--format=%(objectname)",
                &format!("refs/remotes/{r}/"),
            ])?;
            shas.extend(refs.lines().map(String::from));
        }
        let mut args = vec!["rev-list", "--count", "--max-count=1", commit, "--not"];
        args.extend(shas.iter().map(String::as_str));
        Some(self.text(&args)?.parse::<u32>().ok()? == 0)
    }
}
