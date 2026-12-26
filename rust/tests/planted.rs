//! The planted leftovers, on the Rust judge: a real process that is finished (its parent is gone) and a real process
//! that is live (its parent, this test, runs), planted as `test/_lib/plant.mjs` plants them for the Node engine. The
//! process list is read with `ps` here, in the test only; the engine itself never starts `ps`. The finished one is
//! judged for removal, each live one is kept. Nothing is ended by the judge: the test ends what it planted.

use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use swarmjanitor::rulejudge::{judge_process, not_ported, rules, Look};
use swarmjanitor::shapes::{find, FindCtx, PORTED};
use swarmjanitor::types::{Process, Verdict};

const FINISHED: &str = "node --test planted-finished.test.mjs";
const LIVE: &str = "node --test planted-kept.test.mjs";

fn list() -> Vec<Process> {
    let out = Command::new("ps")
        .args(["-axo", "pid=,ppid=,uid=,args="])
        .output()
        .expect("ps runs in the test");
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (pid, ppid, uid) = (it.next()?, it.next()?, it.next()?);
            Some(Process {
                pid: pid.parse().ok()?,
                ppid: ppid.parse().ok()?,
                uid: uid.parse().ok()?,
                started_ms: 0,
                command: it.collect::<Vec<_>>().join(" "),
                ..Process::default()
            })
        })
        .collect()
}

fn orphan(argv0: &str) -> i32 {
    let out = Command::new("/bin/bash")
        .args([
            "-c",
            "exec -a \"$1\" sleep 600 </dev/null >/dev/null 2>&1 & echo $!",
            "_",
            argv0,
        ])
        .output()
        .expect("bash runs");
    String::from_utf8_lossy(&out.stdout).trim().parse().unwrap()
}

fn owned(argv0: &str) -> Child {
    Command::new("sleep")
        .arg0(argv0)
        .arg("600")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .expect("sleep runs")
}

fn end(pid: i32) {
    let _ = Command::new("kill").arg(pid.to_string()).status();
}

#[test]
fn the_planted_finished_test_run_goes_and_the_live_one_is_kept() {
    let finished = orphan(FINISHED);
    let mut live = owned(LIVE);
    std::thread::sleep(Duration::from_millis(300));
    let procs: Vec<Process> = list()
        .into_iter()
        .map(|mut p| {
            p.started_ms = -3_600_000; // started an hour before `now_ms`, past every grace
            p
        })
        .collect();
    let me = procs
        .iter()
        .find(|p| p.pid == live.id() as i32)
        .unwrap()
        .uid;
    let look = Look {
        procs: Some(procs.clone()),
        sessions_readable: true,
        user_id: Some(me),
        now_ms: 0,
        home: "/Users/test".into(),
        ..Look::default()
    };
    let found = find("orphan-test-run", &procs, &FindCtx::default());
    let got = |pid: i32| {
        let p = found.iter().find(|p| p.pid == pid).cloned();
        p.map(|p| judge_process("orphan-test-run", &p, &look))
    };
    let verdict_finished = got(finished);
    let verdict_live = got(live.id() as i32);
    // What the test planted, ended before any assert can leave it running.
    end(finished);
    let _ = live.kill();
    let _ = live.wait();
    assert!(
        matches!(verdict_finished, Some(Verdict::Remove(_))),
        "the finished test run is judged for removal: {verdict_finished:?}"
    );
    // The live one is a child of this test, whose parent runs: kept, or not even found.
    assert!(
        verdict_live.as_ref().is_none_or(Verdict::is_keep),
        "the live test run is kept: {verdict_live:?}"
    );
}

#[test]
fn every_rule_is_judged_by_a_ported_pair_or_named_as_not_ported_and_kept() {
    let ported = rules().iter().filter(|r| PORTED.contains(&r.name.as_str()));
    assert_eq!(ported.count(), PORTED.len());
    assert_eq!(
        not_ported().len() + PORTED.len() + swarmjanitor::foldrules::FOLDER_PORTED.len(),
        rules().len()
    );
}

#[test]
fn the_planted_finished_dev_cache_goes_and_the_one_a_process_holds_open_is_kept() {
    use swarmjanitor::foldrules::{find_dev_caches, judge_dev_cache};
    let root = std::env::temp_dir().join(format!("sj-planted-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (done, live) = (root.join("done"), root.join("live"));
    for d in [&done, &live] {
        std::fs::create_dir_all(d).unwrap();
        std::fs::write(d.join("f"), vec![b'x'; 1_500_000]).unwrap();
    }
    let uid = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&root).unwrap());
    let look = swarmjanitor::judge::Look {
        read: true,
        user_id: uid,
        cwds: Some(Vec::new()),
        open_paths: Some(vec![live.join("f").to_string_lossy().to_string()]),
        procs: Some(Vec::new()),
        low_space: true,
        ..Default::default()
    };
    let dirs = vec![
        done.to_string_lossy().to_string(),
        live.to_string_lossy().to_string(),
    ];
    let found = find_dev_caches(&dirs, None, None, uid);
    let verdicts: Vec<_> = found.iter().map(|c| judge_dev_cache(c, &look)).collect();
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        matches!(verdicts[0], Verdict::Remove(_)),
        "{:?}",
        verdicts[0]
    );
    assert!(verdicts[1].is_keep(), "{:?}", verdicts[1]);
}
