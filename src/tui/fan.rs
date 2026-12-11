//! Fan Control TUI: read-only monitoring with periodic refresh.

use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::components;
use super::theme::Theme;
use crate::app::{BgEvent, Ctx};
use crate::core::fan::{self, FanMode, FanStatus};
use crate::core::Result;

pub struct FanState {
    pub gen: u64,
    pub status: Option<FanStatus>,
    pub error: Option<String>,
    pub last_refresh: Option<Instant>,
    pub refreshing: bool,
    pub status_line: Option<String>,
}

pub fn create(ctx: &mut Ctx) -> FanState {
    let mut state = FanState {
        gen: ctx.new_gen(),
        status: None,
        error: None,
        last_refresh: None,
        refreshing: false,
        status_line: None,
    };
    spawn_sample(ctx, &mut state);
    state
}

pub fn spawn_sample(ctx: &mut Ctx, state: &mut FanState) {
    if state.refreshing {
        return;
    }
    state.refreshing = true;
    let gen = state.gen;
    let tx = ctx.events_tx.clone();
    std::thread::spawn(move || {
        let result = fan::read_status();
        let _ = tx.send(BgEvent::FanSampled {
            gen,
            result: Box::new(result),
        });
    });
}

pub fn on_sample(state: &mut FanState, result: Result<FanStatus>) {
    state.refreshing = false;
    state.last_refresh = Some(Instant::now());
    match result {
        Ok(status) => {
            state.status = Some(status);
            state.error = None;
        }
        Err(err) => {
            state.error = Some(err.to_string());
        }
    }
}

pub fn on_tick(ctx: &mut Ctx, state: &mut FanState) {
    if state
        .last_refresh
        .is_none_or(|at| at.elapsed() >= fan::REFRESH_INTERVAL)
    {
        spawn_sample(ctx, state);
    }
}

pub fn on_key(ctx: &mut Ctx, state: &mut FanState, key: KeyEvent) {
    match key.code {
        KeyCode::Char('?') => ctx.show_help = true,
        KeyCode::Char('r') => spawn_sample(ctx, state),
        KeyCode::Char('a') => {
            state.status_line = Some(
                "Fans are managed by macOS (automatic mode). Mox never overrides fan control."
                    .into(),
            )
        }
        KeyCode::Char('m') => {
            state.status_line = Some(
                "Manual fan control is disabled for safety (hardware-gated enhancement).".into(),
            )
        }
        KeyCode::Char('q') | KeyCode::Esc => ctx.pop(),
        _ => {}
    }
}

pub fn draw(frame: &mut Frame, area: Rect, state: &FanState, tick: usize) {
    let _ = tick;
    let layout = Layout::vertical([
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .split(area);

    let mut header = vec![
        Span::styled(
            format!("{} ", crate::tui::theme::glyph::POINTER),
            Theme::selected(),
        ),
        Span::styled("Fan Control", Theme::title()),
    ];
    header.push(Span::styled("  ·  read-only", Theme::muted()));
    if let Some(line) = &state.status_line {
        header.push(Span::styled(format!("  ·  {line}"), Theme::warning()));
    }
    frame.render_widget(Paragraph::new(Line::from(header)), layout[0]);

    let mut lines: Vec<Line> = Vec::new();
    if let Some(error) = &state.error {
        lines.push(Line::from(Span::styled(
            "  Fan monitoring is unavailable on this machine.",
            Theme::error(),
        )));
        lines.push(Line::from(Span::styled(
            format!("  {}", components::truncate(error, 72)),
            Theme::muted(),
        )));
        lines.push(Line::from(""));
        lines.push(Line::from(Span::styled(
            "  Mox supports fan monitoring on macOS hardware with an accessible SMC.",
            Theme::muted(),
        )));
    } else if let Some(status) = &state.status {
        if status.fans.is_empty() {
            lines.push(Line::from(Span::styled(
                "  No fans detected on this machine.",
                Theme::muted(),
            )));
        }
        for fan_info in &status.fans {
            let range = match fan_info.max_rpm {
                Some(max) => format!("  (min {:.0} · max {:.0} RPM)", fan_info.min_rpm, max),
                None => String::new(),
            };
            lines.push(Line::from(vec![
                Span::raw(format!("  Fan {}  ", fan_info.index)),
                Span::styled(components::truncate(&fan_info.label, 32), Theme::selected()),
                Span::raw(format!("  {:>6.0} RPM", fan_info.rpm)),
                Span::styled(range, Theme::muted()),
            ]));
        }
        if !status.temps.is_empty() {
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                format!("  {} Temperatures", crate::tui::theme::glyph::TEMP),
                Theme::muted(),
            )));
            for temp in &status.temps {
                let color = if temp.celsius >= 80.0 {
                    Theme::ERROR
                } else if temp.celsius >= 65.0 {
                    Theme::WARNING
                } else {
                    Theme::SUCCESS
                };
                lines.push(Line::from(vec![
                    Span::raw(format!("  {:<20}", temp.label)),
                    Span::styled(
                        format!("{:>6.1} °C", temp.celsius),
                        ratatui::style::Style::default().fg(color),
                    ),
                    Span::styled(format!("  {}", temp.key), Theme::muted()),
                ]));
            }
        }
        lines.push(Line::from(""));
        let mode = match status.mode {
            FanMode::Auto => "automatic (managed by macOS)",
            FanMode::Forced => "forced by another tool",
            FanMode::Unknown => "unknown",
        };
        lines.push(Line::from(Span::styled(
            format!("  Control mode: {mode}"),
            Theme::muted(),
        )));
        #[cfg(target_os = "macos")]
        lines.push(Line::from(Span::styled(
            format!("  {}", crate::macos::hardware::summary()),
            Theme::muted(),
        )));
        lines.push(Line::from(Span::styled(
            "  Mox monitors fans read-only; manual control is a hardware-gated enhancement.",
            Theme::muted(),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "  Reading fan sensors…",
            Theme::muted(),
        )));
    }
    frame.render_widget(Paragraph::new(lines), layout[1]);

    let elapsed = state
        .last_refresh
        .map(|at| at.elapsed().as_secs().min(99))
        .unwrap_or(0);
    components::draw_hints(
        frame,
        layout[2],
        &[
            ("r", "Refresh"),
            ("a", "Auto info"),
            ("m", "Manual info"),
            ("Esc", "Back"),
            (&format!("updated {elapsed}s ago"), ""),
        ],
    );
}
