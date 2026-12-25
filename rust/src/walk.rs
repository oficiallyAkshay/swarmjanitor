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

/// What one batch of folders named by the file event stream found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Batch {
    /// Named folders whose time moved, in the order named; the cache holds the new time.
    pub changed: Vec<String>,
    /// Folders opened with `read_dir`.
    pub opened: usize,
    /// Named folders the cache cannot place (outside the root, not known, gone, or a subfolder added or removed):
    /// the caller runs one pass of the subtree. The cache is left as it was for each.
    pub unknown: Vec<String>,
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

    /// Index of the folder `rel` (components under the root) in the cache.
    fn find(&self, rel: &str) -> Option<usize> {
        if self.tree.len() == 0 {
            return None;
        }
        let t = &self.tree;
        let mut at = 0;
        for part in rel.split('/').filter(|p| !p.is_empty()) {
            let mut j = at + 1;
            let end = t.end[at] as usize;
            loop {
                if j >= end {
                    return None;
                }
                if t.name(j) == part.as_bytes() {
                    break;
                }
                j = t.end[j] as usize;
            }
            at = j;
        }
        Some(at)
    }

    /// Looks at the folders the event stream named and no others: one `lstat` for each, and a read of a folder
    /// only when its time moved. A folder whose subfolders are the ones the cache holds takes its new time in
    /// place; any other change (a new or removed subfolder) is left for a pass of that subtree (`unknown`).
    pub fn apply<S: AsRef<str>>(&mut self, root: &str, dirs: &[S]) -> Batch {
        let mut out = Batch::default();
        let known_root = self.tree.len() > 0 && self.tree.name(0) == root.as_bytes();
        for d in dirs {
            let d = d.as_ref();
            let rel = d
                .strip_prefix(root)
                .filter(|r| r.is_empty() || r.starts_with('/'));
            let idx = match rel {
                Some(r) if known_root => self.find(r),
                _ => None,
            };
            let Some(i) = idx else {
                out.unknown.push(d.to_string());
                continue;
            };
            let Ok(meta) = fs::symlink_metadata(d) else {
                out.unknown.push(d.to_string());
                continue;
            };
            let mt = mtime_ns(&meta);
            if !meta.is_dir() {
                out.unknown.push(d.to_string());
                continue;
            }
            if self.tree.mtime[i] == mt {
                continue;
            }
            out.opened += 1;
            let kids = self.tree.children(i);
            let mut seen = 0;
            let mut same = true;
            if let Ok(rd) = fs::read_dir(d) {
                for e in rd.flatten() {
                    if e.file_type().is_ok_and(|t| t.is_dir()) {
                        seen += 1;
                        let n = e.file_name();
                        let n = n.as_encoded_bytes();
                        if !kids.iter().any(|&k| self.tree.name(k) == n) {
                            same = false;
                            break;
                        }
                    }
                }
            }
            if same && seen == kids.len() {
                self.tree.mtime[i] = mt;
                out.changed.push(d.to_string());
            } else {
                out.unknown.push(d.to_string());
            }
        }
        out
    }

    /// One pass over `root` and everything under it (a link is no folder and is not followed).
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
