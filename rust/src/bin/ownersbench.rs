//! Measures the desktop and transcript readers on a Mac: `ownersbench <sessions dir> <registry file> <history dir>
//! <store file> <looks>` builds the desktop reader, asks it about the folders of the history (the shape of a slow
//! pass), then looks again `looks` times, and prints the CPU time of each look and the footprint and the peak
//! footprint of its own process. Trial program: it reads only, and writes only the transcript list at `<store file>`.

use std::cell::RefCell;
use std::rc::Rc;
use swarmjanitor::cpu_ms;
use swarmjanitor::owners::desktop::{DesktopCache, DesktopOwner};
use swarmjanitor::owners::transcripts::Transcripts;
use swarmjanitor::owners::Item;

#[cfg(target_os = "macos")]
fn footprints() -> (u64, u64) {
    extern "C" {
        fn proc_pid_rusage(pid: i32, flavor: i32, buffer: *mut std::ffi::c_void) -> i32;
    }
    let mut raw = [0u64; 48];
    // SAFETY: the buffer is 384 bytes, larger than the 296 bytes of rusage_info_v4.
    let rc = unsafe { proc_pid_rusage(std::process::id() as i32, 4, raw.as_mut_ptr().cast()) };
    if rc != 0 {
        return (0, 0);
    }
    (raw[72 / 8], raw[240 / 8])
}

#[cfg(not(target_os = "macos"))]
fn footprints() -> (u64, u64) {
    (0, 0)
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 5 {
        eprintln!("usage: ownersbench <sessions dir> <registry> <history dir> <store> <looks>");
        std::process::exit(2);
    }
    let looks: usize = a[4].parse().unwrap_or(1);
    let asks: usize = a.get(5).and_then(|s| s.parse().ok()).unwrap_or(50);
    let mut transcripts = Transcripts::new(&a[2], Some(&a[3]));
    let mut cache = DesktopCache::default();
    let _ = &mut transcripts;
    let t = Rc::new(RefCell::new(transcripts));
    for n in 0..looks {
        let c0 = cpu_ms();
        let mut d = match DesktopOwner::new(&a[0], Some(&a[1]), &mut cache, t.clone()) {
            Ok(d) => d,
            Err(e) => {
                println!("desktop error {}", e.0);
                return;
            }
        };
        let c1 = cpu_ms();
        if std::env::var("LISTONLY").is_ok() {
            t.borrow_mut().short_scratches_of("none", &[]);
        }
        let mut answers = 0;
        for i in 0..asks {
            let it = Item {
                path: format!("/nowhere/{i}"),
                short_scratch: Some(format!("{:010}", i)),
                ..Item::default()
            };
            d.ask(&it);
            answers += 1;
        }
        t.borrow_mut().end_look();
        let (f, p) = footprints();
        println!(
            "look {n} desktop_ms {:.1} asks_ms {:.1} answers {answers} folders_read {} footprint {f} peak {p}",
            c1 - c0,
            cpu_ms() - c1,
            t.borrow().folders_read
        );
    }
}
