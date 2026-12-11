//! App Uninstaller TUI: discover → inspect related files → confirm → remove.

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
use crate::core::cleaner::Confidence;
use crate::core::uninstaller::{self, AppInfo, RemovalPlan, RunningApps, UninstallReport};
use crate::core::{human_size, Result};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Loading,
    List,
    Planning,
    Detail,
    Confirm,
    Executing,
    Done,
    Failed,
}

pub struct UninstallerState {
    pub gen: u64,
    pub phase: Phase,
    pub apps: Vec<AppInfo>,
    pub plan: Option<RemovalPlan>,
    pub report: Option<UninstallReport>,
    pub error: Option<String>,
    pub status: Option<String>,
    pub sel: ListState,
    pub offset: usize,
    pub detail_sel: usize,
    pub search_mode: bool,
    pub query: String,
}

pub fn create(ctx: &mut Ctx) -> UninstallerState {
    let mut state = UninstallerState {
        gen: ctx.new_gen(),
        phase: Phase::Loading,
        apps: Vec::new(),
        plan: None,
        report: None,
        error: None,
        status: None,
        sel: ListState::default(),
        offset: 0,
        detail_sel: 0,
        search_mode: false,
        query: String::new(),
    };
    start_discovery(ctx, &mut state);
    state
}

pub fn start_discovery(ctx: &mut Ctx, state: &mut UninstallerState) {
    state.phase = Phase::Loading;
    state.status = Some("Discovering applications…".into());
    let gen = state.gen;
    let tx = ctx.events_tx.clone();
    std::thread::spawn(move || {
        let apps =
            uninstaller::discover_apps(&uninstaller::default_app_dirs(), &RunningApps::detect());
        let _ = tx.send(BgEvent::UninstallListed {
            gen,
            apps: Box::new(apps),
        });
    });
}

pub fn on_apps_listed(state: &mut UninstallerState, apps: Vec<AppInfo>) {
    state.apps = apps;
    state.sel = navigation::initial_state(visible(state).len());
    state.phase = Phase::List;
    state.status = Some("Applications found".into());
}

pub fn on_plan_ready(state: &mut UninstallerState, result: Result<(AppInfo, RemovalPlan)>) {
    match result {
        Ok((_app, plan)) => {
            state.detail_sel = 0;
            state.plan = Some(plan);
            state.phase = Phase::Detail;
        }
        Err(err) => {
            state.phase = Phase::List;
            state.status = Some(err.to_string());
        }
    }
}

pub fn on_uninstall_done(state: &mut UninstallerState, result: Result<UninstallReport>) {
    match result {
        Ok(report) => {
            state.report = Some(report);
            state.phase = Phase::Done;
            state.status = Some("Uninstall complete".into());
        }
        Err(err) => {
            state.phase = Phase::Failed;
            state.error = Some(err.to_string());
        }
    }
}

fn visible(state: &UninstallerState) -> Vec<usize> {
    let query = state.query.to_lowercase();
    state
        .apps
        .iter()
        .enumerate()
        .filter(|(_, app)| {
            query.is_empty()
                || app.name.to_lowercase().contains(&query)
                || app
                    .bundle_id
                    .as_deref()
                    .is_some_and(|id| id.to_lowercase().contains(&query))
        })
        .map(|(index, _)| index)
        .collect()
}

fn current_app(state: &UninstallerState) -> Option<AppInfo> {
    let indices = visible(state);
    let index = *indices.get(state.sel.selected().unwrap_or(0))?;
    state.apps.get(index).cloned()
}

fn start_plan(ctx: &mut Ctx, state: &mut UninstallerState) {
    let Some(target) = current_app(state) else {
        return;
    };
    if target.protected {
        state.status = Some("Protected system application — cannot be removed".into());
        return;
    }
    state.phase = Phase::Planning;
    state.status = Some("Finding related files…".into());
    let gen = state.gen;
    let tx = ctx.events_tx.clone();
    std::thread::spawn(move || {
        let roots = default_roots();
        let running = RunningApps::detect();
        let result = uninstaller::build_plan(&target, &roots, &running).map(|plan| (target, plan));
        let _ = tx.send(BgEvent::UninstallPlanned {
            gen,
            result: Box::new(result),
        });
    });
}

fn start_execute(ctx: &mut Ctx, state: &mut UninstallerState) {
    let Some(plan) = state.plan.clone() else {
        return;
    };
    state.phase = Phase::Executing;
    state.status = None;
    let gen = state.gen;
    let tx = ctx.events_tx.clone();
    std::thread::spawn(move || {
        let roots = default_roots();
        let running = RunningApps::detect();
        let result = uninstaller::execute_plan(&plan, &roots, &running);
        let _ = tx.send(BgEvent::UninstallExecuted {
            gen,
            result: Box::new(result),
        });
    });
}

pub fn on_key(ctx: &mut Ctx, state: &mut UninstallerState, key: KeyEvent) {
    if state.search_mode {
        match key.code {
            KeyCode::Char(c) => state.query.push(c),
            KeyCode::Backspace => {
                state.query.pop();
            }
            KeyCode::Enter | KeyCode::Esc => {
                state.search_mode = false;
                state.sel = navigation::initial_state(visible(state).len());
            }
            _ => {}
        }
        return;
    }
    match state.phase {
        Phase::Loading | Phase::Planning | Phase::Executing => {
            if KeyCode::Char('q') == key.code {
                ctx.pop();
            }
        }
        Phase::List => match key.code {
            KeyCode::Char('?') => ctx.show_help = true,
            KeyCode::Up | KeyCode::Char('k') => {
                let len = visible(state).len();
                navigation::scroll(&mut state.sel, len, -1)
            }
            KeyCode::Down | KeyCode::Char('j') => {
                let len = visible(state).len();
                navigation::scroll(&mut state.sel, len, 1)
            }
            KeyCode::Char('/') => {
                state.search_mode = true;
            }
            KeyCode::Enter | KeyCode::Char('u') => start_plan(ctx, state),
            KeyCode::Char('r') => start_discovery(ctx, state),
            KeyCode::Esc => {
                if !state.query.is_empty() {
                    state.query.clear();
                    state.sel = navigation::initial_state(visible(state).len());
                } else {
                    ctx.pop();
                }
            }
            KeyCode::Char('q') => ctx.pop(),
            _ => {}
        },
        Phase::Detail => {
            let rows = state
                .plan
                .as_ref()
                .map(|plan| plan.related.len() + 1)
                .unwrap_or(1);
            match key.code {
                KeyCode::Char('?') => ctx.show_help = true,
                KeyCode::Up | KeyCode::Char('k') => {
                    state.detail_sel = state.detail_sel.saturating_sub(1)
                }
                KeyCode::Down | KeyCode::Char('j') => {
                    state.detail_sel = (state.detail_sel + 1).min(rows - 1)
                }
                KeyCode::Char(' ') => toggle_related(state),
                KeyCode::Char('u') | KeyCode::Enter => state.phase = Phase::Confirm,
                KeyCode::Esc | KeyCode::Char('q') => state.phase = Phase::List,
                _ => {}
            }
        }
        Phase::Confirm => match key.code {
            KeyCode::Enter => start_execute(ctx, state),
            KeyCode::Esc | KeyCode::Char('q') => state.phase = Phase::Detail,
            _ => {}
        },
        Phase::Done => match key.code {
            KeyCode::Esc | KeyCode::Enter => start_discovery(ctx, state),
            KeyCode::Char('q') => ctx.pop(),
            _ => {}
        },
        Phase::Failed => match key.code {
            KeyCode::Esc | KeyCode::Enter => start_discovery(ctx, state),
            KeyCode::Char('q') => ctx.pop(),
            _ => {}
        },
    }
}

fn toggle_related(state: &mut UninstallerState) {
    let Some(plan) = &mut state.plan else { return };
    if state.detail_sel == 0 {
        return; // the app bundle itself is always part of the removal
    }
    if let Some(related) = plan.related.get_mut(state.detail_sel - 1) {
        related.selected = !related.selected;
    }
}

pub fn draw(frame: &mut Frame, area: Rect, state: &UninstallerState, tick: usize) {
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
        Span::styled("App Uninstaller", Theme::title()),
    ];
    if let Some(status) = &state.status {
        header.push(Span::styled(format!("  ·  {status}"), Theme::muted()));
    }
    frame.render_widget(Paragraph::new(Line::from(header)), layout[0]);

    match state.phase {
        Phase::Loading => draw_loading(frame, layout[1], state, tick),
        Phase::List => draw_list(frame, layout[1], state),
        Phase::Planning => draw_planning(frame, layout[1], state, tick),
        Phase::Detail => {
            draw_list(frame, layout[1], state);
            draw_detail(frame, area, state);
        }
        Phase::Confirm => {
            draw_list(frame, layout[1], state);
            draw_confirm(frame, area, state);
        }
        Phase::Executing => {
            draw_list(frame, layout[1], state);
            let lines = vec![
                Line::from(Span::styled(
                    format!("{}  Uninstalling…", spinner(tick)),
                    Theme::warning(),
                )),
                Line::from(Span::styled(
                    "Moving the application and selected files to the Trash",
                    Theme::muted(),
                )),
            ];
            components::draw_modal(frame, area, "Uninstalling", lines, Theme::WARNING);
        }
        Phase::Done => draw_done(frame, area, state),
        Phase::Failed => draw_failed(frame, area, state),
    }

    let hints: &[(&str, &str)] = match state.phase {
        Phase::Loading | Phase::Planning | Phase::Executing => &[("Q", "Back")],
        Phase::List => &[
            ("↑↓", "Navigate"),
            ("/", "Search"),
            ("Enter", "Inspect"),
            ("r", "Refresh"),
            ("Esc", "Back"),
        ],
        Phase::Detail => &[
            ("↑↓", "Navigate"),
            ("Space", "Toggle"),
            ("u", "Uninstall"),
            ("Esc", "Back"),
        ],
        Phase::Confirm => &[("Enter", "Confirm"), ("Esc", "Cancel")],
        Phase::Done | Phase::Failed => &[("Esc", "Refresh"), ("Q", "Menu")],
    };
    components::draw_hints(frame, layout[2], hints);
}

fn draw_loading(frame: &mut Frame, area: Rect, _state: &UninstallerState, tick: usize) {
    let lines = vec![Line::from(Span::styled(
        format!("{}  Discovering applications…", spinner(tick)),
        Theme::selected(),
    ))];
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_planning(frame: &mut Frame, area: Rect, _state: &UninstallerState, tick: usize) {
    let lines = vec![Line::from(Span::styled(
        format!(
            "{}  Scanning Library locations for related files…",
            spinner(tick)
        ),
        Theme::selected(),
    ))];
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_list(frame: &mut Frame, area: Rect, state: &UninstallerState) {
    let width = area.width.saturating_sub(4) as usize;
    let mut lines: Vec<Line> = Vec::new();
    if state.search_mode || !state.query.is_empty() {
        let cursor = if state.search_mode { "_" } else { "" };
        lines.push(Line::from(vec![
            Span::styled("  / ", Theme::selected()),
            Span::raw(state.query.clone()),
            Span::raw(cursor),
        ]));
    }
    if state.apps.is_empty() {
        lines.push(Line::from(Span::styled(
            "  No applications found.",
            Theme::muted(),
        )));
        lines.push(Line::from(Span::styled(
            "  Press r to refresh.",
            Theme::muted(),
        )));
        frame.render_widget(Paragraph::new(lines), area);
        return;
    }

    let indices = visible(state);
    let selected = state.sel.selected().unwrap_or(0);
    let visible_count = area.height.saturating_sub(lines.len() as u16 + 1) as usize;
    let start = if selected < state.offset {
        selected
    } else if visible_count > 0 && selected >= state.offset + visible_count {
        selected + 1 - visible_count
    } else {
        state.offset
    }
    .min(indices.len().saturating_sub(1));

    for (row, app_index) in indices
        .iter()
        .skip(start)
        .take(visible_count.max(1))
        .enumerate()
    {
        let app = &state.apps[*app_index];
        let is_selected = row + start == selected;
        let marker = if is_selected {
            format!("{} ", crate::tui::theme::glyph::CURSOR)
        } else {
            "  ".to_string()
        };
        let radio = if app.is_running || app.protected {
            crate::tui::theme::glyph::SKIPPED
        } else {
            crate::tui::theme::glyph::SELECTED
        };
        let size = if app.size > 0 {
            human_size(app.size)
        } else {
            "—".into()
        };
        let version = app.version.as_deref().unwrap_or("");
        let mut name_span = Span::styled(
            format!(
                "  {marker}{radio} {}",
                components::truncate(&app.name, width.saturating_sub(42))
            ),
            if app.protected {
                Theme::muted()
            } else if is_selected {
                Theme::selected()
            } else {
                Style::default()
            },
        );
        if is_selected {
            name_span.style = name_span.style.add_modifier(Modifier::BOLD);
        }
        let mut spans = vec![
            name_span,
            Span::styled(format!(" {version}"), Theme::muted()),
            Span::raw(format!("  {size:>9}")),
            Span::styled(
                format!("  {}", app.source.label()),
                if matches!(
                    app.source,
                    crate::core::uninstaller::AppSource::Homebrew
                        | crate::core::uninstaller::AppSource::MacAppStore
                ) {
                    Theme::warning()
                } else {
                    Theme::muted()
                },
            ),
        ];
        if app.is_running {
            spans.push(Span::styled("  [running]", Theme::warning()));
        }
        if app.protected {
            spans.push(Span::styled("  [protected]", Theme::muted()));
        }
        lines.push(Line::from(spans));
    }
    frame.render_widget(Paragraph::new(lines), area);
}

fn draw_detail(frame: &mut Frame, area: Rect, state: &UninstallerState) {
    let Some(plan) = &state.plan else { return };
    let width = area.width.saturating_sub(6) as usize;
    let mut lines = vec![
        Line::from(Span::styled(
            format!(
                "Uninstall {} {}",
                plan.app.name,
                plan.app.version.as_deref().unwrap_or("")
            ),
            Theme::warning(),
        )),
        Line::from(Span::styled(
            format!(
                "  {}",
                components::truncate_path(&plan.app.path.display().to_string(), width)
            ),
            Theme::muted(),
        )),
        Line::from(""),
    ];
    lines.push(Line::from(Span::styled(
        format!(
            "  [x] {:>9}  {} (application bundle)",
            human_size(plan.app.size),
            components::truncate_path(
                &plan.app.path.display().to_string(),
                width.saturating_sub(14)
            )
        ),
        Theme::selected(),
    )));
    for (index, related) in plan.related.iter().enumerate() {
        let selected = state.detail_sel == index + 1;
        let checkbox = if related.selected {
            crate::tui::theme::glyph::DONE
        } else {
            crate::tui::theme::glyph::UNSELECTED
        };
        let tag = match related.confidence {
            Confidence::High => "",
            _ => "  · uncertain",
        };
        lines.push(Line::from(Span::styled(
            format!(
                "  {} {:>9}  {}  ({}){}",
                checkbox,
                human_size(related.size),
                components::truncate_path(
                    &related.path.display().to_string(),
                    width.saturating_sub(20)
                ),
                related.matched_by,
                tag
            ),
            if selected {
                Theme::selected()
            } else if related.selected {
                Style::default()
            } else {
                Theme::muted()
            },
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        format!(
            "Removal total: {}   ({} uncertain item(s) deselected)",
            human_size(plan.total_bytes(false)),
            plan.uncertain_count()
        ),
        Theme::muted(),
    )));
    let popup = components::centered_rect(80, 70, area);
    frame.render_widget(Paragraph::new(lines), popup);
}

fn draw_confirm(frame: &mut Frame, area: Rect, state: &UninstallerState) {
    let Some(plan) = &state.plan else { return };
    let lines = vec![
        Line::from(Span::styled(
            format!("Uninstall {}?", plan.app.name),
            Theme::warning(),
        )),
        Line::from(Span::styled(
            format!(
                "The application and {} related file(s) ({}) are moved to the Trash.",
                plan.related.iter().filter(|r| r.selected).count(),
                human_size(plan.total_bytes(false)),
            ),
            Theme::muted(),
        )),
        Line::from(""),
        Line::from(Span::styled(
            "Enter — Confirm    Esc — Cancel",
            Theme::selected(),
        )),
    ];
    components::draw_modal(frame, area, "Confirm Uninstall", lines, Theme::WARNING);
}

fn draw_done(frame: &mut Frame, area: Rect, state: &UninstallerState) {
    let mut lines = vec![Line::from(Span::styled(
        format!("{}  Uninstall complete", crate::tui::theme::glyph::DONE),
        Theme::success(),
    ))];
    if let Some(report) = &state.report {
        lines.push(Line::from(format!(
            "   Removed {} item(s), reclaimed {}.",
            report.removed,
            human_size(report.bytes_reclaimed),
        )));
        if report.failed > 0 {
            lines.push(Line::from(Span::styled(
                format!(
                    "   {} item(s) could not be removed (see failures below):",
                    report.failed
                ),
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
        "Esc — Back to list",
        Theme::selected(),
    )));
    let banner = components::banner_lines(lines, area.width);
    frame.render_widget(
        Paragraph::new(banner),
        components::centered_rect(88, 44, area),
    );
}

fn draw_failed(frame: &mut Frame, area: Rect, state: &UninstallerState) {
    let mut lines = vec![Line::from(Span::styled(
        "✗  Uninstall failed",
        Theme::error(),
    ))];
    if let Some(error) = &state.error {
        lines.push(Line::from(Span::styled(
            format!("   {}", components::truncate(error, 72)),
            Theme::muted(),
        )));
    }
    lines.push(Line::from(""));
    lines.push(Line::from(Span::styled(
        "Esc — Back to list",
        Theme::selected(),
    )));
    frame.render_widget(
        Paragraph::new(lines),
        components::centered_rect(64, 34, area),
    );
}
