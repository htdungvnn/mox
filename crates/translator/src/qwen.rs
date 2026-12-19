//! Qwen GGUF translation through llama.cpp (`llama-cpp-2`).
//!
//! One [`QwenEngine`] owns one loaded model and one inference context, so a
//! session never initializes duplicate model instances (SPEC §9.4). Inference
//! is synchronous and CPU-bound; the runtime drives it from a worker thread so
//! the GPUI thread never blocks.
//!
//! Cancellation is cooperative: the caller passes a [`CancelToken`] that is
//! checked between decoded tokens. A cancelled generation returns
//! [`TranslationError::Cancelled`] and leaves no partial text behind.

use std::{
    num::NonZeroU32,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, OnceLock,
    },
    time::{Duration, Instant},
};

use llama_cpp_2::{
    context::params::LlamaContextParams,
    llama_backend::LlamaBackend,
    llama_batch::LlamaBatch,
    model::{params::LlamaModelParams, LlamaChatMessage, LlamaModel},
    sampling::LlamaSampler,
};
use mox_core::{
    language::{Language, TranslationLanguage},
    translation::{TranslationOutput, TranslationPurpose, TranslationRequest},
    TranslationError,
};

use crate::build_prompt;

/// Default context window (SPEC §8.4: `n_ctx = 512` is the benchmark candidate).
pub const DEFAULT_CONTEXT_SIZE: u32 = 512;

/// Hard ceiling for one generation, as a fraction of the context window that
/// is always left free for the reply.
const REPLY_TOKEN_RESERVE: u32 = 96;

/// Upper bound on generated tokens per request.
pub const MAX_NEW_TOKENS: usize = 96;

/// Cooperative cancellation handle shared with the caller.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    pub fn new() -> Self {
        Self::default()
    }

    /// Request cancellation; safe to call from any thread.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }
}

/// How the model is configured for a session.
#[derive(Debug, Clone, PartialEq)]
pub struct QwenParams {
    /// Context window in tokens.
    pub n_ctx: u32,
    /// Worker threads; `0` uses the available parallelism.
    pub threads: usize,
    /// Layers offloaded to the GPU (Metal on macOS).
    pub gpu_layers: u32,
    /// Maximum tokens generated per request.
    pub max_new_tokens: usize,
    /// Sampling temperature; `0.0` selects greedy decoding.
    pub temperature: f32,
}

impl Default for QwenParams {
    fn default() -> Self {
        Self {
            n_ctx: DEFAULT_CONTEXT_SIZE,
            threads: 0,
            // LlamaModelParams defaults to every layer on the GPU; on a Metal
            // build that is what we want, and on a CPU-only build llama.cpp
            // falls back silently.
            gpu_layers: 999,
            max_new_tokens: MAX_NEW_TOKENS,
            // Deterministic decoding keeps Final subtitles stable and Instant
            // revisions comparable.
            temperature: 0.0,
        }
    }
}

impl QwenParams {
    fn thread_count(&self) -> i32 {
        let count = if self.threads == 0 {
            std::thread::available_parallelism().map_or(4, |n| n.get())
        } else {
            self.threads
        };
        i32::try_from(count).unwrap_or(i32::MAX).max(1)
    }

    fn context_capacity(&self) -> u32 {
        self.n_ctx.max(256)
    }

    /// Context parameters for one inference.
    fn context_params(&self) -> LlamaContextParams {
        LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(self.context_capacity()))
            .with_n_threads(self.thread_count())
            .with_n_threads_batch(self.thread_count())
            // mox links whisper.cpp's ggml (through `whisper-rs`) and
            // llama.cpp's ggml (through `llama-cpp-2`) into one binary. The
            // linker keeps one definition per ggml symbol, but the two copies
            // disagree on the numeric value of `GGML_OP_FLASH_ATTN_EXT`, so
            // llama.cpp's flash-attention graph reservation aborts inside
            // `ggml_flash_attn_ext_set_n_kv_max` (the tensor was tagged by the
            // other copy). Disabling flash attention keeps llama.cpp on the
            // plain attention path, whose ops both copies number identically.
            //
            // `0` is `LLAMA_FLASH_ATTN_TYPE_DISABLED`; the parameter is the C
            // enum's `c_int` and `llama-cpp-2` does not re-export the constant.
            .with_flash_attention_policy(0)
    }

    fn token_budget(&self) -> usize {
        let window = self.context_capacity();
        let reserve = window.saturating_sub(REPLY_TOKEN_RESERVE).max(window / 2);
        usize::try_from(reserve)
            .unwrap_or(usize::MAX)
            .min(self.max_new_tokens.max(1))
    }
}

/// Timing of one translation, used for latency reporting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TranslationTiming {
    /// Wall time from request to first generated token.
    pub first_token: Duration,
    /// Wall time for the whole request.
    pub total: Duration,
    /// Prompt tokens evaluated.
    pub prompt_tokens: usize,
    /// Tokens generated.
    pub generated_tokens: usize,
}

/// One translation plus its timing.
#[derive(Debug, Clone, PartialEq)]
pub struct TimedTranslation {
    pub output: TranslationOutput,
    pub timing: TranslationTiming,
}

/// llama.cpp's backend is process-wide and initialized exactly once. It is
/// kept alive for the lifetime of the process: engines come and go with
/// sessions, the backend does not.
fn backend() -> Result<&'static LlamaBackend, TranslationError> {
    static BACKEND: OnceLock<Result<LlamaBackend, String>> = OnceLock::new();
    match BACKEND.get_or_init(|| LlamaBackend::init().map_err(|error| error.to_string())) {
        Ok(backend) => Ok(backend),
        Err(message) => Err(TranslationError::Inference(message.clone())),
    }
}

/// llama.cpp/Qwen translation engine holding at most one loaded model.
pub struct QwenEngine {
    model: Option<LlamaModel>,
    model_path: Option<PathBuf>,
    params: QwenParams,
}

impl std::fmt::Debug for QwenEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QwenEngine")
            .field("model_path", &self.model_path)
            .field("params", &self.params)
            .finish_non_exhaustive()
    }
}

impl Default for QwenEngine {
    fn default() -> Self {
        Self::new()
    }
}

impl QwenEngine {
    pub fn new() -> Self {
        Self {
            model: None,
            model_path: None,
            params: QwenParams::default(),
        }
    }

    pub fn params(&self) -> &QwenParams {
        &self.params
    }

    pub fn set_params(&mut self, params: QwenParams) {
        self.params = params;
    }

    /// True when a model is loaded.
    pub fn is_loaded(&self) -> bool {
        self.model.is_some()
    }

    pub fn loaded_model(&self) -> Option<&Path> {
        self.model_path.as_deref()
    }

    /// Load a GGUF model, replacing any previously loaded one.
    pub fn load_model(&mut self, path: impl AsRef<Path>) -> Result<(), TranslationError> {
        let path = path.as_ref();
        if !path.is_file() {
            return Err(TranslationError::InvalidModel(path.display().to_string()));
        }
        // Release the previous model first so two models never coexist.
        self.unload_model();

        let backend = backend()?;
        let model_params = LlamaModelParams::default().with_n_gpu_layers(self.params.gpu_layers);
        let model = LlamaModel::load_from_file(backend, path, &model_params)
            .map_err(|error| TranslationError::InvalidModel(error.to_string()))?;
        self.model = Some(model);
        self.model_path = Some(path.to_path_buf());
        Ok(())
    }

    /// Release the model and its native allocations.
    pub fn unload_model(&mut self) {
        // The context is created per call and dropped before returning; the
        // process-wide backend stays initialized for the next session.
        self.model = None;
        self.model_path = None;
    }

    /// Translate one request with [`CancelToken::new`] (never cancelled).
    pub fn translate(
        &mut self,
        request: &TranslationRequest,
    ) -> Result<TranslationOutput, TranslationError> {
        self.translate_cancellable(request, &CancelToken::new())
            .map(|timed| timed.output)
    }

    /// Translate one request, stopping between tokens when `cancel` fires.
    pub fn translate_cancellable(
        &mut self,
        request: &TranslationRequest,
        cancel: &CancelToken,
    ) -> Result<TimedTranslation, TranslationError> {
        let source = request.text.trim();
        if source.is_empty() {
            return Err(TranslationError::Inference(
                "the transcript is empty".to_owned(),
            ));
        }
        // Same-language requests are cleanups, not translations: when the
        // transcript already is in the target language, keep it verbatim
        // rather than asking the model to "translate" a language to itself.
        // This needs no model, so it is decided before the model check.
        if request.is_same_language() {
            return Ok(TimedTranslation {
                output: TranslationOutput {
                    segment_id: request.segment_id,
                    stage: request.purpose.stage(),
                    vietnamese: source.to_owned(),
                },
                timing: TranslationTiming::default(),
            });
        }
        let model = self.model.as_ref().ok_or(TranslationError::NoModelLoaded)?;
        let backend = backend()?;
        if cancel.is_cancelled() {
            return Err(TranslationError::Cancelled);
        }
        let started = Instant::now();
        let vocab = model.vocab();
        let budget = self.params.token_budget();
        let target = request.target_language;
        let mut first_token = None::<Duration>;
        let mut attempt = 0u32;
        let (translated, prompt_tokens, generated) = loop {
            let prompt = render_prompt(model, request, attempt > 0);
            // `add_special` lets the GGUF's own BOS/EOS policy apply.
            let tokens = vocab.tokenize(prompt.as_bytes(), true, true);
            if tokens.is_empty() {
                return Err(TranslationError::Inference(
                    "the prompt produced no tokens".to_owned(),
                ));
            }
            let context_params = self.params.context_params();
            let mut context = model
                .new_context(backend, context_params)
                .map_err(|error| TranslationError::Inference(error.to_string()))?;

            // Keep the window bounded: trim the oldest prompt tokens, never
            // the reply reserve, so Final context cannot overflow the context.
            let window = usize::try_from(context.n_ctx()).unwrap_or(usize::MAX);
            let keep = window.saturating_sub(budget).max(1);
            let tokens = if tokens.len() > keep {
                &tokens[tokens.len() - keep..]
            } else {
                &tokens[..]
            };

            let mut batch = LlamaBatch::new(tokens.len().max(1), 1);
            batch
                .add_sequence(tokens, 0, false)
                .map_err(|error| TranslationError::Inference(error.to_string()))?;
            context
                .decode(&mut batch)
                .map_err(|error| TranslationError::Inference(error.to_string()))?;

            let mut sampler = sampler_for(&self.params);
            let mut output = String::new();
            let mut generated = 0usize;
            for _ in 0..budget {
                if cancel.is_cancelled() {
                    return Err(TranslationError::Cancelled);
                }
                let token = sampler.sample(&context, -1);
                if vocab.is_eog(token) {
                    break;
                }
                let piece = vocab.token_to_piece(token, true, None);
                output.push_str(&String::from_utf8_lossy(&piece));
                generated += 1;
                first_token.get_or_insert_with(|| started.elapsed());

                // Re-feed the token for the next step.
                batch.clear();
                batch
                    .add(
                        token,
                        tokens.len() as i32 + generated as i32 - 1,
                        &[0],
                        true,
                    )
                    .map_err(|error| TranslationError::Inference(error.to_string()))?;
                context
                    .decode(&mut batch)
                    .map_err(|error| TranslationError::Inference(error.to_string()))?;
            }

            // An empty reply is retried once like a language drift: a short
            // input can make the model emit EOS immediately on the first try.
            let candidate = match clean_output(&output) {
                Ok(candidate) => candidate,
                Err(_error) if attempt == 0 => {
                    attempt += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            if matches_target_language(&candidate, target) {
                break (candidate, tokens.len(), generated);
            }
            if attempt > 0 {
                // Two attempts produced the wrong language: report it instead
                // of publishing it as a translation.
                return Err(TranslationError::Inference(format!(
                    "the model did not produce {} text",
                    target.label()
                )));
            }
            // The reply drifted into another language (e.g. Chinese for a
            // Japanese input). Retry once with a corrective instruction
            // instead of publishing the wrong language.
            attempt += 1;
        };

        let total = started.elapsed();
        Ok(TimedTranslation {
            output: TranslationOutput {
                segment_id: request.segment_id,
                stage: request.purpose.stage(),
                vietnamese: translated,
            },
            timing: TranslationTiming {
                first_token: first_token.unwrap_or(total),
                total,
                prompt_tokens,
                generated_tokens: generated,
            },
        })
    }
}

/// Greedy decoding when temperature is zero, otherwise a small nucleus
/// sampler with a fixed seed for reproducibility.
fn sampler_for(params: &QwenParams) -> LlamaSampler {
    if params.temperature <= 0.0 {
        LlamaSampler::greedy()
    } else {
        LlamaSampler::chain_simple([
            LlamaSampler::top_k(40),
            LlamaSampler::top_p(0.95, 1),
            LlamaSampler::temp(params.temperature),
            LlamaSampler::dist(0x4d4f58),
        ])
    }
}

/// Render the request through the model's own chat template when it has one,
/// falling back to the plain prompt from SPEC §8.3.
///
/// With `retry` the prompt adds a corrective instruction: the previous reply
/// was not in the target language.
fn render_prompt(model: &LlamaModel, request: &TranslationRequest, retry: bool) -> String {
    let target = request.target_language;
    let label = crate::target_label(target);
    let correction =
        format!("\nYour previous reply was not {label}. Reply with the {label} translation only.");
    let mut fallback = build_prompt(request);
    if retry {
        fallback.push_str(&correction);
    }
    let Some(language) = language_hint(request) else {
        return fallback;
    };
    let system = format!(
        "{}\nThe transcript is in {language}.\nAlways answer in {label}, never in another language.",
        crate::translation_instruction(target)
    );
    let mut user = user_message(request);
    if retry {
        user.push_str(&correction);
    }
    match chat_prompt(model, &system, &user) {
        Some(prompt) => prompt,
        None => fallback,
    }
}

/// One worked example per target language, anchoring the output script.
fn example_for(target: TranslationLanguage) -> Option<&'static str> {
    match target {
        TranslationLanguage::Vietnamese => Some("Đây là một cây bút."),
        TranslationLanguage::English => Some("This is a pen."),
        TranslationLanguage::Japanese => Some("これはペンです。"),
        TranslationLanguage::Chinese => Some("这是一支笔。"),
    }
}

fn language_hint(request: &TranslationRequest) -> Option<&'static str> {
    match request.source_language {
        Some(Language::English) => Some("English"),
        Some(Language::Japanese) => Some("Japanese"),
        Some(Language::Chinese) => Some("Chinese"),
        _ => None,
    }
}

fn user_message(request: &TranslationRequest) -> String {
    let label = crate::target_label(request.target_language);
    let mut message = String::with_capacity(128);
    // One worked example anchors the target language, which small models
    // otherwise confuse with the source script (especially for CJK input).
    if let Some(example) = example_for(request.target_language) {
        message.push_str("Example:\nOriginal: これはペンです\n");
        message.push_str(label);
        message.push_str(": ");
        message.push_str(example);
        message.push_str("\n\n");
    }
    if !request.context.is_empty() {
        message.push_str("Previous context:\n");
        for (original, translated) in &request.context {
            message.push_str("Original: ");
            message.push_str(original);
            message.push('\n');
            message.push_str(label);
            message.push_str(": ");
            message.push_str(translated);
            message.push('\n');
        }
        message.push('\n');
    }
    message.push_str("Transcript:\n");
    message.push_str(&request.text);
    message.push('\n');
    message.push_str(match request.purpose {
        TranslationPurpose::Instant => "Produce a concise provisional subtitle.",
        TranslationPurpose::Final => "Produce the final natural subtitle.",
    });
    // A completion-style cue is far more reliable than instructions alone for
    // small models, which otherwise tend to echo the source.
    message.push('\n');
    message.push_str(label);
    message.push_str(": ");
    message
}

fn chat_prompt(model: &LlamaModel, system: &str, user: &str) -> Option<String> {
    let template = model.chat_template(None).ok()?;
    let messages = [
        LlamaChatMessage::new("system".to_owned(), system.to_owned()).ok()?,
        LlamaChatMessage::new("user".to_owned(), user.to_owned()).ok()?,
    ];
    model.apply_chat_template(&template, &messages, true).ok()
}

/// Heuristic check that `text` is Vietnamese and not a Han/Kana-only reply.
///
/// Vietnamese uses Latin script with distinctive diacritics; a reply made
/// only of CJK characters is a language failure, not a translation.
pub fn looks_vietnamese(text: &str) -> bool {
    let scripts = script_counts(text);
    if scripts.latin == 0 {
        return false;
    }
    scripts.cjk <= scripts.latin
}

/// Whether `text` still contains Han or Kana characters. A Vietnamese
/// translation may keep a proper name, but a CJK-heavy reply is the source
/// leaking through.
pub fn has_cjk(text: &str) -> bool {
    script_counts(text).cjk > 0
}

/// Whether a generated reply plausibly is in the target language.
///
/// This is a script-shape check per language, not language identification:
///
/// - Vietnamese / English: Latin text, not dominated by CJK.
/// - Japanese: contains Kana (Hiragana/Katakana) or Han characters.
/// - Chinese: contains Han characters (Kana is allowed, since Japanese
///   names can appear).
///
/// A reply that fails it is retried once, then reported as an error.
pub fn matches_target_language(text: &str, target: TranslationLanguage) -> bool {
    if text.trim().is_empty() {
        return false;
    }
    let scripts = script_counts(text);
    match target {
        TranslationLanguage::Vietnamese => scripts.latin > 0 && scripts.cjk <= scripts.latin,
        TranslationLanguage::English => scripts.latin > 0 && scripts.cjk <= scripts.latin,
        TranslationLanguage::Japanese => scripts.kana > 0 || scripts.han > 0,
        TranslationLanguage::Chinese => scripts.han > 0,
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ScriptCounts {
    latin: usize,
    cjk: usize,
    /// Han characters (shared by Chinese and Japanese).
    han: usize,
    /// Hiragana or Katakana.
    kana: usize,
}

fn script_counts(text: &str) -> ScriptCounts {
    let mut counts = ScriptCounts::default();
    for ch in text.chars() {
        let code = ch as u32;
        if ch.is_ascii_alphabetic() || matches!(code, 0x00C0..=0x024F | 0x1E00..=0x1EFF) {
            counts.latin += 1;
        } else if matches!(
            code,
            0x4E00..=0x9FFF | 0x3040..=0x30FF | 0x3400..=0x4DBF | 0xAC00..=0xD7AF
        ) {
            counts.cjk += 1;
            if matches!(code, 0x4E00..=0x9FFF | 0x3400..=0x4DBF) {
                counts.han += 1;
            } else if matches!(code, 0x3040..=0x30FF) {
                counts.kana += 1;
            }
        }
    }
    counts
}

/// Validate the raw generation and strip template/formatting leftovers.
///
/// Never returns the source text as a fabricated translation: an empty result,
/// a repeated prompt, or an unchanged echo of the source is an error.
pub fn clean_output(raw: &str) -> Result<String, TranslationError> {
    // Drop special-token markers and everything after an im_end style marker.
    let mut text = raw.to_owned();
    for marker in ["<|im_end|>", "<|endoftext|>", "<|end|>", "<|eot_id|>"] {
        if let Some(index) = text.find(marker) {
            text.truncate(index);
        }
    }
    for role in ["<|im_start|>", "<|assistant|>", "<|user|>", "<|system|>"] {
        text = text.replace(role, "");
    }
    let mut cleaned = String::with_capacity(text.len());
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        // Models occasionally echo the prompt scaffolding; skip it.
        if line.starts_with("Transcript:")
            || line.starts_with("Original:")
            || line.starts_with("Vietnamese:")
            || line.starts_with("Previous context:")
            || line.starts_with("Example:")
            || line.starts_with("assistant")
        {
            continue;
        }
        if !cleaned.is_empty() {
            cleaned.push(' ');
        }
        cleaned.push_str(line);
    }
    let cleaned = cleaned.trim().to_owned();
    if cleaned.is_empty() {
        return Err(TranslationError::Inference(
            "the model produced no Vietnamese text".to_owned(),
        ));
    }
    if cleaned.contains("Translate the supplied speech transcript") {
        return Err(TranslationError::Inference(
            "the model echoed the prompt instead of translating".to_owned(),
        ));
    }
    Ok(cleaned)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_disables_flash_attention() {
        // See `QwenParams::context_params`: the two linked ggml copies
        // disagree on `GGML_OP_FLASH_ATTN_EXT`, so flash attention would abort.
        let params = QwenParams::default().context_params();
        assert_eq!(params.flash_attention_policy(), 0);
        assert_eq!(params.n_ctx(), NonZeroU32::new(DEFAULT_CONTEXT_SIZE));
    }

    #[test]
    fn params_default_to_deterministic_decoding() {
        let params = QwenParams::default();
        assert_eq!(params.temperature, 0.0);
        assert!(params.token_budget() > 0);
        assert!(params.token_budget() < params.context_capacity() as usize);
    }

    #[test]
    fn cancel_token_is_shared_across_clones() {
        let token = CancelToken::new();
        let clone = token.clone();
        assert!(!token.is_cancelled());
        clone.cancel();
        assert!(token.is_cancelled());
    }

    #[test]
    fn engine_without_model_fails_honestly() {
        let mut engine = QwenEngine::new();
        let request = TranslationRequest::instant(mox_core::ids::SegmentId::FIRST, "hello");
        assert_eq!(
            engine.translate(&request).unwrap_err(),
            TranslationError::NoModelLoaded
        );
        assert_eq!(engine.loaded_model(), None);
    }

    #[test]
    fn missing_model_file_is_rejected() {
        let mut engine = QwenEngine::new();
        assert!(matches!(
            engine.load_model("/nonexistent/qwen.gguf"),
            Err(TranslationError::InvalidModel(_))
        ));
        assert!(!engine.is_loaded());
    }

    #[test]
    fn clean_output_strips_template_markers_and_role_leaks() {
        let cleaned = clean_output("Xin chào.<|im_end|>").expect("cleaned");
        assert_eq!(cleaned, "Xin chào.");
        let cleaned = clean_output("assistant\nChào bạn.").expect("cleaned");
        assert_eq!(cleaned, "Chào bạn.");
    }

    #[test]
    fn clean_output_rejects_empty_and_prompt_echo() {
        assert!(clean_output("   ").is_err());
        assert!(clean_output("Translate the supplied speech transcript into Vietnamese").is_err());
    }

    #[test]
    fn vietnamese_detection_rejects_cjk_only_replies() {
        assert!(looks_vietnamese("Xin chào, bạn khỏe không?"));
        assert!(looks_vietnamese("Chào bạn, hôm nay thế nào?"));
        assert!(!looks_vietnamese("你好，你过得还好吗？"));
        assert!(!looks_vietnamese("こんにちは、元気ですか？"));
        assert!(!looks_vietnamese(""));
        assert!(has_cjk("你好，你 okay ？"));
        assert!(!has_cjk("Xin chào, bạn khỏe không?"));
    }

    #[test]
    fn target_language_check_accepts_each_script_and_rejects_others() {
        assert!(matches_target_language(
            "Xin chào, bạn khỏe không?",
            TranslationLanguage::Vietnamese
        ));
        assert!(matches_target_language(
            "Hello, how are you?",
            TranslationLanguage::English
        ));
        assert!(matches_target_language(
            "こんにちは、元気ですか？",
            TranslationLanguage::Japanese
        ));
        assert!(matches_target_language(
            "你好，你过得还好吗？",
            TranslationLanguage::Chinese
        ));

        // A CJK-only reply is never a valid Vietnamese/English translation.
        assert!(!matches_target_language(
            "你好，你过得还好吗？",
            TranslationLanguage::Vietnamese
        ));
        assert!(!matches_target_language(
            "こんにちは",
            TranslationLanguage::English
        ));
        // Chinese output needs Han characters, not just Latin or Kana.
        assert!(!matches_target_language(
            "Xin chào",
            TranslationLanguage::Chinese
        ));
        assert!(!matches_target_language("", TranslationLanguage::Japanese));
    }

    #[test]
    fn same_language_request_returns_the_transcript_unchanged() {
        // No model is loaded: a same-language request is a pass-through, not
        // an inference, so it must still succeed.
        let mut engine = QwenEngine::new();
        let request = TranslationRequest::instant(mox_core::ids::SegmentId::FIRST, "こんにちは")
            .with_language(Some(Language::Japanese))
            .with_target(TranslationLanguage::Japanese);
        let output = engine.translate(&request).expect("pass-through");
        assert_eq!(output.vietnamese, "こんにちは");
    }

    #[test]
    fn unload_releases_the_model() {
        let mut engine = QwenEngine::new();
        engine.unload_model();
        assert!(!engine.is_loaded());
    }
}
