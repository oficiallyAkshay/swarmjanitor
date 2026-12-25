use swarmjanitor::cachefile::each_chunk;
use swarmjanitor::find::find_found;
use swarmjanitor::footprint_bytes;
use swarmjanitor::walk::{Pacer, Walker};
fn mb() -> f64 {
    footprint_bytes()
        .map(|(_, p)| p as f64 / 1e6)
        .unwrap_or(0.0)
}
fn main() {
    let root = std::env::args().nth(1).unwrap();
    let cache = std::env::args().nth(2).unwrap();
    println!("start {:.2}", mb());
    let (mut hot, mut rest) = (|| false, || ());
    let mut w = Walker::new();
    let mut p = Pacer::new(&mut hot, &mut rest);
    w.pass_with(&root, &mut p, &mut |_| {});
    println!("after walk {:.2} tree bytes {}", mb(), w.bytes());
    let f = find_found(&[root]);
    println!("after find {:.2} n {}", mb(), f.len());
    let mut n = 0;
    each_chunk(std::path::Path::new(&cache), |c| {
        n += c.len();
    });
    println!("after cache {:.2} n {}", mb(), n);
}
