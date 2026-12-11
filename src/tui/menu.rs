//! Main menu — the single entry point to all five tools.

use crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::components;
use super::theme::Theme;
use crate::app::{Ctx, ScreenKind};

pub const ITEMS: [&str; 5] = [
    "Smart Cleaner",
    "App Uninstaller",
    "Disk Analyzer",
    "Fan Control",
    "System Monitor",
];

pub fn draw(frame: &mut Frame, area: Rect, ctx: &Ctx) {
    let block_area = components::centered_rect(60, 44, area);

    let mut lines = vec![
        Line::from(Span::styled(
            format!("  {}", super::theme::LOGO),
            Style::default()
                .fg(Theme::PRIMARY)
                .add_modifier(Modifier::BOLD),
        )),
        Line::from(Span::styled(
            format!("  {}", super::theme::TAGLINE),
            Theme::muted(),
        )),
        Line::from(Span::styled(
            "  ─────────────────────────────────────",
            Theme::muted(),
        )),
    ];
    for (index, item) in ITEMS.iter().enumerate() {
        let selected = index == ctx.menu_selected;
        let marker = if selected { "> " } else { "  " };
        lines.push(Line::from(Span::styled(
            format!("  {marker}{item}"),
            if selected {
                Theme::selected()
            } else {
                Style::default()
            },
        )));
    }
    frame.render_widget(Paragraph::new(lines), block_area);

    let hints = [
        ("↑↓", "Navigate"),
        ("Enter", "Select"),
        ("?", "Help"),
        ("Q", "Quit"),
    ];
    components::draw_hints(frame, area, &hints);
}

pub fn on_key(ctx: &mut Ctx, key: KeyEvent) {
    match key.code {
        KeyCode::Char('?') => ctx.show_help = true,
        KeyCode::Up | KeyCode::Char('k') => {
            ctx.menu_selected = (ctx.menu_selected + ITEMS.len() - 1) % ITEMS.len();
        }
        KeyCode::Down | KeyCode::Char('j') => {
            ctx.menu_selected = (ctx.menu_selected + 1) % ITEMS.len();
        }
        KeyCode::Enter => open(ctx, ctx.menu_selected),
        KeyCode::Char('q') | KeyCode::Esc => ctx.should_quit = true,
        _ => {}
    }
}

fn open(ctx: &mut Ctx, index: usize) {
    match index {
        0 => ctx.request(ScreenKind::Cleaner),
        1 => ctx.request(ScreenKind::Uninstaller),
        2 => ctx.request(ScreenKind::Analyzer(None)),
        3 => ctx.request(ScreenKind::Fan),
        4 => ctx.request(ScreenKind::Monitor),
        _ => {}
    }
}
