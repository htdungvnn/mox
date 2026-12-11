//! Benchmark: filesystem scan throughput on a synthetic tree.

use std::path::PathBuf;
use std::sync::Arc;

use criterion::{criterion_group, criterion_main, Criterion};
use tempfile::TempDir;

use mox::core::analyzer::{self, ScanOptions};
use mox::core::Cancel;
use mox::core::Progress;

/// Build a synthetic tree: `dirs` directories each with `files` small files.
fn build_tree(dirs: usize, files: usize) -> (TempDir, PathBuf) {
    let tmp = TempDir::new().expect("temp dir");
    let root = tmp.path().join("tree");
    for d in 0..dirs {
        let dir = root.join(format!("dir{d:03}"));
        std::fs::create_dir_all(&dir).expect("mkdir");
        for f in 0..files {
            let file = dir.join(format!("file{f:03}.bin"));
            std::fs::write(&file, vec![0u8; 512]).expect("write");
        }
    }
    (tmp, root)
}

fn bench_scan(c: &mut Criterion) {
    let (_tmp, root) = build_tree(64, 32);
    let mut group = c.benchmark_group("analyzer");
    group.sample_size(10);
    group.bench_function("scan_64x32", |b| {
        b.iter(|| {
            analyzer::scan(
                &root,
                ScanOptions::with_top_files(50),
                Some(Arc::new(Cancel::new())),
                Some(Arc::new(Progress::default())),
            )
            .expect("scan ok")
        })
    });
    group.finish();
}

criterion_group!(benches, bench_scan);
criterion_main!(benches);
