# Rust watcher: trial results

Two trial programs in `rust/` measure the design in the ticket rulings: one always-running watcher, the
one-second watch kept, the walk every 15 minutes and the process list every 30 seconds kept. The bar for Rust is
at most one hundredth of Node's CPU and at most 5 MB of memory (read as the footprint the Mac charges to the process, the figure in Activity Monitor's Memory column, with the resident size written beside it), reached by cheaper work, not by less of it.
The Node engine is unchanged. Build with `cargo build --release` in `rust/`; test with `cargo test --bin walk`.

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

Memory reading (owner call): the bar is the footprint, the memory the Mac charges to the process. Shared system
libraries are in memory anyway, so they are not a cost of this program. The Rust walk alone has a footprint of
1.6 MB, with a resident size of 5.8 MB (the table's peak, 6.1 to 6.2 MB, is resident size). The Node figure in the
table is resident size only; its footprint was not measured here, so the two are compared on resident size until
it is (the compare lines must use one measure for both). The walk is within the memory bar. The bar itself is met
only when the highest footprint of the whole running watcher is at most 5 MB, read on the Mac in the side-by-side
run (OSS-5004); until then it is not called met. Memory stays as far below 5 MB as is sensible: keep any cheap saving.

Result: about 25 times less CPU than the Node full read, 9 times less resident memory. The CPU is not one hundredth,
so the CPU bar is not met. The stat of 40,000 folders is the floor
of this design (about 120 ms). Choice for OSS-5001: keep the folder-times pass, and meet the CPU bar by
spending the 120 ms on stats once per 15 minutes only (0.013 percent of one core), and by letting the
one-second watch use the file event stream for the hot folders, not this pass. The first version of this
trial kept a map of paths and held 20 MB; the arena brought it to 6 MB. Hash clashes could skip one folder
(a 64-bit hash, one in a billion at this size); build with the full path compared if that matters.

Caveat: a folder's time does not change when a file deeper down changes. It changes only when an entry of
that folder is added, removed or renamed. A file written inside a subfolder is not seen by this pass. The rules that
need file contents or sizes (build outputs that grow in place) still need a read, or the event stream.

## Memory pressure event with no polling

`pressure` registers a libdispatch memory pressure source (normal, warn, critical) and sleeps in the dispatch loop.
Idle cost, measured after the program had waited: 0.01 s CPU in total, 1.4 MB resident, no timer.

Event seen: no. `memory_pressure -S` (the system's own simulation) needs root on this Mac (`sysctl:
kern.memorypressure_manual_trigger failed: Operation not permitted`) and no password-free sudo exists, so the
event was neither simulated nor seen. The Mac was not pressed into real shortage. To finish: run `pressure`,
then `sudo memory_pressure -S -l warn -s 3` once; the guide must say the event was simulated.
