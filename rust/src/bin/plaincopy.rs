//! Measures the git starts of the plain-copy judge: `plaincopy <known repository> <copy folder> <passes>` asks the
//! judge about the copy `passes` times with git as the source, and prints the starts, the wall time and the CPU time of
//! each pass. Trial program: it reads only. Read the peak of the engine from outside with `/usr/bin/time -l` (Mac) or
//! `/usr/bin/time -v` (Linux), and the children's peak from the same line (it is the largest of all).

use std::time::Instant;
use swarmjanitor::cpu_ms;
use swarmjanitor::gitcli::GitCli;
use swarmjanitor::judge::Look;
use swarmjanitor::plaincopy::judge_plain_copy;
use swarmjanitor::types::OwnerAnswer;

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
    let git = GitCli::new(&repo);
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
