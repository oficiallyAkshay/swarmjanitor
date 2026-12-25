//! The file event stream trial. The code is in mac.rs because the stream is macOS only.
#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
fn main() {
    mac::main()
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("events: macOS only");
}
