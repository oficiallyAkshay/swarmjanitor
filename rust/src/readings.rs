//! Part 1 (readings): memory pressure, CPU and the process list, read from the kernel with no program started. It
//! reads only; the hot or cool verdict is the watch's (`heat.rs`) and is logged, never written to a file.
//!
//! Node reads the same three through the Swift probe (`src/probe.mjs`: pressure, process list) and `os.cpus()`
//! (`cpuSampler` in `src/engine.mjs`); this part reads the kernel directly, so the probe is not needed.

use crate::sys;
use crate::types::Process;

/// The kernel's memory pressure level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressure {
    Normal,
    Warn,
    Critical,
}

impl Pressure {
    /// The kernel's `kern.memorystatus_vm_pressure_level` values: 1, 2 and 4.
    pub fn from_level(level: i32) -> Option<Pressure> {
        match level {
            1 => Some(Pressure::Normal),
            2 => Some(Pressure::Warn),
            4 => Some(Pressure::Critical),
            _ => None,
        }
    }

    /// The name the log uses.
    pub fn name(self) -> &'static str {
        match self {
            Pressure::Normal => "normal",
            Pressure::Warn => "warn",
            Pressure::Critical => "critical",
        }
    }

    pub fn is_hot(self) -> bool {
        self != Pressure::Normal
    }
}

/// The memory pressure level, or `None` when it is not read.
pub fn pressure() -> Option<Pressure> {
    sys::pressure_level().and_then(Pressure::from_level)
}

/// CPU use of the whole machine since the last call, in percent to one decimal: `cpuSampler` of `src/engine.mjs`.
#[derive(Debug, Default)]
pub struct CpuMeter {
    last: Option<(u64, u64)>,
}

impl CpuMeter {
    /// Gives the use since the previous call from the kernel's `(idle, total)` tick counters; `None` on the first
    /// call, or when no tick passed or the counters could not be read.
    pub fn percent(&mut self, ticks: Option<(u64, u64)>) -> Option<f64> {
        let now = ticks?;
        let last = self.last.replace(now)?;
        let total = now.1.wrapping_sub(last.1) & 0xffff_ffff;
        let idle = now.0.wrapping_sub(last.0) & 0xffff_ffff;
        (total > 0).then(|| ((1.0 - idle as f64 / total as f64) * 1000.0).round() / 10.0)
    }

    /// One reading from the kernel.
    pub fn read(&mut self) -> Option<f64> {
        self.percent(sys::cpu_ticks())
    }
}

/// One entry of the kernel's process table, before the footprint and path are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    pub pid: i32,
    pub ppid: i32,
    pub uid: u32,
    pub started_ms: i64,
    pub stopped: bool,
}

/// Size of `struct kinfo_proc` on macOS (arm64 and x86_64), and the offsets of the fields read from it.
pub const KINFO_SIZE: usize = 648;
const OFF_STARTTIME: usize = 0;
const OFF_STAT: usize = 36;
const OFF_PID: usize = 40;
const OFF_UID: usize = 420;
const OFF_PPID: usize = 560;
/// `SSTOP`: stopped by a signal.
const SSTOP: u8 = 4;

fn le<const N: usize>(buf: &[u8; KINFO_SIZE], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    out.copy_from_slice(&buf[at..at + N]);
    out
}

/// Parses the kernel's process table: `struct kinfo_proc` back to back. A partial entry at the end is dropped.
pub fn parse_table(buf: &[u8]) -> Vec<Entry> {
    buf.as_chunks::<KINFO_SIZE>()
        .0
        .iter()
        .map(|k| Entry {
            pid: i32::from_ne_bytes(le(k, OFF_PID)),
            ppid: i32::from_ne_bytes(le(k, OFF_PPID)),
            uid: u32::from_ne_bytes(le(k, OFF_UID)),
            started_ms: i64::from_ne_bytes(le(k, OFF_STARTTIME)) * 1000
                + i64::from(i32::from_ne_bytes(le(k, OFF_STARTTIME + 8))) / 1000,
            stopped: k[OFF_STAT] == SSTOP,
        })
        .filter(|e| e.pid > 0)
        .collect()
}

/// The process table with no footprint or path read: one system call, the cheap part of a pass.
pub fn entries() -> Vec<Entry> {
    sys::proc_table().map_or_else(Vec::new, |t| parse_table(&t))
}

/// One table entry made into a process: the footprint and CPU time (0 for a process this user may not read, as the
/// probe gives) and the path each cost one system call, so a pass reads them only for the entries it chose.
pub fn fill(e: &Entry) -> Process {
    let (cpu_ms, footprint_kb) = sys::pid_cpu_footprint(e.pid).unwrap_or((0, 0));
    Process {
        pid: e.pid,
        ppid: e.ppid,
        uid: e.uid,
        started_ms: e.started_ms,
        footprint_kb,
        cpu_ms,
        stopped: e.stopped,
        command: sys::pid_path(e.pid).unwrap_or_default(),
    }
}

/// Every process of every owner, each one filled. Starts no program.
pub fn processes() -> Vec<Process> {
    entries().iter().map(fill).collect()
}

/// The processes whose table entry `chosen` keeps, filled; the rest cost no footprint or path read.
pub fn processes_where(chosen: impl Fn(&Entry) -> bool) -> Vec<Process> {
    entries().iter().filter(|e| chosen(e)).map(fill).collect()
}

/// Where the run loop gets what it reads. The kernel is the real source; a test gives recorded readings.
pub trait Source {
    fn now_ms(&mut self) -> i64;
    fn pressure(&mut self) -> Option<Pressure>;
    fn cpu_pct(&mut self) -> Option<f64>;
    fn processes(&mut self) -> Vec<Process>;
}

/// The kernel, read directly.
#[derive(Debug, Default)]
pub struct Kernel {
    cpu: CpuMeter,
}

impl Source for Kernel {
    fn now_ms(&mut self) -> i64 {
        crate::log::now_ms()
    }
    fn pressure(&mut self) -> Option<Pressure> {
        pressure()
    }
    fn cpu_pct(&mut self) -> Option<f64> {
        self.cpu.read()
    }
    fn processes(&mut self) -> Vec<Process> {
        processes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_levels_are_the_kernels() {
        assert_eq!(Pressure::from_level(1), Some(Pressure::Normal));
        assert_eq!(Pressure::from_level(2), Some(Pressure::Warn));
        assert_eq!(Pressure::from_level(4), Some(Pressure::Critical));
        assert_eq!(Pressure::from_level(3), None);
        assert!(
            !Pressure::Normal.is_hot() && Pressure::Warn.is_hot() && Pressure::Critical.is_hot()
        );
    }

    #[test]
    fn cpu_percent_is_the_busy_share_of_the_ticks_since_the_last_reading() {
        let mut m = CpuMeter::default();
        assert_eq!(m.percent(Some((100, 200))), None);
        assert_eq!(m.percent(Some((150, 300))), Some(50.0));
        assert_eq!(m.percent(Some((150, 300))), None);
        assert_eq!(m.percent(Some((151, 303))), Some(66.7));
        assert_eq!(m.percent(None), None);
    }

    #[test]
    fn the_table_parser_reads_the_fields_at_their_offsets() {
        let mut table = vec![0u8; KINFO_SIZE * 2 + 10];
        let put = |t: &mut Vec<u8>, i: usize, at: usize, bytes: &[u8]| {
            t[i * KINFO_SIZE + at..i * KINFO_SIZE + at + bytes.len()].copy_from_slice(bytes)
        };
        put(&mut table, 0, OFF_PID, &7i32.to_ne_bytes());
        put(&mut table, 0, OFF_PPID, &1i32.to_ne_bytes());
        put(&mut table, 0, OFF_UID, &501u32.to_ne_bytes());
        put(
            &mut table,
            0,
            OFF_STARTTIME,
            &1_700_000_000i64.to_ne_bytes(),
        );
        put(&mut table, 0, OFF_STARTTIME + 8, &250_000i32.to_ne_bytes());
        put(&mut table, 0, OFF_STAT, &[SSTOP]);
        put(&mut table, 1, OFF_PID, &0i32.to_ne_bytes());
        let got = parse_table(&table);
        assert_eq!(
            got,
            [Entry {
                pid: 7,
                ppid: 1,
                uid: 501,
                started_ms: 1_700_000_000_250,
                stopped: true
            }]
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_kernel_table_holds_this_process_at_the_offsets() {
        let me = std::process::id() as i32;
        let table = parse_table(&sys::proc_table().unwrap());
        let mine = table
            .iter()
            .find(|e| e.pid == me)
            .expect("this process is in the table");
        let parent = std::os::unix::process::parent_id() as i32;
        assert_eq!(mine.ppid, parent);
        // The test program was built by the user who runs it.
        let exe = std::env::current_exe().unwrap();
        let owner = std::os::unix::fs::MetadataExt::uid(&std::fs::metadata(&exe).unwrap());
        assert_eq!(mine.uid, owner);
        assert!(!mine.stopped);
        let now = crate::log::now_ms();
        assert!(
            mine.started_ms <= now && mine.started_ms > now - 24 * 3_600_000,
            "{}",
            mine.started_ms
        );
        let (cpu, kb) = sys::pid_cpu_footprint(me).unwrap();
        assert!(kb > 0 && cpu < 3_600_000);
        assert!(sys::pid_path(me)
            .unwrap()
            .ends_with(exe.file_name().unwrap().to_str().unwrap()));
        assert!(pressure().is_some());
        assert!(sys::cpu_ticks().is_some());
    }
}
