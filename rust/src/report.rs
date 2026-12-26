//! `rust-report.json`: what the Rust preview says about itself each turn, so the two engines can be compared side by
//! side with the programs each one starts. One small JSON object, rewritten each turn in the settings folder. It is
//! the one file the preview writes besides its lock, and it holds numbers, and the item of each verdict that differs.
//!
//! Fields: `footprintBytes` and `peakFootprintBytes` (physical footprint, `docs/rust.md` "How to measure"; on a system
//! with no `proc_pid_rusage` the peak resident size stands in and `footprintSource` says `rss`), `cpuMs` (user plus
//! system time of this process), `programsStarted` (programs this process started; the preview starts none),
//! `acts` (processes ended or folders removed; the preview does neither, so it stays 0), `differs` (verdicts that differ
//! from the one the Node engine stored for the same unchanged folder; `diffs` lists them, item and both verdicts and reasons) and `overBar` (peak footprint above the
//! 5 MB bar).

use crate::consts::{MEMORY_BAR_BYTES, VERSION};
use crate::log::{iso, json_string};
use std::io::Write;
use std::path::Path;

/// What the preview has counted so far.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Report {
    pub turns: u64,
    pub programs_started: u64,
    pub acts: u64,
    /// Verdicts that differ from the Node engine's (`compare`).
    pub differs: u64,
    pub candidates: u64,
    pub asked: u64,
    /// The first `MAX_DIFFS` differences, as they were found.
    pub diffs: Vec<Diff>,
}

/// How many differences the report lists; `differs` still counts every one.
pub const MAX_DIFFS: usize = 100;

/// One verdict that differs: the item, and each engine's verdict and reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diff {
    pub item: String,
    pub node_reason: String,
    pub rust_verdict: &'static str,
    pub rust_reason: String,
}

/// What the kernel says about this process at one moment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Reading {
    pub footprint: u64,
    pub peak: u64,
    pub from_footprint: bool,
    pub cpu_ms: f64,
}

impl Reading {
    /// Reads this process now: the footprint on a Mac, the peak resident size anywhere else.
    pub fn take() -> Reading {
        let cpu_ms = crate::cpu_ms();
        match crate::footprint_bytes() {
            Some((footprint, peak)) => Reading {
                footprint,
                peak: peak.max(footprint),
                from_footprint: true,
                cpu_ms,
            },
            None => {
                let rss = crate::peak_rss_bytes().max(0) as u64;
                Reading {
                    footprint: rss,
                    peak: rss,
                    from_footprint: false,
                    cpu_ms,
                }
            }
        }
    }
}

impl Report {
    /// Compares the answer of this engine with the keep the Node engine stored for the same folder. Only a folder whose
    /// print is still the one stored with the keep is compared (a changed folder is a new question, not a difference).
    /// Node stores keeps only, so a Node verdict is always `keep`. Gives true when the answers differ.
    pub fn compare(
        &mut self,
        item: &str,
        node: &(String, String),
        answer: &crate::types::Verdict,
        print_now: Option<&str>,
    ) -> bool {
        use crate::types::Verdict;
        if print_now != Some(node.1.as_str()) {
            return false;
        }
        let (verdict, reason) = match answer {
            Verdict::Keep(r) => ("keep", r),
            Verdict::Remove(r) => ("remove", r),
            Verdict::Pause(r) => ("pause", r),
        };
        if verdict == "keep" && *reason == node.0 {
            return false;
        }
        self.differs += 1;
        if self.diffs.len() < MAX_DIFFS {
            self.diffs.push(Diff {
                item: item.to_string(),
                node_reason: node.0.clone(),
                rust_verdict: verdict,
                rust_reason: reason.clone(),
            });
        }
        true
    }

    /// The report text for `reading` at `at_ms`, one line with its newline.
    pub fn render(&self, at_ms: i64, r: &Reading) -> String {
        let mut out = String::from("{\"at\":");
        json_string(&iso(at_ms), &mut out);
        out.push_str(",\"engine\":\"rust\",\"version\":");
        json_string(VERSION, &mut out);
        out.push_str(",\"footprintSource\":");
        json_string(if r.from_footprint { "footprint" } else { "rss" }, &mut out);
        out.push_str(&format!(
            ",\"turns\":{},\"footprintBytes\":{},\"peakFootprintBytes\":{},\"cpuMs\":{:.1},\"programsStarted\":{},\"acts\":{},\"differs\":{},\"candidates\":{},\"asked\":{},\"overBar\":{}}}\n",
            self.turns,
            r.footprint,
            r.peak,
            r.cpu_ms,
            self.programs_started,
            self.acts,
            self.differs,
            self.candidates,
            self.asked,
            r.peak > MEMORY_BAR_BYTES
        ));
        // The two parts the Node engine's compare line reads: this process, and the programs it started (none).
        out.truncate(out.len() - 2);
        out.push_str(&format!(
            ",\"own\":{{\"mb\":{:.3},\"cpuMs\":{:.1}}},\"programs\":{{\"mb\":0,\"cpuMs\":0,\"started\":{}}},\"diffs\":[",
            r.peak as f64 / 1_048_576.0,
            r.cpu_ms,
            self.programs_started
        ));
        for (i, d) in self.diffs.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str("{\"item\":");
            json_string(&d.item, &mut out);
            out.push_str(",\"node\":{\"verdict\":\"keep\",\"reason\":");
            json_string(&d.node_reason, &mut out);
            out.push_str("},\"rust\":{\"verdict\":");
            json_string(d.rust_verdict, &mut out);
            out.push_str(",\"reason\":");
            json_string(&d.rust_reason, &mut out);
            out.push_str("}}");
        }
        out.push_str("]}\n");
        out
    }

    /// Rewrites `file` with the report. A failed write is dropped: the report must never stop the engine.
    pub fn write(&self, file: &Path, at_ms: i64) {
        let text = self.render(at_ms, &Reading::take());
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(file)
        {
            let _ = f.write_all(text.as_bytes());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(peak: u64) -> Reading {
        Reading {
            footprint: 1_500_000,
            peak,
            from_footprint: true,
            cpu_ms: 12.34,
        }
    }

    #[test]
    fn the_line_holds_every_field_the_ticket_names() {
        let report = Report {
            turns: 3,
            differs: 2,
            candidates: 9,
            asked: 4,
            ..Report::default()
        };
        let text = report.render(0, &reading(1_700_000));
        for key in [
            "\"footprintBytes\":1500000",
            "\"peakFootprintBytes\":1700000",
            "\"cpuMs\":12.3",
            "\"programsStarted\":0",
            "\"acts\":0",
            "\"differs\":2",
            "\"overBar\":false",
            "\"footprintSource\":\"footprint\"",
        ] {
            assert!(text.contains(key), "{key} missing in {text}");
        }
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn a_peak_over_five_megabytes_is_flagged() {
        let text = Report::default().render(0, &reading(MEMORY_BAR_BYTES + 1));
        assert!(text.contains("\"overBar\":true"), "{text}");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_mac_footprint_is_read_and_the_peak_is_not_below_it() {
        let r = Reading::take();
        assert!(r.from_footprint);
        assert!(r.footprint > 100_000 && r.peak >= r.footprint, "{r:?}");
        assert!(r.footprint < 64 * 1024 * 1024, "{r:?}");
    }

    #[test]
    fn a_verdict_that_differs_from_a_node_keep_of_an_unchanged_folder_is_listed_with_both_reasons()
    {
        use crate::types::Verdict;
        let node = ("protected branch".to_string(), "p1".to_string());
        let mut r = Report::default();
        // The same keep, a changed folder and an unreadable one are no difference.
        assert!(!r.compare(
            "/w/a",
            &node,
            &Verdict::keep("protected branch"),
            Some("p1")
        ));
        assert!(!r.compare("/w/b", &node, &Verdict::Remove("idle".into()), Some("p2")));
        assert!(!r.compare("/w/c", &node, &Verdict::Remove("idle".into()), None));
        assert_eq!(r.differs, 0);
        assert!(r.compare("/w/d", &node, &Verdict::Remove("idle".into()), Some("p1")));
        assert!(r.compare("/w/e", &node, &Verdict::keep("open file"), Some("p1")));
        assert_eq!(r.differs, 2);
        let text = r.render(0, &reading(1_000_000));
        assert!(text.contains("\"differs\":2"), "{text}");
        assert!(text.contains("{\"item\":\"/w/d\",\"node\":{\"verdict\":\"keep\",\"reason\":\"protected branch\"},\"rust\":{\"verdict\":\"remove\",\"reason\":\"idle\"}}"), "{text}");
        assert!(text.contains("\"own\":{\"mb\":"), "{text}");
        assert!(
            text.contains("\"programs\":{\"mb\":0,\"cpuMs\":0,\"started\":0}"),
            "{text}"
        );
        assert_eq!(text.lines().count(), 1);
    }

    #[test]
    fn the_list_is_capped_and_the_count_is_not() {
        use crate::types::Verdict;
        let node = ("k".to_string(), "p".to_string());
        let mut r = Report::default();
        for i in 0..MAX_DIFFS + 5 {
            r.compare(
                &format!("/w/{i}"),
                &node,
                &Verdict::Remove("x".into()),
                Some("p"),
            );
        }
        assert_eq!(r.diffs.len(), MAX_DIFFS);
        assert_eq!(r.differs as usize, MAX_DIFFS + 5);
    }
}
