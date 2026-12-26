//! The folder pass leaves no growth garbage above its tree (OSS-6148): the columns of the tree grow in fixed blocks, so a
//! first pass allocates about the bytes the tree holds, not twice that through vectors that double and are freed.
//! A counting allocator sums the size of every block of 16 KB or more that the pass asks for (a block that size is
//! not reused by small asks). This is a Linux count of requested bytes, not a Mac footprint.

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs;
use std::sync::atomic::{AtomicUsize, Ordering};
use swarmjanitor::walk::{Pacer, Walker};

const BIG: usize = 16 * 1024;
static BIG_BYTES: AtomicUsize = AtomicUsize::new(0);

struct Count;

unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        if l.size() >= BIG {
            BIG_BYTES.fetch_add(l.size(), Ordering::Relaxed);
        }
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        if n >= BIG && n > l.size() {
            BIG_BYTES.fetch_add(n, Ordering::Relaxed);
        }
        System.realloc(p, l, n)
    }
}

#[global_allocator]
static A: Count = Count;

#[test]
fn a_first_pass_allocates_about_the_bytes_its_tree_holds() {
    let root = std::env::temp_dir().join(format!("sj-heap-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    for g in 0..1000 {
        for p in 0..30 {
            fs::create_dir_all(root.join(format!("g{g:03}/p{p:02}/.git"))).unwrap();
        }
    }
    let r = root.to_str().unwrap().to_string();
    let (mut hot, mut rest) = (|| false, || ());
    let mut pacer = Pacer::new(&mut hot, &mut rest);
    pacer.slice_ms = u64::MAX;
    let mut w = Walker::new();
    BIG_BYTES.store(0, Ordering::Relaxed);
    let got = w.pass_with(&r, &mut pacer, &mut |_| ());
    let asked = BIG_BYTES.load(Ordering::Relaxed);
    assert_eq!(got.folders, 1 + 1000 + 30_000 + 30_000);
    let held = w.bytes();
    assert!(held > 100_000, "tree holds {held}");
    assert!(
        asked * 100 <= held * 125,
        "the pass asked for {asked} bytes in blocks of 16 KB or more; the tree holds {held}"
    );
    let _ = fs::remove_dir_all(&root);
}
