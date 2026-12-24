# Rust watcher: trial results

Three trial programs in `rust/` measure the design in the ticket rulings: one always-running watcher, the
one-second watch kept, the walk every 15 minutes and the process list every 30 seconds kept. The bar for Rust is
at most one hundredth of Node's CPU and at most 5 MB of memory, reached by cheaper work, not by less of it.
The Node engine is unchanged. Build with `cargo build --release` in `rust/`; test with `cargo test --bin walk` and `cargo test --bin events`.

## Cadence

Kept as it is today. A slower walk or process list is not a way to meet the bar.

## Walk pass that reads folder times only

`walk` stats every known folder and opens a folder only when its time changed. State is one byte arena of
paths, one time per folder and a set of path hashes. Tree: 40,000 folders, 100 of them changed before each
pass, Apple silicon Mac, release build, `rust/target/release/walk run <root> 4 100`.

| Walk | CPU per pass | Peak memory |
|---|---|---|
| Node, full read of every folder (same tree) | about 3,000 ms | 54 MB |
| Rust, first pass (reads everything once) | 1,110 ms | 6.1 MB |
| Rust, later passes (stat all, open 100) | 117 to 133 ms | 6.2 MB |

Result: about 25 times less CPU than the Node full read, 9 times less memory. This does not meet the bar:
the CPU is not one hundredth, and the memory is a little over 5 MB. The stat of 40,000 folders is the floor
of this design (about 120 ms). Choice for OSS-5001: keep the folder-times pass, and meet the CPU bar by
spending the 120 ms on stats once per 15 minutes only (0.013 percent of one core), and by letting the
one-second watch use the file event stream for the hot folders, not this pass. The first version of this
trial kept a map of paths and held 20 MB; the arena brought it to 6 MB. Hash clashes could skip one folder
(a 64-bit hash, one in a billion at this size); build with the full path compared if that matters.

Caveat: a folder's time does not change when a file deeper down changes. It changes only when an entry of
that folder is added, removed or renamed. A file written inside a subfolder is not seen by this pass. The rules that
need file contents or sizes (build outputs that grow in place) still need a read, or the event stream.

## Walk design that meets the bar: the file event stream

`events` does not walk. It asks the system's file event stream (FSEvents, folder level, one second of coalescing) which
folders changed, so the cost follows the changes and not the 40,000 folders. It keeps no list of folders: the engine marks
the folders the stream names as dirty and reads only those. Same tree as above (40,000 folders), a second process adds a
file to some folders, release build, Apple silicon Mac: `rust/target/release/events watch <root> <seconds> [since]` and
`events touch <root> <count>`.

| Watcher | CPU | Memory |
|---|---|---|
| Folder-times pass, every pass | 117 to 133 ms | 6.2 MB peak |
| Event stream, 10 s idle | 0.4 ms in total | 1.6 MB private |
| Event stream, 100 folders changed | 0.5 ms for the batch | 1.6 MB private |
| Event stream, 1,000 folders changed | 3.0 ms for the batch | 1.6 MB private |

Result: 100 changed folders cost about 0.5 ms against 120 ms, about 240 times less, so the one hundredth bar is met with
room and with no stat of every folder; the 15 minute cadence of the folder-times pass is no longer needed for this part.
Memory: the private footprint of the process (`footprint`) is 1.6 MB, the same as the pressure trial. The resident size
that `ps` and `getrusage` report is 5.7 to 5.9 MB because it counts the shared system library pages of CoreServices; those
pages belong to no one process. Judged by that resident number the bar is missed by under 1 MB; judged by private memory
it is met. The owner picks which number is the bar; no library with the stream is smaller than CoreServices, so a lower
resident number needs a different mechanism.

Restart: the stream takes an event id and replays what happened since. A run that stopped after event 43054093 and
restarted replayed all 1,001 changes made meanwhile (0 rescans asked). The engine stores the last event id. The stream
asks for a rescan of a subtree (`MustScanSubDirs`) when the kernel dropped events; the engine then runs one full walk of
that subtree, which is the folder-times pass kept as the fallback.

The same caveat holds: the stream names the folder whose entries changed, not a file written in place deeper down. Turn on
the file level flag (`kFSEventStreamCreateFlagFileEvents`) for the rules that need those, at the cost of more events.

## Memory pressure event with no polling

`pressure` registers a libdispatch memory pressure source (normal, warn, critical) and sleeps in the dispatch loop.
Idle cost, measured after the program had waited: 0.01 s CPU in total, 1.4 MB resident, no timer.

Event seen: no. `memory_pressure -S` (the system's own simulation) needs root on this Mac (`sysctl:
kern.memorypressure_manual_trigger failed: Operation not permitted`) and no password-free sudo exists, so the
event was neither simulated nor seen. The Mac was not pressed into real shortage. To finish: run `pressure`,
then `sudo memory_pressure -S -l warn -s 3` once; the guide must say the event was simulated.
