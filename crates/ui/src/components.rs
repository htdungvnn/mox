//! Small reusable GPUI building blocks matching the Stitch design language.

use gpui::{div, prelude::*, px, Div, FontWeight, Hsla, SharedString, Stateful, Styled};

use crate::{assets::Icon, tokens};

/// Solid background color.
pub fn surface(token: u32) -> Hsla {
    tokens::color(token).into()
}

/// A monochrome SVG icon, tinted with `color`.
pub fn icon(icon: Icon, size: f32, color: u32) -> impl IntoElement {
    gpui::svg()
        .path(icon.path())
        .w(px(size))
        .h(px(size))
        .flex_none()
        .text_color(surface(color))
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
///
/// `id` must be unique among simultaneously rendered elements: GPUI keys
/// click state by element id, and duplicate ids drop clicks.
pub fn primary_button(id: impl Into<SharedString>, label: impl IntoElement) -> Stateful<Div> {
    button_shell(id.into().as_ref().to_owned(), label)
        .w_full()
        .bg(surface(tokens::ACCENT_BLUE))
        .text_color(surface(tokens::ON_ACCENT_BLUE))
        .font_weight(FontWeight::MEDIUM)
        .hover(|style| style.opacity(0.9))
}

/// Secondary button (`bg-card border border-border`).
pub fn secondary_button(id: impl Into<SharedString>, label: impl IntoElement) -> Stateful<Div> {
    button_shell(id.into().as_ref().to_owned(), label)
        .bg(surface(tokens::CARD))
        .border_1()
        .border_color(surface(tokens::BORDER))
        .text_color(surface(tokens::TEXT_PRIMARY))
        .hover(|style| style.bg(surface(tokens::CARD_HOVER)))
}

/// Danger-tinted button used for Stop.
pub fn danger_button(id: impl Into<SharedString>, label: impl IntoElement) -> Stateful<Div> {
    button_shell(id.into().as_ref().to_owned(), label)
        .bg(surface(tokens::ERROR_RED_TINT))
        .border_1()
        .border_color(surface(tokens::ERROR_RED))
        .text_color(surface(tokens::ON_ERROR_RED_TINT))
}

fn button_shell(id: String, label: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .px_3()
        .py_2()
        .rounded_md()
        .cursor_pointer()
        .child(label)
}

/// Footer-style small action (`px-2 py-1 rounded-sm bg-bg border`).
///
/// `id` must be unique among the actions rendered at the same time: GPUI keys
/// click state by element id, so two actions sharing one id lose clicks.
pub fn footer_action(id: impl Into<SharedString>, label: impl Into<SharedString>) -> Stateful<Div> {
    div()
        .id(id.into().as_ref().to_owned())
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
