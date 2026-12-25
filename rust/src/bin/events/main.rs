//! The file event trial program. It reads the macOS event stream, so it builds only on a Mac; on another system it
//! says so and stops, which lets the crate and its tests build on Linux.
#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
fn main() {
    mac::main();
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("events: the file event stream exists on macOS only");
    std::process::exit(2);
}
