//! The GPUI Setup & Control window root view.

use gpui::{div, prelude::*, px, Context, Div, FontWeight, IntoElement, Render, Stateful, Window};
use mox_core::{
    session::{BrowserConnectionStatus, EngineStatus},
    AudioSource, RecognitionLanguage,
};

use crate::{
    components::{
        activity_meter, card, danger_button, divider, footer_action, mono, primary_button,
        secondary_button, section_label, status_pill, surface, tag,
    },
    runtime::{Runtime, SttState},
    tokens,
};

/// Which overlay surface is open.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    None,
    ModelManager,
    Settings,
    History,
}

/// Presentation state consumed by the Setup & Control window.
#[derive(Debug, Clone)]
pub struct SetupWindowModel {
    pub audio_source: AudioSource,
    pub input_device: Option<String>,
    pub recognition_language: RecognitionLanguage,
    pub stt_model: Option<String>,
    pub translation_model: Option<String>,
    pub instant_enabled: bool,
    pub final_enabled: bool,
    pub audio_level: f32,
    pub browser: BrowserConnectionStatus,
    pub engine: EngineStatus,
    /// Pairing code shown to the user, once the bridge is running.
    pub pairing_code: Option<String>,
    pub bridge_address: String,
    pub history_len: usize,
    /// Last error reported by the runtime, shown verbatim to the user.
    pub error: Option<String>,
    /// Coarse speech-recognition state.
    pub stt: SttState,
    /// True while Silero VAD reports speech.
    pub vad_active: bool,
    /// Whether a whisper model file is installed.
    pub stt_model_loaded: bool,
}

impl Default for SetupWindowModel {
    fn default() -> Self {
        Self {
            audio_source: AudioSource::SystemAudio,
            input_device: None,
            recognition_language: RecognitionLanguage::Auto,
            stt_model: None,
            translation_model: None,
            instant_enabled: true,
            final_enabled: true,
            audio_level: 0.0,
            browser: BrowserConnectionStatus::Disconnected,
            engine: EngineStatus::Idle,
            pairing_code: None,
            bridge_address: format!("ws://127.0.0.1:{}", mox_local_bridge::DEFAULT_PORT),
            history_len: 0,
            error: None,
            stt: SttState::Idle,
            vad_active: false,
            stt_model_loaded: false,
        }
    }
}

/// Root view of the Setup & Control window.
pub struct SetupWindow {
    model: SetupWindowModel,
    runtime: Runtime,
    overlay: Overlay,
}

impl SetupWindow {
    pub fn new(model: SetupWindowModel) -> Self {
        Self {
            model,
            runtime: Runtime::new(),
            overlay: Overlay::None,
        }
    }

    /// Access the runtime driving this window (tests, app wiring).
    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// Replace the runtime (used by the app binary and tests).
    pub fn with_runtime(mut self, runtime: Runtime) -> Self {
        self.runtime = runtime;
        self
    }

    /// Sync presentation state from the runtime's current snapshot.
    fn sync_from_runtime(&mut self) {
        let snapshot = self.runtime.snapshot();
        self.model.engine = snapshot.engine;
        self.model.browser = snapshot.browser;
        self.model.audio_level = snapshot.audio_level;
        self.model.pairing_code = snapshot.pairing_code;
        self.model.bridge_address = snapshot.bridge_address;
        self.model.audio_source = snapshot.capture_source;
        self.model.error = snapshot.last_error;
        self.model.stt = snapshot.stt;
        self.model.vad_active = snapshot.vad_active;
        self.model.stt_model_loaded = snapshot.stt_model_loaded;
        self.model.history_len = snapshot.metrics.finals as usize;
    }

    pub fn model(&self) -> &SetupWindowModel {
        &self.model
    }

    pub fn overlay(&self) -> Overlay {
        self.overlay
    }

    fn start(&mut self) {
        if self.runtime.engine_status().is_active() {
            return;
        }
        // Start the session and bridge, then the STT worker and real audio
        // capture. Errors (missing model, permissions, unsupported host) are
        // reported verbatim and never hidden.
        if let Err(error) = self.runtime.start() {
            self.model.error = Some(error.to_string());
            self.sync_from_runtime();
            return;
        }
        if let Err(error) = self.runtime.start_capture() {
            self.model.error = Some(error.to_string());
        }
        self.sync_from_runtime();
    }

    fn pause_or_resume(&mut self) {
        let result = match self.runtime.engine_status() {
            EngineStatus::Paused => self.runtime.resume(),
            EngineStatus::Running => self.runtime.pause(),
            _ => Ok(()),
        };
        if let Err(error) = result {
            self.model.error = Some(error.to_string());
        }
        self.sync_from_runtime();
    }

    fn stop(&mut self) {
        self.runtime.stop();
        self.sync_from_runtime();
    }

    fn is_active(&self) -> bool {
        matches!(
            self.model.engine,
            EngineStatus::Running | EngineStatus::Paused | EngineStatus::Starting
        )
    }

    fn header(&self) -> Div {
        let backend_ready = !matches!(
            self.model.engine,
            EngineStatus::Failed | EngineStatus::Stopping
        );
        let (dot, tint, on_tint, border, label) = if backend_ready {
            (
                tokens::ACTIVE_EMERALD,
                tokens::ACTIVE_EMERALD_TINT,
                tokens::ON_ACTIVE_EMERALD_TINT,
                tokens::ACTIVE_EMERALD,
                match self.model.engine {
                    EngineStatus::Running => "Translation Active",
                    EngineStatus::Paused => "Translation Paused",
                    _ => "Backend Ready",
                },
            )
        } else {
            (
                tokens::WARNING_AMBER,
                tokens::WARNING_AMBER_TINT,
                tokens::ON_WARNING_AMBER_TINT,
                tokens::WARNING_AMBER,
                "Backend Unavailable",
            )
        };

        let extension_connected = self.model.browser.is_connected();
        let (ext_dot, ext_tint, ext_on, ext_border, ext_label) = if extension_connected {
            (
                tokens::ACTIVE_EMERALD,
                tokens::ACTIVE_EMERALD_TINT,
                tokens::ON_ACTIVE_EMERALD_TINT,
                tokens::ACTIVE_EMERALD,
                "Extension Connected",
            )
        } else {
            (
                tokens::WARNING_AMBER,
                tokens::WARNING_AMBER_TINT,
                tokens::ON_WARNING_AMBER_TINT,
                tokens::WARNING_AMBER,
                "Waiting for Extension",
            )
        };

        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .h_11()
            .px_4()
            .border_b_1()
            .border_color(surface(tokens::BORDER))
            .bg(surface(tokens::CARD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(surface(tokens::ACCENT_BLUE))
                            .child("◧"),
                    )
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(surface(tokens::TEXT_PRIMARY))
                            .child("SubFlow"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(status_pill(label, dot, tint, on_tint, border))
                    .child(status_pill(
                        ext_label, ext_dot, ext_tint, ext_on, ext_border,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .w_7()
                            .h_7()
                            .rounded_md()
                            .bg(surface(tokens::BG))
                            .border_1()
                            .border_color(surface(tokens::BORDER))
                            .text_color(surface(tokens::TEXT_MUTED))
                            .cursor_pointer()
                            .hover(|style| style.text_color(surface(tokens::TEXT_PRIMARY)))
                            .child("⚙"),
                    ),
            )
    }

    fn audio_card(&self, cx: &mut Context<Self>) -> Div {
        let permission = mono("Permission pending", tokens::TEXT_MUTED);

        let source_row = |source: AudioSource, current: AudioSource, cx: &mut Context<Self>| {
            let selected = source == current;
            div()
                .id(source.label())
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(surface(if selected {
                    tokens::CARD_HOVER
                } else {
                    tokens::BG
                }))
                .border_1()
                .border_color(surface(if selected {
                    tokens::ACCENT_BLUE
                } else {
                    tokens::BORDER
                }))
                .text_size(px(13.0))
                .text_color(surface(if selected {
                    tokens::TEXT_PRIMARY
                } else {
                    tokens::TEXT_MUTED
                }))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.model.audio_source = source;
                    cx.notify();
                }))
                .child(source.label())
        };

        card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_label("Audio Source"))
                    .child(permission),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(source_row(
                                AudioSource::SystemAudio,
                                self.model.audio_source,
                                cx,
                            ))
                            .child(source_row(
                                AudioSource::Microphone,
                                self.model.audio_source,
                                cx,
                            )),
                    )
                    .child(activity_meter(self.model.audio_level)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(mono(
                        self.model
                            .input_device
                            .clone()
                            .unwrap_or_else(|| "Default input device".to_owned()),
                        tokens::TEXT_MUTED,
                    ))
                    .child(tag(
                        self.model.stt.label(),
                        if self.model.vad_active {
                            tokens::ACTIVE_EMERALD_TINT
                        } else {
                            tokens::BG
                        },
                        if self.model.vad_active {
                            tokens::ON_ACTIVE_EMERALD_TINT
                        } else {
                            tokens::TEXT_MUTED
                        },
                    )),
            )
    }

    fn model_row(
        &self,
        label: &'static str,
        model: &Option<String>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let (name, installed) = match model {
            Some(name) => (name.clone(), true),
            None => ("No model selected".to_owned(), false),
        };
        div()
            .id("mox-model-row")
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .cursor_pointer()
            .hover(|style| style.bg(surface(tokens::CARD_HOVER)))
            .on_click(cx.listener(|this, _, _window, cx| {
                this.overlay = Overlay::ModelManager;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .w_32()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(surface(tokens::TEXT_MUTED))
                            .child(label),
                    )
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(surface(if installed {
                                tokens::TEXT_PRIMARY
                            } else {
                                tokens::TEXT_MUTED
                            }))
                            .child(name),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(installed, |row| {
                        row.child(tag(
                            "Installed",
                            tokens::ACTIVE_EMERALD_TINT,
                            tokens::ON_ACTIVE_EMERALD_TINT,
                        ))
                    })
                    .when(!installed, |row| {
                        row.child(tag(
                            "Not installed",
                            tokens::WARNING_AMBER_TINT,
                            tokens::ON_WARNING_AMBER_TINT,
                        ))
                    })
                    .child(
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(surface(tokens::BG))
                            .border_1()
                            .border_color(surface(tokens::BORDER))
                            .text_size(px(11.0))
                            .text_color(surface(tokens::TEXT_PRIMARY))
                            .child("Change"),
                    ),
            )
    }

    fn models_card(&self, cx: &mut Context<Self>) -> Div {
        let stt_model = if self.model.stt_model_loaded {
            self.model.stt_model.clone()
        } else {
            None
        };
        div()
            .flex()
            .flex_col()
            .rounded_md()
            .bg(surface(tokens::CARD))
            .border_1()
            .border_color(surface(tokens::BORDER))
            .overflow_hidden()
            .child(self.model_row("Speech Recognition", &stt_model, cx))
            .child(divider())
            .child(self.model_row("Translation", &self.model.translation_model, cx))
    }

    fn toggle_card(
        &self,
        label: &'static str,
        enabled: bool,
        description: &'static str,
        cx: &mut Context<Self>,
        which: InstantOrFinal,
    ) -> Stateful<Div> {
        let (tint, on_tint) = if enabled {
            match which {
                InstantOrFinal::Instant => (tokens::ACCENT_BLUE_TINT, tokens::ON_ACCENT_BLUE_TINT),
                InstantOrFinal::Final => {
                    (tokens::ACTIVE_EMERALD_TINT, tokens::ON_ACTIVE_EMERALD_TINT)
                }
            }
        } else {
            (tokens::BG, tokens::TEXT_MUTED)
        };

        div()
            .id(label)
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .bg(surface(tokens::BG))
            .border_1()
            .border_color(surface(tokens::BORDER))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _window, cx| {
                match which {
                    InstantOrFinal::Instant => {
                        this.model.instant_enabled = !this.model.instant_enabled
                    }
                    InstantOrFinal::Final => this.model.final_enabled = !this.model.final_enabled,
                }
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(surface(tokens::TEXT_PRIMARY))
                            .child(label),
                    )
                    .child(tag(
                        if enabled { "Enabled" } else { "Disabled" },
                        tint,
                        on_tint,
                    )),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(surface(tokens::TEXT_MUTED))
                    .child(description),
            )
    }

    fn translation_card(&self, cx: &mut Context<Self>) -> Div {
        card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .border_b_1()
                    .border_color(surface(tokens::BORDER))
                    .pb_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(section_label("Source Language"))
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(surface(tokens::BG))
                                    .border_1()
                                    .border_color(surface(tokens::BORDER))
                                    .child(mono(
                                        self.model.recognition_language.label(),
                                        tokens::TEXT_PRIMARY,
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(section_label("Translation Language"))
                            .child(tag("Vietnamese", tokens::BG, tokens::TEXT_PRIMARY)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .pt_1()
                    .child(div().flex_1().child(self.toggle_card(
                        "Instant",
                        self.model.instant_enabled,
                        "Fast provisional subtitles.",
                        cx,
                        InstantOrFinal::Instant,
                    )))
                    .child(div().flex_1().child(self.toggle_card(
                        "Final",
                        self.model.final_enabled,
                        "Natural context-aware translation.",
                        cx,
                        InstantOrFinal::Final,
                    ))),
            )
    }

    fn action_area(&self, cx: &mut Context<Self>) -> Div {
        let mut area = div().flex().flex_col().items_center().gap_1();

        if self.is_active() {
            let paused = self.model.engine == EngineStatus::Paused;
            let status_line = if paused {
                "Paused · Audio capture suspended".to_owned()
            } else {
                let stt = match self.model.stt {
                    SttState::Speech => "speech detected",
                    SttState::Transcribing => "transcribing",
                    SttState::Failed => "STT failed",
                    _ => "listening",
                };
                if self.model.browser.is_connected() {
                    format!("Active · {stt} · Streaming to Browser Extension")
                } else {
                    format!("Active · {stt} · Waiting for Browser Extension")
                }
            };
            let status_color = if self.model.browser.is_connected() {
                tokens::ON_ACTIVE_EMERALD_TINT
            } else {
                tokens::ON_WARNING_AMBER_TINT
            };

            area = area
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .w_full()
                        .child(div().flex_1().child(
                            secondary_button(if paused { "Resume" } else { "Pause" }).on_click(
                                cx.listener(|this, _, _window, cx| {
                                    this.pause_or_resume();
                                    cx.notify();
                                }),
                            ),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .child(danger_button("Stop Translation").on_click(cx.listener(
                                    |this, _, _window, cx| {
                                        this.stop();
                                        cx.notify();
                                    },
                                ))),
                        ),
                )
                .child(mono(status_line, status_color));
            if let Some(error) = self.model.error.clone() {
                area = area.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(surface(tokens::ERROR_RED))
                        .child(error),
                );
            }
        } else {
            area = area
                .child(primary_button("Start Translation").on_click(cx.listener(
                    |this, _, _window, cx| {
                        this.start();
                        cx.notify();
                    },
                )))
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(surface(tokens::TEXT_MUTED))
                        .child("Translation runs locally in the background."),
                );

            // The runtime's last error (permissions, capture, bridge) is shown
            // verbatim so failures are never silent.
            if let Some(error) = self.model.error.clone() {
                area = area.child(
                    div()
                        .text_size(px(12.0))
                        .text_color(surface(tokens::ERROR_RED))
                        .child(error),
                );
            }
        }
        area
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .h_10()
            .px_4()
            .border_t_1()
            .border_color(surface(tokens::BORDER))
            .bg(surface(tokens::CARD))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        footer_action(format!("Transcript History ({})", self.model.history_len))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.overlay = Overlay::History;
                                cx.notify();
                            })),
                    )
                    .child(footer_action("Export SRT"))
                    .child(footer_action("Export TXT")),
            )
            .child(
                footer_action("Settings").on_click(cx.listener(|this, _, _window, cx| {
                    this.overlay = Overlay::Settings;
                    cx.notify();
                })),
            )
    }

    fn overlay_panel(&self, title: &str, body: impl IntoElement, cx: &mut Context<Self>) -> Div {
        div()
            .absolute()
            .top_0()
            .left_0()
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            .bg(gpui::rgba(0x0F11_15E6))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w_full()
                    .max_w_128()
                    .rounded_md()
                    .bg(surface(tokens::CARD))
                    .border_1()
                    .border_color(surface(tokens::BORDER))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_4()
                            .py_3()
                            .border_b_1()
                            .border_color(surface(tokens::BORDER))
                            .child(
                                div()
                                    .text_size(px(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(surface(tokens::TEXT_PRIMARY))
                                    .child(title.to_owned()),
                            )
                            .child(
                                div()
                                    .id("mox-modal-close")
                                    .text_color(surface(tokens::TEXT_MUTED))
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(surface(tokens::TEXT_PRIMARY)))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.overlay = Overlay::None;
                                        cx.notify();
                                    }))
                                    .child("✕"),
                            ),
                    )
                    .child(div().p_4().flex().flex_col().gap_3().child(body)),
            )
    }

    fn modal(&self, cx: &mut Context<Self>) -> Option<Div> {
        match self.overlay {
            Overlay::None => None,
            Overlay::ModelManager => {
                let row = |name: &'static str, role: &'static str| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(surface(tokens::BORDER))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .font_family(tokens::FONT_MONO)
                                        .text_size(px(12.0))
                                        .text_color(surface(tokens::TEXT_PRIMARY))
                                        .child(name),
                                )
                                .child(mono(role, tokens::TEXT_MUTED)),
                        )
                        .child(tag(
                            "Not installed",
                            tokens::WARNING_AMBER_TINT,
                            tokens::ON_WARNING_AMBER_TINT,
                        ))
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(mono(
                        format!("Storage: {}", self.model.bridge_address),
                        tokens::TEXT_MUTED,
                    ))
                    .child(section_label("Speech Recognition (Whisper)"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .rounded_sm()
                            .border_1()
                            .border_color(surface(tokens::BORDER))
                            .child(row("Whisper Small", "STT"))
                            .child(row("Whisper Base", "STT"))
                            .child(row("Whisper Tiny", "STT")),
                    )
                    .child(section_label("Translation (Qwen / Local)"))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .rounded_sm()
                            .border_1()
                            .border_color(surface(tokens::BORDER))
                            .child(row("Qwen2.5-1.5B", "Translation"))
                            .child(row("Qwen2.5-3B", "Translation")),
                    );
                Some(self.overlay_panel("Model Manager", body, cx))
            }
            Overlay::Settings => {
                let setting = |label: &'static str, value: String| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px_3()
                        .py_2()
                        .rounded_sm()
                        .bg(surface(tokens::BG))
                        .border_1()
                        .border_color(surface(tokens::BORDER))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .text_color(surface(tokens::TEXT_PRIMARY))
                                .child(label),
                        )
                        .child(mono(value, tokens::TEXT_MUTED))
                };
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(setting("Audio Preferences", "16 kHz · VAD 0.50".to_owned()))
                    .child(setting(
                        "Recognition Language",
                        self.model.recognition_language.label().to_owned(),
                    ))
                    .child(setting(
                        "Browser Connection",
                        format!(
                            "{} · {}",
                            self.model.bridge_address,
                            self.model.browser.label()
                        ),
                    ))
                    .child(setting(
                        "Pairing Code",
                        self.model
                            .pairing_code
                            .clone()
                            .unwrap_or_else(|| "Bridge not started".to_owned()),
                    ))
                    .child(setting(
                        "Startup Behavior",
                        "Keep running in background".to_owned(),
                    ));
                Some(self.overlay_panel("Settings", body, cx))
            }
            Overlay::History => {
                let body = if self.model.history_len == 0 {
                    div()
                        .text_size(px(13.0))
                        .text_color(surface(tokens::TEXT_MUTED))
                        .child("No finalized transcript entries yet.")
                } else {
                    div()
                        .text_size(px(13.0))
                        .text_color(surface(tokens::TEXT_MUTED))
                        .child(format!(
                            "{} finalized entries available.",
                            self.model.history_len
                        ))
                };
                Some(self.overlay_panel("Transcript History", body, cx))
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstantOrFinal {
    Instant,
    Final,
}

impl Render for SetupWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let modal = self.modal(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(surface(tokens::BG))
            .text_color(surface(tokens::ON_BG))
            .font_family(tokens::FONT_SANS)
            .text_size(px(13.0))
            .child(self.header())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap_3()
                    .p_4()
                    .overflow_hidden()
                    .child(self.audio_card(cx))
                    .child(self.models_card(cx))
                    .child(self.translation_card(cx))
                    .child(self.action_area(cx)),
            )
            .child(self.footer(cx))
            .when_some(modal, |root, modal| root.child(modal))
    }
}
