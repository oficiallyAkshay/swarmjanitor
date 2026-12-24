//! Trial: wait on the macOS memory pressure event with no polling.
//! Prints one line per event. Stays asleep in the dispatch loop between events.
#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::c_void;

    extern "C" {
        static _dispatch_source_type_memorypressure: u8;
        static _dispatch_main_q: u8;
        fn dispatch_source_create(
            ty: *const u8,
            handle: usize,
            mask: usize,
            queue: *const u8,
        ) -> *mut c_void;
        fn dispatch_set_context(obj: *mut c_void, ctx: *mut c_void);
        fn dispatch_source_set_event_handler_f(src: *mut c_void, h: extern "C" fn(*mut c_void));
        fn dispatch_source_get_data(src: *mut c_void) -> usize;
        fn dispatch_resume(obj: *mut c_void);
        fn dispatch_main() -> !;
    }

    const NORMAL: usize = 1;
    const WARN: usize = 2;
    const CRITICAL: usize = 4;

    extern "C" fn on_event(src: *mut c_void) {
        // SAFETY: src is the live source this handler was set on.
        let d = unsafe { dispatch_source_get_data(src) };
        let name = match d {
            CRITICAL => "critical",
            WARN => "warn",
            NORMAL => "normal",
            _ => "other",
        };
        println!(
            "event {name} at cpu {:.1} ms peak rss {:.2} MB",
            swarmjanitor::cpu_ms(),
            swarmjanitor::peak_rss_bytes() as f64 / 1048576.0
        );
    }

    pub fn main() {
        // SAFETY: plain libdispatch calls; the source lives for the whole process.
        unsafe {
            let src = dispatch_source_create(
                &_dispatch_source_type_memorypressure,
                0,
                NORMAL | WARN | CRITICAL,
                &_dispatch_main_q,
            );
            assert!(!src.is_null());
            dispatch_set_context(src, src);
            dispatch_source_set_event_handler_f(src, on_event);
            dispatch_resume(src);
            println!("waiting at cpu {:.1} ms", swarmjanitor::cpu_ms());
            dispatch_main();
        }
    }
}

#[cfg(target_os = "macos")]
fn main() {
    imp::main()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("pressure: macOS only");
}
