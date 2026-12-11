//! Fan decoding, monitor sampling and shared utility tests.

use std::time::Instant;

use mox::core::fan::{self, decode};
use mox::core::monitor::Monitor;
use mox::core::{human_duration, human_size, is_bundle_id_like, normalize_identifier};

#[test]
fn fan_decoders_cover_smc_types() {
    // fpe2 (RPM): 0x1F40 = 8000 -> 2000.0 RPM
    assert_eq!(decode::fpe2(&[0x1F, 0x40]), 2000.0);
    // sp78 (temperature): 0x1E 0x66 = 7782 -> 30.3984375 C
    let temp = decode::sp78(&[0x1E, 0x66]);
    assert!((temp - 30.3984375).abs() < 1e-9);
    // ui8 (fan count)
    assert_eq!(decode::ui8(&[2]), 2);
    assert_eq!(decode::ui8(&[]), 0);
    // ch8* fan names
    assert_eq!(decode::chars(b"Left side\0\0"), "Left side");
    // fourcc
    assert_eq!(decode::fourcc(u32::from_be_bytes(*b"sp78")), "sp78");
}

#[test]
// Deliberate constant: this test pins the safety contract into CI.
#[allow(clippy::assertions_on_constants)]
fn fan_mode_and_constants_are_safe_by_default() {
    assert!(!fan::MANUAL_CONTROL_SUPPORTED);
    assert_eq!(fan::REFRESH_INTERVAL, std::time::Duration::from_secs(2));
    assert!(fan::TEMPERATURE_SENSORS
        .iter()
        .all(|(key, label)| { key.len() == 4 && !label.is_empty() }));
}

#[test]
fn fan_read_status_reports_unsupported_platform_off_macos() {
    let result = fan::read_status();
    if cfg!(target_os = "macos") {
        // On real hardware this may succeed or fail depending on SMC access;
        // either way it must not panic.
        let _ = result;
    } else {
        let err = result.unwrap_err();
        assert!(err.to_string().contains("macOS"));
    }
}

#[test]
fn monitor_samples_live_metrics() {
    let mut monitor = Monitor::new();
    let _ = monitor.sample(10); // warm-up for CPU deltas
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    let sample = monitor.sample(10);
    assert!(sample.mem_total > 0);
    assert!(!sample.disks.is_empty());
    assert!(sample.cpu_usage >= 0.0);
    assert!(!sample.top_by_cpu.is_empty());
    // Sorted descending by memory.
    let mems: Vec<u64> = sample.top_by_mem.iter().map(|p| p.mem_bytes).collect();
    let mut sorted = mems.clone();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    assert_eq!(mems, sorted);
}

#[test]
fn net_rates_derive_from_totals() {
    use mox::core::monitor::{NetTotals, Sample};
    let sample = Sample {
        cpu_usage: 0.0,
        per_core: vec![],
        mem_total: 1,
        mem_used: 0,
        disks: vec![],
        net: NetTotals {
            total_rx: 2000,
            total_tx: 1000,
        },
        uptime_secs: 0,
        load: (0.0, 0.0, 0.0),
        os_version: None,
        top_by_cpu: vec![],
        top_by_mem: vec![],
    };
    let prev = Some((
        Instant::now() - std::time::Duration::from_secs(2),
        NetTotals {
            total_rx: 0,
            total_tx: 0,
        },
    ));
    let (rx, tx) = sample.net_rates(prev);
    assert_eq!(rx, 1000.0);
    assert_eq!(tx, 500.0);
    let (rx0, tx0) = sample.net_rates(None);
    assert_eq!((rx0, tx0), (0.0, 0.0));
}

#[test]
fn human_helpers_format() {
    assert_eq!(human_duration(59), "59s");
    assert_eq!(human_duration(125), "2m 5s");
    assert_eq!(human_duration(7200), "2h 0m 0s");
    assert_eq!(human_duration(2 * 86_400 + 3 * 3600), "2d 3h 0m");
    assert_eq!(human_size(999), "999 B");
}

#[test]
fn identifier_matching_helpers() {
    assert!(is_bundle_id_like("com.apple.dock"));
    assert!(is_bundle_id_like("dev.zed.Zed"));
    assert!(!is_bundle_id_like("Zed"));
    assert!(!is_bundle_id_like(".hidden"));
    assert!(!is_bundle_id_like("a..b"));
    assert_eq!(normalize_identifier("Orbit App!"), "orbitapp");
}
