//! The macOS file event stream (FSEvents) as a source for an `EventSink`. Not built or run on Linux: it needs a Mac
//! (docs/rust.md, OSS-5600). The stream runs on its own dispatch queue, so the one-second watch of the loop is not
//! blocked; its callback only copies the paths into the sink.

use crate::events::EventSink;
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::Arc;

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
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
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
}

const UTF8: u32 = 0x0800_0100;
const NO_DEFER: u32 = 0x02;
const SINCE_NOW: u64 = u64::MAX;

extern "C" fn on_events(
    _s: *const c_void,
    info: *mut c_void,
    n: usize,
    paths: *mut c_void,
    flags: *const u32,
    ids: *const u64,
) {
    // SAFETY: `info` is the `Arc<EventSink>` leaked in `start`; the stream hands over `n` NUL-ended paths (no
    // CFTypes flag, so a C array of C strings), `n` flags and `n` ids, valid for the call.
    unsafe {
        let sink = &*(info as *const EventSink);
        let paths = std::slice::from_raw_parts(paths as *const *const c_char, n);
        let flags = std::slice::from_raw_parts(flags, n);
        let ids = std::slice::from_raw_parts(ids, n);
        let batch: Vec<(String, u32, u64)> = (0..n)
            .map(|i| {
                (
                    CStr::from_ptr(paths[i]).to_string_lossy().into_owned(),
                    flags[i],
                    ids[i],
                )
            })
            .collect();
        sink.push(&batch);
    }
}

/// Starts a stream over `root` that fills `sink`; `since` is a stored event id to replay from, or `None` for now.
/// The stream lives until the process ends. False when the stream cannot be made or started.
pub fn start(root: &str, since: Option<u64>, sink: Arc<EventSink>) -> bool {
    let Ok(c) = CString::new(root) else {
        return false;
    };
    // SAFETY: plain CoreFoundation and FSEvents calls; the sink is leaked on purpose so the callback's pointer never
    // dangles, and the path array and the stream live for the whole process.
    unsafe {
        let s = CFStringCreateWithCString(std::ptr::null(), c.as_ptr(), UTF8);
        let arr = CFArrayCreate(std::ptr::null(), &s, 1, &kCFTypeArrayCallBacks);
        let mut ctx = StreamContext {
            version: 0,
            info: Arc::into_raw(sink) as *mut c_void,
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_description: std::ptr::null(),
        };
        let stream = FSEventStreamCreate(
            std::ptr::null(),
            on_events,
            &mut ctx,
            arr,
            since.unwrap_or(SINCE_NOW),
            1.0,
            NO_DEFER,
        );
        if stream.is_null() {
            return false;
        }
        let queue = dispatch_queue_create(c"swarmjanitor.events".as_ptr(), std::ptr::null());
        FSEventStreamSetDispatchQueue(stream, queue);
        FSEventStreamStart(stream) != 0
    }
}
