//! Compare std::fs::remove_dir_all with safety::remove_tree_fast on identical
//! node_modules-shaped trees. Run on the target machine (EDR matters):
//!   cargo run --release -p clean-core --example delete_bench -- 20000

use std::path::Path;
use std::time::Instant;

fn build(root: &Path, files: usize) {
    for i in 0..files {
        let dir = root.join(format!("pkg{}", i / 50)).join("lib");
        if i % 50 == 0 {
            std::fs::create_dir_all(&dir).unwrap();
        }
        std::fs::write(dir.join(format!("f{i}.js")), b"module.exports = 1;\n").unwrap();
    }
}

fn main() {
    let files: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(20_000);
    let base = std::env::temp_dir().join("clean-delete-bench");
    let _ = std::fs::remove_dir_all(&base);
    let (a, b) = (base.join("std"), base.join("fast"));
    let t = Instant::now();
    build(&a, files);
    build(&b, files);
    println!(
        "built 2 x {files} files in {:.1}s",
        t.elapsed().as_secs_f64()
    );

    let t = Instant::now();
    std::fs::remove_dir_all(&a).unwrap();
    let std_s = t.elapsed().as_secs_f64();
    let t = Instant::now();
    clean_core::safety::remove_tree_fast(&b).unwrap();
    let fast_s = t.elapsed().as_secs_f64();
    println!(
        "remove_dir_all   {std_s:7.2}s  {:8.0} files/s",
        files as f64 / std_s
    );
    println!(
        "remove_tree_fast {fast_s:7.2}s  {:8.0} files/s  ({:.1}x)",
        files as f64 / fast_s,
        std_s / fast_s
    );
    let _ = std::fs::remove_dir_all(&base);
}
