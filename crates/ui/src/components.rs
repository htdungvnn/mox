//! Small reusable GPUI building blocks matching the Stitch design language.

use gpui::{div, prelude::*, px, Div, FontWeight, Hsla, SharedString, Stateful};

use crate::tokens;

/// Solid background color.
pub fn surface(token: u32) -> Hsla {
    tokens::color(token).into()
}

/// A bordered card container (`rounded-md bg-card border border-border`).
pub fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
        .bg(surface(tokens::CARD))
        .border_1()
        .border_color(surface(tokens::BORDER))
        .rounded_md()
        .p_3()
}

/// Small uppercase section label (`label-sm text-text-muted uppercase`).
pub fn section_label(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .text_size(px(11.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(surface(tokens::TEXT_MUTED))
        .child(text.into().to_uppercase())
}

/// Monospace status text.
pub fn mono(text: impl Into<SharedString>, token: u32) -> impl IntoElement {
    div()
        .font_family(tokens::FONT_MONO)
        .text_size(px(11.0))
        .text_color(surface(token))
        .child(text.into())
}

/// Pill-shaped status badge with a dot, mirroring the header indicators.
pub fn status_pill(
    text: impl Into<SharedString>,
    dot: u32,
    tint: u32,
    on_tint: u32,
    border: u32,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_0p5()
        .rounded_full()
        .bg(surface(tint))
        .border_1()
        .border_color(surface(border))
        .child(div().w_1p5().h_1p5().rounded_full().bg(surface(dot)))
        .child(mono(text, on_tint))
}

/// Badge with plain text (`px-1 rounded-sm font-mono text-mono-sm`).
pub fn tag(text: impl Into<SharedString>, tint: u32, on_tint: u32) -> Div {
    div()
        .px_1()
        .py_0p5()
        .rounded_sm()
        .bg(surface(tint))
        .child(mono(text, on_tint))
}

/// Primary button (`bg-accent-blue text-on-accent-blue rounded`).
pub fn primary_button(label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id("mox-primary-button")
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .w_full()
        .px_4()
        .py_2()
        .rounded_md()
        .bg(surface(tokens::ACCENT_BLUE))
        .text_color(surface(tokens::ON_ACCENT_BLUE))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|style| style.opacity(0.9))
        .child(label.into())
}

/// Secondary button (`bg-card border border-border`).
pub fn secondary_button(label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id("mox-secondary-button")
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(surface(tokens::CARD))
        .border_1()
        .border_color(surface(tokens::BORDER))
        .text_color(surface(tokens::TEXT_PRIMARY))
        .cursor_pointer()
        .hover(|style| style.bg(surface(tokens::CARD_HOVER)))
        .child(label.into())
}

/// Danger-tinted button used for Stop.
pub fn danger_button(label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id("mox-danger-button")
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_md()
        .bg(surface(tokens::ERROR_RED_TINT))
        .border_1()
        .border_color(surface(tokens::ERROR_RED))
        .text_color(surface(tokens::ON_ERROR_RED_TINT))
        .cursor_pointer()
        .child(label.into())
}

/// Footer-style small action (`px-2 py-1 rounded-sm bg-bg border`).
pub fn footer_action(label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id("mox-footer-action")
        .flex()
        .items_center()
        .gap_1()
        .px_2()
        .py_1()
        .rounded_sm()
        .bg(surface(tokens::BG))
        .border_1()
        .border_color(surface(tokens::BORDER))
        .text_color(surface(tokens::TEXT_MUTED))
        .text_size(px(11.0))
        .cursor_pointer()
        .hover(|style| style.text_color(surface(tokens::TEXT_PRIMARY)))
        .child(label.into())
}

/// Audio activity meter with a fixed number of bars; `level` in `0.0..=1.0`.
pub fn activity_meter(level: f32) -> Div {
    const BARS: usize = 4;
    let level = level.clamp(0.0, 1.0);
    let active = (level * BARS as f32).round() as usize;
    let mut meter = div()
        .flex()
        .items_center()
        .gap_0p5()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(surface(tokens::BG))
        .border_1()
        .border_color(surface(tokens::BORDER));
    for index in 0..BARS {
        let height = [4.0, 10.0, 7.0, 12.0][index];
        let color = if index < active {
            tokens::ACTIVE_EMERALD
        } else {
            tokens::BORDER
        };
        meter = meter.child(
            div()
                .w_0p5()
                .h(px(height))
                .rounded_full()
                .bg(surface(color)),
        );
    }
    meter
}

/// Divider line.
pub fn divider() -> Div {
    div().h_px().w_full().bg(surface(tokens::BORDER))
}
