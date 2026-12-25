//! The macOS file event stream (FSEvents), folder level. The stream names the folders whose entries changed, so a
//! repeat pass reads those and stats no other folder (`docs/rust.md`, "the file event stream").

use std::ffi::{c_void, CString};
use std::os::raw::c_char;
use std::sync::{Arc, Mutex};

/// Event flag: the kernel dropped events, so the subtree named must be walked in full.
pub const MUST_SCAN_SUB_DIRS: u32 = 0x01;
/// Start from now, with no replay.
pub const SINCE_NOW: u64 = u64::MAX;

const UTF8: u32 = 0x0800_0100;
const NO_DEFER: u32 = 0x02;
/// Stream flag `kFSEventStreamCreateFlagFileEvents`: one event for each file, with its own flags.
const FILE_EVENTS: u32 = 0x10;
/// Event flag `kFSEventStreamEventFlagItemIsFile`: the path is a file, not a folder.
pub const ITEM_IS_FILE: u32 = 0x0001_0000;

/// One folder the stream named.
pub struct Event<'a> {
    pub path: &'a str,
    pub flags: u32,
    pub id: u64,
}

type Handler = Box<dyn FnMut(&[Event]) + Send>;
type Shared = Mutex<Handler>;
type Callback =
    extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[repr(C)]
struct StreamContext {
    version: isize,
    info: *mut c_void,
    retain: extern "C" fn(*const c_void) -> *const c_void,
    release: extern "C" fn(*const c_void),
    copy_description: *const c_void,
}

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
    fn CFRelease(cf: *const c_void);
}

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn FSEventStreamCreate(
        alloc: *const c_void,
        cb: Callback,
        ctx: *mut StreamContext,
        paths: *const c_void,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamSetDispatchQueue(stream: *mut c_void, queue: *mut c_void);
    fn FSEventStreamStart(stream: *mut c_void) -> u8;
    fn FSEventStreamStop(stream: *mut c_void);
    fn FSEventStreamInvalidate(stream: *mut c_void);
    fn FSEventStreamRelease(stream: *mut c_void);
    fn FSEventStreamGetLatestEventId(stream: *mut c_void) -> u64;
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_release(obj: *mut c_void);
}

/// The stream holds one reference to the handler; these two keep it alive until the stream is released, so a
/// callback that is running while the stream is dropped never reads freed memory.
extern "C" fn retain(info: *const c_void) -> *const c_void {
    // SAFETY: `info` is the pointer `Arc::into_raw` gave in `Stream::start`, and a reference is still held.
    unsafe { Arc::increment_strong_count(info as *const Shared) };
    info
}

extern "C" fn release(info: *const c_void) {
    // SAFETY: as above; this gives back one reference taken by `retain` or by `start`.
    unsafe { Arc::decrement_strong_count(info as *const Shared) };
}

extern "C" fn on_events(
    _stream: *const c_void,
    info: *mut c_void,
    n: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
) {
    // SAFETY: without the CFTypes flag the stream hands over `n` NUL-ended path strings, `n` flags and `n` ids, all
    // live for this call; `info` is the handler pointer of `start`, kept alive by `retain`.
    let (paths, flags, ids, handler) = unsafe {
        (
            std::slice::from_raw_parts(paths as *const *const c_char, n),
            std::slice::from_raw_parts(flags, n),
            std::slice::from_raw_parts(ids, n),
            &*(info as *const Shared),
        )
    };
    let events = decode(paths, flags, ids);
    if let Ok(mut h) = handler.lock() {
        h(&events);
    }
}

fn decode<'a>(paths: &[*const c_char], flags: &[u32], ids: &[u64]) -> Vec<Event<'a>> {
    let mut out = Vec::with_capacity(paths.len());
    for i in 0..paths.len() {
        // SAFETY: each pointer is a NUL-ended string that lives as long as the callback.
        let bytes = unsafe { std::ffi::CStr::from_ptr(paths[i]) }.to_bytes();
        if let Ok(path) = std::str::from_utf8(bytes) {
            out.push(Event {
                path,
                flags: flags[i],
                id: ids[i],
            });
        }
    }
    out
}

/// A running stream. Dropping it stops the stream.
pub struct Stream {
    stream: *mut c_void,
    queue: *mut c_void,
}

// SAFETY: the pointers are used only by `latest_id` and `drop`, which FSEvents allows from any thread.
unsafe impl Send for Stream {}

impl Stream {
    /// Listens to `root` and everything under it. `since` is `SINCE_NOW` or an event id kept from an earlier run
    /// (the stream replays what happened meanwhile). `latency` is the seconds the stream waits to batch events.
    /// `handler` runs on a private queue, one batch at a time. `None` when the stream cannot start.
    pub fn start(root: &str, since: u64, latency: f64, handler: Handler) -> Option<Stream> {
        Stream::start_with(root, since, latency, NO_DEFER, handler)
    }

    /// As `start`, at file level: the stream names each file that changed (flag `ITEM_IS_FILE`) as well as folders.
    pub fn start_files(root: &str, since: u64, latency: f64, handler: Handler) -> Option<Stream> {
        Stream::start_with(root, since, latency, NO_DEFER | FILE_EVENTS, handler)
    }

    fn start_with(
        root: &str,
        since: u64,
        latency: f64,
        flags: u32,
        handler: Handler,
    ) -> Option<Stream> {
        let c = CString::new(root).ok()?;
        let info = Arc::into_raw(Arc::new(Mutex::new(handler))) as *mut c_void;
        let mut ctx = StreamContext {
            version: 0,
            info,
            retain,
            release,
            copy_description: std::ptr::null(),
        };
        // SAFETY: plain CoreFoundation and FSEvents calls. The path string and array are released after the stream
        // copies them; the stream owns the reference to `info` that `into_raw` made, and gives it back through
        // `release` when it is released; the queue is released in `drop`.
        unsafe {
            let s = CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8);
            let arr = CFArrayCreate(std::ptr::null(), &s, 1, &kCFTypeArrayCallBacks);
            let stream = FSEventStreamCreate(
                std::ptr::null(),
                on_events,
                &mut ctx,
                arr,
                since,
                latency,
                flags,
            );
            CFRelease(arr);
            CFRelease(s);
            if stream.is_null() {
                release(info);
                return None;
            }
            // The stream took its own reference in `retain`; give back the one `into_raw` made.
            release(info);
            let queue = dispatch_queue_create(c"swarmjanitor.fsevents".as_ptr(), std::ptr::null());
            FSEventStreamSetDispatchQueue(stream, queue);
            if FSEventStreamStart(stream) == 0 {
                FSEventStreamInvalidate(stream);
                FSEventStreamRelease(stream);
                dispatch_release(queue);
                return None;
            }
            Some(Stream { stream, queue })
        }
    }

    /// The newest event id the stream has seen: keep it, and pass it as `since` after a restart.
    pub fn latest_id(&self) -> u64 {
        // SAFETY: `stream` is live until `drop`.
        unsafe { FSEventStreamGetLatestEventId(self.stream) }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: stop, invalidate and release in the order the API asks; each is called once on a live stream.
        unsafe {
            FSEventStreamStop(self.stream);
            FSEventStreamInvalidate(self.stream);
            FSEventStreamRelease(self.stream);
            dispatch_release(self.queue);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    #[test]
    fn decodes_a_captured_batch() {
        let a = CString::new("/t/a").unwrap();
        let b = CString::new("/t/b").unwrap();
        let paths = [a.as_ptr(), b.as_ptr()];
        let ev = decode(&paths, &[0, MUST_SCAN_SUB_DIRS], &[7, 9]);
        assert_eq!(ev.len(), 2);
        assert_eq!((ev[0].path, ev[0].id), ("/t/a", 7));
        assert_eq!((ev[1].flags, ev[1].id), (MUST_SCAN_SUB_DIRS, 9));
    }
}
