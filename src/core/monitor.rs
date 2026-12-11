//! System Monitor: read-only sampling of CPU, memory, disk, network and
//! processes. The caller controls refresh frequency; nothing polls while no
//! monitor screen is active.

use std::path::PathBuf;
use std::time::Instant;

use sysinfo::{ProcessesToUpdate, System};

#[derive(Debug, Clone, serde::Serialize)]
pub struct DiskUsage {
    pub mount: String,
    pub total: u64,
    pub available: u64,
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize)]
pub struct NetTotals {
    pub total_rx: u64,
    pub total_tx: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ProcInfo {
    pub pid: u32,
    pub name: String,
    pub cpu: f32,
    pub mem_bytes: u64,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Sample {
    pub cpu_usage: f32,
    pub per_core: Vec<f32>,
    pub mem_total: u64,
    pub mem_used: u64,
    pub disks: Vec<DiskUsage>,
    pub net: NetTotals,
    pub uptime_secs: u64,
    pub load: (f64, f64, f64),
    pub os_version: Option<String>,
    pub top_by_cpu: Vec<ProcInfo>,
    pub top_by_mem: Vec<ProcInfo>,
}

impl Sample {
    /// Network rates in bytes/sec, given the previous totals snapshot.
    pub fn net_rates(&self, prev: Option<(Instant, NetTotals)>) -> (f64, f64) {
        match prev {
            Some((at, prev_net)) => {
                let dt = at.elapsed().as_secs_f64();
                if dt <= 0.0 {
                    return (0.0, 0.0);
                }
                let rx = self.net.total_rx.saturating_sub(prev_net.total_rx) / dt as u64;
                let tx = self.net.total_tx.saturating_sub(prev_net.total_tx) / dt as u64;
                (rx as f64, tx as f64)
            }
            None => (0.0, 0.0),
        }
    }
}

/// Stateful sampler. Reuse one instance per monitor session so CPU deltas
/// accumulate correctly.
pub struct Monitor {
    sys: System,
    networks: sysinfo::Networks,
}

impl Default for Monitor {
    fn default() -> Self {
        Self::new()
    }
}

impl Monitor {
    pub fn new() -> Self {
        let mut networks = sysinfo::Networks::new_with_refreshed_list();
        let _ = networks.refresh(true);
        Self {
            sys: System::new(),
            networks,
        }
    }

    /// Take a fresh sample. `top` bounds the process lists.
    pub fn sample(&mut self, top: usize) -> Sample {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        self.sys.refresh_processes(ProcessesToUpdate::All, true);
        self.networks.refresh(true);

        let mut total_rx = 0u64;
        let mut total_tx = 0u64;
        for (_name, data) in self.networks.iter() {
            total_rx += data.total_received();
            total_tx += data.total_transmitted();
        }

        let disks = sysinfo::Disks::new_with_refreshed_list();
        let disks: Vec<DiskUsage> = disks
            .list()
            .iter()
            .map(|d| DiskUsage {
                mount: d.mount_point().display().to_string(),
                total: d.total_space(),
                available: d.available_space(),
            })
            .collect();

        let mut procs: Vec<ProcInfo> = self
            .sys
            .processes()
            .values()
            .map(|p| ProcInfo {
                pid: p.pid().as_u32(),
                name: p.name().to_string_lossy().into_owned(),
                cpu: p.cpu_usage(),
                mem_bytes: p.memory(),
            })
            .collect();

        procs.sort_by(|a, b| {
            b.cpu
                .partial_cmp(&a.cpu)
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        let top_by_cpu = procs.iter().take(top).cloned().collect();
        procs.sort_by(|a, b| b.mem_bytes.cmp(&a.mem_bytes));
        let top_by_mem = procs.into_iter().take(top).collect();

        let mem_total = self.sys.total_memory();
        let mem_used = mem_total.saturating_sub(self.sys.available_memory());

        Sample {
            cpu_usage: self.sys.global_cpu_usage(),
            per_core: self.sys.cpus().iter().map(|c| c.cpu_usage()).collect(),
            mem_total,
            mem_used,
            disks,
            net: NetTotals { total_rx, total_tx },
            uptime_secs: System::uptime(),
            load: {
                let load = System::load_average();
                (load.one, load.five, load.fifteen)
            },
            os_version: System::os_version(),
            top_by_cpu,
            top_by_mem,
        }
    }
}
