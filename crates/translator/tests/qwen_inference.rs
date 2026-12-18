//! Real Qwen inference over llama.cpp.
//!
//! These tests load an actual GGUF model and are therefore environment
//! dependent:
//!
//! - `MOX_QWEN_MODEL` points at a Qwen2.5 Instruct GGUF file.
//!
//! Without it the tests are skipped (they still pass, and say so), so the
//! default suite stays offline and deterministic. Nothing here fabricates a
//! translation: the Vietnamese text comes from the model running on real
//! prompts.

use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use mox_core::{
    ids::SegmentId,
    translation::{TranslationContext, TranslationRequest},
};
use mox_translator::{percentile_ms, CancelToken, QwenEngine, QwenParams};

/// Real-model tests are opt-in: set `MOX_RUN_HEAVY_TESTS=1` (the default
/// suite must stay fast). Model paths alone no longer trigger inference.
fn heavy_tests_enabled() -> bool {
    std::env::var_os("MOX_RUN_HEAVY_TESTS").is_some_and(|v| v == "1")
}

fn qwen_model() -> Option<PathBuf> {
    if !heavy_tests_enabled() {
        return None;
    }
    std::env::var_os("MOX_QWEN_MODEL").map(PathBuf::from)
}

macro_rules! require_model {
    () => {
        match qwen_model() {
            Some(model) => model,
            None => {
                eprintln!(
                    "skipping: set MOX_RUN_HEAVY_TESTS=1 and MOX_QWEN_MODEL to a Qwen2.5 Instruct GGUF"
                );
                return;
            }
        }
    };
}

fn engine(model: &PathBuf) -> QwenEngine {
    let mut engine = QwenEngine::new();
    engine.set_params(QwenParams {
        // Keep the window small so the benchmark reflects the SPEC candidate.
        n_ctx: 512,
        ..QwenParams::default()
    });
    engine.load_model(model).expect("load Qwen GGUF");
    engine
}

fn request(language: mox_core::Language, text: &str) -> TranslationRequest {
    TranslationRequest::final_(SegmentId::FIRST, text).with_language(Some(language))
}

#[test]
fn qwen_translates_english_to_vietnamese() {
    let model = require_model!();
    let mut engine = engine(&model);
    let output = engine
        .translate(&request(mox_core::Language::English, "Hello, how are you?"))
        .expect("translate");
    let vietnamese = output.vietnamese.trim();
    assert!(!vietnamese.is_empty(), "translation is not empty");
    assert_ne!(
        vietnamese, "Hello, how are you?",
        "the source text is never returned as a translation"
    );
    eprintln!("EN -> VI: {vietnamese}");
    engine.unload_model();
    assert!(engine.loaded_model().is_none());
}

#[test]
fn qwen_translates_japanese_to_vietnamese() {
    let model = require_model!();
    let mut engine = engine(&model);
    match engine.translate(&request(
        mox_core::Language::Japanese,
        "こんにちは、元気ですか？",
    )) {
        Ok(output) => {
            assert!(!output.vietnamese.trim().is_empty());
            assert!(!output.vietnamese.contains("こんにちは"));
            assert!(
                mox_translator::qwen::looks_vietnamese(&output.vietnamese),
                "a published translation is Vietnamese: {}",
                output.vietnamese
            );
            eprintln!("JA -> VI: {}", output.vietnamese.trim());
        }
        Err(error) => {
            // The small model can drift to Chinese; the engine must then
            // report an error rather than publish the wrong language.
            eprintln!("JA -> VI failed honestly: {error}");
            assert_eq!(
                error,
                mox_core::TranslationError::Inference(
                    "the model did not produce Vietnamese text".to_owned()
                )
            );
        }
    }
}

#[test]
fn qwen_translates_chinese_to_vietnamese() {
    let model = require_model!();
    let mut engine = engine(&model);
    match engine.translate(&request(
        mox_core::Language::Chinese,
        "你好，你最近怎么样？",
    )) {
        Ok(output) => {
            assert!(!output.vietnamese.trim().is_empty());
            assert!(!output.vietnamese.contains("你好"));
            assert!(
                mox_translator::qwen::looks_vietnamese(&output.vietnamese),
                "a published translation is Vietnamese: {}",
                output.vietnamese
            );
            eprintln!("ZH -> VI: {}", output.vietnamese.trim());
        }
        Err(error) => {
            eprintln!("ZH -> VI failed honestly: {error}");
            assert_eq!(
                error,
                mox_core::TranslationError::Inference(
                    "the model did not produce Vietnamese text".to_owned()
                )
            );
        }
    }
}

#[test]
fn final_translation_uses_previous_context() {
    let model = require_model!();
    let mut engine = engine(&model);
    let mut context = TranslationContext::default();
    context.push(
        "The meeting starts at nine.",
        "Cuộc họp bắt đầu lúc chín giờ.",
    );
    context.push("Bring the report.", "Mang theo báo cáo.");
    let request = TranslationRequest::final_(SegmentId::new(3), "It is on the table.")
        .with_language(Some(mox_core::Language::English))
        .with_context(context.snapshot());
    let output = engine.translate(&request).expect("translate");
    assert!(!output.vietnamese.trim().is_empty());
    assert_eq!(output.stage, mox_core::SubtitleStage::Final);
}

#[test]
fn cancelled_generation_stops_between_tokens() {
    let model = require_model!();
    let mut engine = engine(&model);
    let token = CancelToken::new();
    token.cancel();
    let error = engine
        .translate_cancellable(
            &request(
                mox_core::Language::English,
                "This sentence would otherwise take a while to translate.",
            ),
            &token,
        )
        .expect_err("cancelled before generation");
    assert_eq!(error, mox_core::TranslationError::Cancelled);
}

#[test]
fn measures_load_and_translation_latency() {
    let model = require_model!();

    let load_started = Instant::now();
    let mut engine = engine(&model);
    let load = load_started.elapsed();

    let mut instant_ms = Vec::new();
    let mut final_ms = Vec::new();
    let mut first_token_ms = Vec::new();
    for text in [
        "Okay, let's get started.",
        "Can you see the screen?",
        "This is the second part of the demo.",
        "And that's how it works.",
        "Thanks for watching.",
    ] {
        let instant = TranslationRequest::instant(SegmentId::new(1), text)
            .with_language(Some(mox_core::Language::English));
        let timed = engine
            .translate_cancellable(&instant, &CancelToken::new())
            .expect("instant");
        instant_ms.push(timed.timing.total);
        first_token_ms.push(timed.timing.first_token);

        let final_ = request(mox_core::Language::English, text);
        let timed = engine
            .translate_cancellable(&final_, &CancelToken::new())
            .expect("final");
        final_ms.push(timed.timing.total);
    }

    eprintln!("Qwen load: {:?}", load);
    let to_duration = |ms: Option<f64>| ms.map(|ms| Duration::from_secs_f64(ms / 1000.0));
    eprintln!(
        "first token p50/p95: {:?} / {:?}",
        to_duration(percentile_ms(&first_token_ms, 50.0)),
        to_duration(percentile_ms(&first_token_ms, 95.0))
    );
    eprintln!(
        "instant p50/p95: {} / {} ms",
        percentile_ms(&instant_ms, 50.0).unwrap_or_default().round(),
        percentile_ms(&instant_ms, 95.0).unwrap_or_default().round()
    );
    eprintln!(
        "final p50/p95: {} / {} ms",
        percentile_ms(&final_ms, 50.0).unwrap_or_default().round(),
        percentile_ms(&final_ms, 95.0).unwrap_or_default().round()
    );

    // Sanity bounds only: a loaded 1.5B model on CPU/Metal translates a short
    // sentence well within ten seconds; nothing here asserts quality.
    assert!(instant_ms.iter().all(|d| *d < Duration::from_secs(10)));
    assert!(final_ms.iter().all(|d| *d < Duration::from_secs(10)));
}

#[test]
fn missing_model_fails_honestly_without_a_gguf() {
    if qwen_model().is_some() {
        return;
    }
    let mut engine = QwenEngine::new();
    let error = engine
        .translate(&request(mox_core::Language::English, "hello"))
        .expect_err("no model");
    assert_eq!(error, mox_core::TranslationError::NoModelLoaded);
    assert_eq!(
        engine
            .load_model("/nonexistent/qwen.gguf")
            .expect_err("missing file"),
        mox_core::TranslationError::InvalidModel("/nonexistent/qwen.gguf".to_owned())
    );
}
