//! Bundled fonts and icons.
//!
//! Every asset is compiled into the binary with `include_bytes!`, so the
//! development build and the packaged `Mox.app` render identically with no
//! runtime file paths.
//!
//! Licenses: Inter and JetBrains Mono are SIL OFL 1.1; the icons are Apache
//! 2.0 Material Symbols outlines. License texts live next to the files in
//! `assets/`.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

/// SVG icon identifiers used by the Setup window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Subtitles,
    Settings,
    Speaker,
    Mic,
    GraphicEq,
    History,
    Download,
    Tune,
    Play,
    Pause,
    Stop,
    Close,
    Refresh,
    Check,
}

impl Icon {
    /// Asset path, also used as the `svg()` element path.
    pub fn path(self) -> &'static str {
        match self {
            Icon::Subtitles => "icons/subtitles.svg",
            Icon::Settings => "icons/settings.svg",
            Icon::Speaker => "icons/speaker.svg",
            Icon::Mic => "icons/mic.svg",
            Icon::GraphicEq => "icons/graphic_eq.svg",
            Icon::History => "icons/history.svg",
            Icon::Download => "icons/download.svg",
            Icon::Tune => "icons/tune.svg",
            Icon::Play => "icons/play_arrow.svg",
            Icon::Pause => "icons/pause.svg",
            Icon::Stop => "icons/stop.svg",
            Icon::Close => "icons/close.svg",
            Icon::Refresh => "icons/refresh.svg",
            Icon::Check => "icons/check_circle.svg",
        }
    }

    fn bytes(self) -> &'static [u8] {
        match self {
            Icon::Subtitles => include_bytes!("../../../assets/icons/ui/subtitles.svg"),
            Icon::Settings => include_bytes!("../../../assets/icons/ui/settings.svg"),
            Icon::Speaker => include_bytes!("../../../assets/icons/ui/speaker.svg"),
            Icon::Mic => include_bytes!("../../../assets/icons/ui/mic.svg"),
            Icon::GraphicEq => include_bytes!("../../../assets/icons/ui/graphic_eq.svg"),
            Icon::History => include_bytes!("../../../assets/icons/ui/history.svg"),
            Icon::Download => include_bytes!("../../../assets/icons/ui/download.svg"),
            Icon::Tune => include_bytes!("../../../assets/icons/ui/tune.svg"),
            Icon::Play => include_bytes!("../../../assets/icons/ui/play_arrow.svg"),
            Icon::Pause => include_bytes!("../../../assets/icons/ui/pause.svg"),
            Icon::Stop => include_bytes!("../../../assets/icons/ui/stop.svg"),
            Icon::Close => include_bytes!("../../../assets/icons/ui/close.svg"),
            Icon::Refresh => include_bytes!("../../../assets/icons/ui/refresh.svg"),
            Icon::Check => include_bytes!("../../../assets/icons/ui/check_circle.svg"),
        }
    }
}

/// Font files registered with the GPUI text system at startup.
pub fn font_files() -> Vec<Cow<'static, [u8]>> {
    vec![
        Cow::Borrowed(include_bytes!("../../../assets/fonts/Inter-Regular.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/fonts/Inter-Medium.ttf")),
        Cow::Borrowed(include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf")),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/JetBrainsMono-Regular.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/JetBrainsMono-Medium.ttf"
        )),
        Cow::Borrowed(include_bytes!(
            "../../../assets/fonts/JetBrainsMono-SemiBold.ttf"
        )),
    ]
}

/// Registers the bundled fonts. A failure is not fatal: text falls back to
/// the platform fonts instead of refusing to start.
pub fn register_fonts(cx: &gpui::App) {
    if let Err(error) = cx.text_system().add_fonts(font_files()) {
        eprintln!("mox: bundled fonts failed to load ({error}); using system fonts");
    }
}

/// Asset source for SVG icons (and any future static assets).
pub struct Assets;

impl Assets {
    /// Asset source rooted at the bundled files.
    pub fn new() -> Self {
        Self
    }
}

impl Default for Assets {
    fn default() -> Self {
        Self::new()
    }
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let Some(name) = path.strip_prefix("icons/") else {
            return Ok(None);
        };
        let icon = ALL_ICONS
            .iter()
            .copied()
            .find(|icon| icon.path() == format!("icons/{name}").as_str());
        Ok(icon.map(|icon| Cow::Borrowed(icon.bytes())))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        if path == "icons" || path == "icons/" {
            return Ok(ALL_ICONS
                .iter()
                .map(|icon| SharedString::from(icon.path()))
                .collect());
        }
        Ok(Vec::new())
    }
}

const ALL_ICONS: &[Icon] = &[
    Icon::Subtitles,
    Icon::Settings,
    Icon::Speaker,
    Icon::Mic,
    Icon::GraphicEq,
    Icon::History,
    Icon::Download,
    Icon::Tune,
    Icon::Play,
    Icon::Pause,
    Icon::Stop,
    Icon::Close,
    Icon::Refresh,
    Icon::Check,
];
