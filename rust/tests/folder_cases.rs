//! The recorded folder cases of `test/cases/folders-*.json` for the folder rules ported in `foldrules.rs`: each case
//! plants its tree under a made-up root and must give the verdict, act and reason of Node. A state that cannot be read
//! (no look, no open files, no process list) keeps the folder.

use std::fs;
use std::path::PathBuf;

use swarmjanitor::foldrules::{
    find_dev_caches, find_vm_images, judge_dev_cache, judge_vm_image, FOLDER_PORTED,
};
use swarmjanitor::jsonv::{self, Value};
use swarmjanitor::judge::Look;
use swarmjanitor::rulejudge::rule;
use swarmjanitor::types::Verdict;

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

fn plant(root: &std::path::Path, tree: &[Value]) {
    for e in tree {
        let p = root.join(e.get("path").and_then(Value::str).unwrap());
        if e.get("type").and_then(Value::str) == Some("file") {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            let n = e.get("bytes").and_then(Value::num).unwrap_or(1.0) as usize;
            fs::write(&p, vec![b'x'; n]).unwrap();
        } else {
            fs::create_dir_all(&p).unwrap();
        }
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
        now_ms: 1_800_000_000_000,
        user_id: uid(),
        owners_readable: true,
        cwds: Some(Vec::new()),
        open_paths: Some(open),
        procs: Some(Vec::new()),
        low_space: c.get("lowSpace").and_then(Value::bool).unwrap_or(true),
        ..Look::default()
    }
}

#[test]
fn the_ported_folder_cases_give_the_verdict_and_reason_of_node() {
    let mut ran = 0;
    for c in cases().iter().filter(|c| c.get("tree").is_some()) {
        let name = c.get("rule").and_then(Value::str).unwrap();
        if !FOLDER_PORTED.contains(&name) {
            continue;
        }
        let id = c.get("id").and_then(Value::str).unwrap();
        let r = root(&format!("c{ran}"));
        let rs = r.to_string_lossy().to_string();
        plant(&r, c.get("tree").unwrap().arr());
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
    }
    let missing = find_dev_caches(&[format!("{path}/none")], None, None, uid());
    assert!(
        missing.is_empty(),
        "a folder that cannot be read is not found"
    );
    assert!(find_vm_images(&["/nonexistent".into()], uid()).is_empty());
    let _ = fs::remove_dir_all(&r);
}
