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

/// Entries in one block of a column. A column grows by whole blocks that are never copied or freed, so a tree that
/// is built leaves no vector that doubled and was given back: the heap above the finished tree is its last blocks.
const BLOCK: usize = 8192;
/// Bytes in one block of names. A name never crosses a block (a name is at most `u16::MAX` bytes).
const NAME_BLOCK: usize = 1 << 16;

#[derive(Debug, Default)]
struct Col<T> {
    blocks: Vec<Vec<T>>,
    len: usize,
}

impl<T: Copy> Col<T> {
    fn push(&mut self, v: T) {
        if self.len.is_multiple_of(BLOCK) {
            self.blocks.push(Vec::with_capacity(BLOCK));
        }
        if let Some(b) = self.blocks.last_mut() {
            b.push(v);
        }
        self.len += 1;
    }

    fn get(&self, i: usize) -> T {
        self.blocks[i / BLOCK][i % BLOCK]
    }

    fn set(&mut self, i: usize, v: T) {
        self.blocks[i / BLOCK][i % BLOCK] = v;
    }

    /// Gives back the unused tail of the last block.
    fn shrink(&mut self) {
        if let Some(b) = self.blocks.last_mut() {
            b.shrink_to_fit();
        }
        self.blocks.shrink_to_fit();
    }

    fn bytes(&self) -> usize {
        self.blocks.iter().map(|b| b.capacity()).sum::<usize>() * std::mem::size_of::<T>()
    }
}

#[derive(Debug, Default)]
struct Tree {
    name_off: Col<u32>,
    end: Col<u32>,
    mtime: Col<u32>,
    names: Vec<Vec<u8>>,
}

impl Tree {
    fn push(&mut self, name: &str, mtime: u32) -> usize {
        let i = self.mtime.len;
        let b = name.as_bytes();
        if self
            .names
            .last()
            .is_none_or(|l| l.len() + b.len() > NAME_BLOCK)
        {
            self.names.push(Vec::with_capacity(NAME_BLOCK));
        }
        let at = (self.names.len() - 1) * NAME_BLOCK + self.names.last().map_or(0, |l| l.len());
        if let Some(l) = self.names.last_mut() {
            l.extend_from_slice(b);
        }
        self.name_off.push(at as u32);
        self.end.push(0);
        self.mtime.push(mtime);
        i
    }

    fn name(&self, i: usize) -> &[u8] {
        // Names lie end to end inside a block, so a name ends where the next one in the same block begins,
        // or at the end of its block.
        let o = self.name_off.get(i) as usize;
        let blk = o / NAME_BLOCK;
        let to = if i + 1 < self.len() && self.name_off.get(i + 1) as usize / NAME_BLOCK == blk {
            self.name_off.get(i + 1) as usize % NAME_BLOCK
        } else {
            self.names[blk].len()
        };
        &self.names[blk][o % NAME_BLOCK..to]
    }

    fn children(&self, i: usize) -> Vec<usize> {
        let mut out = Vec::new();
        let mut j = i + 1;
        while j < self.end.get(i) as usize {
            out.push(j);
            j = self.end.get(j) as usize;
        }
        out
    }

    fn len(&self) -> usize {
        self.mtime.len
    }

    /// Gives back the unused tail of the last block of each column once a tree is built.
    fn shrink(&mut self) {
        self.name_off.shrink();
        self.end.shrink();
        self.mtime.shrink();
        if let Some(l) = self.names.last_mut() {
            l.shrink_to_fit();
        }
        self.names.shrink_to_fit();
    }

    /// Bytes this tree holds, for the memory note.
    fn bytes(&self) -> usize {
        self.names.iter().map(|b| b.capacity()).sum::<usize>()
            + self.name_off.bytes()
            + self.end.bytes()
            + self.mtime.bytes()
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

/// A folder's time folded to 32 bits (the high half of its nanoseconds xor the low half): half the bytes of the time
/// itself for each folder. Two different times that fold alike would hide one change until the next change of that
/// folder (one in 2^32 for a change); a folder's time never goes unnoticed for any other reason.
fn mtime_ns(m: &fs::Metadata) -> u32 {
    let ns = m
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(m.mtime_nsec()) as u64;
    (ns ^ (ns >> 32)) as u32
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
        let old = std::mem::take(&mut self.tree);
        let mut fresh = Tree::default();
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
    if !meta.is_dir() || mtime_ns(&meta) != t.mtime.get(i) {
        return false;
    }
    let mut j = i + 1;
    while j < t.end.get(i) as usize {
        path.push(String::from_utf8_lossy(t.name(j)).as_ref());
        let ok = unchanged(t, j, path, pacer);
        path.pop();
        if !ok {
            return false;
        }
        j = t.end.get(j) as usize;
    }
    true
}

/// Copies the known subtree at `o` into `fresh` as it stands, with no system call.
fn copy_subtree(old: &Tree, fresh: &mut Tree, o: usize) {
    let base = fresh.len();
    let end = old.end.get(o) as usize;
    for i in o..end {
        let me = fresh.push(&String::from_utf8_lossy(old.name(i)), old.mtime.get(i));
        fresh
            .end
            .set(me, (base + old.end.get(i) as usize - o) as u32);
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
    let same = old_idx.is_some_and(|o| old.mtime.get(o) == mt);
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
        let mut names = crate::sys::list_subfolders_packed(path).unwrap_or_default();
        names.sort();
        let kids: Vec<usize> = old_idx.map(|o| old.children(o)).unwrap_or_default();
        for n in names.sorted() {
            let known = kids
                .binary_search_by(|&k| old.name(k).cmp(n.as_bytes()))
                .ok()
                .map(|p| kids[p]);
            path.push(n);
            visit(k, fresh, path, n, known, pacer, sink);
            path.pop();
        }
    }
    fresh.end.set(me, fresh.len() as u32);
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
        let before = w.tree.mtime.blocks[0].as_ptr();
        let again = w.pass(&r, &mut pacer);
        assert_eq!(
            (again.folders, again.changed_count, again.opened),
            (4, 0, 0)
        );
        assert_eq!(w.tree.mtime.blocks[0].as_ptr(), before);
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
    fn a_tree_costs_twelve_bytes_a_folder_and_a_rebuild_never_grows_its_columns() {
        let root = std::env::temp_dir().join(format!("sj-bytes-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for i in 0..40 {
            fs::create_dir_all(root.join(format!("d{i:02}/x"))).unwrap();
        }
        let r = root.to_str().unwrap().to_string();
        let (mut hot, mut rest) = (|| false, || ());
        let mut w = Walker::new();
        let mut pacer = Pacer::new(&mut hot, &mut rest);
        no_rest(&mut pacer);
        let n = w.pass(&r, &mut pacer).folders;
        // Three columns of 4 bytes (name offset, end, folded time) and the names: nothing wider.
        let names = |t: &Tree| t.names.iter().map(|b| b.len()).sum::<usize>();
        assert_eq!(w.tree.bytes(), n * 12 + names(&w.tree));
        // A rebuild holds no slack either: the columns grow in blocks, never by doubling.
        fs::create_dir(root.join("d00/x/new")).unwrap();
        let again = w.pass(&r, &mut pacer);
        assert_eq!(again.folders, n + 1);
        assert_eq!(w.tree.bytes(), (n + 1) * 12 + names(&w.tree));
        // A change of a folder's time is still seen, through the folded time.
        fs::create_dir(root.join("d01/x/new")).unwrap();
        assert_eq!(w.pass(&r, &mut pacer).changed_count, 2);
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
}
