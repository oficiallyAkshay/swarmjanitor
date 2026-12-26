//! Measures the git starts of the plain-copy judge: `plaincopy <known repository> <copy folder> <passes>` asks the
//! judge about the copy `passes` times with git as the source, and prints the starts, the wall time and the CPU time of
//! each pass. Trial program: it reads only. Read the peak of the engine from outside with `/usr/bin/time -l` (Mac) or
//! `/usr/bin/time -v` (Linux), and the children's peak from the same line (it is the largest of all).

use std::cell::Cell;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Instant;
use swarmjanitor::consts::{GIT_POINTERS, GIT_SAFE};
use swarmjanitor::cpu_ms;
use swarmjanitor::judge::Look;
use swarmjanitor::plaincopy::{commit_of_tree_line, judge_plain_copy, Algo, GitSource};
use swarmjanitor::types::OwnerAnswer;

struct Git {
    repo: String,
    starts: Cell<u32>,
}

impl Git {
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

impl GitSource for Git {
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

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (repo, copy) = (
        a.get(1).cloned().unwrap_or_default(),
        a.get(2).cloned().unwrap_or_default(),
    );
    let passes: usize = a.get(3).and_then(|p| p.parse().ok()).unwrap_or(1);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let look = Look {
        read: true,
        now_ms: now + 30 * 24 * 60 * 60_000, // the trial looks 30 days on, so the copy is idle
        idle_days: 7,
        owners_readable: true,
        cwds: Some(vec![]),
        open_paths: Some(vec![]),
        procs: Some(vec![]),
        ..Look::default()
    };
    let git = Git {
        repo,
        starts: Cell::new(0),
    };
    for i in 0..passes {
        let (t, c0, s0) = (Instant::now(), cpu_ms(), git.starts.get());
        let ans = judge_plain_copy(
            &copy,
            &OwnerAnswer::Over {
                who: "trial".into(),
            },
            &look,
            &git,
        );
        println!(
            "pass {i}: {} git starts, {} ms wall, {} ms cpu of this program, {:?}",
            git.starts.get() - s0,
            t.elapsed().as_millis(),
            cpu_ms() - c0,
            ans.verdict
        );
    }
}
