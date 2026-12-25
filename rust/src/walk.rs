//! Part 4 (walk): the disk walk and its cache.
//!
//! The walk keeps one record for each folder it saw: the folder's name, its own modification time and where its
//! subtree ends. Folders are stored depth first, children sorted by name, so the children of folder `i` are
//! `i + 1`, then `end[i + 1]`, and so on, and no path is kept: a path is built while the walk goes down. A pass
//! reads one `lstat` for each known folder and opens a folder (`read_dir`) only when its time changed; a pass with
//! nothing changed opens nothing. A folder's time changes when an entry of it is added, removed or renamed, so a
//! file written deeper down is not seen by this pass (docs/rust.md, "Walk pass that reads folder times only").
//!
//! The walk rests as Node does: after each slice of work (`SLICE_MS`) it rests (`WALK_REST_MS`), and it waits
//! while memory is hot, before each folder, so it adds nothing to the pressure. Single thread.

use crate::consts::SLICE_MS;
use std::collections::HashSet;
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::time::Instant;

/// How the walk rests. `hot` says memory is hot; `rest` waits one rest. Both are given by the caller, so a test
/// runs the walk with no clock and no sleep.
pub struct Pacer<'a> {
    pub hot: &'a mut dyn FnMut() -> bool,
    pub rest: &'a mut dyn FnMut(),
    pub slice_ms: u64,
    since: Instant,
}

impl<'a> Pacer<'a> {
    pub fn new(hot: &'a mut dyn FnMut() -> bool, rest: &'a mut dyn FnMut()) -> Pacer<'a> {
        Pacer {
            hot,
            rest,
            slice_ms: SLICE_MS,
            since: Instant::now(),
        }
    }

    /// Asked before each folder: waits while memory is hot, and rests once a slice of work is spent.
    pub fn before_folder(&mut self) {
        while (self.hot)() {
            (self.rest)();
            self.since = Instant::now();
        }
        if self.since.elapsed().as_millis() as u64 >= self.slice_ms {
            (self.rest)();
            self.since = Instant::now();
        }
    }
}

#[derive(Debug, Default)]
struct Tree {
    name_off: Vec<u32>,
    name_len: Vec<u16>,
    end: Vec<u32>,
    mtime: Vec<i64>,
    names: Vec<u8>,
}

impl Tree {
    fn push(&mut self, name: &str, mtime: i64) -> usize {
        let i = self.mtime.len();
        let b = name.as_bytes();
        // A name longer than a u16 cannot occur in a path component; the root is cut and is never compared.
        let len = b.len().min(u16::MAX as usize);
        self.name_off.push(self.names.len() as u32);
        self.name_len.push(len as u16);
        self.names.extend_from_slice(&b[..len]);
        self.end.push(0);
        self.mtime.push(mtime);
        i
    }

    /// Copies folder `i` of `old` and its whole subtree to the end of `self`, with no system call. Entries and names
    /// of a subtree are stored in one run, so each column is one slice copy.
    fn copy_subtree(&mut self, old: &Tree, i: usize) {
        let e = old.end[i] as usize;
        let shift = self.len() as i64 - i as i64;
        let first = old.name_off[i] as usize;
        let last = old.name_off[e - 1] as usize + old.name_len[e - 1] as usize;
        let name_shift = self.names.len() as i64 - first as i64;
        self.names.extend_from_slice(&old.names[first..last]);
        self.name_off.extend(
            old.name_off[i..e]
                .iter()
                .map(|o| (*o as i64 + name_shift) as u32),
        );
        self.name_len.extend_from_slice(&old.name_len[i..e]);
        self.mtime.extend_from_slice(&old.mtime[i..e]);
        self.end
            .extend(old.end[i..e].iter().map(|x| (*x as i64 + shift) as u32));
    }

    fn name(&self, i: usize) -> &[u8] {
        let o = self.name_off[i] as usize;
        &self.names[o..o + self.name_len[i] as usize]
    }

    fn children(&self, i: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut j = i + 1;
        while j < self.end[i] as usize {
            out.push(j);
            j = self.end[j] as usize;
        }
        out
    }

    fn len(&self) -> usize {
        self.mtime.len()
    }

    /// Bytes this tree holds, for the memory note.
    fn bytes(&self) -> usize {
        self.names.capacity()
            + self.name_off.capacity() * 4
            + self.name_len.capacity() * 2
            + self.end.capacity() * 4
            + self.mtime.capacity() * 8
    }
}

/// What one pass found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pass {
    /// Folders new or with a changed time since the last pass, in walk order (the first pass names every folder).
    pub changed: Vec<String>,
    /// How many folders were new or changed (`pass_with` leaves `changed` empty).
    pub changed_count: usize,
    /// Folders the pass saw.
    pub folders: usize,
    /// Folders it opened with `read_dir`.
    pub opened: usize,
}

/// The walk and its cache of folder times.
#[derive(Debug, Default)]
pub struct Walker {
    tree: Tree,
}

fn mtime_ns(m: &fs::Metadata) -> i64 {
    m.mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(m.mtime_nsec())
}

impl Walker {
    pub fn new() -> Walker {
        Walker::default()
    }

    /// Bytes the cache holds now.
    pub fn bytes(&self) -> usize {
        self.tree.bytes()
    }

    pub fn folders(&self) -> usize {
        self.tree.len()
    }

    /// The repeat pass fed by the file event stream: `dirty` holds the folders the stream named. Each one that is still
    /// a folder is opened and named in `changed`; no other folder is read or stat. The cache is not changed, so the
    /// full pass that runs as the fallback (a rescan request, a restart, the slow cadence) still sees the same times.
    pub fn pass_named(&self, dirty: &[&str]) -> Pass {
        let mut out = Pass {
            folders: self.tree.len(),
            ..Pass::default()
        };
        for d in dirty {
            if fs::symlink_metadata(d).is_ok_and(|m| m.is_dir()) {
                let _ = fs::read_dir(d).map(|rd| rd.flatten().count());
                out.changed.push((*d).to_string());
                out.opened += 1;
            }
        }
        out
    }

    /// One pass over `root` and everything under it (a link is no folder and is not followed). The changed folders are
    /// collected in `Pass::changed`; the first pass names every folder, so a caller that holds a big tree uses
    /// `pass_with` and takes each name as it comes.
    pub fn pass(&mut self, root: &str, pacer: &mut Pacer) -> Pass {
        let mut changed = Vec::new();
        let mut out = self.pass_with(root, pacer, &mut |p| {
            changed.push(p.to_string_lossy().into_owned())
        });
        out.changed = changed;
        out
    }

    /// As `pass`, but each changed folder goes to `on_changed` as it is found and `Pass::changed` stays empty, so a
    /// first pass over a large tree does not hold one path string for each folder.
    pub fn pass_with(
        &mut self,
        root: &str,
        pacer: &mut Pacer,
        on_changed: &mut dyn FnMut(&std::path::Path),
    ) -> Pass {
        let mut fresh = Tree::default();
        let mut out = Pass::default();
        let old = std::mem::take(&mut self.tree);
        let old_root = if old.len() > 0 && old.name(0) == root.as_bytes() {
            Some(0)
        } else {
            None
        };
        let mut path = PathBuf::from(root);
        let mut sink = Sink {
            out: &mut out,
            on_changed,
        };
        visit(
            &old, &mut fresh, &mut path, root, old_root, pacer, &mut sink,
        );
        out.folders = fresh.len();
        self.tree = fresh;
        out
    }
}

impl Walker {
    /// One pass fed by the file event stream: `dirty` names the folders the stream says changed. Only a dirty folder is
    /// read (one `lstat` and one `read_dir`) and only its new subfolders are walked; every other known folder is copied
    /// with no system call, so the cost follows the changes and not the folder count. The first pass, and a root that is
    /// not the cached one, take the full `pass`. A dirty path outside `root` is ignored; one that is gone leaves the
    /// cache. The stream names the folder whose entries changed, so a file written in place deeper down is not seen
    /// (docs/rust.md, "Walk design that meets the bar"). When the stream asks for a rescan, call `pass` instead.
    /// True when the cache holds `root` from an earlier pass, so an event-fed pass can build on it.
    pub fn knows(&self, root: &str) -> bool {
        self.tree.len() > 0 && self.tree.name(0) == root.as_bytes()
    }

    pub fn pass_events(&mut self, root: &str, dirty: &[String], pacer: &mut Pacer) -> Pass {
        if !self.knows(root) {
            return self.pass(root, pacer);
        }
        let root_path = root.trim_end_matches('/');
        let mut marked: HashSet<String> = HashSet::new();
        let mut hit: HashSet<String> = HashSet::new();
        for d in dirty {
            let d = d.trim_end_matches('/');
            if d != root_path && !d.starts_with(&format!("{root_path}/")) {
                continue;
            }
            hit.insert(d.to_string());
            let mut a = d;
            loop {
                if !marked.insert(a.to_string()) {
                    break;
                }
                match a.rfind('/') {
                    Some(i) if a.len() > root_path.len() => a = &a[..i],
                    _ => break,
                }
            }
        }
        let old = std::mem::take(&mut self.tree);
        let mut fresh = Tree::default();
        let mut out = Pass::default();
        let mut path = PathBuf::from(root);
        let mut cx = Cx {
            old: &old,
            marked: &marked,
            hit: &hit,
            pacer,
        };
        rebuild(&mut cx, &mut fresh, &mut path, root, Some(0), &mut out);
        out.folders = fresh.len();
        self.tree = fresh;
        out
    }
}

struct Cx<'a, 'b> {
    old: &'a Tree,
    marked: &'a HashSet<String>,
    hit: &'a HashSet<String>,
    pacer: &'a mut Pacer<'b>,
}

fn rebuild(
    cx: &mut Cx,
    fresh: &mut Tree,
    path: &mut PathBuf,
    name: &str,
    old_idx: Option<usize>,
    out: &mut Pass,
) {
    let key = path.to_string_lossy();
    if !cx.marked.contains(&*key) {
        if let Some(o) = old_idx {
            fresh.copy_subtree(cx.old, o);
        }
        return;
    }
    let is_hit = cx.hit.contains(&*key);
    drop(key);
    let mt = if is_hit {
        cx.pacer.before_folder();
        let Ok(meta) = fs::symlink_metadata(&*path) else {
            return;
        };
        if !meta.is_dir() {
            return;
        }
        mtime_ns(&meta)
    } else {
        old_idx.map_or(0, |o| cx.old.mtime[o])
    };
    let me = fresh.push(name, mt);
    if is_hit {
        out.changed.push(path.to_string_lossy().into_owned());
        out.changed_count += 1;
        out.opened += 1;
        let mut names = crate::sys::list_subfolders(path).unwrap_or_default();
        names.sort();
        let kids: Vec<usize> = old_idx.map(|o| cx.old.children(o)).unwrap_or_default();
        for n in names {
            let known = kids
                .binary_search_by(|&k| cx.old.name(k).cmp(n.as_bytes()))
                .ok()
                .map(|p| kids[p]);
            path.push(&n);
            match known {
                Some(_) => rebuild(cx, fresh, path, &n, known, out),
                None => {
                    let mut added = Vec::new();
                    let mut sink = Sink {
                        out,
                        on_changed: &mut |p| added.push(p.to_string_lossy().into_owned()),
                    };
                    visit(&Tree::default(), fresh, path, &n, None, cx.pacer, &mut sink);
                    out.changed.extend(added);
                }
            }
            path.pop();
        }
    } else if let Some(o) = old_idx {
        for c in cx.old.children(o) {
            let child = String::from_utf8_lossy(cx.old.name(c)).into_owned();
            path.push(&child);
            rebuild(cx, fresh, path, &child, Some(c), out);
            path.pop();
        }
    }
    fresh.end[me] = fresh.len() as u32;
}

/// Where a pass reports: its counts, and the callback each changed folder goes to.
struct Sink<'a> {
    out: &'a mut Pass,
    on_changed: &'a mut dyn FnMut(&std::path::Path),
}

fn visit(
    old: &Tree,
    fresh: &mut Tree,
    path: &mut PathBuf,
    name: &str,
    old_idx: Option<usize>,
    pacer: &mut Pacer,
    sink: &mut Sink,
) {
    pacer.before_folder();
    let Ok(meta) = fs::symlink_metadata(&*path) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let mt = mtime_ns(&meta);
    let me = fresh.push(name, mt);
    let same = old_idx.is_some_and(|o| old.mtime[o] == mt);
    if same {
        // Nothing was added, removed or renamed here: the known children stand, and each is looked at.
        let o = old_idx.unwrap_or(0);
        for c in old.children(o) {
            let child = String::from_utf8_lossy(old.name(c)).into_owned();
            path.push(&child);
            visit(old, fresh, path, &child, Some(c), pacer, sink);
            path.pop();
        }
    } else {
        (sink.on_changed)(path);
        sink.out.changed_count += 1;
        sink.out.opened += 1;
        let mut names = crate::sys::list_subfolders(path).unwrap_or_default();
        names.sort();
        let kids: Vec<usize> = old_idx.map(|o| old.children(o)).unwrap_or_default();
        for n in names {
            let known = kids
                .binary_search_by(|&k| old.name(k).cmp(n.as_bytes()))
                .ok()
                .map(|p| kids[p]);
            path.push(&n);
            visit(old, fresh, path, &n, known, pacer, sink);
            path.pop();
        }
    }
    fresh.end[me] = fresh.len() as u32;
}
