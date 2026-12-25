//! Part 4 (walk): the disk walk and its cache.
//!
//! The walk keeps one record for each folder it saw: the folder's name, a 32-bit hash of its own modification time
//! (with its nanoseconds, mixed with the folder's place in the tree) and where its subtree ends. Folders are stored depth first, children sorted by name, so the children of folder `i` are
//! `i + 1`, then `end[i + 1]`, and so on, and no path is kept: a path is built while the walk goes down. A pass
//! reads one `lstat` for each known folder and opens a folder (`read_dir`) only when its time changed; a pass with
//! nothing changed opens nothing. A folder's time changes when an entry of it is added, removed or renamed, so a
//! file written deeper down is not seen by this pass (docs/rust.md, "Walk pass that reads folder times only").
//!
//! The walk rests as Node does: after each slice of work (`SLICE_MS`) it rests (`WALK_REST_MS`), and it waits
//! while memory is hot, before each folder, so it adds nothing to the pressure. Single thread.
//!
//! A match of the time hash only decides whether the walk opens a folder again. It is never proof that a folder is
//! unused: the judge reads the folder fresh, with its exact time, before anything is removed (`lookread::judge_folder`).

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
    mhash: Vec<u32>,
    names: Vec<u8>,
}

impl Tree {
    fn push(&mut self, name: &str, mhash: u32) -> usize {
        let i = self.mhash.len();
        let b = name.as_bytes();
        // A name longer than a u16 cannot occur in a path component; the root is cut and is never compared.
        let len = b.len().min(u16::MAX as usize);
        // Grow by an eighth, not by doubling: a doubled vector holds up to twice what it needs, and on a tree of
        // 176,000 folders that slack was about 2 MB of the footprint.
        if self.mhash.len() == self.mhash.capacity() {
            let more = self.mhash.len() / 8 + 1024;
            self.name_off.reserve_exact(more);
            self.name_len.reserve_exact(more);
            self.end.reserve_exact(more);
            self.mhash.reserve_exact(more);
        }
        if self.names.capacity() - self.names.len() < len {
            self.names.reserve_exact(self.names.len() / 8 + 4096 + len);
        }
        self.name_off.push(self.names.len() as u32);
        self.name_len.push(len as u16);
        self.names.extend_from_slice(&b[..len]);
        self.end.push(0);
        self.mhash.push(mhash);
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
        self.mhash.len()
    }

    /// Gives back the growth slack of the columns once a tree is built (a column that doubled holds up to twice its use).
    fn shrink(&mut self) {
        self.name_off.shrink_to_fit();
        self.name_len.shrink_to_fit();
        self.end.shrink_to_fit();
        self.mhash.shrink_to_fit();
        self.names.shrink_to_fit();
    }

    /// Bytes this tree holds, for the memory note.
    fn bytes(&self) -> usize {
        self.names.capacity()
            + self.name_off.capacity() * 4
            + self.name_len.capacity() * 2
            + self.end.capacity() * 4
            + self.mhash.capacity() * 4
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

/// Where a folder sits: a hash of its path from the root, built name by name on the way down (FNV-1a), so a folder
/// keeps its place when folders before it come or go.
pub fn path_hash(parent: u64, name: &[u8]) -> u64 {
    let mut h = parent;
    for b in name.iter().chain(std::iter::once(&b'/')) {
        h = (h ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// The hash of the root folder's path.
pub fn root_hash(root: &str) -> u64 {
    path_hash(0xcbf2_9ce4_8422_2325, root.as_bytes())
}

/// What the tree keeps of a folder's time: 32 bits of the full time in nanoseconds mixed with the folder's place, so
/// one time shared by many folders is not one hash. Two times can share it (1 in 4 billion); that only makes the walk
/// skip a reopen, and the judge reads the folder fresh before anything is removed.
pub fn time_hash(place: u64, ns: i64) -> u32 {
    let mut x = place ^ (ns as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((x ^ (x >> 31)) >> 32) as u32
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
        let rh = root_hash(root);
        if old_root.is_some() && unchanged(&self.tree, 0, &mut PathBuf::from(root), rh, pacer) {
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
        visit(
            &k,
            &mut fresh,
            &mut path,
            Place {
                name: root,
                hash: rh,
            },
            old_root,
            pacer,
            &mut sink,
        );
        fresh.shrink();
        out.folders = fresh.len();
        fresh.shrink();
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
        visit(
            &k,
            &mut fresh,
            &mut path,
            Place {
                name: root,
                hash: root_hash(root),
            },
            Some(0),
            pacer,
            &mut sink,
        );
        out.changed = changed;
        out.folders = fresh.len();
        self.tree = fresh;
        out
    }
}

/// True when folder `i` and every known folder under it still has the time the tree holds. Reads, never writes.
fn unchanged(t: &Tree, i: usize, path: &mut PathBuf, place: u64, pacer: &mut Pacer) -> bool {
    pacer.before_folder();
    let Ok(meta) = fs::symlink_metadata(&*path) else {
        return false;
    };
    if !meta.is_dir() || time_hash(place, mtime_ns(&meta)) != t.mhash[i] {
        return false;
    }
    let mut j = i + 1;
    while j < t.end[i] as usize {
        path.push(String::from_utf8_lossy(t.name(j)).as_ref());
        let ok = unchanged(t, j, path, path_hash(place, t.name(j)), pacer);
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
        let me = fresh.push(&String::from_utf8_lossy(old.name(i)), old.mhash[i]);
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

/// A folder's name and the hash of its place in the tree.
struct Place<'a> {
    name: &'a str,
    hash: u64,
}

fn visit(
    k: &Known,
    fresh: &mut Tree,
    path: &mut PathBuf,
    place: Place,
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
    let mh = time_hash(place.hash, mtime_ns(&meta));
    let me = fresh.push(place.name, mh);
    let same = old_idx.is_some_and(|o| old.mhash[o] == mh);
    if same {
        // Nothing was added, removed or renamed here: the known children stand, and each is looked at.
        let o = old_idx.unwrap_or(0);
        for c in old.children(o) {
            let child = String::from_utf8_lossy(old.name(c)).into_owned();
            path.push(&child);
            visit(
                k,
                fresh,
                path,
                Place {
                    name: &child,
                    hash: path_hash(place.hash, old.name(c)),
                },
                Some(c),
                pacer,
                sink,
            );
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
            visit(
                k,
                fresh,
                path,
                Place {
                    name: &n,
                    hash: path_hash(place.hash, n.as_bytes()),
                },
                known,
                pacer,
                sink,
            );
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
        let before = w.tree.mhash.as_ptr();
        let again = w.pass(&r, &mut pacer);
        assert_eq!(
            (again.folders, again.changed_count, again.opened),
            (4, 0, 0)
        );
        assert_eq!(w.tree.mhash.as_ptr(), before);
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
    fn a_time_hash_depends_on_the_whole_time_and_the_place() {
        let p = path_hash(root_hash("/r"), b"a");
        assert_ne!(time_hash(p, 5), time_hash(p, 5 + 1_000_000_000));
        assert_ne!(time_hash(p, 5), time_hash(p, 6));
        assert_ne!(
            time_hash(p, 5),
            time_hash(path_hash(root_hash("/r"), b"b"), 5)
        );
        assert_eq!(time_hash(p, 5), time_hash(p, 5));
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
    fn a_repeat_pass_with_nothing_changed_builds_no_second_tree() {
        let root = std::env::temp_dir().join(format!("sj-same-{}", std::process::id()));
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
        assert!(unchanged(
            &w.tree,
            0,
            &mut PathBuf::from(&r),
            root_hash(&r),
            &mut pacer
        ));
        let same = w.pass(&r, &mut pacer);
        assert_eq!((same.folders, same.opened, same.changed.len()), (6, 0, 0));
        // A folder made, then one removed: the in-place check fails and the full pass sees each.
        fs::create_dir(root.join("a/x/deep")).unwrap();
        assert!(!unchanged(
            &w.tree,
            0,
            &mut PathBuf::from(&r),
            root_hash(&r),
            &mut pacer
        ));
        assert_eq!(w.pass(&r, &mut pacer).folders, 7);
        fs::remove_dir_all(root.join("b/z")).unwrap();
        assert!(!unchanged(
            &w.tree,
            0,
            &mut PathBuf::from(&r),
            root_hash(&r),
            &mut pacer
        ));
        assert_eq!(w.pass(&r, &mut pacer).folders, 6);
        let _ = fs::remove_dir_all(&root);
    }
}
