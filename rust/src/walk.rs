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
use std::path::{Path, PathBuf};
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

    /// Gives back the growth slack of the columns once a tree is built (a column that doubled holds up to twice its use).
    fn shrink(&mut self) {
        self.name_off.shrink_to_fit();
        self.name_len.shrink_to_fit();
        self.end.shrink_to_fit();
        self.mtime.shrink_to_fit();
        self.names.shrink_to_fit();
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

/// The git repositories of a walk's tree, one path at a time (`Walker::repos`).
pub struct Repos<'a> {
    tree: &'a Tree,
    path: String,
    // Per level: the next child to look at, the end of the folder, and the length of the path to the folder.
    stack: Vec<(usize, usize, usize)>,
}

impl Iterator for Repos<'_> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        let t = self.tree;
        while let Some(depth) = Some(self.stack.len()).filter(|d| *d > 0) {
            let top = &mut self.stack[depth - 1];
            if top.0 >= top.1 {
                self.stack.pop();
                continue;
            }
            let (j, base) = (top.0, top.2);
            top.0 = t.end[j] as usize;
            let name = String::from_utf8_lossy(t.name(j));
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            self.path.truncate(base);
            if !self.path.ends_with('/') {
                self.path.push('/');
            }
            self.path.push_str(&name);
            if t.children(j).iter().any(|&c| t.name(c) == b".git") {
                return Some(self.path.clone());
            }
            if depth < 2 {
                self.stack.push((j + 1, t.end[j] as usize, self.path.len()));
            }
        }
        None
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

    /// The folders with a `.git` folder, up to two levels under the root the tree was built for, as
    /// `find_code_repos` names them (a name that starts with a dot and `node_modules` are skipped; a repository is
    /// not entered). Read from the tree the pass built, so the finding costs no second walk and holds one path at a
    /// time. A folder the pass could not read is not in the tree.
    pub fn repos(&self) -> Repos<'_> {
        let t = &self.tree;
        let mut stack = Vec::new();
        let mut path = String::new();
        if t.len() > 0 {
            path = String::from_utf8_lossy(t.name(0)).into_owned();
            stack.push((1, t.end[0] as usize, path.len()));
        }
        Repos {
            tree: t,
            path,
            stack,
        }
    }

    /// The repeat pass fed by the file event stream: `dirty` holds the folders the stream named. Each one that is still
    /// a folder is opened and named in `changed`; no other folder is read or stat. The cache is not changed, so the
    /// full pass that runs as the fallback (a rescan request, a restart, the slow cadence) still sees the same times.
    pub fn pass_events(&self, dirty: &[&str]) -> Pass {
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
        let mut out = Pass::default();
        let old_root = if self.tree.len() > 0 && self.tree.name(0) == root.as_bytes() {
            Some(0)
        } else {
            None
        };
        // A repeat pass that finds every folder as it was keeps the one tree it has: no second copy is built, so the
        // old and the new tree are never alive together (the common case; a change falls through to the rebuild).
        if old_root.is_some() && unchanged(&self.tree, 0, &mut PathBuf::from(root), pacer) {
            out.folders = self.tree.len();
            return out;
        }
        let mut fresh = Tree::default();
        let old = std::mem::take(&mut self.tree);
        let mut path = PathBuf::from(root);
        let k = Known {
            old: &old,
            only: None,
        };
        let mut sink = Sink {
            out: &mut out,
            on_changed,
        };
        visit(&k, &mut fresh, &mut path, root, old_root, pacer, &mut sink);
        fresh.shrink();
        out.folders = fresh.len();
        self.tree = fresh;
        out
    }

    /// Feeds the walk from the file event stream: re-reads only the folders in `dirty` (and what lies under a new
    /// or changed one), and copies every other known folder as it stands with no `lstat`. A path outside `root` is
    /// ignored. With no known tree for `root` it does one full pass. The stream names the folder whose entries
    /// changed; a rescan request (`MustScanSubDirs`) is the caller's call to `pass`.
    pub fn apply(&mut self, root: &str, dirty: &[String], pacer: &mut Pacer) -> Pass {
        if self.tree.len() == 0 || self.tree.name(0) != root.as_bytes() {
            return self.pass(root, pacer);
        }
        // The dirty folders and each folder above them, up to the root: the only folders the walk goes into.
        let mut mark: HashSet<PathBuf> = HashSet::new();
        for d in dirty {
            let mut p = Path::new(d.trim_end_matches('/'));
            if !p.starts_with(root) {
                continue;
            }
            mark.insert(p.to_path_buf());
            while p != Path::new(root) {
                match p.parent() {
                    Some(up) => {
                        p = up;
                        mark.insert(p.to_path_buf());
                    }
                    None => break,
                }
            }
        }
        let old = std::mem::take(&mut self.tree);
        let mut fresh = Tree::default();
        let mut out = Pass::default();
        let mut path = PathBuf::from(root);
        let k = Known {
            old: &old,
            only: Some(&mark),
        };
        // Only the dirty folders are opened, so the list is as long as the event batch, never the tree.
        let mut changed = Vec::new();
        let mut collect = |p: &std::path::Path| changed.push(p.to_string_lossy().into_owned());
        let mut sink = Sink {
            out: &mut out,
            on_changed: &mut collect,
        };
        visit(&k, &mut fresh, &mut path, root, Some(0), pacer, &mut sink);
        out.changed = changed;
        out.folders = fresh.len();
        self.tree = fresh;
        out
    }
}

/// True when folder `i` and every known folder under it still has the time the tree holds. Reads, never writes.
fn unchanged(t: &Tree, i: usize, path: &mut PathBuf, pacer: &mut Pacer) -> bool {
    pacer.before_folder();
    let Ok(meta) = fs::symlink_metadata(&*path) else {
        return false;
    };
    if !meta.is_dir() || mtime_ns(&meta) != t.mtime[i] {
        return false;
    }
    let mut j = i + 1;
    while j < t.end[i] as usize {
        path.push(String::from_utf8_lossy(t.name(j)).as_ref());
        let ok = unchanged(t, j, path, pacer);
        path.pop();
        if !ok {
            return false;
        }
        j = t.end[j] as usize;
    }
    true
}

/// Copies the known subtree at `o` into `fresh` as it stands, with no system call.
fn copy_subtree(old: &Tree, fresh: &mut Tree, o: usize) {
    let base = fresh.len();
    let end = old.end[o] as usize;
    for i in o..end {
        let me = fresh.push(&String::from_utf8_lossy(old.name(i)), old.mtime[i]);
        fresh.end[me] = (base + old.end[i] as usize - o) as u32;
    }
}

/// What `visit` reads: the known tree, and the folders to go into (all of them when `only` is `None`).
struct Known<'a> {
    old: &'a Tree,
    only: Option<&'a HashSet<PathBuf>>,
}

/// Where a pass reports: its counts, and the callback each changed folder goes to.
struct Sink<'a> {
    out: &'a mut Pass,
    on_changed: &'a mut dyn FnMut(&std::path::Path),
}

fn visit(
    k: &Known,
    fresh: &mut Tree,
    path: &mut PathBuf,
    name: &str,
    old_idx: Option<usize>,
    pacer: &mut Pacer,
    sink: &mut Sink,
) {
    let (old, only) = (k.old, k.only);
    if let (Some(mark), Some(o)) = (only, old_idx) {
        if !mark.contains(&*path) {
            copy_subtree(old, fresh, o);
            return;
        }
    }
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
            visit(k, fresh, path, &child, Some(c), pacer, sink);
            path.pop();
        }
    } else {
        (sink.on_changed)(path);
        sink.out.changed_count += 1;
        sink.out.opened += 1;
        let mut names = crate::sys::list_subfolders(path).unwrap_or_default();
        names.sort();
        // The names are packed into one buffer (a name holds no NUL) and the strings given back at once: a folder with
        // 30,000 children held 30,000 allocations for the whole walk below it.
        let mut packed: Vec<u8> = Vec::with_capacity(names.iter().map(|n| n.len() + 1).sum());
        for n in &names {
            packed.extend_from_slice(n.as_bytes());
            packed.push(0);
        }
        drop(names);
        let kids: Vec<usize> = old_idx.map(|o| old.children(o)).unwrap_or_default();
        for n in packed.split(|&b| b == 0).filter(|n| !n.is_empty()) {
            let n = String::from_utf8_lossy(n);
            let n: &str = &n;
            let known = kids
                .binary_search_by(|&k| old.name(k).cmp(n.as_bytes()))
                .ok()
                .map(|p| kids[p]);
            path.push(n);
            visit(k, fresh, path, n, known, pacer, sink);
            path.pop();
        }
    }
    fresh.end[me] = fresh.len() as u32;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_rest(p: &mut Pacer) {
        p.slice_ms = u64::MAX;
    }

    #[test]
    fn a_repeat_pass_with_no_change_builds_no_second_tree() {
        let root = std::env::temp_dir().join(format!("sj-keep-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["a/x", "b"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest) = (|| false, || ());
        let mut w = Walker::new();
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        assert_eq!(w.pass(&r, &mut pacer).folders, 4);
        let before = w.tree.mtime.as_ptr();
        let again = w.pass(&r, &mut pacer);
        assert_eq!(
            (again.folders, again.changed_count, again.opened),
            (4, 0, 0)
        );
        assert_eq!(w.tree.mtime.as_ptr(), before);
        // A change is still found, by the rebuild.
        fs::create_dir(root.join("a/x/new")).unwrap();
        let got = w.pass(&r, &mut pacer);
        assert_eq!(got.folders, 5);
        assert_eq!(
            got.changed,
            vec![format!("{r}/a/x"), format!("{r}/a/x/new")]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn apply_reads_only_the_dirty_folders() {
        let root = std::env::temp_dir().join(format!("sj-apply-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in ["a/x", "a/y", "b/z"] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest) = (|| false, || ());
        let mut w = Walker::new();
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        assert_eq!(w.pass(&r, &mut pacer).folders, 6);
        // A new folder under a, and a change in b that the event stream names; a folder it does not name stays.
        fs::create_dir(root.join("a/new")).unwrap();
        let dirty = vec![format!("{r}/a"), "/elsewhere".to_string()];
        let got = w.apply(&r, &dirty, &mut pacer);
        assert_eq!(got.folders, 7);
        assert_eq!(got.opened, 2);
        assert_eq!(got.changed, vec![format!("{r}/a"), format!("{r}/a/new")]);
        // A change the stream did not name is not seen by apply, and is seen by the next full pass.
        fs::create_dir(root.join("b/late")).unwrap();
        assert_eq!(w.apply(&r, &[], &mut pacer).folders, 7);
        assert_eq!(w.pass(&r, &mut pacer).folders, 8);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_trees_repositories_are_the_ones_the_finder_names() {
        let root = std::env::temp_dir().join(format!("sj-repos-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for d in [
            "a/.git",
            "b/c/.git",
            "b/plain",
            "b/c/deep/.git",
            "d/e/f/.git",
            ".hid/.git",
            "node_modules/.git",
            "g/node_modules/.git",
            "wt",
        ] {
            fs::create_dir_all(root.join(d)).unwrap();
        }
        // A worktree's `.git` is a file: no repository, and it is no folder in the tree.
        fs::write(root.join("wt/.git"), "gitdir: x").unwrap();
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest) = (|| false, || ());
        let mut w = Walker::new();
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        assert_eq!(w.repos().count(), 0);
        w.pass(&r, &mut pacer);
        let mut got: Vec<String> = w.repos().collect();
        let mut want = crate::find::find_code_repos(std::slice::from_ref(&r)).found;
        got.sort();
        want.sort();
        assert_eq!(got, want);
        assert_eq!(got, vec![format!("{r}/a"), format!("{r}/b/c")]);
        let _ = fs::remove_dir_all(&root);
    }
}
