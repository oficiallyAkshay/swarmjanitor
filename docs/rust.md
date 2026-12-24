# Memory pressure event: listener trial

## Result

No event was seen yet. This is a real result, not a simulated one: no sudo, no `memory_pressure -S`, and the Mac was not pushed into memory shortage.

## What was run

A small listener for the macOS memory pressure event (a dispatch memory pressure source on warn, critical and normal), started without sudo on the dev Mac and left for 10 minutes (2026-12-24 22:30:18Z to 22:40:33Z).

- The listener starts and waits. It does not poll: it holds no timer or loop and wakes only when the kernel sends an event.
- While it waited, its CPU stayed at 0.0% (CPU time 0:00.01 over the 10 minutes).
- While it waited, its memory settled at about 4.8 MB resident (6.8 MB at start).
- No event came in the 10 minutes. No level or time is recorded, because none was seen.

## Open check

The first real event is still to be seen. It is to be seen during the side-by-side run of the watcher. When it comes, record its time and level here.

The ticket that builds the memory part (OSS-5004) reads this open check: do not treat the event path as seen until a real event is written here.
