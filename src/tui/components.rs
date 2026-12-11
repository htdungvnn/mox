//! Shared reusable TUI components: layout helpers, modals, status hints.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Borders, Clear, Paragraph};
use ratatui::Frame;

use super::theme::Theme;

/// Centered sub-rectangle of `area`.
pub fn centered_rect(percent_x: u16, percent_y: u16, area: Rect) -> Rect {
    let vertical = Layout::vertical([
        Constraint::Percentage((100 - percent_y) / 2),
        Constraint::Percentage(percent_y),
        Constraint::Percentage((100 - percent_y) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - percent_x) / 2),
        Constraint::Percentage(percent_x),
        Constraint::Percentage((100 - percent_x) / 2),
    ])
    .split(vertical[1])[1]
}

pub fn block_title(title: &str) -> Block<'_> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(Theme::MUTED))
        .title_style(Theme::title())
        .title(format!(" {title} "))
}

/// Bottom hint bar: `("key", "action")` pairs rendered as ` ↑↓ Navigate  Enter Select`.
pub fn draw_hints(frame: &mut Frame, area: Rect, hints: &[(&str, &str)]) {
    let mut spans = Vec::with_capacity(hints.len() * 3 + 1);
    spans.push(Span::raw(" "));
    for (key, action) in hints {
        spans.push(Span::styled(*key, Theme::selected()));
        spans.push(Span::raw(format!(" {action}   ")));
    }
    let paragraph = Paragraph::new(Line::from(spans));
    frame.render_widget(paragraph, area);
}

/// Modal dialog with title and lines. Caller decides colors per line.
pub fn draw_modal(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    lines: Vec<Line<'_>>,
    accent: ratatui::style::Color,
) {
    let popup = centered_rect(64, 44, area);
    frame.render_widget(Clear, popup);
    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(accent))
        .title_style(Style::default().fg(accent).add_modifier(Modifier::BOLD))
        .title(format!(" {title} "));
    let paragraph = Paragraph::new(lines).block(block);
    frame.render_widget(paragraph, popup);
}

/// The `?` shortcuts overlay shared by every screen.
pub fn help_lines() -> Vec<Line<'static>> {
    let rows = [
        ("↑ / ↓  or  j / k", "Navigate"),
        ("Enter", "Select / confirm"),
        ("Space", "Toggle selection"),
        ("a", "Toggle whole category"),
        ("Esc", "Back / cancel"),
        ("/", "Search or enter path"),
        ("r", "Refresh / rescan"),
        ("f", "Largest files (analyzer)"),
        ("t", "Toggle sort (analyzer)"),
        ("c", "Cancel running operation"),
        ("?", "Show this help"),
        ("q", "Quit / back to menu"),
    ];
    rows.into_iter()
        .map(|(key, action)| {
            Line::from(vec![
                Span::styled(format!("  {key:<18}"), Theme::selected()),
                Span::raw(action),
            ])
        })
        .collect()
}

/// Truncate a string to `max` characters, adding an ellipsis when cut.
pub fn truncate(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else if max <= 1 {
        String::new()
    } else {
        let keep = max - 1;
        let mut out: String = s.chars().take(keep).collect();
        out.push('…');
        out
    }
}

/// Left-side path with the tail kept visible: `…/some/long/path`.
pub fn truncate_path(path: &str, max: usize) -> String {
    if path.chars().count() <= max {
        return path.to_string();
    }
    let tail: String = path
        .chars()
        .skip(path.chars().count().saturating_sub(max.saturating_sub(1)))
        .collect();
    format!("…{tail}")
}
