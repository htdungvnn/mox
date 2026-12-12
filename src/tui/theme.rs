//! Mox visual identity: a restrained, terminal-friendly palette.

use ratatui::style::{Color, Modifier, Style};

pub const LOGO: &str = "MOX";
pub const TAGLINE: &str = "Keep your Mac clean, cool, and fast.";

pub struct Theme;

impl Theme {
    pub const PRIMARY: Color = Color::Cyan;
    pub const SUCCESS: Color = Color::Green;
    pub const WARNING: Color = Color::Yellow;
    pub const ERROR: Color = Color::Red;
    pub const MUTED: Color = Color::DarkGray;

    pub fn title() -> Style {
        Style::default()
            .fg(Self::PRIMARY)
            .add_modifier(Modifier::BOLD)
    }

    pub fn selected() -> Style {
        Style::default()
            .fg(Self::PRIMARY)
            .add_modifier(Modifier::BOLD)
    }

    pub fn muted() -> Style {
        Style::default().fg(Self::MUTED)
    }

    pub fn success() -> Style {
        Style::default().fg(Self::SUCCESS)
    }

    pub fn warning() -> Style {
        Style::default().fg(Self::WARNING)
    }

    pub fn error() -> Style {
        Style::default().fg(Self::ERROR)
    }
}

/// Braille spinner frames for loading states.
pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub fn spinner(tick: usize) -> &'static str {
    SPINNER[tick % SPINNER.len()]
}

/// Terminal-native status glyphs (Mole-style, Mox's own set).
pub mod glyph {
    pub const POINTER: &str = "➤";
    pub const CURSOR: &str = "▶";
    pub const SELECTED: &str = "●";
    pub const UNSELECTED: &str = "○";
    pub const DONE: &str = "✓";
    pub const SKIPPED: &str = "◎";
    pub const CPU: &str = "⚙";
    pub const MEMORY: &str = "▦";
    pub const DISK: &str = "▤";
    pub const FAN: &str = "⚡";
    pub const TEMP: &str = "🌡";
    pub const NET: &str = "⇅";
    pub const PROCS: &str = "▶";
}

/// Horizontal gauge: `█████░░░░░` for `ratio` of `width` cells.
pub fn bar(ratio: f64, width: usize) -> String {
    let ratio = ratio.clamp(0.0, 1.0);
    let filled = (ratio * width as f64).round() as usize;
    let filled = filled.min(width);
    let mut out = String::with_capacity(width * 3);
    for _ in 0..filled {
        out.push('█');
    }
    for _ in filled..width {
        out.push('░');
    }
    out
}

/// Five-cell process bar: `▮▮▮▯▯`.
pub fn mini_bar(ratio: f64) -> String {
    bar_cells(ratio, 5, '▮', '▯')
}

/// Sparkline from recent samples, e.g. `▁▁█▂▁▁▁▁▁▇▆▅▂`.
pub fn sparkline(values: &[f64], width: usize) -> String {
    const LEVELS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    let start = values.len().saturating_sub(width);
    let window = &values[start..];
    if window.is_empty() {
        return "░".repeat(width);
    }
    let max = window.iter().cloned().fold(0.0_f64, f64::max).max(1.0);
    window
        .iter()
        .map(|v| {
            let level = ((v / max) * (LEVELS.len() - 1) as f64).round() as usize;
            LEVELS[level.min(LEVELS.len() - 1)]
        })
        .collect()
}

fn bar_cells(ratio: f64, width: usize, full: char, empty: char) -> String {
    let ratio = ratio.clamp(0.0, 1.0);
    let filled = ((ratio * width as f64).round() as usize).min(width);
    let mut out = String::with_capacity(width);
    for _ in 0..filled {
        out.push(full);
    }
    for _ in filled..width {
        out.push(empty);
    }
    out
}
