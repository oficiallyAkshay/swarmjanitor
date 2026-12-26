//! The recorded folder cases of `test/cases/folders-*.json` for the folder rules ported in `foldrules.rs`: each case
//! plants its tree under a made-up root and must give the verdict, act and reason of Node. A state that cannot be read
//! (no look, no open files, no process list) keeps the folder.

use std::fs;
use std::path::PathBuf;

use swarmjanitor::foldrules::{
    find_chrome_copies, find_closed_ticket_folders, find_dev_caches, find_finished_board_runs,
    find_module_caches, find_playwright_builds, find_test_folders, find_uv_entries, find_vm_images,
    judge_chrome_copy, judge_closed_ticket_folder, judge_dev_cache, judge_finished_board_run,
    judge_module_cache, judge_playwright_build, judge_test_folder, judge_uv_entry, judge_vm_image,
    FOLDER_PORTED,
};
use swarmjanitor::jsonv::{self, Value};
use swarmjanitor::judge::Look;
use swarmjanitor::owners::board::{Board, BoardOwner};
use swarmjanitor::owners::{Answer, Item};
use swarmjanitor::rulejudge::rule;
use swarmjanitor::types::Verdict;
use swarmjanitor::types::{GitAnswer, OwnerAnswer};

const REPO_RULES: [&str; 8] = [
    "temp-entries",
    "private-tmp-folders",
    "listed-run-folders",
    "idle-node-modules",
    "rebuildable-folders",
    "session-scratch",
    "worktrees",
    "plain-copies",
];

fn cases() -> Vec<Value> {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../test/cases");
    let mut files: Vec<_> = fs::read_dir(dir)
        .expect("test/cases")
        .map(|e| e.expect("entry").path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    files
        .iter()
        .flat_map(|f| {
            jsonv::parse(&fs::read_to_string(f).expect("read"))
                .expect("valid json")
                .arr()
                .to_vec()
        })
        .collect()
}

fn root(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sj-fold-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    fs::canonicalize(&d).unwrap()
}

/// The clock of the cases: a fixed day, so every `ageDays` is relative to it.
const NOW_MS: i64 = 1_800_000_000_000;
const DAY_MS: i64 = 86_400_000;

fn plant(root: &std::path::Path, tree: &[Value], now_ms: i64) {
    let rs = root.to_string_lossy().to_string();
    for e in tree {
        let p = root.join(e.get("path").and_then(Value::str).unwrap());
        match e.get("type").and_then(Value::str) {
            Some("file") => {
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                let n = e.get("bytes").and_then(Value::num).unwrap_or(1.0) as usize;
                match e.get("content").and_then(Value::str) {
                    Some(c) => fs::write(&p, fill(c, &rs)).unwrap(),
                    None => fs::write(&p, vec![b'x'; n]).unwrap(),
                }
            }
            Some("link") => {
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                let to = fill(e.get("to").and_then(Value::str).unwrap(), &rs);
                std::os::unix::fs::symlink(to, &p).unwrap();
            }
            _ => fs::create_dir_all(&p).unwrap(),
        }
    }
    // Ages last, deepest first, so planting a child does not move its folder's time.
    for e in tree.iter().rev() {
        if e.get("type").and_then(Value::str) == Some("link") {
            continue;
        }
        let days = e.get("ageDays").and_then(Value::num).unwrap_or(60.0);
        let at = std::time::UNIX_EPOCH
            + std::time::Duration::from_millis((now_ms - (days * DAY_MS as f64) as i64) as u64);
        let p = root.join(e.get("path").and_then(Value::str).unwrap());
        fs::File::open(&p).unwrap().set_modified(at).unwrap();
    }
}

fn fill(s: &str, root: &str) -> String {
    s.replace("$ROOT", root)
}

fn strings(v: Option<&Value>, root: &str) -> Vec<String> {
    v.map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|x| x.str().map(|s| fill(s, root)))
        .collect()
}

fn uid() -> u32 {
    fs::metadata(".")
        .map(|m| std::os::unix::fs::MetadataExt::uid(&m))
        .unwrap()
}

fn case_procs(c: &Value, root: &std::path::Path) -> Vec<swarmjanitor::types::ProcRef> {
    let rs = root.to_string_lossy().to_string();
    let alive = c
        .get("alive")
        .map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .map(|n| swarmjanitor::types::ProcRef {
            pid: n.num().unwrap() as i32,
            ppid: 1,
            uid: uid(),
            command: "sleep".into(),
            started_ms: 0,
        });
    c.get("processes")
        .map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .map(|p| swarmjanitor::types::ProcRef {
            pid: p.get("pid").and_then(Value::num).unwrap() as i32,
            ppid: 1,
            uid: uid(),
            command: fill(p.get("command").and_then(Value::str).unwrap(), &rs),
            started_ms: 0,
        })
        .chain(alive)
        .collect()
}

fn look(c: &Value, root: &std::path::Path) -> Look {
    let open = c
        .get("openFiles")
        .map(Value::arr)
        .unwrap_or(&[])
        .iter()
        .filter_map(|x| x.str().map(|s| root.join(s).to_string_lossy().to_string()))
        .collect();
    Look {
        read: true,
        now_ms: NOW_MS,
        user_id: uid(),
        owners_readable: true,
        cwds: Some(Vec::new()),
        open_paths: Some(open),
        procs: Some(case_procs(c, root)),
        low_space: c.get("lowSpace").and_then(Value::bool).unwrap_or(true),
        ..Look::default()
    }
}

#[test]
fn the_ported_folder_cases_give_the_verdict_and_reason_of_node() {
    let mut ran = 0;
    for c in cases().iter().filter(|c| c.get("tree").is_some()) {
        let name = c.get("rule").and_then(Value::str).unwrap();
        // The five repository rules need real git repositories to plant (`repo_folders.rs` holds their cases); the three temp rules have `temp_rules.rs`.
        if !FOLDER_PORTED.contains(&name) || REPO_RULES.contains(&name) {
            continue;
        }
        let id = c.get("id").and_then(Value::str).unwrap();
        let r = root(&format!("c{ran}"));
        let rs = r.to_string_lossy().to_string();
        plant(&r, c.get("tree").unwrap().arr(), NOW_MS);
        let l = look(c, &r);
        let ctx = c.get("ctx");
        let found: Vec<(String, Verdict)> = if name == "dev-caches" {
            let dirs = strings(ctx.and_then(|x| x.get("devCacheDirs")), &rs);
            let gomod = ctx
                .and_then(|x| x.get("goModCacheDir"))
                .and_then(Value::str)
                .map(|s| fill(s, &rs));
            let gobin = ctx
                .and_then(|x| x.get("goBin"))
                .and_then(Value::str)
                .map(str::to_string);
            find_dev_caches(&dirs, gomod.as_deref(), gobin.as_deref(), uid())
                .iter()
                .map(|d| (d.path.clone(), judge_dev_cache(d, &l)))
                .collect()
        } else if name == "uv-cache-entries" {
            let uv = c.get("uv").unwrap();
            let dir = r.join(uv.get("cacheDir").and_then(Value::str).unwrap());
            let holders: Vec<i32> = uv
                .get("holders")
                .map(Value::arr)
                .unwrap_or(&[])
                .iter()
                .filter_map(|x| x.num().map(|n| n as i32))
                .collect();
            let procs = l.procs.clone().unwrap();
            find_uv_entries(&dir.to_string_lossy(), Some(&holders), &procs)
                .iter()
                .map(|e| (e.path.clone(), judge_uv_entry(e, &l)))
                .collect()
        } else if name == "chrome-copies" {
            let roots = strings(ctx.and_then(|x| x.get("chromeRoots")), &rs);
            find_chrome_copies(&roots, &|_| true, uid())
                .into_iter()
                .map(|p| {
                    let v = judge_chrome_copy(&p, &l);
                    (p, v)
                })
                .collect()
        } else if name == "closed-ticket-folders" {
            let tickets: Vec<(String, String)> = c.get("boards").unwrap().arr()[0]
                .get("tickets")
                .map(|t| match t {
                    Value::Obj(m) => m
                        .iter()
                        .map(|(k, v)| (k.clone(), v.str().unwrap_or("").to_string()))
                        .collect(),
                    _ => Vec::new(),
                })
                .unwrap_or_default();
            let work = r.join("work").to_string_lossy().to_string();
            let board = Board {
                worktrees: format!("{rs}/none"),
                work: Some(work.clone()),
                runs: Vec::new(),
                tickets,
            };
            let owner = BoardOwner::new(&[board]);
            find_closed_ticket_folders(&[work])
                .into_iter()
                .map(|p| {
                    let o = match owner.ask(&Item {
                        path: p.clone(),
                        ..Item::default()
                    }) {
                        Answer::Yes(_) => OwnerAnswer::Over { who: String::new() },
                        Answer::No(w) => OwnerAnswer::Mine { who: w },
                        Answer::NotMine => OwnerAnswer::NotMine,
                    };
                    let v = judge_closed_ticket_folder(&p, &o, GitAnswer::NotARepo, &l);
                    (p, v)
                })
                .collect()
        } else if name == "finished-board-runs" {
            let runs: Vec<(String, String)> = c.get("boards").unwrap().arr()[0]
                .get("runs")
                .map(|t| match t {
                    Value::Obj(m) => m
                        .iter()
                        .map(|(k, v)| (k.clone(), v.str().unwrap_or("").to_string()))
                        .collect(),
                    _ => Vec::new(),
                })
                .unwrap_or_default();
            let wt = r.join("worktrees").to_string_lossy().to_string();
            let board = Board {
                worktrees: wt.clone(),
                work: None,
                runs,
                tickets: Vec::new(),
            };
            let owner = BoardOwner::new(&[board]);
            let ask = |p: &str| {
                owner.ask(&Item {
                    path: p.to_string(),
                    ..Item::default()
                })
            };
            find_finished_board_runs(&[wt], &|p| !matches!(ask(p), Answer::NotMine))
                .into_iter()
                .map(|p| {
                    let o = match ask(&p) {
                        Answer::Yes(_) => OwnerAnswer::Over { who: String::new() },
                        Answer::No(w) => OwnerAnswer::Mine { who: w },
                        Answer::NotMine => OwnerAnswer::NotMine,
                    };
                    let v = judge_finished_board_run(&p, &o, GitAnswer::NotARepo, &l);
                    (p, v)
                })
                .collect()
        } else if name == "module-caches" {
            let dirs: Vec<String> = fill(
                c.get("marks")
                    .and_then(|x| x.get("moduleCacheDirs"))
                    .and_then(Value::str)
                    .unwrap_or(""),
                &rs,
            )
            .split(':')
            .map(str::to_string)
            .collect();
            let mut repo_paths: Vec<String> = Vec::new();
            for repo in ctx.and_then(|x| x.get("repos")).map_or(&[][..], Value::arr) {
                for rec in repo.get("records").map_or(&[][..], Value::arr) {
                    let p = fill(rec.get("path").and_then(Value::str).unwrap(), &rs);
                    if !repo_paths.contains(&p) {
                        repo_paths.push(p);
                    }
                }
            }
            find_module_caches(&dirs, &repo_paths)
                .iter()
                .map(|m| (m.path.clone(), judge_module_cache(m, &l)))
                .collect()
        } else if name == "playwright-browsers" {
            let root = ctx
                .and_then(|x| x.get("playwrightRoot"))
                .and_then(Value::str)
                .map(|s| fill(s, &rs));
            find_playwright_builds(root.as_deref(), &[])
                .iter()
                .map(|b| (b.path.clone(), judge_playwright_build(b, &l)))
                .collect()
        } else if name == "test-folders" {
            let listed = c
                .get("marks")
                .and_then(|x| x.get("testDirs"))
                .and_then(Value::str)
                .map(|d| fill(d, &rs))
                .unwrap_or_default();
            let dirs: Vec<String> = listed.split(':').map(str::to_string).collect();
            find_test_folders(&dirs)
                .iter()
                .map(|t| (t.path.clone(), judge_test_folder(t, &l)))
                .collect()
        } else if name == "session-scratch" {
            // No session record names these folders: the owner is not known to be over, so the idle days rule.
            let scratch = fill(
                ctx.and_then(|x| x.get("scratchRoot"))
                    .and_then(Value::str)
                    .unwrap(),
                &rs,
            );
            // The harness protects nothing, as the Node cases do.
            let mut l = l.clone();
            l.protected = Some(Vec::new());
            swarmjanitor::find::scratch_candidates(&scratch)
                .into_iter()
                .map(|p| {
                    let v = swarmjanitor::copyrules::judge_scratch(&p, &OwnerAnswer::NotMine, &l).0;
                    (p, v)
                })
                .collect()
        } else {
            let roots = strings(ctx.and_then(|x| x.get("vmRoots")), &rs);
            find_vm_images(&roots, uid())
                .into_iter()
                .map(|p| {
                    let v = judge_vm_image(&p, &l);
                    (p, v)
                })
                .collect()
        };
        for e in c.get("expect").unwrap().arr() {
            let path = r.join(e.get("path").and_then(Value::str).unwrap());
            let path = path.to_string_lossy().to_string();
            let got = &found
                .iter()
                .find(|(p, _)| *p == path)
                .unwrap_or_else(|| panic!("{id}: {path} is not found"))
                .1;
            match e.get("verdict").and_then(Value::str).unwrap() {
                "go" => {
                    assert!(
                        matches!(got, Verdict::Remove(_)),
                        "{id}: {path} gave {got:?}"
                    );
                    assert_eq!(
                        e.get("act").and_then(Value::str),
                        Some(rule(name).unwrap().act.as_str())
                    );
                }
                _ => assert_eq!(
                    got,
                    &Verdict::Keep(e.get("reason").and_then(Value::str).unwrap().to_string()),
                    "{id}: {path}"
                ),
            }
            ran += 1;
        }
        assert_eq!(
            found.len(),
            c.get("expect").unwrap().arr().len(),
            "{id}: only what Node finds"
        );
        let _ = fs::remove_dir_all(&r);
    }
    assert!(ran >= 6, "the cases ran: {ran}");
}

#[test]
fn each_state_that_cannot_be_read_keeps_a_folder_rule_item() {
    let r = root("unreadable");
    let dir = r.join("c");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("f"), vec![b'x'; 1_500_000]).unwrap();
    let path = dir.to_string_lossy().to_string();
    let cache = find_dev_caches(std::slice::from_ref(&path), None, None, uid()).remove(0);
    let good = Look {
        read: true,
        user_id: uid(),
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        procs: Some(Vec::new()),
        low_space: true,
        ..Look::default()
    };
    assert!(matches!(judge_dev_cache(&cache, &good), Verdict::Remove(_)));
    for (what, l) in [
        (
            "no look",
            Look {
                read: false,
                ..good.clone()
            },
        ),
        (
            "no process list",
            Look {
                procs: None,
                ..good.clone()
            },
        ),
        (
            "no open files",
            Look {
                open_paths: None,
                ..good.clone()
            },
        ),
        (
            "no working folders",
            Look {
                cwds: None,
                ..good.clone()
            },
        ),
        (
            "a process unreadable",
            Look {
                unreadable_may_be_in: true,
                ..good.clone()
            },
        ),
    ] {
        assert!(
            judge_dev_cache(&cache, &l).is_keep(),
            "{what} keeps a dev cache"
        );
        assert!(
            judge_vm_image(&path, &l).is_keep(),
            "{what} keeps a vm image"
        );
        let entry = swarmjanitor::foldrules::UvEntry {
            path: path.clone(),
            links: Vec::new(),
        };
        assert!(
            judge_uv_entry(&entry, &l).is_keep(),
            "{what} keeps a uv entry"
        );
    }
    let missing = find_dev_caches(&[format!("{path}/none")], None, None, uid());
    assert!(
        missing.is_empty(),
        "a folder that cannot be read is not found"
    );
    assert!(find_vm_images(&["/nonexistent".into()], uid()).is_empty());
    let uv = Some(&[7][..]);
    let uv_proc = swarmjanitor::types::ProcRef {
        pid: 7,
        ppid: 1,
        uid: uid(),
        command: "/bin/uv run x".into(),
        started_ms: 0,
    };
    assert!(
        find_uv_entries("/nonexistent", uv, std::slice::from_ref(&uv_proc)).is_empty(),
        "an unreadable cache finds nothing"
    );
    assert!(
        find_uv_entries(&path, None, std::slice::from_ref(&uv_proc)).is_empty(),
        "no lock holder read finds nothing"
    );
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn each_state_that_cannot_be_read_keeps_a_chrome_copy_and_a_test_folder() {
    let r = root("unreadable2");
    let dir = r.join("c");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("f"), b"x").unwrap();
    let path = dir.to_string_lossy().to_string();
    let test = swarmjanitor::foldrules::TestFolder {
        path: path.clone(),
        test_pid: 4141,
    };
    let good = Look {
        read: true,
        user_id: uid(),
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        procs: Some(Vec::new()),
        ..Look::default()
    };
    assert!(matches!(
        judge_chrome_copy(&path, &good),
        Verdict::Remove(_)
    ));
    assert!(matches!(
        judge_test_folder(&test, &good),
        Verdict::Remove(_)
    ));
    for (what, l) in [
        (
            "no look",
            Look {
                read: false,
                ..good.clone()
            },
        ),
        (
            "no process list",
            Look {
                procs: None,
                ..good.clone()
            },
        ),
        (
            "no open files",
            Look {
                open_paths: None,
                ..good.clone()
            },
        ),
    ] {
        assert!(judge_chrome_copy(&path, &l).is_keep(), "{what}: chrome");
        assert!(
            judge_test_folder(&test, &l).is_keep(),
            "{what}: test folder"
        );
    }
    let unreadable = Look {
        unreadable_may_be_in: true,
        ..good.clone()
    };
    assert!(judge_test_folder(&test, &unreadable).is_keep());
    // A Chrome whose start time could not be read counts as older than the copy, so it keeps the copy.
    let chrome = swarmjanitor::types::ProcRef {
        pid: 9,
        ppid: 1,
        uid: uid(),
        command: "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome --type=x".into(),
        started_ms: 0,
    };
    let with_chrome = Look {
        procs: Some(vec![chrome]),
        ..good.clone()
    };
    assert!(judge_chrome_copy(&path, &with_chrome).is_keep());
    // A copy that is gone, or a link, keeps.
    assert!(judge_chrome_copy(&format!("{path}/none"), &good).is_keep());
    let link = r.join("l");
    std::os::unix::fs::symlink(&dir, &link).unwrap();
    let link_s = link.to_string_lossy().to_string();
    assert!(judge_chrome_copy(&link_s, &good).is_keep());
    let linked = swarmjanitor::foldrules::TestFolder {
        path: link_s,
        test_pid: 4141,
    };
    assert!(judge_test_folder(&linked, &good).is_keep());
    assert!(find_test_folders(&["relative".into(), "/nonexistent".into()]).is_empty());
    assert!(find_chrome_copies(&["/nonexistent".into()], &|_| true, uid()).is_empty());
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn each_state_that_cannot_be_read_keeps_a_closed_ticket_folder() {
    let r = root("closed-unreadable");
    let dir = r.join("work/abc-1-job");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.to_string_lossy().to_string();
    let good = Look {
        read: true,
        user_id: uid(),
        cwds: Some(Vec::new()),
        open_paths: Some(Vec::new()),
        procs: Some(Vec::new()),
        ..Look::default()
    };
    let over = OwnerAnswer::Over { who: String::new() };
    let go = |o: &OwnerAnswer, g: GitAnswer, l: &Look| judge_closed_ticket_folder(&path, o, g, l);
    let is_keep = |v: Verdict| matches!(v, Verdict::Keep(_));
    assert!(matches!(
        go(&over, GitAnswer::Clean, &good),
        Verdict::Remove(_)
    ));
    assert!(is_keep(go(&OwnerAnswer::Unknown, GitAnswer::Clean, &good)));
    assert!(is_keep(go(&over, GitAnswer::Unknown, &good)));
    assert!(is_keep(go(&over, GitAnswer::Dirty, &good)));
    for l in [
        Look {
            read: false,
            ..good.clone()
        },
        Look {
            procs: None,
            ..good.clone()
        },
        Look {
            open_paths: None,
            ..good.clone()
        },
        Look {
            cwds: None,
            ..good.clone()
        },
    ] {
        assert!(is_keep(go(&over, GitAnswer::Clean, &l)));
    }
    let _ = fs::remove_dir_all(&r);
}

#[test]
fn each_state_that_cannot_be_read_keeps_a_playwright_build() {
    let r = root("unreadable3");
    let pw = r.join("pw");
    let core = r.join("core");
    fs::create_dir_all(pw.join(".links")).unwrap();
    fs::create_dir_all(pw.join("chromium-1100")).unwrap();
    fs::write(pw.join("chromium-1100/f"), b"x").unwrap();
    fs::create_dir_all(&core).unwrap();
    fs::write(
        core.join("browsers.json"),
        br#"{"browsers":[{"name":"chromium","revision":"1200"}]}"#,
    )
    .unwrap();
    fs::write(pw.join(".links/a"), core.to_string_lossy().as_bytes()).unwrap();
    let root_s = pw.to_string_lossy().to_string();
    let found = find_playwright_builds(Some(&root_s), &[]);
    assert_eq!(found.len(), 1);
    let b = &found[0];
    let good = Look {
        read: true,
        user_id: uid(),
        open_paths: Some(Vec::new()),
        ..Look::default()
    };
    assert!(matches!(
        judge_playwright_build(b, &good),
        Verdict::Remove(_)
    ));
    for (what, l) in [
        (
            "no look",
            Look {
                read: false,
                ..good.clone()
            },
        ),
        (
            "no open files",
            Look {
                open_paths: None,
                ..good.clone()
            },
        ),
        (
            "a process that could not be read",
            Look {
                unreadable_may_be_in: true,
                ..good.clone()
            },
        ),
    ] {
        assert!(
            matches!(judge_playwright_build(b, &l), Verdict::Keep(_)),
            "{what} keeps"
        );
    }
    // no installed playwright found, one that cannot be read, a missing root: nothing is found
    fs::write(core.join("browsers.json"), b"{not json").unwrap();
    assert!(
        find_playwright_builds(Some(&root_s), &[]).is_empty(),
        "unreadable browsers.json"
    );
    fs::remove_file(core.join("browsers.json")).unwrap();
    assert!(
        find_playwright_builds(Some(&root_s), &[]).is_empty(),
        "no playwright found"
    );
    assert!(find_playwright_builds(Some("/nonexistent"), &[]).is_empty());
    assert!(find_playwright_builds(None, &[]).is_empty());
    // a build that became a link is kept
    let link = Look { ..good.clone() };
    let swapped = r.join("sw");
    std::os::unix::fs::symlink(&core, &swapped).unwrap();
    let mut b2 = b.clone();
    b2.path = swapped.to_string_lossy().to_string();
    assert!(matches!(
        judge_playwright_build(&b2, &link),
        Verdict::Keep(_)
    ));
    let _ = fs::remove_dir_all(&r);
}
