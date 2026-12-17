//! mox application entrypoint: runtime initialization and dependency wiring.

#![forbid(unsafe_code)]

use gpui::{px, size, App, AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions};
use gpui_platform::application;
use mox_core::{AudioSource, ModelRepository, TranslationContext};
use mox_models::{default_model_root, LocalModelRepository};
use mox_platform_macos::MacAudioCapture;
use mox_translator::TranslationCoordinator;
use mox_ui::{setup_window::SetupWindowModel, tokens, SetupWindow};

/// Long-lived services owned by the application runtime.
///
/// The GPUI window is only a view onto these; they are meant to keep running
/// when the window is hidden or minimized. Phase 1 wires them into the window
/// state; capture/STT/translation loops arrive in later phases.
struct Runtime {
    capture: MacAudioCapture,
    models: LocalModelRepository,
    coordinator: TranslationCoordinator,
    final_context: TranslationContext,
}

impl Runtime {
    fn initialize() -> Self {
        Self {
            capture: MacAudioCapture::new(),
            models: LocalModelRepository::discover(default_model_root()),
            coordinator: TranslationCoordinator::new(8),
            final_context: TranslationContext::new(TranslationContext::DEFAULT_CAPACITY),
        }
    }

    fn log_summary(&self) {
        let system = self.capture.api_for(AudioSource::SystemAudio);
        let microphone = self.capture.api_for(AudioSource::Microphone);
        tracing::info!(
            platform = mox_platform_macos::platform_name(),
            models_root = %self.models.storage_root().display(),
            installed_models = self.models.list().len(),
            capture_api = %format!("{}/{}", system.name(), microphone.name()),
            stt_backend = mox_stt::LocalSttEngine::new().backend().name(),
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
    let model = SetupWindowModel::default();
    let ui_runtime = mox_ui::Runtime::new()
        .with_model_root(default_model_root())
        .with_recognition_language(mox_core::RecognitionLanguage::Auto.hint());
    let setup = SetupWindow::new(model).with_runtime(ui_runtime);

    application().run(move |cx: &mut App| {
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
