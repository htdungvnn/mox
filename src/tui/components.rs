//! Shared reusable TUI components: flat Mole-style layout, modals, hints.

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use ratatui::Frame;

use super::theme::{glyph, Theme};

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

/// Convert a borrowed line into an owned `'static` line, keeping styles.
fn to_static(line: Line<'_>) -> Line<'static> {
    Line::from(
        line.spans
            .into_iter()
            .map(|span| Span::styled(span.content.into_owned(), span.style))
            .collect::<Vec<_>>(),
    )
}

/// Flat section header: `➤ Title  ·  context` (no borders, Mole-style).
pub fn section_header(title: &str, context: Option<String>) -> Line<'static> {
    let mut spans = vec![
        Span::styled(
            format!("{glyph} ", glyph = glyph::POINTER),
            Theme::selected(),
        ),
        Span::styled(title.to_string(), Theme::title()),
    ];
    if let Some(ctx) = context {
        spans.push(Span::styled(format!("  ·  {ctx}"), Theme::muted()));
    }
    to_static(Line::from(spans))
}

/// Full-width `====` completion banner, Mole-style.
pub fn banner_lines(lines: Vec<Line<'static>>, width: u16) -> Vec<Line<'static>> {
    let rule = "=".repeat(width.saturating_sub(2).max(10) as usize);
    let mut out = vec![Line::from(Span::styled(rule.clone(), Theme::muted()))];
    out.extend(lines);
    out.push(Line::from(Span::styled(rule, Theme::muted())));
    out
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

/// Borderless centered dialog: accent title, body lines, no box (Mole-style).
pub fn draw_modal(
    frame: &mut Frame,
    area: Rect,
    title: &str,
    lines: Vec<Line<'_>>,
    accent: ratatui::style::Color,
) {
    let popup = centered_rect(64, 44, area);
    frame.render_widget(Clear, popup);
    let mut out = vec![
        Line::from(Span::styled(
            title.to_string(),
            Style::default().fg(accent).bold(),
        )),
        Line::from(""),
    ];
    out.extend(lines.into_iter().map(to_static));
    frame.render_widget(Paragraph::new(out), popup);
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
