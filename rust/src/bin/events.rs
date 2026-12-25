//! Trial: learn which folders changed from the macOS file event stream, with no walk and no stat of every folder.
//!
//! events watch <root> <seconds> [since]   listen for that long, then print counts, CPU and peak memory;
//!                                          [since] is an event id kept from an earlier run (replays what was missed)
//! events touch <root> <count>              add a file to <count> folders of the tree (run in another process, so
//!                                          the writer's CPU is not counted as the watcher's)
//!
//! Use the tree that `walk gen <root> <folders>` makes.
use std::ffi::{c_void, CString};
use std::fs;
use std::os::raw::c_char;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_description: *const c_void,
}

type Callback =
    extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFTypeArrayCallBacks: u8;
    fn CFStringCreateWithCString(alloc: *const c_void, s: *const c_char, enc: u32)
        -> *const c_void;
    fn CFArrayCreate(
        alloc: *const c_void,
        vals: *const *const c_void,
        n: isize,
        cb: *const u8,
    ) -> *const c_void;
}

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    static _dispatch_main_q: u8;
    fn FSEventStreamCreate(
        alloc: *const c_void,
        cb: Callback,
        ctx: *mut StreamContext,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *const u8);
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
    fn FSEventStreamGetLatestEventId(stream: *mut c_void) -> u64;
    fn dispatch_main() -> !;
}

const UTF8: u32 = 0x0800_0100;
const NO_DEFER: u32 = 0x02;
const MUST_SCAN_SUB_DIRS: u32 = 0x01;
const SINCE_NOW: u64 = u64::MAX;
const LATENCY_SECONDS: f64 = 1.0;

static EVENTS: AtomicU64 = AtomicU64::new(0);
static BATCHES: AtomicU64 = AtomicU64::new(0);
static RESCANS: AtomicU64 = AtomicU64::new(0);
static LAST_ID: AtomicU64 = AtomicU64::new(0);

extern "C" fn on_events(
    _s: *const c_void,
    _i: *mut c_void,
    n: usize,
    _paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
) {
    // SAFETY: the stream hands over n flags and n ids; the paths are folder paths the engine would mark dirty.
    let (flags, ids) = unsafe {
        (
            std::slice::from_raw_parts(flags, n),
            std::slice::from_raw_parts(ids, n),
        )
    };
    EVENTS.fetch_add(n as u64, Ordering::Relaxed);
    BATCHES.fetch_add(1, Ordering::Relaxed);
    RESCANS.fetch_add(
        flags
            .iter()
            .filter(|f| *f & MUST_SCAN_SUB_DIRS != 0)
            .count() as u64,
        Ordering::Relaxed,
    );
    LAST_ID.store(*ids.iter().max().unwrap_or(&0), Ordering::Relaxed);
}

fn watch(root: &Path, seconds: u64, since: u64) {
    let c = CString::new(root.to_str().unwrap()).unwrap();
    // SAFETY: plain CoreFoundation and FSEvents calls; the stream and its path array live for the whole process.
    unsafe {
        let s = CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8);
        let arr = CFArrayCreate(std::ptr::null(), &s, 1, &kCFTypeArrayCallBacks);
        let mut ctx = StreamContext {
            version: 0,
            info: std::ptr::null_mut(),
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
        };
        let stream = FSEventStreamCreate(
            std::ptr::null(),
            on_events,
            &mut ctx,
            arr,
            since,
            LATENCY_SECONDS,
            NO_DEFER,
        );
        assert!(!stream.is_null());
        FSEventStreamSetDispatchQueue(stream, &_dispatch_main_q);
        assert!(FSEventStreamStart(stream) != 0);
        let addr = stream as usize;
        let c0 = swarmjanitor::cpu_ms();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds));
            let id = FSEventStreamGetLatestEventId(addr as *mut c_void);
            println!(
                "watched {seconds} s: {} events in {} batches, {} rescans asked, last event id {}, cpu {:.1} ms, peak rss {:.2} MB",
                EVENTS.load(Ordering::Relaxed),
                BATCHES.load(Ordering::Relaxed),
                RESCANS.load(Ordering::Relaxed),
                id.max(LAST_ID.load(Ordering::Relaxed)),
                swarmjanitor::cpu_ms() - c0,
                swarmjanitor::peak_rss_bytes() as f64 / 1048576.0
            );
            std::process::exit(0);
        });
        dispatch_main();
    }
}

/// Folders of the tree, deepest levels first reached by a plain walk; only used by the writer.
fn folders(root: &Path, want: usize) -> Vec<PathBuf> {
    let mut out = vec![root.to_path_buf()];
    let mut i = 0;
    while i < out.len() && out.len() < want {
        if let Ok(rd) = fs::read_dir(&out[i]) {
            for e in rd.flatten() {
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                    out.push(e.path());
                }
            }
        }
        i += 1;
    }
    out
}

fn touch(root: &Path, count: usize) {
    let all = folders(root, 40_000);
    let n = all.len();
    for i in 0..count {
        let _ = fs::write(all[(i * 997 + 13) % n].join("e.txt"), format!("{i}"));
    }
    println!("touched {count} of {n} folders");
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    match a.get(1).map(String::as_str) {
        Some("watch") => watch(
            Path::new(&a[2]),
            a[3].parse().unwrap(),
            a.get(4).map(|s| s.parse().unwrap()).unwrap_or(SINCE_NOW),
        ),
        Some("touch") => touch(Path::new(&a[2]), a[3].parse().unwrap()),
        _ => {
            eprintln!("usage: events watch <root> <seconds> [since] | events touch <root> <count>")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_events_and_rescan_requests() {
        let flags = [0u32, MUST_SCAN_SUB_DIRS, 0];
        let ids = [7u64, 9, 8];
        on_events(
            std::ptr::null(),
            std::ptr::null_mut(),
            3,
            std::ptr::null_mut(),
            flags.as_ptr(),
            ids.as_ptr(),
        );
        assert_eq!(EVENTS.load(Ordering::Relaxed), 3);
        assert_eq!(BATCHES.load(Ordering::Relaxed), 1);
        assert_eq!(RESCANS.load(Ordering::Relaxed), 1);
        assert_eq!(LAST_ID.load(Ordering::Relaxed), 9);
    }
}
