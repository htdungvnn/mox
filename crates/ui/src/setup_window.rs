//! The GPUI Setup & Control window root view.

use gpui::{
    div, prelude::*, px, Context, Div, FontWeight, InteractiveElement, IntoElement, Render,
    Stateful, Window,
};
use mox_core::{
    models::ModelRole,
    session::{BrowserConnectionStatus, EngineStatus},
    AudioSource, HistoryStore, RecognitionLanguage, TranslationLanguage,
};

use crate::{
    assets::Icon,
    components::{
        activity_meter, card, danger_button, divider, footer_action, icon, mono, primary_button,
        secondary_button, section_label, status_pill, surface, tag,
    },
    models::{JobState, ModelManager},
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
    FirstRun,
    Diagnostics,
}

gpui::actions!(mox, [ToggleTranslation]);

/// Key binding for the Start / Stop shortcut shown on the primary button.
pub fn toggle_translation_binding() -> gpui::KeyBinding {
    gpui::KeyBinding::new("cmd-shift-s", ToggleTranslation, None)
}

/// Presentation state consumed by the Setup & Control window.
#[derive(Debug, Clone)]
pub struct SetupWindowModel {
    pub audio_source: AudioSource,
    /// Label of the configured input device (disconnected ones are marked).
    pub input_device: Option<String>,
    pub recognition_language: RecognitionLanguage,
    pub output_language: TranslationLanguage,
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
    /// Whether a Qwen GGUF is installed.
    pub translation_model_loaded: bool,
    /// p50/p95 end-to-end latency for Instant and Final subtitles.
    pub instant_latency: String,
    pub final_latency: String,
    /// Number of persisted sessions in transcript history.
    pub history_sessions: usize,
    /// Model Manager storage summary, e.g. `Storage: 1.6 GB installed`.
    pub storage_label: String,
    /// Set while a download or model load is in progress.
    pub busy: Option<String>,
}

impl Default for SetupWindowModel {
    fn default() -> Self {
        Self {
            audio_source: AudioSource::SystemAudio,
            input_device: None,
            recognition_language: RecognitionLanguage::Auto,
            output_language: TranslationLanguage::Vietnamese,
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
            translation_model_loaded: false,
            instant_latency: "no samples yet".to_owned(),
            final_latency: "no samples yet".to_owned(),
            history_sessions: 0,
            storage_label: "Storage: 0 B installed".to_owned(),
            busy: None,
        }
    }
}

/// Root view of the Setup & Control window.
pub struct SetupWindow {
    model: SetupWindowModel,
    runtime: Runtime,
    overlay: Overlay,
    models: ModelManager,
    history: HistoryStore,
    /// Microphone list shown in the device picker.
    input_devices: Vec<mox_core::audio::AudioDeviceInfo>,
    /// Whether first-run onboarding was dismissed.
    first_run_done: bool,
    /// True while a repaint timer is scheduled (downloads, pairing, speech).
    ticking: bool,
    /// Seconds left before the pairing code expires, from the bridge.
    pairing_expires_in: Option<u64>,
    /// Which connection value most recently showed "Copied!" feedback.
    copied: Option<CopiedValue>,
    /// Deadline for clearing the "Copied!" feedback.
    copied_until: Option<std::time::Instant>,
    /// Live Diagnostics console state (filters, auto-scroll, notice).
    diagnostics: crate::diagnostics::ConsoleState,
    /// Per-component pipeline status derived from the log stream.
    monitor: crate::diagnostics::PipelineMonitor,
    /// Log generation last rendered, so the screen repaints only on change.
    diagnostics_generation: u64,
    /// Item count currently registered with the log list.
    diagnostics_items: usize,
    /// Virtualized log list state (follows the tail when auto-scroll is on).
    diagnostics_list: gpui::ListState,
}

/// Connection values that can be copied to the clipboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CopiedValue {
    Address,
    PairingCode,
}

impl SetupWindow {
    pub fn new(model: SetupWindowModel) -> Self {
        let models = ModelManager::discover(mox_core::default_model_dir());
        let history = HistoryStore::new(mox_core::default_history_dir());
        Self {
            model,
            runtime: Runtime::new(),
            overlay: Overlay::None,
            models,
            history,
            input_devices: Vec::new(),
            first_run_done: false,
            ticking: false,
            pairing_expires_in: None,
            copied: None,
            copied_until: None,
            diagnostics: crate::diagnostics::ConsoleState::default(),
            monitor: crate::diagnostics::PipelineMonitor::new(),
            diagnostics_generation: 0,
            diagnostics_items: 0,
            diagnostics_list: gpui::ListState::new(0, gpui::ListAlignment::Bottom, px(512.)),
        }
    }

    /// Access the runtime driving this window (tests, app wiring).
    pub fn runtime(&self) -> &Runtime {
        &self.runtime
    }

    /// Replace the runtime (used by the app binary and tests).
    pub fn with_runtime(mut self, runtime: Runtime) -> Self {
        self.runtime = runtime;
        // Populate the device picker with the current CoreAudio list so a
        // saved device is recognized (or reported missing) from first paint.
        self.runtime.refresh_input_devices();
        self.input_devices = self.runtime.input_devices().to_vec();
        self.model.input_device = self.runtime.selected_input_device_label();
        self
    }

    /// Use an explicit Model Manager root (tests, portable installs).
    pub fn with_model_manager(mut self, models: ModelManager) -> Self {
        self.models = models;
        self
    }

    /// Use an explicit history store (tests, portable installs).
    pub fn with_history_store(mut self, history: HistoryStore) -> Self {
        self.history = history;
        self
    }

    /// Skip first-run onboarding (the user has completed it before).
    pub fn with_first_run_done(mut self, done: bool) -> Self {
        self.first_run_done = done;
        self
    }

    /// Close onboarding permanently: hides the modal and persists completion
    /// so it never reopens, even after a restart.
    fn complete_onboarding(&mut self) {
        self.first_run_done = true;
        self.overlay = Overlay::None;
        if let Err(error) = self
            .runtime
            .update_config(|config| config.onboarding_completed = true)
        {
            self.model.error = Some(error.to_string());
        }
    }

    /// Dismiss the current overlay. Onboarding dismissals are persisted;
    /// other overlays just close.
    fn dismiss_overlay(&mut self) {
        if self.overlay == Overlay::FirstRun {
            self.complete_onboarding();
        } else {
            self.overlay = Overlay::None;
        }
    }

    /// True when the pairing code is present and has not expired.
    fn pairing_valid(&self) -> bool {
        self.model.pairing_code.is_some() && self.pairing_expires_in.is_none_or(|secs| secs > 0)
    }

    /// Copy `value` to the clipboard and show "Copied!" briefly.
    fn copy_value(&mut self, which: CopiedValue, value: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(value));
        self.copied = Some(which);
        self.copied_until =
            Some(std::time::Instant::now() + std::time::Duration::from_millis(1500));
        cx.notify();
    }

    /// Replace the pairing code with a fresh one from the bridge.
    fn regenerate_pairing(&mut self, cx: &mut Context<Self>) {
        match self.runtime.regenerate_pairing_code() {
            Ok(code) => {
                self.model.pairing_code = Some(code);
                self.model.error = None;
            }
            Err(error) => self.model.error = Some(error.to_string()),
        }
        self.sync_from_runtime();
        cx.notify();
    }

    /// Sync presentation state from the runtime's current snapshot.
    fn sync_from_runtime(&mut self) {
        let snapshot = self.runtime.snapshot();
        self.input_devices = self.runtime.input_devices().to_vec();
        self.model.input_device = self.runtime.selected_input_device_label();
        self.model.engine = snapshot.engine;
        self.model.browser = snapshot.browser;
        self.model.audio_level = snapshot.audio_level;
        self.model.pairing_code = snapshot.pairing_code;
        self.model.bridge_address = snapshot.bridge_address;
        // Pairing lifetime comes straight from the bridge, so the countdown
        // and the server's own expiry check can never disagree.
        self.pairing_expires_in = self.runtime.pairing_info().map(|info| info.expires_in_secs);
        self.model.audio_source = snapshot.capture_source;
        // Keep an error raised by a UI action visible until the next start.
        if snapshot.last_error.is_some() {
            self.model.error = snapshot.last_error;
        }
        self.model.stt = snapshot.stt;
        self.model.vad_active = snapshot.vad_active;
        // Languages live in the runtime's config: mirror them so the
        // selectors always show what the next session will actually use.
        self.model.recognition_language = self.runtime.recognition_language();
        self.model.output_language = self.runtime.output_language();
        self.model.stt_model = snapshot.stt_model;
        self.model.stt_model_loaded = snapshot.stt_model_loaded;
        self.model.translation_model = snapshot.translation_model;
        self.model.translation_model_loaded = snapshot.translation_model_loaded;
        self.model.history_len = snapshot.metrics.finals as usize;
        let latency = self.runtime.latency();
        self.model.instant_latency = latency.instant.summary().label();
        self.model.final_latency = latency.final_.summary().label();
        if let Ok(sessions) = self.history.sessions() {
            self.model.history_sessions = sessions.len();
            self.model.history_len = self
                .model
                .history_len
                .max(sessions.iter().map(|s| s.entries).sum());
        }
        self.model.storage_label = format!(
            "Storage: {} installed · {} history",
            mox_core::format_size(self.models.installed_bytes()),
            mox_core::format_size(self.history.total_bytes().unwrap_or(0)),
        );
    }

    pub fn model(&self) -> &SetupWindowModel {
        &self.model
    }

    /// Refresh the diagnostics monitor and keep the virtualized log list in
    /// sync with the (filtered) entries. Runs once per frame while the screen
    /// is open; the list follows the tail when auto-scroll is enabled.
    fn sync_diagnostics(&mut self) {
        let logs = self.runtime.logs();
        self.monitor.refresh(logs);
        // Connectivity is authoritative from the bridge, not inferred.
        use crate::diagnostics::ComponentStatus;
        let browser = self.runtime.browser_status();
        self.monitor.set_status(
            crate::diagnostics::Component::Extension,
            if browser.is_connected() {
                ComponentStatus::Active
            } else {
                ComponentStatus::Disconnected
            },
        );
        let bridge_up = self
            .runtime
            .bridge_status()
            .is_some_and(|status| status.listening);
        self.monitor.set_status(
            crate::diagnostics::Component::Bridge,
            if bridge_up {
                ComponentStatus::Active
            } else {
                ComponentStatus::Disconnected
            },
        );
        let count = logs
            .filtered(self.diagnostics.severity, self.diagnostics.component)
            .len();
        if count != self.diagnostics_items {
            if count > self.diagnostics_items && self.diagnostics_items != usize::MAX {
                self.diagnostics_list
                    .splice(self.diagnostics_items..self.diagnostics_items, count - self.diagnostics_items);
            } else {
                self.diagnostics_list.reset(count);
            }
            self.diagnostics_items = count;
        }
        if self.diagnostics.auto_scroll && count > 0 {
            self.diagnostics_list.scroll_to_end();
        }
        self.diagnostics_generation = logs.generation();
    }

    pub fn overlay(&self) -> Overlay {
        self.overlay
    }

    fn start(&mut self) {
        if self.runtime.engine_status().is_active() {
            return;
        }
        self.model.error = None;
        self.model.busy = Some("Loading models…".to_owned());
        // Prefer the models chosen in the Model Manager; the runtime also
        // falls back to scanning the model root.
        self.runtime.set_models(
            self.models.active_path(ModelRole::SpeechRecognition),
            self.models.active_path(ModelRole::Translation),
        );
        // Start the session and bridge, then the STT worker and real audio
        // capture. Errors (missing model, permissions, unsupported host) are
        // reported verbatim and never hidden.
        if let Err(error) = self.runtime.start() {
            self.model.error = Some(error.to_string());
            self.model.busy = None;
            self.sync_from_runtime();
            return;
        }
        if let Err(error) = self.runtime.start_capture() {
            self.model.error = Some(error.to_string());
        }
        self.model.busy = None;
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

    /// True when something is changing in the background and the view should
    /// repaint soon: a running download, a pairing handshake, or live speech.
    fn needs_tick(&self) -> bool {
        // The diagnostics console mirrors a live log stream: repaint while it
        // is open so new entries appear without user input.
        if self.overlay == Overlay::Diagnostics {
            return true;
        }
        let downloading = self.models.rows().iter().any(|row| {
            row.job
                .as_ref()
                .is_some_and(|job| matches!(job, JobState::Downloading(_) | JobState::Verifying))
        });
        let pairing = matches!(
            self.model.browser,
            BrowserConnectionStatus::Pairing | BrowserConnectionStatus::Reconnecting
        );
        let speaking = matches!(self.model.stt, SttState::Speech | SttState::Transcribing);
        // Keep repainting while a pairing countdown or "Copied!" feedback is
        // visible so both stay accurate without user input.
        let countdown = self.pairing_expires_in.is_some_and(|secs| secs > 0);
        let copied = self
            .copied_until
            .is_some_and(|deadline| std::time::Instant::now() < deadline);
        downloading || pairing || speaking || countdown || copied || self.runtime.speech_active()
    }

    /// Schedule one repaint after `delay`, at most one timer at a time.
    fn tick(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.ticking = false;
                cx.notify();
            });
        })
        .detach();
    }

    /// One coherent session state for the header, the action area, and tests.
    ///
    /// Priority: a failure is never hidden behind "active"; a missing speech
    /// worker is never reported as translation; pause/processing/idle/listening
    /// are mutually exclusive.
    fn session_state(&self) -> SessionState {
        match self.model.engine {
            EngineStatus::Failed => return SessionState::Error,
            EngineStatus::Stopping => return SessionState::Stopping,
            EngineStatus::Starting => return SessionState::Starting,
            _ => {}
        }
        let stt_dead = matches!(self.model.stt, SttState::Failed | SttState::Idle);
        match self.model.engine {
            EngineStatus::Running if stt_dead => SessionState::SttUnavailable,
            EngineStatus::Paused => SessionState::Paused,
            EngineStatus::Running => match self.model.stt {
                SttState::Transcribing => SessionState::Processing,
                SttState::Translating => SessionState::Translating,
                _ => SessionState::Listening,
            },
            _ => SessionState::Idle,
        }
    }

    fn header(&self, cx: &mut Context<Self>) -> Div {
        let state = self.session_state();
        let (dot, tint, on_tint, border) = state.palette();
        let label = state.label();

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
                    .child(icon(Icon::Subtitles, 15.0, tokens::ACCENT_BLUE))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(surface(tokens::TEXT_PRIMARY))
                            .child("Mox"),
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
                            .id("mox-header-settings")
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
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = Overlay::Settings;
                                cx.notify();
                            }))
                            .child(icon(Icon::Settings, 15.0, tokens::TEXT_MUTED)),
                    ),
            )
    }

    fn audio_card(&self, cx: &mut Context<Self>) -> Div {
        // Permission comes from the real backend probe, never a fixed label.
        let availability = self.runtime.capture_availability();
        let permission = if availability.is_available() {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .w_1p5()
                        .h_1p5()
                        .rounded_full()
                        .bg(surface(tokens::ACTIVE_EMERALD)),
                )
                .child(mono("Permission Granted", tokens::ON_ACTIVE_EMERALD_TINT))
        } else {
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .w_1p5()
                        .h_1p5()
                        .rounded_full()
                        .bg(surface(tokens::WARNING_AMBER)),
                )
                .child(mono(
                    format!("Permission: {}", availability.describe()),
                    tokens::ON_WARNING_AMBER_TINT,
                ))
        };

        let source_option = |source: AudioSource, current: AudioSource, cx: &mut Context<Self>| {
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
                .hover(|style| style.bg(surface(tokens::CARD_HOVER)))
                .on_click(cx.listener(move |this, _, _window, cx| {
                    this.model.audio_source = source;
                    // Persist the choice; a capture error is reported, not hidden.
                    if let Err(error) = this
                        .runtime
                        .update_config(|config| config.audio.source = source)
                    {
                        this.model.error = Some(error.to_string());
                    }
                    cx.notify();
                }))
                .child(icon(
                    if source == AudioSource::SystemAudio {
                        Icon::Speaker
                    } else {
                        Icon::Mic
                    },
                    14.0,
                    tokens::TEXT_MUTED,
                ))
                .child(source.label())
        };

        let device_label = self
            .runtime
            .selected_input_device_label()
            .unwrap_or_else(|| "System default input".to_owned());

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
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .p_1()
                                    .rounded_sm()
                                    .border_1()
                                    .border_color(surface(tokens::BORDER))
                                    .bg(surface(tokens::BG))
                                    .child(source_option(
                                        AudioSource::SystemAudio,
                                        self.model.audio_source,
                                        cx,
                                    ))
                                    .child(source_option(
                                        AudioSource::Microphone,
                                        self.model.audio_source,
                                        cx,
                                    )),
                            )
                            .child(
                                div()
                                    .id("mox-input-device-selector")
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .bg(surface(tokens::BG))
                                    .border_1()
                                    .border_color(surface(tokens::BORDER))
                                    .cursor_pointer()
                                    .hover(|style| style.bg(surface(tokens::CARD_HOVER)))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.runtime.refresh_input_devices();
                                        this.sync_from_runtime();
                                        this.overlay = Overlay::Settings;
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Speaker, 14.0, tokens::TEXT_MUTED))
                                    .child(mono(
                                        device_label,
                                        if self.runtime.unavailable_input_device().is_some() {
                                            tokens::ERROR_RED
                                        } else {
                                            tokens::TEXT_PRIMARY
                                        },
                                    )),
                            ),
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
                        if self.model.vad_active {
                            "Speech detected · VAD active"
                        } else {
                            "Listening for speech · VAD idle"
                        },
                        if self.model.vad_active {
                            tokens::ON_ACTIVE_EMERALD_TINT
                        } else {
                            tokens::TEXT_MUTED
                        },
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
        installed: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = model
            .clone()
            .unwrap_or_else(|| "No model selected".to_owned());
        div()
            .id(format!("mox-model-row-{label}"))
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
                            .id(format!("mox-model-change-{label}"))
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .bg(surface(tokens::BG))
                            .border_1()
                            .border_color(surface(tokens::BORDER))
                            .text_size(px(11.0))
                            .text_color(surface(tokens::TEXT_PRIMARY))
                            .cursor_pointer()
                            .hover(|style| style.bg(surface(tokens::CARD_HOVER)))
                            .on_click(cx.listener(|this, _, _window, cx| {
                                this.overlay = Overlay::ModelManager;
                                cx.notify();
                            }))
                            .child("Change"),
                    ),
            )
    }

    fn models_card(&self, cx: &mut Context<Self>) -> Div {
        let stt_model = self.model.stt_model.clone().or_else(|| {
            self.models
                .store()
                .active(ModelRole::SpeechRecognition)
                .map(|m| m.descriptor.display_name.clone())
        });
        let translation_model = self.model.translation_model.clone().or_else(|| {
            self.models
                .store()
                .active(ModelRole::Translation)
                .map(|m| m.descriptor.display_name.clone())
        });
        div()
            .flex()
            .flex_col()
            .rounded_md()
            .bg(surface(tokens::CARD))
            .border_1()
            .border_color(surface(tokens::BORDER))
            .overflow_hidden()
            .child(
                self.model_row(
                    "Speech Recognition",
                    &stt_model,
                    self.model.stt_model_loaded
                        || self
                            .models
                            .active_path(ModelRole::SpeechRecognition)
                            .is_some(),
                    cx,
                ),
            )
            .child(divider())
            .child(self.model_row(
                "Translation",
                &translation_model,
                self.model.translation_model_loaded
                    || self.models.active_path(ModelRole::Translation).is_some(),
                cx,
            ))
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
            .id(format!("mox-toggle-{label}"))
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
                // Flip the visible state, then push it to the runtime so the
                // pipeline honors it and the choice persists.
                let (instant, final_) = match which {
                    InstantOrFinal::Instant => {
                        this.model.instant_enabled = !this.model.instant_enabled;
                        (this.model.instant_enabled, this.model.final_enabled)
                    }
                    InstantOrFinal::Final => {
                        this.model.final_enabled = !this.model.final_enabled;
                        (this.model.instant_enabled, this.model.final_enabled)
                    }
                };
                if let Err(error) = this.runtime.update_config(|config| {
                    config.translation.instant_enabled = instant;
                    config.translation.final_enabled = final_;
                }) {
                    this.model.error = Some(error.to_string());
                }
                // Mirror what the runtime actually holds, so the tag never
                // shows a value the pipeline is not using.
                this.model.instant_enabled = this.runtime.config().translation.instant_enabled;
                this.model.final_enabled = this.runtime.config().translation.final_enabled;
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
        // One pill per option; the selected one is highlighted. Controls are
        // disabled (and say why) while a session owns the configuration.
        let locked = self.is_active();
        let input_selector = {
            let mut row = div().flex().flex_wrap().items_center().gap_1();
            for option in RecognitionLanguage::ALL {
                row = row.child(self.language_option(
                    format!("mox-input-language-{}", option.short_label()),
                    option.label(),
                    option == self.model.recognition_language,
                    locked,
                    cx,
                    LanguageChoice::Input(option),
                ));
            }
            row
        };
        let output_selector = {
            let mut row = div().flex().flex_wrap().items_center().gap_1();
            for option in TranslationLanguage::ALL {
                row = row.child(self.language_option(
                    format!("mox-output-language-{}", option.label()),
                    option.label(),
                    option == self.model.output_language,
                    locked,
                    cx,
                    LanguageChoice::Output(option),
                ));
            }
            row
        };
        // An unsupported model/language combination is reported, not hidden.
        let compatibility = (!self.model.stt_model_loaded
            && self.model.recognition_language != RecognitionLanguage::Auto)
            .then(|| {
                mono(
                    "Install a speech model to use an explicit input language",
                    tokens::ON_WARNING_AMBER_TINT,
                )
            });
        card()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .border_b_1()
                    .border_color(surface(tokens::BORDER))
                    .pb_2()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(section_label("Input Language"))
                            .child(tag(
                                self.model.recognition_language.short_label(),
                                tokens::BG,
                                tokens::TEXT_PRIMARY,
                            )),
                    )
                    .child(input_selector)
                    .when_some(compatibility, |card, warning| card.child(warning))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(section_label("Output Language"))
                            .child(tag(
                                self.model.output_language.label(),
                                tokens::BG,
                                tokens::TEXT_PRIMARY,
                            )),
                    )
                    .child(output_selector)
                    .when(locked, |card| {
                        card.child(mono(
                            "Languages are locked while a session is active · Stop to change them",
                            tokens::ON_WARNING_AMBER_TINT,
                        ))
                    }),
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

    /// One selectable language pill.
    fn language_option(
        &self,
        id: String,
        label: &'static str,
        selected: bool,
        locked: bool,
        cx: &mut Context<Self>,
        choice: LanguageChoice,
    ) -> Stateful<Div> {
        div()
            .id(id)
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
            .text_size(px(12.0))
            .text_color(surface(if locked {
                tokens::TEXT_MUTED
            } else if selected {
                tokens::TEXT_PRIMARY
            } else {
                tokens::TEXT_MUTED
            }))
            .cursor_pointer()
            .when(!locked, |pill| {
                pill.hover(|style| style.bg(surface(tokens::CARD_HOVER)))
            })
            .on_click(cx.listener(move |this, _, _window, cx| {
                // The runtime enforces the active-session lock; its error is
                // surfaced verbatim instead of being swallowed.
                let result = match choice {
                    LanguageChoice::Input(language) => {
                        this.runtime.set_recognition_language(language)
                    }
                    LanguageChoice::Output(language) => this.runtime.set_output_language(language),
                };
                match result {
                    Ok(()) => this.model.error = None,
                    Err(error) => this.model.error = Some(error.to_string()),
                }
                this.sync_from_runtime();
                cx.notify();
            }))
            .when(selected, |pill| {
                pill.child(icon(Icon::Check, 12.0, tokens::ACCENT_BLUE))
            })
            .child(label)
    }

    /// Connection details the user copies into the Chrome extension.
    ///
    /// Every value is read from the running bridge; nothing is invented.
    fn connection_card(&self, cx: &mut Context<Self>) -> Div {
        let bridge = self.runtime.bridge_status();
        let running = bridge.as_ref().is_some_and(|status| status.listening);
        let (service_tint, service_on, service_label) = if running {
            (
                tokens::ACTIVE_EMERALD_TINT,
                tokens::ON_ACTIVE_EMERALD_TINT,
                "Listening",
            )
        } else if self.model.engine == EngineStatus::Failed {
            (tokens::ERROR_RED_TINT, tokens::ON_ERROR_RED_TINT, "Error")
        } else {
            (tokens::BG, tokens::TEXT_MUTED, "Stopped")
        };

        let address = self.model.bridge_address.clone();
        let address_available = running && !address.is_empty();
        let pairing = self.model.pairing_code.clone();
        let expires = self.pairing_expires_in;
        let pairing_available = self.pairing_valid();

        let expiration: (String, u32) = match (pairing.as_ref(), expires) {
            (Some(_), Some(0)) => ("Expired · regenerate".to_owned(), tokens::ERROR_RED),
            (Some(_), Some(secs)) => (
                format!("Expires in {:02}:{:02}", secs / 60, secs % 60),
                tokens::TEXT_MUTED,
            ),
            (Some(_), None) => ("No expiry reported".to_owned(), tokens::TEXT_MUTED),
            (None, _) => (
                "Start Translation to begin pairing".to_owned(),
                tokens::TEXT_MUTED,
            ),
        };

        // One label + value + Copy row; Copy is disabled when unavailable.
        let row = |id: &'static str,
                   label: &'static str,
                   value: Option<String>,
                   enabled: bool,
                   which: CopiedValue,
                   cx: &mut Context<Self>| {
            let copied = self.copied == Some(which)
                && self
                    .copied_until
                    .is_some_and(|deadline| std::time::Instant::now() < deadline);
            let display = value.clone().unwrap_or_else(|| "Unavailable".to_owned());
            let copy = footer_action(
                format!("connection-copy-{id}"),
                if copied { "Copied!" } else { "Copy" },
            );
            let copy = if enabled {
                let to_copy = value.unwrap_or_default();
                copy.on_click(cx.listener(move |this, _, _, cx| {
                    this.copy_value(which, to_copy.clone(), cx);
                }))
            } else {
                copy.text_color(surface(tokens::BORDER))
            };
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .px_3()
                .py_2()
                .rounded_sm()
                .bg(surface(tokens::BG))
                .border_1()
                .border_color(surface(tokens::BORDER))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(section_label(label))
                        .child(mono(
                            display,
                            if enabled {
                                tokens::TEXT_PRIMARY
                            } else {
                                tokens::TEXT_MUTED
                            },
                        )),
                )
                .child(copy)
        };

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
                    .child(section_label("Browser Extension Connection"))
                    .child(tag(service_label, service_tint, service_on)),
            )
            .child(row(
                "address",
                "Bridge Address",
                Some(address),
                address_available,
                CopiedValue::Address,
                cx,
            ))
            .child(row(
                "pairing",
                "Pairing Code",
                pairing,
                pairing_available,
                CopiedValue::PairingCode,
                cx,
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(mono(expiration.0.clone(), expiration.1))
                    .child(
                        secondary_button("connection-regenerate", "Regenerate Pairing Code")
                            .on_click(cx.listener(|this, _, _, cx| this.regenerate_pairing(cx))),
                    ),
            )
    }

    fn action_area(&self, cx: &mut Context<Self>) -> Div {
        let mut area = div().flex().flex_col().items_center().gap_1();

        if self.is_active() {
            let state = self.session_state();
            let paused = state == SessionState::Paused;
            // One status line derived from the same state as the header, so
            // the two can never disagree (e.g. "active" after STT died).
            let status_line = match state {
                SessionState::Paused => "Paused · Audio capture suspended".to_owned(),
                SessionState::SttUnavailable => {
                    "Speech recognition stopped · check the error and restart".to_owned()
                }
                SessionState::Starting => "Starting · loading models".to_owned(),
                other => {
                    let detail = match other {
                        SessionState::Processing => "transcribing",
                        SessionState::Translating => "translating",
                        _ if self.model.vad_active => "speech detected",
                        _ => "listening",
                    };
                    if self.model.browser.is_connected() {
                        format!(
                            "{} · {detail} · Streaming to Browser Extension",
                            other.label()
                        )
                    } else {
                        format!(
                            "{} · {detail} · Waiting for Browser Extension",
                            other.label()
                        )
                    }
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
                        .child(
                            div().flex_1().child(
                                secondary_button(
                                    "action-pause",
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(icon(
                                            if paused { Icon::Play } else { Icon::Pause },
                                            14.0,
                                            tokens::ACTIVE_EMERALD,
                                        ))
                                        .child(if paused { "Resume" } else { "Pause" }),
                                )
                                .on_click(cx.listener(
                                    |this, _, _window, cx| {
                                        this.pause_or_resume();
                                        cx.notify();
                                    },
                                )),
                            ),
                        )
                        .child(
                            div().flex_1().child(
                                danger_button(
                                    "action-stop",
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1()
                                        .child(icon(Icon::Stop, 14.0, tokens::ON_ERROR_RED_TINT))
                                        .child("Stop Translation"),
                                )
                                .on_click(cx.listener(
                                    |this, _, _window, cx| {
                                        this.stop();
                                        cx.notify();
                                    },
                                )),
                            ),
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
            let shortcut = div()
                .px_1()
                .py_0p5()
                .rounded_sm()
                .bg(surface(tokens::KBD_BG))
                .border_1()
                .border_color(surface(tokens::BORDER))
                .child(mono("⌘⇧S", tokens::ON_KBD_BG));
            area = area
                .child(
                    primary_button(
                        "action-start",
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(icon(Icon::Play, 15.0, tokens::ON_ACCENT_BLUE))
                            .child("Start Translation")
                            .child(shortcut),
                    )
                    .on_click(cx.listener(|this, _, _window, cx| {
                        this.start();
                        cx.notify();
                    })),
                )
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
                        footer_action(
                            "footer-history",
                            format!("Transcript History ({})", self.model.history_len),
                        )
                        .on_click(cx.listener(|this, _, _window, cx| {
                            this.overlay = Overlay::History;
                            cx.notify();
                        })),
                    )
                    .child(
                        footer_action("footer-export-srt", "Export SRT").on_click(cx.listener(
                            |this, _, _, cx| {
                                let outcome = match this
                                    .history
                                    .sessions()
                                    .ok()
                                    .and_then(|s| s.into_iter().next())
                                {
                                    Some(latest) => {
                                        this.export_session(&latest.session_id, ExportFormat::Srt)
                                    }
                                    None => "Export failed: no transcript history yet".to_owned(),
                                };
                                this.runtime.logs().log(
                                    crate::diagnostics::Severity::Info,
                                    crate::diagnostics::Component::System,
                                    None,
                                    outcome,
                                );
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        footer_action("footer-export-txt", "Export TXT").on_click(cx.listener(
                            |this, _, _, cx| {
                                let outcome = match this
                                    .history
                                    .sessions()
                                    .ok()
                                    .and_then(|s| s.into_iter().next())
                                {
                                    Some(latest) => {
                                        this.export_session(&latest.session_id, ExportFormat::Txt)
                                    }
                                    None => "Export failed: no transcript history yet".to_owned(),
                                };
                                this.runtime.logs().log(
                                    crate::diagnostics::Severity::Info,
                                    crate::diagnostics::Component::System,
                                    None,
                                    outcome,
                                );
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        footer_action("footer-logs", "Logs").on_click(cx.listener(
                            |this, _, _window, cx| {
                                this.overlay = Overlay::Diagnostics;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(
                footer_action("footer-settings", "Settings").on_click(cx.listener(
                    |this, _, _window, cx| {
                        this.overlay = Overlay::Settings;
                        cx.notify();
                    },
                )),
            )
    }

    /// Live Diagnostics: pipeline status chips, console filters, and the
    /// realtime log console. Every row comes from the runtime's log sink.
    fn diagnostics_screen(&self, cx: &mut Context<Self>) -> Div {
        use crate::diagnostics::{Component, ComponentStatus, SeverityFilter};

        let logs = self.runtime.logs();
        let severity = self.diagnostics.severity;
        let component = self.diagnostics.component;
        let entries = logs.filtered(severity, component);

        let back = secondary_button("diagnostics-back", "Back").on_click(cx.listener(
            |this, _, _, cx| {
                this.overlay = Overlay::None;
                cx.notify();
            },
        ));
        let copy = footer_action("diagnostics-copy", "Copy Logs").on_click(cx.listener(
            |this, _, _, cx| {
                let entries = this
                    .runtime
                    .logs()
                    .filtered(this.diagnostics.severity, this.diagnostics.component);
                let text = entries
                    .iter()
                    .map(crate::diagnostics::LogEntry::line)
                    .collect::<Vec<_>>()
                    .join("\n");
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                this.diagnostics.flash("Copied!");
                cx.notify();
            },
        ));
        let export = footer_action("diagnostics-export", "Export").on_click(cx.listener(
            |this, _, _, cx| {
                let entries = this
                    .runtime
                    .logs()
                    .filtered(this.diagnostics.severity, this.diagnostics.component);
                let text = entries
                    .iter()
                    .map(crate::diagnostics::LogEntry::line)
                    .collect::<Vec<_>>()
                    .join("\n");
                let dir = this.history.dir().join("diagnostics");
                let _ = std::fs::create_dir_all(&dir);
                let path = dir.join("mox-diagnostics.log");
                let result = std::fs::write(&path, text);
                this.diagnostics.flash(match result {
                    Ok(()) => format!("Exported to {}", path.display()),
                    Err(error) => format!("Export failed: {error}"),
                });
                cx.notify();
            },
        ));

        let toolbar = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(back)
                    .child(
                        div()
                            .text_size(px(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(surface(tokens::TEXT_PRIMARY))
                            .child("Live Diagnostics"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when_some(self.diagnostics.notice_text(), |row, notice| {
                        row.child(mono(notice.to_owned(), tokens::ACTIVE_EMERALD))
                    })
                    .child(copy)
                    .child(export),
            );

        // Pipeline status chips: log-derived, with connectivity overridden by
        // the authoritative bridge/extension state.
        let mut status = div().flex().flex_wrap().gap_2();
        for health in self.monitor.health() {
            let (tint, on_tint) = match health.status {
                ComponentStatus::Active => (tokens::ACTIVE_EMERALD_TINT, tokens::ON_ACTIVE_EMERALD_TINT),
                ComponentStatus::Waiting => (tokens::KBD_BG, tokens::ON_KBD_BG),
                ComponentStatus::Error => (tokens::ERROR_RED_TINT, tokens::ON_ERROR_RED_TINT),
                ComponentStatus::Disconnected => {
                    (tokens::WARNING_AMBER_TINT, tokens::ON_WARNING_AMBER_TINT)
                }
            };
            let activity = health
                .last_activity
                .map(|at| format!("{}s ago", at.elapsed().as_secs()))
                .unwrap_or_else(|| "no activity".to_owned());
            let mut chip = div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w(px(96.0))
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(surface(tokens::BORDER))
                .bg(surface(tokens::BG))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .child(mono(
                            health.component.short_label().to_owned(),
                            tokens::TEXT_PRIMARY,
                        ))
                        .child(tag(health.status.label(), tint, on_tint)),
                )
                .child(mono(
                    format!("{} events", health.events),
                    tokens::TEXT_MUTED,
                ))
                .child(mono(activity, tokens::TEXT_MUTED));
            if let Some(error) = &health.last_error {
                chip = chip.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(surface(tokens::ERROR_RED))
                        .child(error.clone()),
                );
            }
            status = status.child(chip);
        }

        let severity_toggle = |value: SeverityFilter, cx: &mut Context<Self>| {
            let selected = self.diagnostics.severity == value;
            footer_action(format!("diagnostics-severity-{}", value.label()), value.label())
                .when(selected, |button| {
                    button
                        .bg(surface(tokens::ACCENT_BLUE_TINT))
                        .text_color(surface(tokens::ON_ACCENT_BLUE_TINT))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.diagnostics.severity = value;
                    this.diagnostics_items = usize::MAX; // force list resync
                    cx.notify();
                }))
        };
        let mut filters = div()
            .flex()
            .items_center()
            .gap_2()
            .child(severity_toggle(SeverityFilter::All, cx))
            .child(severity_toggle(SeverityFilter::Info, cx))
            .child(severity_toggle(SeverityFilter::Warning, cx))
            .child(severity_toggle(SeverityFilter::Error, cx));
        for value in Component::ALL {
            let selected = component == Some(value);
            filters = filters.child(
                footer_action(format!("diagnostics-component-{}", value.label()), value.label())
                    .when(selected, |button| {
                        button
                            .bg(surface(tokens::ACCENT_BLUE_TINT))
                            .text_color(surface(tokens::ON_ACCENT_BLUE_TINT))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Clicking the active component clears the filter.
                        this.diagnostics.component =
                            (this.diagnostics.component != Some(value)).then_some(value);
                        this.diagnostics_items = usize::MAX;
                        cx.notify();
                    })),
            );
        }
        let auto_scroll = {
            let on = self.diagnostics.auto_scroll;
            footer_action(
                "diagnostics-autoscroll",
                if on { "Auto-scroll: On" } else { "Auto-scroll: Paused" },
            )
            .when(on, |button| {
                button
                    .bg(surface(tokens::ACTIVE_EMERALD_TINT))
                    .text_color(surface(tokens::ON_ACTIVE_EMERALD_TINT))
            })
            .on_click(cx.listener(|this, _, _, cx| {
                this.diagnostics.auto_scroll = !this.diagnostics.auto_scroll;
                cx.notify();
            }))
        };
        let clear = footer_action("diagnostics-clear", "Clear").on_click(cx.listener(
            |this, _, _, cx| {
                this.runtime.logs().clear();
                this.diagnostics_items = usize::MAX;
                cx.notify();
            },
        ));

        let console = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .rounded_sm()
            .border_1()
            .border_color(surface(tokens::BORDER))
            .bg(surface(tokens::BG))
            .child({
                let list = self.diagnostics_list.clone();
                gpui::list(list, move |index, _window, _cx| {
                    let entry = entries.get(index).cloned();
                    let (severity_color, row_bg) = match entry.as_ref().map(|e| e.severity) {
                        Some(crate::diagnostics::Severity::Error) => {
                            (tokens::ERROR_RED, Some(tokens::ERROR_RED_TINT))
                        }
                        Some(crate::diagnostics::Severity::Warning) => {
                            (tokens::WARNING_AMBER, None)
                        }
                        _ => (tokens::TEXT_MUTED, None),
                    };
                    let mut row = div()
                        .flex()
                        .items_center()
                        .px_3()
                        .py_1()
                        .border_b_1()
                        .border_color(surface(tokens::BORDER))
                        .font_family(tokens::FONT_MONO)
                        .text_size(px(11.5));
                    if let Some(bg) = row_bg {
                        row = row.bg(surface(bg));
                    }
                    match entry {
                        Some(entry) => {
                            let time = entry.time_label();
                            let severity = entry.severity.label();
                            let component = entry.component.label();
                            let segment = entry
                                .segment_id
                                .map(|id| format!(" #{id}"))
                                .unwrap_or_default();
                            row.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_2()
                                    .child(
                                        div()
                                            .text_color(surface(tokens::TEXT_MUTED))
                                            .child(format!("{time} {severity:<5} {component:<9}{segment}")),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .text_color(surface(severity_color))
                                            .child(entry.message),
                                    ),
                            )
                        }
                        None => row.child(div().child("")),
                    }
                    .into_any()
                })
            })
            .into_any();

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
                    .gap_3()
                    .w_full()
                    .max_w_128()
                    .h_full()
                    .max_h(px(640.0))
                    .p_4()
                    .rounded_md()
                    .bg(surface(tokens::CARD))
                    .border_1()
                    .border_color(surface(tokens::BORDER))
                    .overflow_hidden()
                    .child(toolbar)
                    .child(status)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap_2()
                            .child(filters)
                            .child(div().flex().items_center().gap_2().child(auto_scroll).child(clear)),
                    )
                    .child(divider())
                    .child(console),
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
                                        this.dismiss_overlay();
                                        cx.notify();
                                    }))
                                    .child(icon(Icon::Close, 14.0, tokens::TEXT_MUTED)),
                            ),
                    )
                    .child(div().p_4().flex().flex_col().gap_3().child(body)),
            )
    }

    fn modal(&self, cx: &mut Context<Self>) -> Option<Div> {
        match self.overlay {
            Overlay::None => None,
            Overlay::ModelManager => Some(self.model_manager_modal(cx)),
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
                let device_option =
                    |id: Option<String>, label: String, selected: bool, cx: &mut Context<Self>| {
                        div()
                            .id(format!("mox-device-{}", id.as_deref().unwrap_or("default")))
                            .flex()
                            .items_center()
                            .justify_between()
                            .px_3()
                            .py_2()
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
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(surface(tokens::TEXT_PRIMARY))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                if let Err(error) = this.runtime.select_input_device(id.clone()) {
                                    this.model.error = Some(error.to_string());
                                }
                                this.sync_from_runtime();
                                cx.notify();
                            }))
                            .child(label)
                            .child(if selected {
                                mono("selected", tokens::ACCENT_BLUE)
                            } else {
                                mono("", tokens::TEXT_MUTED)
                            })
                    };
                let selected_device = self.runtime.selected_input_device().map(str::to_owned);
                let mut devices = div().flex().flex_col().gap_1();
                devices = devices.child(device_option(
                    None,
                    "System default input".to_owned(),
                    selected_device.is_none(),
                    cx,
                ));
                for device in &self.input_devices {
                    let marker = if device.is_default { " · default" } else { "" };
                    devices = devices.child(device_option(
                        Some(device.id.clone()),
                        format!("{}{marker}", device.name),
                        selected_device.as_deref() == Some(device.id.as_str()),
                        cx,
                    ));
                }
                let body = div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(section_label("Input Device"))
                    .child(devices)
                    .child(setting("Audio Preferences", "16 kHz · VAD 0.50".to_owned()))
                    .child(setting(
                        "Input Language",
                        self.model.recognition_language.label().to_owned(),
                    ))
                    .child(setting(
                        "Output Language",
                        self.model.output_language.label().to_owned(),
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
                    ))
                    .child(
                        secondary_button("settings-show-onboarding", "Show Getting Started")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.overlay = Overlay::FirstRun;
                                cx.notify();
                            })),
                    );
                Some(self.overlay_panel("Settings", body, cx))
            }
            Overlay::History => Some(self.history_modal(cx)),
            Overlay::FirstRun => Some(self.first_run_modal(cx)),
            Overlay::Diagnostics => Some(self.diagnostics_screen(cx)),
        }
    }

    /// Model Manager: every catalog model with install state, progress,
    /// download / cancel / select / delete actions.
    fn model_manager_modal(&self, cx: &mut Context<Self>) -> Div {
        let rows = self.models.rows();
        let mut list = div().flex().flex_col().gap_2();
        for role in [ModelRole::SpeechRecognition, ModelRole::Translation] {
            list = list.child(section_label(match role {
                ModelRole::SpeechRecognition => "Speech Recognition (Whisper)",
                ModelRole::Translation => "Translation (Qwen / Local)",
            }));
            let mut group = div()
                .flex()
                .flex_col()
                .rounded_sm()
                .border_1()
                .border_color(surface(tokens::BORDER))
                .overflow_hidden();
            for row in rows.iter().filter(|row| row.role == role) {
                let id = row.id.to_string();
                let installed = row.is_installed();
                let job_active = row.job.as_ref().is_some_and(JobState::is_active);
                let mut action = div().flex().items_center().gap_2();
                if job_active {
                    let cancel_id = id.clone();
                    action =
                        action.child(footer_action(format!("cancel-{id}"), "Cancel").on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.models.cancel_download(&cancel_id);
                                cx.notify();
                            }),
                        ));
                } else if installed {
                    if !row.active {
                        let select_id = row.id.clone();
                        action =
                            action.child(footer_action(format!("select-{id}"), "Select").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Err(error) = this.models.select(role, select_id.clone())
                                    {
                                        this.model.error = Some(error.to_string());
                                    }
                                    cx.notify();
                                }),
                            ));
                    }
                    let delete_id = row.id.clone();
                    action =
                        action.child(footer_action(format!("delete-{id}"), "Delete").on_click(
                            cx.listener(move |this, _, _, cx| {
                                if let Err(error) = this.models.remove(&delete_id) {
                                    this.model.error = Some(error.to_string());
                                }
                                cx.notify();
                            }),
                        ));
                } else {
                    let download_id = id.clone();
                    action = action.child(
                        footer_action(format!("download-{id}"), "Download").on_click(cx.listener(
                            move |this, _, _, cx| {
                                if !this.models.start_download(&download_id) {
                                    this.model.error =
                                        Some(format!("Could not start download for {download_id}"));
                                }
                                cx.notify();
                            },
                        )),
                    );
                }
                group = group.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px_3()
                        .py_2()
                        .border_b_1()
                        .border_color(surface(tokens::BORDER))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .min_w_0()
                                .child(
                                    div()
                                        .font_family(tokens::FONT_MONO)
                                        .text_size(px(12.0))
                                        .text_color(surface(tokens::TEXT_PRIMARY))
                                        .child(row.display_name.clone()),
                                )
                                .child(mono(
                                    row.status_label(),
                                    if row.active {
                                        tokens::ON_ACTIVE_EMERALD_TINT
                                    } else {
                                        tokens::TEXT_MUTED
                                    },
                                )),
                        )
                        .child(action),
                );
                if let Some(fraction) = row.progress_fraction() {
                    group = group.child(
                        div().h(px(3.0)).w_full().bg(surface(tokens::BG)).child(
                            div()
                                .h_full()
                                .w(gpui::relative(fraction.max(0.02)))
                                .bg(surface(tokens::ACCENT_BLUE)),
                        ),
                    );
                }
            }
            list = list.child(group);
        }
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(mono(self.model.storage_label.clone(), tokens::TEXT_MUTED))
            .child(list);
        self.overlay_panel("Model Manager", body, cx)
    }

    /// Transcript History: persisted sessions with copy, export and delete.
    fn history_modal(&self, cx: &mut Context<Self>) -> Div {
        let sessions = self.history.sessions().unwrap_or_default();
        let mut list = div().flex().flex_col();
        if sessions.is_empty() {
            list = list.child(
                div()
                    .text_size(px(13.0))
                    .text_color(surface(tokens::TEXT_MUTED))
                    .child("No finalized transcript entries yet."),
            );
        }
        for session in sessions {
            let copy_id = session.session_id.clone();
            let srt_id = session.session_id.clone();
            let txt_id = session.session_id.clone();
            let delete_id = session.session_id.clone();
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .py_2()
                    .border_b_1()
                    .border_color(surface(tokens::BORDER))
                    .child(div().flex().flex_col().min_w_0().child(mono(
                        format!(
                            "{} · {} entries · {}",
                            session.session_id,
                            session.entries,
                            mox_core::format_size(session.bytes)
                        ),
                        tokens::TEXT_MUTED,
                    )))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(footer_action(format!("copy-{copy_id}"), "Copy").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    if let Ok(history) = this.history.load_session(&copy_id) {
                                        let text: Vec<String> = history
                                            .entries()
                                            .iter()
                                            .map(|e| format!("{} | {}", e.original, e.vietnamese))
                                            .collect();
                                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                            text.join("\n"),
                                        ));
                                    }
                                    cx.notify();
                                }),
                            ))
                            .child(footer_action(format!("srt-{srt_id}"), "SRT").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let outcome = this.export_session(&srt_id, ExportFormat::Srt);
                                    this.runtime.logs().log(
                                        crate::diagnostics::Severity::Info,
                                        crate::diagnostics::Component::System,
                                        None,
                                        outcome,
                                    );
                                    cx.notify();
                                }),
                            ))
                            .child(footer_action(format!("txt-{txt_id}"), "TXT").on_click(
                                cx.listener(move |this, _, _, cx| {
                                    let outcome = this.export_session(&txt_id, ExportFormat::Txt);
                                    this.runtime.logs().log(
                                        crate::diagnostics::Severity::Info,
                                        crate::diagnostics::Component::System,
                                        None,
                                        outcome,
                                    );
                                    cx.notify();
                                }),
                            ))
                            .child(
                                footer_action(format!("delete-{delete_id}"), "Delete").on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        let _ = this.history.delete_session(&delete_id);
                                        cx.notify();
                                    }),
                                ),
                            ),
                    ),
            );
        }
        let body = div()
            .flex()
            .flex_col()
            .gap_2()
            .child(mono(self.model.storage_label.clone(), tokens::TEXT_MUTED))
            .child(list);
        self.overlay_panel("Transcript History", body, cx)
    }

    /// Export one session next to the history directory.
    ///
    /// Returns a one-line outcome so the caller can report success or the
    /// exact failure instead of the button appearing to do nothing.
    fn export_session(&self, session: &mox_core::SessionId, format: ExportFormat) -> String {
        let history = match self.history.load_session(session) {
            Ok(history) => history,
            Err(error) => return format!("Export failed: {error}"),
        };
        let (text, extension) = match format {
            ExportFormat::Srt => (history.export_srt(), "srt"),
            ExportFormat::Txt => (history.export_txt(), "txt"),
        };
        if text.trim().is_empty() {
            return "Export failed: session has no entries".to_owned();
        }
        let path = self
            .history
            .dir()
            .join("exports")
            .join(format!("{session}.{extension}"));
        if let Some(parent) = path.parent() {
            if let Err(error) = std::fs::create_dir_all(parent) {
                return format!("Export failed: {error}");
            }
        }
        match std::fs::write(&path, text) {
            Ok(()) => format!("Exported {extension} to {}", path.display()),
            Err(error) => format!("Export failed: {error}"),
        }
    }

    /// First-run onboarding: permissions, models, extension, pairing, ready.
    fn first_run_modal(&self, cx: &mut Context<Self>) -> Div {
        let stt_ready = self
            .models
            .active_path(ModelRole::SpeechRecognition)
            .is_some();
        let translation_ready = self.models.active_path(ModelRole::Translation).is_some();
        let extension_ready = self.model.browser.is_connected();
        let ready = stt_ready && translation_ready && extension_ready;
        let step = |index: usize, title: &str, detail: String, done: bool| {
            div()
                .flex()
                .items_start()
                .gap_2()
                .child(tag(
                    if done {
                        format!("{index} ✓")
                    } else {
                        format!("{index}")
                    },
                    if done {
                        tokens::ACTIVE_EMERALD_TINT
                    } else {
                        tokens::BG
                    },
                    if done {
                        tokens::ON_ACTIVE_EMERALD_TINT
                    } else {
                        tokens::TEXT_MUTED
                    },
                ))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(surface(tokens::TEXT_PRIMARY))
                                .child(title.to_owned()),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(surface(tokens::TEXT_MUTED))
                                .child(detail),
                        ),
                )
        };
        let body = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(surface(tokens::TEXT_PRIMARY))
                    .child("Welcome to Mox"),
            )
            .child(
                div()
                    .text_size(px(13.0))
                    .text_color(surface(tokens::TEXT_MUTED))
                    .child("Real-time Vietnamese subtitles, running entirely on this Mac."),
            )
            .child(step(
                1,
                "Allow audio capture",
                "macOS asks for Screen Recording (system audio) or Microphone the first time you start."
                    .to_owned(),
                false,
            ))
            .child(step(
                2,
                "Install a speech and translation model",
                if stt_ready && translation_ready {
                    "Models are installed.".to_owned()
                } else {
                    "Open the Model Manager and download Whisper + Qwen.".to_owned()
                },
                stt_ready && translation_ready,
            ))
            .child(step(
                3,
                "Install the browser extension",
                "Load extension/ in Chrome (Developer mode → Load unpacked).".to_owned(),
                false,
            ))
            .child(step(
                4,
                "Pair the extension",
                match &self.model.pairing_code {
                    Some(code) => format!("Enter the pairing code {code} in the extension popup."),
                    None => "Start Translation to display the pairing code.".to_owned(),
                },
                extension_ready,
            ))
            .child(step(
                5,
                "Ready to start",
                if ready {
                    "Everything is ready. Press Start Translation."
                } else {
                    "Finish the steps above, then press Start Translation."
                }
                .to_owned(),
                ready,
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(secondary_button("onboarding-model-manager", "Model Manager").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.overlay = Overlay::ModelManager;
                            cx.notify();
                        },
                    )))
                    .child(
                        // Skip only hides the guide for this session; the
                        // primary button (or close) persists dismissal.
                        secondary_button("onboarding-skip", "Skip").on_click(cx.listener(|this, _, _, cx| {
                            this.overlay = Overlay::None;
                            cx.notify();
                        })),
                    )
                    .child(primary_button("onboarding-done", if ready { "Done" } else { "Skip for now" }).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.complete_onboarding();
                            cx.notify();
                        }),
                    )),
            );
        self.overlay_panel("Getting Started", body, cx)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstantOrFinal {
    Instant,
    Final,
}

/// Which language a selector pill changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LanguageChoice {
    Input(RecognitionLanguage),
    Output(TranslationLanguage),
}

/// Coherent session state shown by the header and the action area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionState {
    Idle,
    Starting,
    Listening,
    Processing,
    Translating,
    Paused,
    Stopping,
    /// The engine runs but the speech worker is gone (helper crashed).
    SttUnavailable,
    Error,
}

impl SessionState {
    pub fn label(self) -> &'static str {
        match self {
            SessionState::Idle => "Idle",
            SessionState::Starting => "Starting",
            SessionState::Listening => "Listening",
            SessionState::Processing => "Processing",
            SessionState::Translating => "Translating",
            SessionState::Paused => "Paused",
            SessionState::Stopping => "Stopping",
            SessionState::SttUnavailable => "STT Unavailable",
            SessionState::Error => "Error",
        }
    }

    /// (dot, tint, on-tint, border) for status pills.
    fn palette(self) -> (u32, u32, u32, u32) {
        match self {
            SessionState::Idle => (
                tokens::TEXT_MUTED,
                tokens::BG,
                tokens::TEXT_MUTED,
                tokens::BORDER,
            ),
            SessionState::Starting | SessionState::Stopping => (
                tokens::ACCENT_BLUE,
                tokens::ACCENT_BLUE_TINT,
                tokens::ON_ACCENT_BLUE_TINT,
                tokens::ACCENT_BLUE,
            ),
            SessionState::Listening | SessionState::Processing | SessionState::Translating => (
                tokens::ACTIVE_EMERALD,
                tokens::ACTIVE_EMERALD_TINT,
                tokens::ON_ACTIVE_EMERALD_TINT,
                tokens::ACTIVE_EMERALD,
            ),
            SessionState::Paused | SessionState::SttUnavailable => (
                tokens::WARNING_AMBER,
                tokens::WARNING_AMBER_TINT,
                tokens::ON_WARNING_AMBER_TINT,
                tokens::WARNING_AMBER,
            ),
            SessionState::Error => (
                tokens::ERROR_RED,
                tokens::ERROR_RED_TINT,
                tokens::ON_ERROR_RED_TINT,
                tokens::ERROR_RED,
            ),
        }
    }

    /// Whether the session is still running (pause/stop are meaningful).
    pub fn is_active(self) -> bool {
        matches!(
            self,
            SessionState::Listening
                | SessionState::Processing
                | SessionState::Translating
                | SessionState::Paused
                | SessionState::SttUnavailable
                | SessionState::Starting
        )
    }
}

/// Transcript export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExportFormat {
    Srt,
    Txt,
}

impl Render for SetupWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // First run opens onboarding once; afterwards the overlay state is
        // whatever the user chose.
        if !self.first_run_done && self.overlay == Overlay::None {
            self.overlay = Overlay::FirstRun;
        }
        // Refresh model/history/latency state each frame so background
        // downloads and worker output appear without polling the UI thread.
        if self.overlay == Overlay::ModelManager {
            self.models.refresh();
        }
        self.sync_from_runtime();
        if self.overlay == Overlay::Diagnostics {
            self.sync_diagnostics();
        }
        if self.needs_tick() {
            // A transient capture failure (e.g. SCK reporting no display right
            // after launch) is retried here instead of pausing forever.
            self.runtime.retry_capture_if_due();
            self.sync_from_runtime();
            self.tick(cx);
        }
        let modal = self.modal(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(surface(tokens::BG))
            .text_color(surface(tokens::ON_BG))
            .font_family(tokens::FONT_SANS)
            .text_size(px(13.0))
            // The shortcut mirrors the button: start when idle, stop when active.
            .on_action(cx.listener(|this, _: &ToggleTranslation, _window, cx| {
                if this.is_active() {
                    this.stop();
                } else {
                    this.start();
                }
                cx.notify();
            }))
            // Escape dismisses the open overlay so the window is never trapped.
            .on_key_down(
                cx.listener(|this, event: &gpui::KeyDownEvent, _window, cx| {
                    if event.keystroke.key == "escape" && this.overlay != Overlay::None {
                        this.dismiss_overlay();
                        cx.notify();
                    }
                }),
            )
            .child(self.header(cx))
            .child(
                div()
                    .id("mox-main-content")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .gap_3()
                    .p_4()
                    // The cards can exceed the window height; scroll instead
                    // of clipping controls the user needs.
                    .overflow_y_scroll()
                    .child(self.audio_card(cx))
                    .child(self.models_card(cx))
                    .child(self.translation_card(cx))
                    .child(self.connection_card(cx))
                    .child(self.action_area(cx)),
            )
            .child(self.footer(cx))
            .when_some(modal, |root, modal| root.child(modal))
    }
}
