//! CLI definition and non-interactive (text) command runners.
//!
//! Interactive behavior: every feature command opens its TUI when attached
//! to a terminal. Text mode is used for read-only output, JSON, and
//! scripted usage; destructive non-interactive operations require an
//! explicit, intentional confirmation flag.

use std::io::IsTerminal;
use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::core::cleaner::{CleanupItem, CleanupReport, ScanOutcome};
use crate::core::uninstaller::{self, UninstallReport};
use crate::core::{analyzer, cleaner, fan, human_size, monitor, MoxError};

#[derive(Parser)]
#[command(name = "mox", version, about = "Keep your Mac clean, cool, and fast.")]
pub struct Cli {
    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand)]
pub enum Command {
    /// Smart Cleaner — scan for reclaimable space and clean it safely
    Clean {
        /// Execute the cleanup of the items selected by the default rules
        #[arg(long)]
        execute: bool,
        /// Explicitly confirm a non-interactive cleanup (required with --execute)
        #[arg(long, requires = "execute")]
        yes: bool,
        /// Emit the scan result as JSON (implies non-interactive mode)
        #[arg(long)]
        json: bool,
    },
    /// App Uninstaller — remove applications and their related files
    Uninstall {
        /// List installed applications and exit
        #[arg(long)]
        list: bool,
        /// Application name or bundle identifier to remove
        #[arg(long, conflicts_with = "list")]
        app: Option<String>,
        /// Explicitly confirm a non-interactive uninstall (required with --app)
        #[arg(long, requires = "app")]
        yes: bool,
        /// Emit output as JSON (implies non-interactive mode)
        #[arg(long)]
        json: bool,
    },
    /// Disk Analyzer — find out what is using your disk
    Analyze {
        /// Directory to analyze (defaults to your home directory)
        #[arg(value_name = "PATH")]
        path: Option<PathBuf>,
        /// Number of largest files to report
        #[arg(long, default_value_t = 20)]
        top: usize,
        /// Emit the result as JSON (implies non-interactive mode)
        #[arg(long)]
        json: bool,
    },
    /// Fan Control — read-only fan and temperature monitoring
    Fan {
        #[command(subcommand)]
        subcommand: Option<FanCommand>,
    },
    /// System Monitor — CPU, memory, disk, network and processes
    Status {
        /// Print one text report and exit
        #[arg(long)]
        once: bool,
        /// Emit the report as JSON (implies non-interactive mode)
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
pub enum FanCommand {
    /// Show fans and temperatures (default)
    Status,
    /// Report the fan-control mode (Mox never overrides firmware control)
    Auto,
}

/// Which screen the TUI should open on.
pub enum Launch {
    Menu,
    Cleaner,
    Uninstaller,
    Analyzer(Option<PathBuf>),
    Fan,
    Monitor,
}

pub fn run(cli: Cli) -> i32 {
    let interactive = std::io::stdin().is_terminal();
    match cli.command {
        None => launch_tui(Launch::Menu),
        Some(Command::Clean { execute, yes, json }) => {
            if interactive && !json {
                launch_tui(Launch::Cleaner)
            } else {
                text_clean(execute, yes, json)
            }
        }
        Some(Command::Uninstall {
            list,
            app,
            yes,
            json,
        }) => {
            if interactive && !json && !list && app.is_none() {
                launch_tui(Launch::Uninstaller)
            } else {
                text_uninstall(list, app, yes, json)
            }
        }
        Some(Command::Analyze { path, top, json }) => {
            if interactive && !json {
                launch_tui(Launch::Analyzer(path))
            } else {
                text_analyze(path, top, json)
            }
        }
        Some(Command::Fan { subcommand }) => {
            if interactive {
                launch_tui(Launch::Fan)
            } else {
                text_fan(matches!(subcommand, Some(FanCommand::Auto)))
            }
        }
        Some(Command::Status { once, json }) => {
            if interactive && !once && !json {
                launch_tui(Launch::Monitor)
            } else {
                text_status(json)
            }
        }
    }
}

fn launch_tui(launch: Launch) -> i32 {
    match crate::tui::run_app(launch) {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("mox: {err}");
            1
        }
    }
}

fn fail(err: &MoxError) -> i32 {
    eprintln!("mox: {err}");
    crate::core::exit_code(err)
}

// ---------------------------------------------------------------------------
// Smart Cleaner (text)
// ---------------------------------------------------------------------------

fn text_clean(execute: bool, yes: bool, json: bool) -> i32 {
    let roots = crate::app::default_roots();
    let installed = uninstaller::installed_identity();
    match cleaner::scan(&roots, &installed, None, None) {
        Ok(outcome) => {
            if json {
                return print_json(&outcome);
            }
            println!("Mox Smart Cleaner — dry-run scan (nothing is deleted)");
            println!();
            for (category, items) in outcome.grouped() {
                let bytes: u64 = items.iter().map(|item| item.size).sum();
                println!(
                    "{} — {} item(s), {}",
                    category.label(),
                    items.len(),
                    human_size(bytes)
                );
                for item in items.iter().take(10) {
                    println!(
                        "  {:>9}  {}{}",
                        human_size(item.size),
                        item.path.display(),
                        if item.selected {
                            String::new()
                        } else {
                            "   (not selected by default)".to_string()
                        }
                    );
                }
                if items.len() > 10 {
                    println!("  … and {} more", items.len() - 10);
                }
                println!();
            }
            println!(
                "Total reclaimable: {}  ·  selected by default: {}",
                human_size(outcome.total_reclaimable()),
                human_size(outcome.selected_reclaimable()),
            );
            if execute {
                if !yes {
                    eprintln!("mox: refusing a destructive non-interactive cleanup without --yes");
                    return 2;
                }
                return execute_clean(&outcome, &roots);
            }
            println!("Run `mox clean` in a terminal for the interactive cleanup.");
            0
        }
        Err(err) => fail(&err),
    }
}

fn execute_clean(outcome: &ScanOutcome, roots: &cleaner::CleanupRoots) -> i32 {
    let selected: Vec<CleanupItem> = outcome
        .items
        .iter()
        .filter(|item| item.selected)
        .cloned()
        .collect();
    if selected.is_empty() {
        println!("Nothing selected for cleanup.");
        return 0;
    }
    match cleaner::execute(&selected, roots) {
        Ok(report) => {
            print_report(&report);
            if report.failed > 0 {
                1
            } else {
                0
            }
        }
        Err(err) => fail(&err),
    }
}

fn print_report(report: &CleanupReport) {
    println!(
        "Cleaned {} item(s), reclaimed {}.",
        report.moved,
        human_size(report.bytes_reclaimed)
    );
    for failure in &report.failures {
        eprintln!("  failed: {failure}");
    }
}

// ---------------------------------------------------------------------------
// App Uninstaller (text)
// ---------------------------------------------------------------------------

fn text_uninstall(list: bool, app: Option<String>, yes: bool, json: bool) -> i32 {
    let apps = uninstaller::discover_apps(
        &uninstaller::default_app_dirs(),
        &uninstaller::RunningApps::detect(),
    );
    if list {
        if json {
            return print_json(&apps);
        }
        println!("Installed applications:");
        for app in &apps {
            let version = app.version.as_deref().unwrap_or("—");
            println!(
                "  {:<30} {:<10} {:>9}  {:<10} {}{}",
                app.name,
                version,
                human_size(app.size),
                app.source.label(),
                app.path.display(),
                if app.protected { "  [protected]" } else { "" },
            );
        }
        return 0;
    }
    let Some(query) = app else {
        eprintln!("mox: nothing to do — use --list, or --app <name> with --yes");
        return 2;
    };
    if !yes {
        eprintln!("mox: refusing a destructive non-interactive uninstall without --yes");
        return 2;
    }
    let Some(target) = uninstaller::find_app(&apps, &query) else {
        eprintln!("mox: no application matches '{query}'");
        return 2;
    };
    let roots = crate::app::default_roots();
    let target = target.clone();
    match uninstaller::build_plan(&target, &roots, &uninstaller::RunningApps::detect()) {
        Ok(plan) => {
            println!(
                "Uninstalling {} ({} + {} related file(s), {})",
                plan.app.name,
                human_size(plan.app.size),
                plan.related.iter().filter(|r| r.selected).count(),
                human_size(plan.total_bytes(false)),
            );
            for related in plan.related.iter().filter(|r| r.selected) {
                println!("  {}", related.path.display());
            }
            match uninstaller::execute_plan(&plan, &roots, &uninstaller::RunningApps::detect()) {
                Ok(report) => {
                    print_uninstall_report(&report);
                    if report.failed > 0 {
                        1
                    } else {
                        0
                    }
                }
                Err(err) => fail(&err),
            }
        }
        Err(err) => fail(&err),
    }
}

fn print_uninstall_report(report: &UninstallReport) {
    println!(
        "Removed {} item(s), reclaimed {}.",
        report.removed,
        human_size(report.bytes_reclaimed)
    );
    for failure in &report.failures {
        eprintln!("  failed: {failure}");
    }
}

// ---------------------------------------------------------------------------
// Disk Analyzer (text)
// ---------------------------------------------------------------------------

fn text_analyze(path: Option<PathBuf>, top: usize, json: bool) -> i32 {
    let root = path.unwrap_or_else(crate::core::home_dir);
    match analyzer::scan(
        &root,
        analyzer::ScanOptions::with_top_files(top),
        None,
        None,
    ) {
        Ok(result) => {
            if json {
                return print_json(&result);
            }
            println!("Disk usage of {}", result.stats.root.display());
            if let Some((total, available)) = analyzer::disk_capacity(&result.stats.root) {
                println!(
                    "Volume: {} free of {}",
                    human_size(available),
                    human_size(total)
                );
            }
            println!(
                "Total: {} in {} files, {} directories ({} ms){}",
                human_size(result.stats.total_size),
                result.stats.total_files,
                result.stats.total_dirs,
                result.stats.duration_ms,
                if result.stats.error_count > 0 {
                    format!(" · {} unreadable entries", result.stats.error_count)
                } else {
                    String::new()
                }
            );
            println!();
            println!("Largest items in this directory:");
            for child in result.children.iter().take(15) {
                println!(
                    "  {:>9}  {}{}",
                    human_size(child.size),
                    child.path.display(),
                    if child.is_dir { "/" } else { "" }
                );
            }
            if !result.largest_files.is_empty() {
                println!();
                println!("Largest files:");
                for file in &result.largest_files {
                    println!("  {:>9}  {}", human_size(file.size), file.path.display());
                }
            }
            0
        }
        Err(err) => fail(&err),
    }
}

// ---------------------------------------------------------------------------
// Fan Control (text)
// ---------------------------------------------------------------------------

fn text_fan(auto: bool) -> i32 {
    match fan::read_status() {
        Ok(status) => {
            println!("Fan status ({})", status.source);
            for info in &status.fans {
                let range = info
                    .max_rpm
                    .map(|max| format!(" (min {:.0} · max {:.0})", info.min_rpm, max))
                    .unwrap_or_default();
                println!("  Fan {}: {:>6.0} RPM{}", info.index, info.rpm, range);
            }
            for temp in &status.temps {
                println!("  {}: {:.1} °C ({})", temp.label, temp.celsius, temp.key);
            }
            println!(
                "  Mode: {}",
                match status.mode {
                    fan::FanMode::Auto => "automatic (managed by macOS)",
                    fan::FanMode::Forced => "forced by another tool",
                    fan::FanMode::Unknown => "unknown",
                }
            );
            if auto {
                println!(
                    "Mox never overrides fan control; macOS manages fan speed in automatic mode."
                );
            }
            0
        }
        Err(err) => fail(&err),
    }
}

// ---------------------------------------------------------------------------
// System Monitor (text)
// ---------------------------------------------------------------------------

fn text_status(json: bool) -> i32 {
    let mut mon = monitor::Monitor::new();
    let _ = mon.sample(10); // warm-up so CPU usage has a delta window
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    let sample = mon.sample(10);
    if json {
        return print_json(&sample);
    }
    println!(
        "CPU {:.1}%   RAM {}/{}   uptime {}",
        sample.cpu_usage,
        human_size(sample.mem_used),
        human_size(sample.mem_total),
        crate::core::human_duration(sample.uptime_secs),
    );
    if let Some(version) = &sample.os_version {
        println!("OS version: {version}");
    }
    for disk in sample.disks.iter().take(3) {
        println!(
            "Disk {}: {} free of {}",
            disk.mount,
            human_size(disk.available),
            human_size(disk.total)
        );
    }
    println!(
        "Network totals: ↓ {} received · ↑ {} sent",
        human_size(sample.net.total_rx),
        human_size(sample.net.total_tx)
    );
    println!("Top processes by CPU:");
    for proc in sample.top_by_cpu.iter().take(5) {
        println!(
            "  {:>6}  {:<28} {:>5.1}%  {}",
            proc.pid,
            proc.name,
            proc.cpu,
            human_size(proc.mem_bytes)
        );
    }
    println!("Top processes by memory:");
    for proc in sample.top_by_mem.iter().take(5) {
        println!(
            "  {:>6}  {:<28} {:>5.1}%  {}",
            proc.pid,
            proc.name,
            proc.cpu,
            human_size(proc.mem_bytes)
        );
    }
    0
}

fn print_json<T: serde::Serialize>(value: &T) -> i32 {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            println!("{text}");
            0
        }
        Err(err) => {
            eprintln!("mox: json encoding failed: {err}");
            1
        }
    }
}
