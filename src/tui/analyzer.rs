//! Disk Analyzer TUI: streaming scan with navigation, sorting and cancellation.

use std::path::PathBuf;
use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{ListState, Paragraph};
use ratatui::Frame;

use super::components;
use super::navigation;
use super::theme::{glyph, spinner, Theme};
use crate::app::{BgEvent, Ctx};
use crate::core::analyzer::{self, ScanOptions, ScanResult};
use crate::core::{home_dir, human_size, Cancel, MoxError, Progress, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Scanning,
    Ready,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Dirs,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Size,
    Name,
}

pub struct AnalyzerState {
    pub gen: u64,
    pub root: PathBuf,
    pub path_stack: Vec<PathBuf>,
    pub phase: Phase,
    pub view: View,
    pub sort: Sort,
    pub result: Option<ScanResult>,
    pub sel: ListState,
    pub input: Option<String>,
    pub cancel: Option<Arc<Cancel>>,
    pub progress: Option<Arc<Progress>>,
    pub error: Option<String>,
    pub status: Option<String>,
}

pub fn create(ctx: &mut Ctx, path: Option<PathBuf>) -> AnalyzerState {
    let root = path.unwrap_or_else(home_dir);
    let mut state = AnalyzerState {
        gen: ctx.new_gen(),
        root: root.clone(),
        path_stack: vec![root],
        phase: Phase::Scanning,
        view: View::Dirs,
        sort: Sort::Size,
        result: None,
        sel: ListState::default(),
        input: None,
        cancel: None,
        progress: None,
        error: None,
        status: None,
    };
    let root = state.root.clone();
    start_scan(ctx, &mut state, root);
    state
}

pub fn start_scan(ctx: &mut Ctx, state: &mut AnalyzerState, root: PathBuf) {
    if let Some(cancel) = state.cancel.take() {
        cancel.cancel();
    }
    let cancel = Arc::new(Cancel::new());
    let progress = Arc::new(Progress::default());
    state.cancel = Some(cancel.clone());
    state.progress = Some(progress.clone());
    state.root = root.clone();
    state.phase = Phase::Scanning;
    state.error = None;
    state.sel = ListState::default();
    let gen = state.gen;
    let tx = ctx.events_tx.clone();
    std::thread::spawn(move || {
        let result = analyzer::scan(
            &root,
            ScanOptions::with_top_files(50),
            Some(cancel),
            Some(progress),
        );
        let _ = tx.send(BgEvent::AnalyzeScanned {
            gen,
            root,
            result: Box::new(result),
        });
    });
}

pub fn on_scan_result(state: &mut AnalyzerState, result: Result<ScanResult>) {
    match result {
        Ok(scan) => {
            let rows = match state.view {
                View::Dirs => scan.children.len(),
                View::Files => scan.largest_files.len(),
            };
            state.sel = navigation::initial_state(rows);
            state.result = Some(scan);
            state.phase = Phase::Ready;
        }
        Err(MoxError::Cancelled) => {
            state.status = Some("Scan cancelled".into());
            state.phase = if state.result.is_some() {
                Phase::Ready
            } else {
                state.error = Some("Scan cancelled".into());
                Phase::Failed
            };
        }
        Err(err) => {
            state.phase = Phase::Failed;
            state.error = Some(err.to_string());
        }
    }
}

fn go_up(ctx: &mut Ctx, state: &mut AnalyzerState) {
    if state.path_stack.len() > 1 {
        state.path_stack.pop();
        let parent = state.path_stack.last().cloned().unwrap_or_else(home_dir);
        start_scan(ctx, state, parent);
    }
}

fn enter_child(ctx: &mut Ctx, state: &mut AnalyzerState) {
    let Some(result) = &state.result else { return };
    let index = state.sel.selected().unwrap_or(0);
    let child = match state.view {
        View::Dirs => result.children.get(index).filter(|c| c.is_dir),
        View::Files => None,
    };
    if let Some(child) = child {
        let path = child.path.clone();
        state.path_stack.push(path.clone());
        start_scan(ctx, state, path);
    }
}

pub fn on_key(ctx: &mut Ctx, state: &mut AnalyzerState, key: KeyEvent) {
    if let Some(input) = &mut state.input {
        match key.code {
            KeyCode::Char(c) => input.push(c),
            KeyCode::Backspace => {
                input.pop();
            }
            KeyCode::Enter => {
                let raw = state.input.take().unwrap_or_default();
                let expanded = if let Some(rest) = raw.strip_prefix('~') {
                    home_dir().join(rest.trim_start_matches('/'))
                } else {
                    PathBuf::from(raw)
                };
                state.path_stack.push(expanded.clone());
                start_scan(ctx, state, expanded);
            }
            KeyCode::Esc => state.input = None,
            _ => {}
        }
        return;
    }
    match state.phase {
        Phase::Scanning => match key.code {
            KeyCode::Char('c') | KeyCode::Esc => {
                if let Some(cancel) = &state.cancel {
                    cancel.cancel();
                }
                state.status = Some("Cancelling…".into());
            }
            KeyCode::Char('q') => ctx.pop(),
            _ => {}
        },
        Phase::Ready => {
            let rows = match (&state.result, state.view) {
                (Some(result), View::Dirs) => result.children.len(),
                (Some(result), View::Files) => result.largest_files.len(),
                _ => 0,
            };
            match key.code {
                KeyCode::Char('?') => ctx.show_help = true,
                KeyCode::Up | KeyCode::Char('k') => navigation::scroll(&mut state.sel, rows, -1),
                KeyCode::Down | KeyCode::Char('j') => navigation::scroll(&mut state.sel, rows, 1),
                KeyCode::Enter => enter_child(ctx, state),
                KeyCode::Backspace | KeyCode::Char('u') => go_up(ctx, state),
                KeyCode::Char('f') => {
                    state.view = if state.view == View::Dirs {
                        View::Files
                    } else {
                        View::Dirs
                    };
                    let rows = match (&state.result, state.view) {
                        (Some(result), View::Dirs) => result.children.len(),
                        (Some(result), View::Files) => result.largest_files.len(),
                        _ => 0,
                    };
                    state.sel = navigation::initial_state(rows);
                }
                KeyCode::Char('t') => {
                    state.sort = if state.sort == Sort::Size {
                        Sort::Name
                    } else {
                        Sort::Size
                    };
                }
                KeyCode::Char('r') => {
                    let root = state.root.clone();
                    start_scan(ctx, state, root);
                }
                KeyCode::Char('/') => state.input = Some(String::new()),
                KeyCode::Char('q') => ctx.pop(),
                KeyCode::Esc => {
                    if state.path_stack.len() > 1 {
                        go_up(ctx, state);
                    } else {
                        ctx.pop();
                    }
                }
                _ => {}
            }
        }
        Phase::Failed => match key.code {
            KeyCode::Char('r') => {
                let root = state.root.clone();
                start_scan(ctx, state, root);
            }
            KeyCode::Esc | KeyCode::Char('q') => ctx.pop(),
            _ => {}
        },
    }
}

pub fn draw(frame: &mut Frame, area: Rect, state: &AnalyzerState, tick: usize) {
    let layout = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .split(area);

    // Breadcrumb title.
    let depth = state.path_stack.len();
    let crumb: Vec<String> = state
        .path_stack
        .iter()
        .rev()
        .take(3)
        .rev()
        .map(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| p.display().to_string())
        })
        .collect();
    let mut title = vec![Span::styled("Disk Analyzer", Theme::title())];
    if !crumb.is_empty() {
        title.push(Span::styled(
            format!("  ·  {}", crumb.join(" / ")),
            if depth > 1 {
                Style::default().fg(Theme::PRIMARY)
            } else {
                Theme::muted()
            },
        ));
    }
    if let Some(status) = &state.status {
        title.push(Span::styled(format!("  ·  {status}"), Theme::muted()));
    }
    frame.render_widget(Paragraph::new(Line::from(title)), layout[0]);

    if let Some(input) = &state.input {
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled("  Path: ", Theme::selected()),
                Span::raw(input.clone()),
                Span::raw("_"),
            ])),
            layout[1],
        );
    } else if let Some(result) = &state.result {
        let (total, available) = analyzer::disk_capacity(&state.root).unwrap_or((0, 0));
        frame.render_widget(
            Paragraph::new(Line::from(Span::styled(
                format!(
                    "  {} in {} files · {} dirs · {} ms · disk {} free of {}{}",
                    human_size(result.stats.total_size),
                    result.stats.total_files,
                    result.stats.total_dirs,
                    result.stats.duration_ms,
                    human_size(available),
                    human_size(total),
                    if result.stats.error_count > 0 {
                        format!(" · {} errors", result.stats.error_count)
                    } else {
                        String::new()
                    }
                ),
                Theme::muted(),
            ))),
            layout[1],
        );
    } else {
        frame.render_widget(Paragraph::new(""), layout[1]);
    }

    match state.phase {
        Phase::Scanning => {
            let (files, bytes) = state
                .progress
                .as_ref()
                .map(|p| p.snapshot())
                .unwrap_or((0, 0));
            let lines = vec![
                Line::from(Span::styled(
                    format!("{}  Scanning {}…", spinner(tick), state.root.display()),
                    Theme::selected(),
                )),
                Line::from(Span::styled(
                    format!("   {} in {} files scanned", human_size(bytes), files),
                    Theme::muted(),
                )),
                Line::from(""),
                Line::from(Span::styled("Esc — cancel the scan", Theme::muted())),
            ];
            frame.render_widget(Paragraph::new(lines), layout[2]);
        }
        Phase::Ready => draw_ready(frame, layout[2], state),
        Phase::Failed => {
            let mut lines = vec![Line::from(Span::styled("✗  Scan failed", Theme::error()))];
            if let Some(error) = &state.error {
                lines.push(Line::from(Span::styled(
                    format!("   {}", components::truncate(error, 76)),
                    Theme::muted(),
                )));
            }
            lines.push(Line::from(""));
            lines.push(Line::from(Span::styled(
                "r — Retry    Esc — Back",
                Theme::selected(),
            )));
            frame.render_widget(Paragraph::new(lines), layout[2]);
        }
    }

    let hints: &[(&str, &str)] = match state.phase {
        Phase::Scanning => &[("Esc", "Cancel"), ("Q", "Back")],
        Phase::Ready if state.view == View::Dirs => &[
            ("↑↓", "Navigate"),
            ("Enter", "Open"),
            ("Esc", "Up"),
            ("f", "Files"),
            ("t", "Sort"),
            ("/", "Path"),
            ("r", "Rescan"),
        ],
        Phase::Ready => &[
            ("↑↓", "Navigate"),
            ("f", "Dirs"),
            ("Esc", "Back"),
            ("r", "Rescan"),
        ],
        Phase::Failed => &[("r", "Retry"), ("Esc", "Back")],
    };
    components::draw_hints(frame, layout[3], hints);
}

fn draw_ready(frame: &mut Frame, area: Rect, state: &AnalyzerState) {
    let Some(result) = &state.result else { return };
    let width = area.width.saturating_sub(4) as usize;
    let mut lines: Vec<Line> = Vec::new();

    match state.view {
        View::Dirs => {
            let mut children = result.children.clone();
            match state.sort {
                Sort::Size => children.sort_by_key(|c| std::cmp::Reverse(c.size)),
                Sort::Name => children.sort_by_key(|c| c.name.clone()),
            }
            if children.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  Empty directory.",
                    Theme::muted(),
                )));
            }
            let total = result.stats.total_size.max(1);
            let bar_width = 12usize;
            let selected = state.sel.selected().unwrap_or(0);
            for (index, child) in children.iter().enumerate() {
                let is_selected = index == selected;
                let marker = if is_selected {
                    format!("{} ", glyph::CURSOR)
                } else {
                    "  ".to_string()
                };
                let icon = if child.is_dir { "▸" } else { " " };
                let ratio = child.size as f64 / total as f64;
                let pct = format!("{:>5.1}%", ratio * 100.0);
                let name = components::truncate(&child.name, width.saturating_sub(28));
                let mut spans = vec![
                    Span::styled(
                        format!("  {marker}"),
                        if is_selected {
                            Theme::selected()
                        } else {
                            Theme::muted()
                        },
                    ),
                    Span::styled(
                        crate::tui::theme::bar(ratio, bar_width),
                        if is_selected {
                            Theme::selected()
                        } else {
                            Theme::muted()
                        },
                    ),
                    Span::raw(format!(" {pct} {icon}")),
                    Span::styled(
                        format!("{name:<width$}"),
                        if is_selected {
                            Theme::selected()
                        } else {
                            Style::default()
                        },
                    ),
                    Span::styled(format!("{:>9}", human_size(child.size)), {
                        let mut style = Style::default();
                        if is_selected {
                            style = style.add_modifier(Modifier::BOLD);
                        }
                        style
                    }),
                ];
                if child.is_dir {
                    spans.push(Span::styled(
                        format!("  {} files", child.files),
                        Theme::muted(),
                    ));
                }
                lines.push(Line::from(spans));
            }
        }
        View::Files => {
            lines.push(Line::from(Span::styled("  Largest files", Theme::muted())));
            if result.largest_files.is_empty() {
                lines.push(Line::from(Span::styled(
                    "  No files found.",
                    Theme::muted(),
                )));
            }
            let selected = state.sel.selected().unwrap_or(0);
            for (index, file) in result.largest_files.iter().enumerate() {
                let is_selected = index == selected;
                let marker = if is_selected { "› " } else { "  " };
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("  {marker}"),
                        if is_selected {
                            Theme::selected()
                        } else {
                            Theme::muted()
                        },
                    ),
                    Span::styled(
                        format!("{:>9}", human_size(file.size)),
                        if is_selected {
                            Theme::selected()
                        } else {
                            Style::default()
                        },
                    ),
                    Span::raw(format!(
                        "  {}",
                        components::truncate_path(
                            &file.path.display().to_string(),
                            width.saturating_sub(12)
                        )
                    )),
                ]));
            }
        }
    }

    let visible = area.height as usize;
    let selected_row = state.sel.selected().unwrap_or(0);
    let mut offset = selected_row.saturating_sub(visible.saturating_sub(1) / 2);
    offset = offset.min(lines.len().saturating_sub(visible.min(lines.len())));
    let window: Vec<Line> = lines.into_iter().skip(offset).take(visible).collect();
    frame.render_widget(Paragraph::new(window), area);
}
