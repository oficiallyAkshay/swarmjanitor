use std::{thread::sleep,time::Duration};
fn main(){ let n:u32=std::env::args().nth(1).and_then(|a|a.parse().ok()).unwrap_or(5); for _ in 0..n{ sleep(Duration::from_secs(1)); } }
