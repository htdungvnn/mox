# Benchmarks

Mox's performance targets (README §12) and how to measure them. Per the
product rules, **no claim of being faster or lighter than Mole is made
without reproducible side-by-side benchmarks on the same machine.**

## Measured baseline (release build)

Measured on a Linux CI container (2026-12-11), `cargo build --release`
(LTO, `codegen-units = 1`, stripped). macOS numbers to be filled from a Mac.

| Metric | Target (§12) | Measured |
|---|---|---|
| CLI startup (`mox --version`) | < 100 ms | **~0.8 ms** |
| Scan 20,000 files / 200 dirs | streaming, bounded | **27 ms**, peak RSS **~10 MB** |
| Idle RAM | < 20 MB | ~10 MB peak incl. mappings |
| Binary size | minimize | **1.8 MB** |
| Background services | none | none (polling only while a monitor screen is open) |

## Scan throughput (criterion)

```bash
cargo bench          # benches/scan.rs — parallel scan on a synthetic tree
```

## Side-by-side protocol vs Mole (to run on a Mac)

Run both tools on the **same machine, same tree, same shell**, release
builds, three runs each, report the median:

```bash
# 1. Startup
for i in 1 2 3; do /usr/bin/time -h target/release/mox --version; done
for i in 1 2 3; do /usr/bin/time -h mo --version; done

# 2. Peak memory (RSS) and wall time on an equivalent tree
/usr/bin/time -h target/release/mox analyze TREE --top 20 --json > /dev/null
/usr/bin/time -h mo analyze TREE > /dev/null

# 3. Idle RAM while the interactive UI is open (Activity Monitor or)
ps -o rss= -p $(pgrep -x mox)
```

Record: startup time, wall time, peak RSS, binary size, idle CPU. Publish
the table with the machine model, macOS version, and tool versions — or do
not publish a comparison at all.
