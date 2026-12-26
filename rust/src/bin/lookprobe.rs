//! Measures the loop's look on a Mac: `lookprobe <facts.json> <passes>`. Each pass is one turn of the loop that asks
//! the judge about every process (the process list and the protected list) and then one folder question (the working
//! folders and open files of every process, read through `lookloop::LookSource`, which reads a process again only when it
//! is new or its reading is older than `lookloop::FILES_TTL_MS`). Prints the CPU time of each part and the footprint at the end.
//! Trial program: it reads only (it is not the engine). Read the peak from outside as well, with `/usr/bin/time -l`.

#[cfg(target_os = "macos")]
mod mac {
    use std::ffi::c_int;

    extern "C" {
        fn proc_pid_rusage(pid: c_int, flavor: c_int, buffer: *mut std::ffi::c_void) -> c_int;
    }

    /// Footprint of this process in bytes, and its lifetime peak.
    pub fn own_footprint() -> (u64, u64) {
        let mut raw = [0u64; 48];
        // SAFETY: the buffer is 384 bytes, larger than rusage_info_v4.
        let rc =
            unsafe { proc_pid_rusage(std::process::id() as c_int, 4, raw.as_mut_ptr().cast()) };
        if rc != 0 {
            return (0, 0);
        }
        (raw[72 / 8], raw[240 / 8])
    }
}

#[cfg(target_os = "macos")]
fn main() {
    use swarmjanitor::cpu_ms;
    use swarmjanitor::lookloop::{read_proc_files, LookSource};
    let args: Vec<String> = std::env::args().collect();
    let facts = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("../src/facts.json");
    let passes: usize = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1);
    let mut source = LookSource::new(
        Some(facts.into()),
        swarmjanitor::current_uid(),
        &std::env::var("HOME").unwrap_or_default(),
    );
    let mut read = read_proc_files;
    for pass in 0..passes {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as i64);
        let c0 = cpu_ms();
        let procs = swarmjanitor::readings::processes_where(&|_| true);
        let c1 = cpu_ms();
        let judged = source.judge_processes(&procs, procs.clone());
        let c2 = cpu_ms();
        let before = source.files_read;
        let look = source.folder_look(&procs, now, &mut read);
        let c3 = cpu_ms();
        println!(
            "pass {pass} processes {} judged {} kept {} cwds {} open_paths {} unreadable {} files_read {} cpu_ms list {:.2} process_question {:.2} folder_look {:.2} total {:.2}",
            procs.len(),
            judged.asked,
            judged.kept,
            look.cwds.as_ref().map_or(0, Vec::len),
            look.open_paths.as_ref().map_or(0, Vec::len),
            look.unreadable_may_be_in,
            source.files_read - before,
            c1 - c0,
            c2 - c1,
            c3 - c2,
            c3 - c0
        );
    }
    let (now, peak) = mac::own_footprint();
    println!(
        "passes {passes} cpu_ms_total {:.1} footprint_bytes {now} peak_footprint_bytes {peak}",
        cpu_ms()
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("lookprobe reads the Mac's processes and runs on macOS only");
    std::process::exit(2);
}
