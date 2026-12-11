//! System Monitor TUI: live CPU, memory, disk, network and processes.
//! Mole-style flat dashboard: two columns on wide terminals, stacked when narrow.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table};
use ratatui::Frame;

use super::components;
use super::theme::{glyph, mini_bar, sparkline, Theme};
use crate::app::{BgEvent, Ctx};
use crate::core::monitor::{Monitor, NetTotals, Sample};
use crate::core::{human_duration, human_size};

const HISTORY_LEN: usize = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcSort {
    Cpu,
    Mem,
}

pub struct MonitorState {
    pub gen: u64,
    pub sample: Option<Sample>,
    pub prev_net: Option<(Instant, NetTotals)>,
    pub rates: (f64, f64),
    pub cpu_hist: Vec<f64>,
    pub rx_hist: Vec<f64>,
    pub tx_hist: Vec<f64>,
    pub sort: ProcSort,
    pub last_refresh: Option<Instant>,
    pub refreshing: bool,
}

pub fn create(ctx: &mut Ctx) -> MonitorState {
    let mut state = MonitorState {
        gen: ctx.new_gen(),
        sample: None,
        prev_net: None,
        rates: (0.0, 0.0),
        cpu_hist: Vec::new(),
        rx_hist: Vec::new(),
        tx_hist: Vec::new(),
        sort: ProcSort::Cpu,
        last_refresh: None,
        refreshing: false,
    };
    spawn_sample(ctx, &mut state);
    state
}

pub fn spawn_sample(ctx: &mut Ctx, state: &mut MonitorState) {
    if state.refreshing {
        return;
    }
    state.refreshing = true;
    let gen = state.gen;
    let tx = ctx.events_tx.clone();
    std::thread::spawn(move || {
        let mut monitor = Monitor::new();
        let sample = monitor.sample(20);
        let _ = tx.send(BgEvent::MonitorSampled {
            gen,
            sample: Box::new(sample),
        });
    });
}

pub fn on_sample(state: &mut MonitorState, sample: Sample) {
    state.refreshing = false;
    state.last_refresh = Some(Instant::now());
    let prev = state.prev_net;
    state.rates = sample.net_rates(prev);
    state.prev_net = Some((Instant::now(), sample.net));
    push_history(&mut state.cpu_hist, sample.cpu_usage as f64);
    push_history(&mut state.rx_hist, state.rates.0);
    push_history(&mut state.tx_hist, state.rates.1);
    state.sample = Some(sample);
}

fn push_history(hist: &mut Vec<f64>, value: f64) {
    if hist.len() >= HISTORY_LEN {
        hist.remove(0);
    }
    hist.push(value);
}

pub fn on_tick(ctx: &mut Ctx, state: &mut MonitorState) {
    if state
        .last_refresh
        .is_none_or(|at| at.elapsed().as_millis() >= 2_000)
    {
        spawn_sample(ctx, state);
    }
}

pub fn on_key(ctx: &mut Ctx, state: &mut MonitorState, key: KeyEvent) {
    match key.code {
        KeyCode::Char('?') => ctx.show_help = true,
        KeyCode::Char('c') => state.sort = ProcSort::Cpu,
        KeyCode::Char('m') => state.sort = ProcSort::Mem,
        KeyCode::Char('r') => spawn_sample(ctx, state),
        KeyCode::Char('q') | KeyCode::Esc => ctx.pop(),
        _ => {}
    }
}

pub fn draw(frame: &mut Frame, area: Rect, state: &MonitorState, tick: usize) {
    let _ = tick;
    let layout = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .split(area);

    let mut header = vec![
        Span::styled(format!("{glyph} ", glyph = glyph::PROCS), Theme::selected()),
        Span::styled("System Monitor", Theme::title()),
    ];
    header.push(Span::styled("  ·  refresh 2s · read-only", Theme::muted()));
    frame.render_widget(Paragraph::new(Line::from(header)), layout[0]);

    let wide = area.width >= 100;
    if wide {
        let cols = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(layout[1]);
        draw_left_column(frame, cols[0], state);
        draw_right_column(frame, cols[1], state);
    } else {
        draw_left_column(frame, layout[1], state);
    }

    components::draw_hints(
        frame,
        layout[2],
        &[
            ("c", "Sort CPU"),
            ("m", "Sort RAM"),
            ("r", "Refresh"),
            ("Esc", "Back"),
        ],
    );
}

fn section(title: &str, glyph: &str, context: Option<String>) -> Line<'static> {
    let mut spans = vec![
        Span::styled(format!("{glyph} "), Theme::selected()),
        Span::styled(title.to_string(), Theme::title()),
    ];
    if let Some(ctx) = context {
        spans.push(Span::styled(format!("  {ctx}"), Theme::muted()));
    }
    Line::from(spans)
}

fn gauge_line(label: &str, ratio: f64, text: String, width: usize) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("  {label:<6}"), Theme::muted()),
        Span::styled(crate::tui::theme::bar(ratio, width), Theme::selected()),
        Span::raw(format!("  {text}")),
    ])
}

fn draw_left_column(frame: &mut Frame, area: Rect, state: &MonitorState) {
    let mut lines: Vec<Line> = Vec::new();
    let width = area.width.saturating_sub(20).clamp(8, 22) as usize;

    if let Some(sample) = &state.sample {
        // ⚙ CPU
        let cpu_ratio = sample.cpu_usage as f64 / 100.0;
        let cores = sample.per_core.len();
        lines.push(section(
            "CPU",
            glyph::CPU,
            Some(format!(
                "load {:.2} {:.2} {:.2} ({cores} cores)",
                sample.load.0, sample.load.1, sample.load.2
            )),
        ));
        lines.push(gauge_line(
            "Total",
            cpu_ratio,
            format!("{:>5.1} %", sample.cpu_usage),
            width,
        ));
        for (index, core) in sample.per_core.iter().take(8).enumerate() {
            lines.push(gauge_line(
                &format!("Core {}", index + 1),
                *core as f64 / 100.0,
                format!("{core:.1}%"),
                width,
            ));
        }
        lines.push(Line::from(""));

        // ▦ Memory
        let mem_ratio = if sample.mem_total > 0 {
            sample.mem_used as f64 / sample.mem_total as f64
        } else {
            0.0
        };
        lines.push(section("Memory", glyph::MEMORY, None));
        lines.push(gauge_line(
            "Used",
            mem_ratio,
            format!(
                "{} / {}",
                human_size(sample.mem_used),
                human_size(sample.mem_total)
            ),
            width,
        ));
        lines.push(Line::from(""));

        // ⇅ Network
        let (rx, tx) = state.rates;
        lines.push(section(
            "Network",
            glyph::NET,
            Some("last 24 samples".to_string()),
        ));
        lines.push(Line::from(vec![
            Span::styled("  Down   ", Theme::muted()),
            Span::styled(sparkline(&state.rx_hist, width), Theme::selected()),
            Span::raw(format!("  {}/s", human_size(rx as u64))),
        ]));
        lines.push(Line::from(vec![
            Span::styled("  Up     ", Theme::muted()),
            Span::styled(sparkline(&state.tx_hist, width), Theme::selected()),
            Span::raw(format!("  {}/s", human_size(tx as u64))),
        ]));
    } else {
        lines.push(Line::from(Span::styled(
            "  Collecting samples…",
            Theme::muted(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_right_column(frame: &mut Frame, area: Rect, state: &MonitorState) {
    let Some(sample) = &state.sample else {
        return;
    };
    let width = area.width.saturating_sub(20).clamp(8, 22) as usize;
    let top = area.height.min(20);

    let disk_area = Rect {
        height: (top / 3).max(3),
        ..area
    };
    let proc_area = Rect {
        y: area.y + disk_area.height + 1,
        height: area.height.saturating_sub(disk_area.height + 1),
        ..area
    };

    // ▤ Disk
    let mut disk_lines: Vec<Line> = vec![section("Disk", glyph::DISK, None)];
    for disk in sample.disks.iter().take(3) {
        let used_ratio = if disk.total > 0 {
            1.0 - (disk.available as f64 / disk.total as f64)
        } else {
            0.0
        };
        disk_lines.push(gauge_line(
            &components::truncate(disk.mount.trim_end_matches('/'), 8),
            used_ratio,
            format!("{} free", human_size(disk.available)),
            width,
        ));
    }
    disk_lines.push(Line::from(Span::styled(
        format!(
            "  {} uptime · {}",
            human_duration(sample.uptime_secs),
            sample
                .os_version
                .as_deref()
                .map(|v| format!("macOS {v}"))
                .unwrap_or_default()
        ),
        Theme::muted(),
    )));
    frame.render_widget(Paragraph::new(disk_lines), disk_area);

    // ▶ Processes
    let proc_header = match state.sort {
        ProcSort::Cpu => "Processes — by CPU (m: memory)",
        ProcSort::Mem => "Processes — by memory (c: CPU)",
    };
    if proc_area.height > 2 {
        let lines: Vec<Line> = vec![section(proc_header, glyph::PROCS, None)];
        frame.render_widget(
            Paragraph::new(lines),
            Rect {
                height: 1,
                ..proc_area
            },
        );

        let list_area = Rect {
            y: proc_area.y + 1,
            height: proc_area.height - 1,
            ..proc_area
        };
        let procs = match state.sort {
            ProcSort::Cpu => &sample.top_by_cpu,
            ProcSort::Mem => &sample.top_by_mem,
        };
        let rows: Vec<Row> = procs
            .iter()
            .take(list_area.height.saturating_sub(1) as usize)
            .map(|proc| {
                Row::new(vec![
                    Cell::from(components::truncate(&proc.name, 24)),
                    Cell::from(mini_bar(proc.cpu as f64 / 100.0)),
                    Cell::from(format!("{:>5.1}%", proc.cpu)),
                    Cell::from(format!("{:>8}", human_size(proc.mem_bytes))),
                ])
            })
            .collect();
        let widths = [
            Constraint::Min(12),
            Constraint::Length(6),
            Constraint::Length(7),
            Constraint::Length(9),
        ];
        let table = Table::new(rows, widths)
            .header(Row::new(vec!["Name", "", "CPU", "Memory"]).style(Theme::muted()));
        frame.render_widget(table, list_area);
    }
}
