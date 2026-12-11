//! System Monitor TUI: live CPU, memory, disk, network and processes.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Cell, Paragraph, Row, Table};
use ratatui::Frame;

use super::components;
use super::theme::Theme;
use crate::app::{BgEvent, Ctx};
use crate::core::monitor::{Monitor, NetTotals, Sample};
use crate::core::{human_duration, human_size};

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
    state.sample = Some(sample);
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

    let mut header = vec![Span::styled("System Monitor", Theme::title())];
    header.push(Span::styled("  ·  refresh 2s · read-only", Theme::muted()));
    frame.render_widget(Paragraph::new(Line::from(header)), layout[0]);

    let mut lines: Vec<Line> = Vec::new();
    if let Some(sample) = &state.sample {
        // CPU
        lines.push(Line::from(vec![
            Span::raw("  CPU   "),
            Span::styled(format!("{:>5.1} %", sample.cpu_usage), Theme::selected()),
            Span::styled(
                format!(
                    "   cores: {}",
                    sample
                        .per_core
                        .iter()
                        .map(|c| format!("{c:.0}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                ),
                Theme::muted(),
            ),
        ]));
        // Memory
        let mem_pct = if sample.mem_total > 0 {
            (sample.mem_used as f64 / sample.mem_total as f64) * 100.0
        } else {
            0.0
        };
        lines.push(Line::from(vec![
            Span::raw("  RAM   "),
            Span::styled(
                format!(
                    "{} / {}",
                    human_size(sample.mem_used),
                    human_size(sample.mem_total)
                ),
                Theme::selected(),
            ),
            Span::styled(format!("  ({mem_pct:.0} %)"), Theme::muted()),
        ]));
        // Disk
        for disk in sample.disks.iter().take(3) {
            let free_pct = if disk.total > 0 {
                (disk.available as f64 / disk.total as f64) * 100.0
            } else {
                0.0
            };
            lines.push(Line::from(vec![
                Span::raw(format!("  DISK  {}", components::truncate(&disk.mount, 24))),
                Span::styled(
                    format!(
                        "  {} free of {}",
                        human_size(disk.available),
                        human_size(disk.total)
                    ),
                    if free_pct < 10.0 {
                        Theme::warning()
                    } else {
                        Theme::muted()
                    },
                ),
            ]));
        }
        // Network
        let (rx, tx) = state.rates;
        lines.push(Line::from(vec![
            Span::raw("  NET   "),
            Span::styled(format!("↓ {}/s", human_size(rx as u64)), Theme::selected()),
            Span::raw("   "),
            Span::styled(format!("↑ {}/s", human_size(tx as u64)), Theme::selected()),
        ]));
        lines.push(Line::from(Span::styled(
            format!(
                "  UP    {} · load {:.2} {:.2} {:.2}",
                human_duration(sample.uptime_secs),
                sample.load.0,
                sample.load.1,
                sample.load.2,
            ),
            Theme::muted(),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "  Collecting samples…",
            Theme::muted(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), layout[1]);

    // Process table.
    if let Some(sample) = &state.sample {
        let rows_area = layout[1];
        let table_height = rows_area.height.saturating_sub(8);
        let proc_area = Rect {
            y: layout[1].y + 8.min(rows_area.height),
            height: table_height,
            ..rows_area
        };
        if proc_area.height > 1 {
            let procs = match state.sort {
                ProcSort::Cpu => &sample.top_by_cpu,
                ProcSort::Mem => &sample.top_by_mem,
            };
            let rows: Vec<Row> = procs
                .iter()
                .take(proc_area.height.saturating_sub(1) as usize)
                .map(|proc| {
                    Row::new(vec![
                        Cell::from(format!("{:>7}", proc.pid)),
                        Cell::from(components::truncate(&proc.name, 28)),
                        Cell::from(format!("{:>6.1} %", proc.cpu)),
                        Cell::from(format!("{:>9}", human_size(proc.mem_bytes))),
                    ])
                })
                .collect();
            let widths = [
                Constraint::Length(9),
                Constraint::Min(10),
                Constraint::Length(10),
                Constraint::Length(12),
            ];
            let title = match state.sort {
                ProcSort::Cpu => " Processes — by CPU (m: by memory) ",
                ProcSort::Mem => " Processes — by memory (c: by CPU) ",
            };
            let table = Table::new(rows, widths)
                .header(Row::new(vec!["PID", "Name", "CPU", "Memory"]).style(Theme::muted()))
                .block(super::components::block_title(title));
            frame.render_widget(table, proc_area);
        }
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
