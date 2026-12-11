//! Smart Cleaner TUI: scan → select → preview → confirm → execute.

use std::sync::Arc;

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{ListState, Paragraph};
use ratatui::Frame;

use super::components;
use super::navigation;
use super::theme::{spinner, Theme};
use crate::app::{default_roots, BgEvent, Ctx};
use crate::core::cleaner::{self, Category, CleanupItem, CleanupReport, ScanOutcome};
use crate::core::uninstaller;
use crate::core::{Cancel, MoxError, Progress, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Scanning,
    Results,
    Confirm,
    Executing,
    Done,
    Failed,
}

pub struct CleanerState {
    pub gen: u64,
    pub phase: Phase,
    pub outcome: Option<ScanOutcome>,
    pub report: Option<CleanupReport>,
    pub error: Option<String>,
    pub status: Option<String>,
    pub sel: ListState,
    pub offset: usize,
    pub cancel: Option<Arc<Cancel>>,
    pub progress: Option<Arc<Progress>>,
}

pub fn create(ctx: &mut Ctx) -> CleanerState {
    let mut state = CleanerState {
        gen: ctx.new_gen(),
        phase: Phase::Scanning,
        outcome: None,
        report: None,
        error: None,
        status: None,
        sel: ListState::default(),
        offset: 0,
        cancel: None,
        progress: None,
    };
    start_scan(ctx, &mut state);
    state
}

pub fn start_scan(ctx: &mut Ctx, state: &mut CleanerState) {
    let cancel = Arc::new(Cancel::new());
    let progress = Arc::new(Progress::default());
    state.cancel = Some(cancel.clone());
    state.progress = Some(progress.clone());
    state.phase = Phase::Scanning;
    state.error = None;
    state.report = None;
    state.status = Some("Scanning…".into());
    let gen = state.gen;
    let tx = ctx.events_tx.clone();
    std::thread::spawn(move || {
        let roots = default_roots();
        let installed = uninstaller::installed_identity();
        let result = cleaner::scan(&roots, &installed, Some(cancel), Some(progress));
        let _ = tx.send(BgEvent::CleanScanned {
            gen,
            result: Box::new(result),
        });
    });
}

fn start_execute(ctx: &mut Ctx, state: &mut CleanerState) {
    let selected: Vec<CleanupItem> = state
        .outcome
        .as_ref()
        .map(|outcome| {
            outcome
                .items
                .iter()
                .filter(|item| item.selected)
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if selected.is_empty() {
        state.status = Some("Nothing selected".into());
        state.phase = Phase::Results;
        return;
    }
    state.phase = Phase::Executing;
    let gen = state.gen;
    let tx = ctx.events_tx.clone();
    std::thread::spawn(move || {
        let roots = default_roots();
        let result = cleaner::execute(&selected, &roots);
        let _ = tx.send(BgEvent::CleanExecuted {
            gen,
            result: Box::new(result),
        });
    });
}

pub fn on_scan_result(state: &mut CleanerState, result: Result<ScanOutcome>) {
    match result {
        Ok(outcome) => {
            state.sel = navigation::initial_state(outcome.items.len());
            state.offset = 0;
            state.outcome = Some(outcome);
            state.phase = Phase::Results;
            state.status = Some("Scan complete".into());
        }
        Err(MoxError::Cancelled) => {
            state.phase = if state.outcome.is_some() {
                Phase::Results
            } else {
                Phase::Failed
            };
            state.error = Some("Scan cancelled".into());
        }
        Err(err) => {
            state.phase = Phase::Failed;
            state.error = Some(err.to_string());
        }
    }
}

pub fn on_execute_result(state: &mut CleanerState, result: Result<CleanupReport>) {
    match result {
        Ok(report) => {
            state.status = Some("Cleanup complete".into());
            state.report = Some(report);
            state.phase = Phase::Done;
        }
        Err(err) => {
            state.phase = Phase::Failed;
            state.error = Some(err.to_string());
        }
    }
}

pub fn on_key(ctx: &mut Ctx, state: &mut CleanerState, key: KeyEvent) {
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
        Phase::Results => match key.code {
            KeyCode::Up | KeyCode::Char('k') => move_selection(state, -1),
            KeyCode::Down | KeyCode::Char('j') => move_selection(state, 1),
            KeyCode::Char(' ') => toggle_current(state),
            KeyCode::Char('a') => toggle_category(state),
            KeyCode::Char('A') => set_all(state, true),
            KeyCode::Char('N') => set_all(state, false),
            KeyCode::Enter => {
                let any_selected = state
                    .outcome
                    .as_ref()
                    .is_some_and(|outcome| outcome.items.iter().any(|item| item.selected));
                if any_selected {
                    state.phase = Phase::Confirm;
                } else {
                    state.status = Some("Nothing selected — use Space to select items".into());
                }
            }
            KeyCode::Char('r') => start_scan(ctx, state),
            KeyCode::Char('q') | KeyCode::Esc => ctx.pop(),
            _ => {}
        },
        Phase::Confirm => match key.code {
            KeyCode::Enter => start_execute(ctx, state),
            KeyCode::Esc | KeyCode::Char('q') => state.phase = Phase::Results,
            _ => {}
        },
        Phase::Executing => {}
        Phase::Done => match key.code {
            KeyCode::Esc | KeyCode::Enter => {
                state.phase = Phase::Results;
                state.status = Some("Rescan to see updated sizes (r)".into());
            }
            KeyCode::Char('q') => ctx.pop(),
            _ => {}
        },
        Phase::Failed => match key.code {
            KeyCode::Esc | KeyCode::Enter => {
                if state.outcome.is_some() {
                    state.phase = Phase::Results;
                    state.error = None;
                } else {
                    ctx.pop();
                }
            }
            _ => {}
        },
    }
}

fn move_selection(state: &mut CleanerState, delta: i32) {
    if let Some(outcome) = &state.outcome {
        navigation::scroll(&mut state.sel, outcome.items.len(), delta);
    }
}

fn current_index(state: &CleanerState) -> Option<usize> {
    state.sel.selected()
}

fn toggle_current(state: &mut CleanerState) {
    let Some(index) = current_index(state) else {
        return;
    };
    if let Some(outcome) = &mut state.outcome {
        if let Some(item) = outcome.items.get_mut(index) {
            if item.category != Category::Trash {
                item.selected = !item.selected;
            }
        }
    }
}

fn toggle_category(state: &mut CleanerState) {
    let Some(index) = current_index(state) else {
        return;
    };
    let category = match &state.outcome {
        Some(outcome) => outcome.items.get(index).map(|item| item.category),
        None => None,
    };
    let Some(category) = category else { return };
    if category == Category::Trash {
        return;
    }
    if let Some(outcome) = &mut state.outcome {
        let all_selected = outcome
            .items
            .iter()
            .filter(|item| item.category == category)
            .all(|item| item.selected);
        for item in outcome
            .items
            .iter_mut()
            .filter(|item| item.category == category)
        {
            item.selected = !all_selected;
        }
    }
}

fn set_all(state: &mut CleanerState, selected: bool) {
    if let Some(outcome) = &mut state.outcome {
        for item in outcome.items.iter_mut() {
            if item.category != Category::Trash {
                item.selected = selected;
            }
        }
    }
}

/// One render row: either a category header or a cleanup item.
enum Row {
    Header(Category),
    Item(usize),
}

pub fn draw(frame: &mut Frame, area: Rect, state: &CleanerState, tick: usize) {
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
        Span::styled("Smart Cleaner", Theme::title()),
    ];
    if let Some(status) = &state.status {
        header.push(Span::styled(format!("  ·  {status}"), Theme::muted()));
    }
    frame.render_widget(Paragraph::new(Line::from(header)), layout[0]);

    match state.phase {
        Phase::Scanning => draw_scanning(frame, layout[1], state, tick),
        Phase::Results => draw_results(frame, layout[1], state),
        Phase::Confirm => {
            draw_results(frame, layout[1], state);
            draw_confirm(frame, area, state);
        }
        Phase::Executing => {
            draw_results(frame, layout[1], state);
            let lines = vec![
                Line::from(Span::styled(
                    format!("{}  Cleaning…", spinner(tick)),
                    Theme::warning(),
                )),
                Line::from(Span::styled(
                    "Moving selected items to the Trash",
                    Theme::muted(),
                )),
            ];
            components::draw_modal(frame, area, "Cleaning", lines, Theme::WARNING);
        }
        Phase::Done => draw_done(frame, area, state),
        Phase::Failed => draw_failed(frame, area, state),
    }

    let hints: &[(&str, &str)] = match state.phase {
        Phase::Scanning => &[("Esc", "Cancel"), ("Q", "Back")],
        Phase::Results => &[
            ("↑↓", "Navigate"),
            ("Space", "Toggle"),
            ("a", "Category"),
            ("A/N", "All/None"),
            ("Enter", "Preview"),
            ("r", "Rescan"),
            ("Esc", "Back"),
        ],
        Phase::Confirm => &[("Enter", "Confirm"), ("Esc", "Cancel")],
        Phase::Executing => &[],
        Phase::Done => &[("Esc", "Back"), ("Q", "Menu")],
        Phase::Failed => &[("Esc", "Back")],
    };
    components::draw_hints(frame, layout[2], hints);
}

fn draw_scanning(frame: &mut Frame, area: Rect, state: &CleanerState, tick: usize) {
    let (files, bytes) = state
        .progress
        .as_ref()
        .map(|p| p.snapshot())
        .unwrap_or((0, 0));
    let lines = vec![
        Line::from(Span::styled(
            format!("{}  Scanning for reclaimable files…", spinner(tick)),
            Theme::selected(),
        )),
        Line::from(Span::styled(
            format!(
                "   {} in {} files scanned",
                crate::core::human_size(bytes),
                files
            ),
            Theme::muted(),
        )),
        Line::from(""),
        Line::from(Span::styled("Esc — cancel the scan", Theme::muted())),
    ];
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_results(frame: &mut Frame, area: Rect, state: &CleanerState) {
    let Some(outcome) = &state.outcome else {
        return;
    };
    let width = area.width.saturating_sub(2) as usize;

    // Build render rows (headers + items).
    let mut rows: Vec<Row> = Vec::new();
    let mut last_category: Option<Category> = None;
    for (index, item) in outcome.items.iter().enumerate() {
        if last_category != Some(item.category) {
            rows.push(Row::Header(item.category));
            last_category = Some(item.category);
        }
        rows.push(Row::Item(index));
    }

    let selected_total = outcome.selected_reclaimable();
    let mut lines: Vec<Line> = Vec::with_capacity(rows.len() + 2);
    lines.push(Line::from(Span::styled(
        format!(
            "  Reclaimable: {}   Selected: {}   (dry-run — nothing is deleted without confirmation)",
            crate::core::human_size(outcome.total_reclaimable()),
            crate::core::human_size(selected_total),
        ),
        Style::default().fg(if selected_total > 0 {
            Theme::SUCCESS
        } else {
            Theme::MUTED
        }),
    )));
    lines.push(Line::from(""));

    // Per-category totals for the ➤ group headers.
    let mut group_stats: std::collections::HashMap<Category, (usize, u64, u64)> =
        std::collections::HashMap::new();
    for item in &outcome.items {
        let entry = group_stats.entry(item.category).or_insert((0, 0, 0));
        entry.0 += 1;
        entry.1 += item.size;
        if item.selected {
            entry.2 += item.size;
        }
    }

    let selected_item = state.sel.selected();
    for row in &rows {
        match row {
            Row::Header(category) => {
                let (count, total, selected) =
                    group_stats.get(category).copied().unwrap_or((0, 0, 0));
                lines.push(Line::from(vec![
                    Span::styled(
                        format!("{} ", crate::tui::theme::glyph::POINTER),
                        Theme::selected(),
                    ),
                    Span::styled(category.label().to_string(), Theme::title()),
                    Span::styled(
                        format!(
                            "  ·  {count} items · {} total · {} selected",
                            crate::core::human_size(total),
                            crate::core::human_size(selected),
                        ),
                        Theme::muted(),
                    ),
                ]));
            }
            Row::Item(index) => {
                let item = &outcome.items[*index];
                let is_selected_row = selected_item == Some(*index);
                let checkbox = if item.category == Category::Trash {
                    crate::tui::theme::glyph::CURSOR
                } else if item.selected {
                    crate::tui::theme::glyph::DONE
                } else {
                    crate::tui::theme::glyph::UNSELECTED
                };
                let confidence = match item.confidence {
                    cleaner::Confidence::High => "",
                    cleaner::Confidence::Medium => " · uncertain",
                    cleaner::Confidence::Low => " · uncertain",
                };
                let path = components::truncate_path(
                    &item.path.display().to_string(),
                    width.saturating_sub(24),
                );
                let mut spans = vec![
                    Span::styled(
                        format!("  {checkbox} "),
                        if is_selected_row {
                            Theme::selected()
                        } else {
                            Theme::muted()
                        },
                    ),
                    Span::styled(format!("{:>9}", crate::core::human_size(item.size)), {
                        let mut style = Style::default();
                        if is_selected_row {
                            style = style.fg(Theme::PRIMARY).add_modifier(Modifier::BOLD);
                        }
                        style
                    }),
                    Span::raw(format!("  {path}")),
                    Span::styled(format!("  {}{}", item.note, confidence), Theme::muted()),
                ];
                if is_selected_row {
                    for span in &mut spans {
                        span.style = span.style.add_modifier(Modifier::BOLD);
                    }
                }
                lines.push(Line::from(spans));
            }
        }
    }

    // Scroll offset so the selected item stays visible.
    let visible = area.height.saturating_sub(1) as usize;
    let selected_row = rows
        .iter()
        .position(|row| matches!(row, Row::Item(i) if selected_item == Some(*i)))
        .unwrap_or(0);
    let mut offset = state.offset.min(lines.len().saturating_sub(1));
    if selected_row < offset + 2 {
        offset = selected_row.saturating_sub(2);
    } else if selected_row + 1 >= offset + visible {
        offset = selected_row + 1 - visible;
    }
    let window: Vec<Line> = lines.into_iter().skip(offset).take(visible).collect();
    frame.render_widget(Paragraph::new(window), area);
}

fn draw_confirm(frame: &mut Frame, area: Rect, state: &CleanerState) {
    let Some(outcome) = &state.outcome else {
        return;
    };
    let selected: Vec<&CleanupItem> = outcome.items.iter().filter(|item| item.selected).collect();
    let bytes: u64 = selected.iter().map(|item| item.size).sum();
    let trash = selected.iter().any(|item| item.category == Category::Trash);
    let mut lines = vec![
        Line::from(Span::styled(
            format!(
                "Clean {} item(s) and reclaim {}?",
                selected.len(),
                crate::core::human_size(bytes)
            ),
            Theme::warning(),
        )),
        Line::from(Span::styled(
            "Selected files are moved to the Trash — recoverable until it is emptied.",
            Theme::muted(),
        )),
    ];
    if trash {
        lines.push(Line::from(Span::styled(
            "The entire Trash will be emptied. This cannot be undone.",
            Theme::error(),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Enter — Confirm    Esc — Cancel",
        Theme::selected(),
    )));
    components::draw_modal(frame, area, "Confirm Cleanup", lines, Theme::WARNING);
}

fn draw_done(frame: &mut Frame, area: Rect, state: &CleanerState) {
    let mut lines = vec![Line::from(Span::styled(
        format!("{}  Cleanup complete", crate::tui::theme::glyph::DONE),
        Theme::success(),
    ))];
    if let Some(report) = &state.report {
        lines.push(Line::from(format!(
            "   Moved {} item(s) to the Trash, reclaimed {}.",
            report.moved,
            crate::core::human_size(report.bytes_reclaimed),
        )));
        if report.failed > 0 {
            lines.push(Line::from(Span::styled(
                format!("   {} item(s) could not be removed:", report.failed),
                Theme::warning(),
            )));
            for failure in report.failures.iter().take(6) {
                lines.push(Line::from(Span::styled(
                    format!("     · {}", components::truncate(failure, 72)),
                    Theme::muted(),
                )));
            }
        }
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Esc — Back    Q — Menu",
        Theme::selected(),
    )));
    let banner = components::banner_lines(lines, area.width);
    frame.render_widget(
        Paragraph::new(banner),
        components::centered_rect(80, 40, area),
    );
}

fn draw_failed(frame: &mut Frame, area: Rect, state: &CleanerState) {
    let mut lines = vec![Line::from(Span::styled("✗  Scan failed", Theme::error()))];
    if let Some(error) = &state.error {
        lines.push(Line::from(Span::styled(
            format!("   {}", components::truncate(error, 72)),
            Theme::muted(),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled("Esc — Back", Theme::selected())));
    frame.render_widget(
        Paragraph::new(lines),
        components::centered_rect(60, 30, area),
    );
}
