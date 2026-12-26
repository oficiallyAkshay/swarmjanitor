# AGENTS.md

Swarm Janitor is a Node engine (`src/`, `bin/`) with a Swift probe (`mac/`). A Rust engine is in `rust/`; the `engine` setting picks which one cleans (README, "The acts").

## Before you edit `rust/`

Read [docs/rust.md](docs/rust.md) first. It holds the crates allowed, the threads rule, how to read processes, memory and folders, the unsafe rule, the build profile, and the memory and CPU budget for each part. A change that breaks a budget there is a regression.

## Commands

Node (unchanged): `node --test test/<file>.test.mjs` for one file; CI runs the whole suite.

Rust (run from `rust/`; run only the tests of the code you changed, by name):

| Step | Command |
|---|---|
| Build | `cargo build --release --locked` |
| Test | `cargo test --locked <test name>` |
| Lint | `cargo clippy --locked --all-targets -- -D warnings` |
| Format | `cargo fmt --check` |
| Size | `ls -l target/release/<name>` (disk size is not memory) |
| Memory | `/usr/bin/time -l target/release/<name> <args>` on a Mac, then read the "peak memory footprint" line; see docs/rust.md, "How to measure" |

A change under `rust/` runs the Lint and Format commands before its commit, not only the named tests: CI fails a push at either one.

CI takes a GitHub Mac only for a change that needs one: words and pictures take none, a change in `rust/` alone takes the Rust checks, anything else takes every check (`ops/ci-scope.mjs`).

The engine runs on macOS only. Linux can build and unit-test the pure parts; a number measured on Linux is labelled Linux and never stands for a Mac number.

## Rules

- Public repository: no personal name, email, path or machine detail in code, commits or notes.
- Every memory or CPU claim carries a measurement or a source link. The result goes on the ticket as proof, and the pull request text can quote it; it never goes in a file of this repository. docs/rust.md holds limits, rules and design choices only.
