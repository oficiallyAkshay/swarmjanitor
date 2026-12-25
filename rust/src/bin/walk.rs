//! Trial: a walk pass that reads folder times only and opens a folder only when its time changed.
//!
//! walk gen <root> <folders>      make a synthetic tree of about that many folders
//! walk run <root> <passes> <touch>   cold pass, then steady passes; before each steady pass, add a
//!                                    file to <touch> folders so their time changes
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::hash::{Hash, Hasher};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::Instant;

#[derive(Default)]
struct Stats {
    statted: usize,
    opened: usize,
}

/// Known folders, kept compact: one byte arena of paths, one time per folder, and a set of path hashes
/// so a folder found by an open is added once. A hash clash would skip one folder; fine for a trial.
#[derive(Default)]
struct State {
    arena: Vec<u8>,
    entries: Vec<(u32, u32, i64)>, // offset, length (0 = gone), mtime in ns (0 = not read yet)
    known: HashSet<u64>,
}

fn hash(p: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    p.hash(&mut h);
    h.finish()
}

impl State {
    fn add(&mut self, path: &[u8]) {
        if self.known.insert(hash(path)) {
            self.entries
                .push((self.arena.len() as u32, path.len() as u32, 0));
            self.arena.extend_from_slice(path);
        }
    }
    fn path(&self, i: usize) -> &Path {
        let (o, l, _) = self.entries[i];
        Path::new(OsStr::from_bytes(&self.arena[o as usize..(o + l) as usize]))
    }
}

fn mtime_ns(m: &fs::Metadata) -> i64 {
    m.mtime() * 1_000_000_000 + m.mtime_nsec()
}

/// One pass over every known folder: stat it, open it only when its time moved.
fn pass(root: &Path, st: &mut State) -> Stats {
    let mut out = Stats::default();
    st.add(root.as_os_str().as_bytes());
    let mut i = 0;
    while i < st.entries.len() {
        if st.entries[i].1 == 0 {
            i += 1;
            continue;
        }
        let meta = fs::symlink_metadata(st.path(i));
        out.statted += 1;
        let Ok(meta) = meta else {
            let p = st.path(i).as_os_str().as_bytes().to_vec();
            st.known.remove(&hash(&p));
            st.entries[i].1 = 0;
            i += 1;
            continue;
        };
        let t = mtime_ns(&meta);
        if t != st.entries[i].2 {
            st.entries[i].2 = t;
            out.opened += 1;
            let dir = st.path(i).to_path_buf();
            if let Ok(rd) = fs::read_dir(&dir) {
                for e in rd.flatten() {
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        st.add(e.path().as_os_str().as_bytes());
                    }
                }
            }
        }
        i += 1;
    }
    out
}

fn gen(root: &Path, folders: usize) {
    // 40 children per level keeps the tree about 3 deep for 40,000 folders.
    let mut made = 0usize;
    let mut level = vec![root.to_path_buf()];
    fs::create_dir_all(root).unwrap();
    'outer: while !level.is_empty() {
        let mut next = Vec::new();
        for p in &level {
            for i in 0..40 {
                if made >= folders {
                    break 'outer;
                }
                let c = p.join(format!("d{i}"));
                fs::create_dir(&c).unwrap();
                fs::write(c.join("f.txt"), b"x").unwrap();
                next.push(c);
                made += 1;
            }
        }
        level = next;
    }
    println!("made {made} folders under {}", root.display());
}

fn run(root: &Path, passes: usize, touch: usize) {
    let mut state = State::default();
    for round in 0..=passes {
        if round > 0 && touch > 0 {
            let n = state.entries.len();
            for i in 0..touch {
                let d = state.path((i * 997 + round * 13) % n);
                let _ = fs::write(d.join(format!("t{round}.txt")), b"y");
            }
        }
        let (c0, t0) = (swarmjanitor::cpu_ms(), Instant::now());
        let st = pass(root, &mut state);
        let (c1, t1) = (swarmjanitor::cpu_ms(), t0.elapsed());
        println!(
            "pass {round} ({}): statted {} opened {} wall {:.0} ms cpu {:.0} ms peak rss {:.1} MB",
            if round == 0 { "cold" } else { "steady" },
            st.statted,
            st.opened,
            t1.as_secs_f64() * 1000.0,
            c1 - c0,
            swarmjanitor::peak_rss_bytes() as f64 / 1048576.0
        );
    }
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("gen") => gen(Path::new(&a[2]), a[3].parse().unwrap()),
        Some("run") => run(
            Path::new(&a[2]),
            a[3].parse().unwrap(),
            a[4].parse().unwrap(),
        ),
        _ => eprintln!("usage: walk gen <root> <folders> | walk run <root> <passes> <touch>"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_only_changed_folders() {
        let root = std::env::temp_dir().join(format!("walk-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        gen(&root, 50);
        let mut state = State::default();
        let cold = pass(&root, &mut state);
        assert_eq!(cold.opened, cold.statted);
        let idle = pass(&root, &mut state);
        assert_eq!(idle.opened, 0);
        assert_eq!(idle.statted, cold.statted);
        std::thread::sleep(std::time::Duration::from_millis(20));
        fs::write(root.join("d1").join("new.txt"), b"z").unwrap();
        assert_eq!(pass(&root, &mut state).opened, 1);
        let _ = fs::remove_dir_all(&root);
    }
}
