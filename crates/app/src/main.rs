//! mox application entrypoint: runtime initialization and dependency wiring.

#![forbid(unsafe_code)]

use gpui::{px, size, App, AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions};
use gpui_platform::application;
use mox_core::{models::ModelRole, AudioSource, HistoryStore, SettingsStore, TranslationContext};
use mox_models::{default_model_root, store::ModelStore};
use mox_platform_macos::MacAudioCapture;
use mox_translator::TranslationCoordinator;
use mox_ui::{
    models::ModelManager, setup_window::SetupWindowModel, tokens, Runtime as UiRuntime, SetupWindow,
};

/// Long-lived services owned by the application runtime.
///
/// The GPUI window is only a view onto these; they are meant to keep running
/// when the window is hidden or minimized.
struct Runtime {
    capture: MacAudioCapture,
    models: ModelStore,
    coordinator: TranslationCoordinator,
    final_context: TranslationContext,
}

impl Runtime {
    fn initialize() -> Self {
        Self {
            capture: MacAudioCapture::new(),
            models: ModelStore::discover(default_model_root()),
            coordinator: TranslationCoordinator::new(8),
            final_context: TranslationContext::new(TranslationContext::DEFAULT_CAPACITY),
        }
    }

    fn log_summary(&self) {
        let system = self.capture.api_for(AudioSource::SystemAudio);
        let microphone = self.capture.api_for(AudioSource::Microphone);
        tracing::info!(
            platform = mox_platform_macos::platform_name(),
            models_root = %self.models.root().display(),
            installed_models = self.models.installed().count(),
            capture_api = %format!("{}/{}", system.name(), microphone.name()),
            stt_backend = mox_ui::HELPER_BACKEND_NAME,
            bridge_port = mox_local_bridge::DEFAULT_PORT,
            queue_capacity = self.coordinator.capacity(),
            final_context_capacity = self.final_context.len(),
            "mox runtime initialized"
        );
    }
}

fn main() {
    let runtime = Runtime::initialize();
    runtime.log_summary();

    // Persisted settings and history live in the per-user data directory.
    let settings_store = SettingsStore::in_dir(mox_core::default_data_dir());
    let loaded = settings_store.load().unwrap_or(mox_core::LoadedConfig {
        config: mox_core::config::AppConfig::default(),
        warning: Some("settings could not be read; using defaults".to_owned()),
    });
    if let Some(warning) = &loaded.warning {
        tracing::warn!("{warning}");
    }
    let history = HistoryStore::new(mox_core::default_history_dir());
    let model_manager = ModelManager::discover(mox_core::default_model_dir());
    // First run: onboarding was never completed or dismissed.
    let first_run = !loaded.config.onboarding_completed;

    let mut model = SetupWindowModel {
        audio_source: loaded.config.audio.source,
        recognition_language: loaded.config.audio.recognition_language,
        output_language: loaded.config.translation.output_language,
        instant_enabled: loaded.config.translation.instant_enabled,
        final_enabled: loaded.config.translation.final_enabled,
        bridge_address: format!("ws://127.0.0.1:{}", loaded.config.browser.port),
        ..SetupWindowModel::default()
    };
    if let Some(stt) = model_manager.store().active(ModelRole::SpeechRecognition) {
        model.stt_model = Some(stt.descriptor.display_name.clone());
        model.stt_model_loaded = true;
    }
    if let Some(translation) = model_manager.store().active(ModelRole::Translation) {
        model.translation_model = Some(translation.descriptor.display_name.clone());
        model.translation_model_loaded = true;
    }

    // `with_settings` applies the whole config (both languages included), so
    // no separate language argument is needed here.
    let ui_runtime = UiRuntime::new()
        .with_model_root(mox_core::default_model_dir())
        .with_settings(settings_store, loaded.config)
        .with_history(history.clone());
    let setup = SetupWindow::new(model)
        .with_runtime(ui_runtime)
        .with_model_manager(model_manager)
        .with_history_store(history)
        .with_first_run_done(!first_run);

    application()
        .with_assets(mox_ui::Assets::new())
        .run(move |cx: &mut App| {
            // Bundled fonts (Inter, JetBrains Mono) and SVG icons, compiled
            // into the binary so the dev build and Mox.app render identically.
            mox_ui::register_fonts(cx);
            cx.bind_keys([mox_ui::setup_window::toggle_translation_binding()]);
            // Keep services alive for the lifetime of the event loop.
            let _runtime = runtime;
            let bounds = Bounds::centered(
                None,
                size(px(tokens::WINDOW_WIDTH), px(tokens::WINDOW_HEIGHT)),
                cx,
            );
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    ..Default::default()
                },
                move |_window, cx| cx.new(|_| setup),
            )
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
