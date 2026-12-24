# Rust guide

Read this before you edit `rust/`. It says what the Rust engine may use, what each part may cost, and how to measure it.

**State of the evidence (2026-12-24).** The run that wrote this guide had a Linux machine, not the dev Mac. So:

- **Measured** here means measured on Linux (Rust 1.101.0, musl target, programs in [rust-experiments/](rust-experiments/)). A Linux number is a proxy and never a Mac number.
- **Source** means a link to the primary text.
- **Budget** means a target set from those, not yet a Mac measurement. The Mac runs are listed under "Still owed" at the end.

## The bars (owner, 2026-12-24)

- CPU: at most one hundredth of the Node engine's.
- Memory: at most 5 MB physical footprint at its highest.
- Fixed: one watcher that always runs, with the one-second watch. No start-on-demand design.
- Floor: a program that only sleeps holds 1.18 MB in C, 1.22 MB in Rust with no standard library and 1.23 MB in Rust with it, on the dev Mac (owner's measurement, 2026-12-24). The Node engine holds 76 MB, 115 MB at its highest. So 5 MB leaves about 3.8 MB for everything the engine does.

## Lessons of the first try

Trash Panda pull request 92 was slower and heavier than Node because it was written before anyone checked what costs time and memory. Rules taken from that:

1. Measure each part as a small program first, on the target Mac, before it joins the engine.
2. A size on disk is not memory in use. Compare like with like (see Forma and Sculta below).
3. Every part has a budget in this file. A part with no budget is not merged.

## Choices

| Topic | Choice | Reason and source |
|---|---|---|
| Crates | `libc` only (MIT or Apache-2.0). Add another only with a measured gain in this file. | `libc` declares every call this engine needs for macOS: `proc_listpids`, `proc_pidinfo`, `proc_pid_rusage`, `proc_pidpath`, `proc_name`, `getattrlistbulk`, `host_statistics64`, `task_info`, `sysctlbyname`, `kevent`, and the struct `rusage_info_v4` with `ri_phys_footprint` ([libc source, apple/mod.rs](https://github.com/rust-lang/libc/blob/main/src/unix/bsd/apple/mod.rs)). `mach_task_self` was not found in that file; declare it by hand (see Unsafe). No async runtime, no `serde` (hand-write the one-line JSON logs), no `regex`, no `sysinfo`. Allocator stays the system one: alternative allocators "are likely to increase binary size" ([Perf Book, build configuration](https://nnethercote.github.io/perf-book/build-configuration.html)). |
| Threads | One thread. | Each extra thread costs a stack and runtime state; the walk is 40,000 folders in about 0.25 s of CPU on one thread (measured, below), and it is slowed on purpose (`walkRestMs`). A thread pool buys nothing the bar needs. Reopen only with a measured case. |
| Processes | `proc_listpids` for pids, `proc_pidinfo` (`PROC_PIDTBSDINFO`) for owner and parent, `proc_pid_rusage` for footprint. The existing Swift probe reads `sysctl` `KERN_PROC` and libproc the same way ([Probe.swift](../mac/Sources/SwarmJanitorCore/Probe.swift)). Never start `ps` or `top`. | Node's `top -l 1` takes about a quarter second per reading and starts a program ([memreader.mjs](../src/memreader.mjs)). `ri_phys_footprint` is the physical footprint, the number the bar is stated in ([libc struct](https://github.com/rust-lang/libc/blob/main/src/unix/bsd/apple/mod.rs)). |
| Memory pressure | Level: `sysctlbyname("kern.memorystatus_vm_pressure_level")`, as the probe does now. Wait without polling: a `kqueue` with `EVFILT_VM` / `NOTE_VM_PRESSURE` ([xnu sys/event.h](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/event.h)), or the dispatch memory-pressure source ([Apple docs](https://developer.apple.com/documentation/dispatch/dispatch_source_type_memorypressure)). | The one-second watch can be one `kevent` call with a one-second timeout: it sleeps in the kernel. Not yet measured on a Mac: which of the two events fires for warn and critical (see Still owed). |
| Folders | One thread, depth first, a stack of folders. `getattrlistbulk` reads names and types for many entries per call ([man page](https://developer.apple.com/library/archive/documentation/System/Conceptual/ManPages_iPhoneOS/man2/getattrlistbulk.2.html)); fall back to `readdir`. Cache one 16-byte entry per folder (a 64-bit hash of its path and its mtime); never keep the paths. | Linux proxy, measured: 40,201 folders, std `read_dir`, cache of hash to mtime: peak 1.9 MB, 0.23 s CPU (baseline 0.3 MB for a sleeping program on Linux). A cache keyed by a counter instead of a hash gave the same peak, so the cost is the walk's stack and the hash table, not the key. |
| Changes | FSEvents ([docs](https://developer.apple.com/documentation/coreservices/file_system_events)) only if a budget row proves it cheaper than the timed walk. It is not in the first build. | It needs CoreServices linking and a run loop thread. Unmeasured. |
| Errors | `Result<T, E>` with one small enum error; no `unwrap` or `expect` outside tests; `panic = "abort"` so a panic ends the process and launchd restarts it. One JSON log line per error, same fields as [docs/telemetry.md](telemetry.md). | [Rust API guidelines](https://rust-lang.github.io/api-guidelines/): functions return `Result` with meaningful error types. [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html): `panic = "abort"` terminates the process on panic. |
| Unsafe | Allowed only in `rust/src/sys/`, one small function per system call, each with a `// SAFETY:` comment, returning a safe type. Nothing else in the crate uses `unsafe` (`#![deny(unsafe_code)]` outside `sys`). Each wrapper has a test that runs the real call on the test machine (macOS) and checks the shape, and a test that feeds the parser a captured buffer. | [Rustonomicon, FFI](https://doc.rust-lang.org/nomicon/ffi.html); [The Rust Book, unsafe](https://doc.rust-lang.org/book/ch20-01-unsafe-rust.html). |
| Build profile | `opt-level = "s"`, `lto = true`, `codegen-units = 1`, `panic = "abort"`, `strip = true`. | Defaults are `opt-level 3`, `lto false`, `codegen-units 16`, `panic unwind`, `strip none` ([Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)). The Perf Book names these settings for size and says to benchmark ([build configuration](https://nnethercote.github.io/perf-book/build-configuration.html)). Measured (Linux musl, sleep and walk programs): 370 KB and 388 KB on disk. Binary size does not set memory in use; resident code pages do, so measure both. |
| Signing and start | On Apple silicon the program must carry a signature to run; `codesign -s - <binary>` gives an ad-hoc one (see [Apple, code signing](https://developer.apple.com/documentation/security/code_signing_services)). launchd starts it with `KeepAlive` and a low-priority `ProcessType` ([launchd.plist man page](https://developer.apple.com/library/archive/documentation/Darwin/Reference/ManPages/man5/launchd.plist.5.html)); the Node engine's job file already does the restart. | Not measured. |

## Memory and CPU budget

Peak physical footprint on the Mac, in MB. "Measured" is a Linux proxy; "estimate" is arithmetic from record sizes, to be replaced by a Mac measurement.

| Part | Budget MB | Basis |
|---|---|---|
| Floor: a running program | 1.23 | Measured on the dev Mac by the owner (Rust, std). |
| Process list, 400 | 0.30 | Estimate: 400 records of about 200 bytes plus a pid buffer of 400 x 4 bytes; kernel table read in place. |
| Owners (uid to name) | 0.02 | Estimate: a few dozen entries. |
| Judge (rules and verdicts) | 0.15 | Estimate: rule table and 400 verdicts; no regex. |
| Walk, 40,000 folders | 1.70 | Linux proxy measured: 1.9 MB peak minus the 0.3 MB baseline, 0.23 s CPU. |
| Log | 0.02 | Estimate: one line buffer reused. |
| Wait (kevent, one second) | 0.00 | One system call; no allocation. |
| **Total** | **3.4** | Under the 5 MB bar with 1.6 MB left. |

CPU. A sleeping Rust loop that wakes each second used 0 ticks in 5 s (Linux, 10 ms tick). The walk costs about 0.25 s of CPU per pass and runs at most every 15 minutes, so about 0.03 percent of one core. **Gap:** the bar is one hundredth of Node's CPU, and this run did not read Node's CPU on the dev Mac (the engine's `self` log line holds `hourPct`; take it from there). The walk figure is a Linux number. Stated plainly: the CPU bar is not shown to be met until both are read on the Mac.

## How to measure

- Memory: `proc_pid_rusage` with `RUSAGE_INFO_V4`, field `ri_phys_footprint`, read for the program's own pid at the end of a run and after each part; or `footprint <pid>` on the Mac. CPU: `ri_user_time` plus `ri_system_time` from the same call. Do not use RSS alone: macOS compresses memory, and RSS misses it ([memreader.mjs](../src/memreader.mjs) says fseventsd once held 28 GB compressed with RSS 240 MB).
- Linux proxy: [rust-experiments/run.sh](rust-experiments/run.sh) polls `VmHWM` and CPU ticks; the programs are `sleep1.rs` and `walk.rs`, the profile is `Cargo.toml.txt`. Build for the musl target (no C linker was on the run machine).
- Node baseline, same method: node sleeping on a timer, Linux: 46.5 MB peak, so Node's floor alone is ten times the whole Rust budget.

## Small Rust tools and licences

| Tool | What it teaches | Licence |
|---|---|---|
| `ripgrep` and the `ignore` crate, `fd` | Parallel folder walk; we do not copy it (threads cost memory). | MIT or Unlicense / MIT or Apache-2.0 |
| `libc` crate | The calls above. | MIT or Apache-2.0 |
| Forma / Sculta ([README](https://github.com/wrong-nebula/forma)) | Single static binary, musl and LTO. | GPL-3.0-or-later per its README (one site lists MIT): **do not reuse its code.** |

Not checked: the licences of `ripgrep`, `fd` and the `ignore` crate were stated from memory of their repositories, not read in this run. Read the `LICENSE` files before any reuse.

**Forma and Sculta, compared like with like.** The README table gives "Binary / Install Footprint" 953 MB for Blender against about 5.7 to 7.2 MB native (2.96 MB WASM) for Sculta, and "Peak Memory RSS" 223 MB against about 6 to 14 MB (6.1 MB on macOS, 13.5 MB on Linux). Size on disk and memory are two numbers: the disk row mixes an install folder with one binary, and the memory row is RSS, not footprint. Even the small one needs 6.1 MB of RSS on macOS, above our 5 MB bar, so a small file is no proof of low memory. What they left out is the desktop stack, scripting and import of `.blend` files, which need an optional Blender bridge; their README names only "self-contained LTO musl binaries" and `wasm-opt -Oz`, no opt-level, codegen-units, panic or strip settings, and the method sits in two reports the run could not read.

## Still owed (needs the dev Mac)

1. The four throwaway programs on the Mac, each with footprint and CPU: process list of 400 with owners; walk of 40,000 folders with a cache (`getattrlistbulk` against `readdir`); memory-pressure wait with no polling (`EVFILT_VM` against the dispatch source); sleep loop that wakes each second.
2. The Node engine's CPU over an hour, for the one-hundredth bar.
3. Picking one way for each, and replacing the estimates in the budget table.
4. Licence read of `ripgrep`, `fd` and `ignore`.
