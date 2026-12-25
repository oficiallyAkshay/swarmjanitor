//! Measures the process look on a Mac: `argsprobe <facts.json> <passes> [orphans]` lists the processes, reads the full command
//! line of each (with `orphans`, only of the loop's candidates: the user's own processes whose parent is launchd, each read once and kept by pid and start time, as the loop does) with `sysctl KERN_PROCARGS2`, matches it against the protected list and prints the CPU of each pass
//! and, at the end, the footprint and the peak footprint of its own process. Trial program: it reads only.
//! Read the peak from outside as well, with `/usr/bin/time -l`.

use swarmjanitor::readings::{command_line, orphan_of};
use swarmjanitor::{cpu_ms, current_uid, footprint_bytes};

/// The names of the protected list in `facts.json`, as the judge reads them.
fn protected_list(text: &str) -> Option<Vec<String>> {
    let j = swarmjanitor::json::parse(text)?;
    let swarmjanitor::json::Json::Arr(list) = j.get("protected")? else {
        return None;
    };
    Some(
        list.iter()
            .filter_map(|e| e.get("name").and_then(|n| n.as_str()).map(String::from))
            .collect(),
    )
}

#[cfg(target_os = "macos")]
fn main() {
    use swarmjanitor::judge::protected;
    use swarmjanitor::types::{Item, OwnerAnswer};
    let args: Vec<String> = std::env::args().collect();
    let facts = args
        .get(1)
        .map(String::as_str)
        .unwrap_or("../src/facts.json");
    let passes: usize = args.get(2).and_then(|a| a.parse().ok()).unwrap_or(1);
    let list = std::fs::read_to_string(facts)
        .ok()
        .and_then(|t| protected_list(&t));
    let orphans = args.get(3).is_some_and(|a| a == "orphans");
    let rule = orphan_of(current_uid());
    let mut cache = swarmjanitor::readings::CommandCache::default();
    let mut buf = vec![
        0u8;
        if passes == 0 {
            0
        } else {
            swarmjanitor::sys::arg_max()
        }
    ];
    for pass in 0..passes {
        let c0 = cpu_ms();
        let mut procs = swarmjanitor::readings::processes_where(&|p| !orphans || rule(p));
        let c1 = cpu_ms();
        let (mut read, mut unreadable, mut hits, mut longest) = (0usize, 0usize, 0usize, 0usize);
        if orphans {
            read = cache.fill(&mut procs);
            for p in &procs {
                longest = longest.max(p.command.len());
                if protected(
                    &Item::Process(p.clone(), OwnerAnswer::Unknown),
                    list.as_deref(),
                )
                .is_some()
                {
                    hits += 1;
                }
            }
        } else {
            for p in &procs {
                let Some(n) = swarmjanitor::sys::proc_args(p.pid, &mut buf) else {
                    unreadable += 1;
                    continue;
                };
                let Some(cmd) = command_line(&buf[..n]) else {
                    unreadable += 1;
                    continue;
                };
                read += 1;
                longest = longest.max(cmd.len());
                let mut q = p.clone();
                q.command = cmd;
                if protected(&Item::Process(q, OwnerAnswer::Unknown), list.as_deref()).is_some() {
                    hits += 1;
                }
            }
        }
        let c2 = cpu_ms();
        println!(
            "pass {pass} processes {} read {read} unreadable {unreadable} protected_hits {hits} longest {longest} cpu_ms list {:.2} args_and_match {:.2} total {:.2}",
            procs.len(),
            c1 - c0,
            c2 - c1,
            c2 - c0
        );
    }
    let (now, peak) = footprint_bytes().unwrap_or((0, 0));
    println!(
        "passes {passes} cpu_ms_total {:.1} footprint_bytes {now} peak_footprint_bytes {peak}",
        cpu_ms()
    );
}

#[cfg(not(target_os = "macos"))]
fn main() {
    let _ = (
        cpu_ms,
        protected_list,
        command_line,
        orphan_of,
        current_uid,
        footprint_bytes,
    );
    eprintln!("argsprobe reads the Mac's processes and runs on macOS only");
    std::process::exit(2);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_protected_list_gives_the_name_of_each_entry() {
        let t = r#"{"protected":[{"name":"apps","app":"*"},{"name":"engine"}]}"#;
        assert_eq!(
            protected_list(t),
            Some(vec!["apps".to_string(), "engine".to_string()])
        );
        assert_eq!(protected_list("{}"), None);
    }
}
