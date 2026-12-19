//! Translation request/response types and the dual-layer context policy.

use std::{collections::VecDeque, time::Duration};

use crate::{
    ids::SegmentId,
    language::{Language, TranslationLanguage},
    subtitle::SubtitleStage,
};

/// Why a translation is requested.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TranslationPurpose {
    /// Fast provisional translation of a stable partial transcript.
    Instant,
    /// Context-aware translation of a finalized transcript.
    Final,
}

impl TranslationPurpose {
    pub fn stage(self) -> SubtitleStage {
        match self {
            TranslationPurpose::Instant => SubtitleStage::Instant,
            TranslationPurpose::Final => SubtitleStage::Final,
        }
    }
}

/// One translation job handed to a [`TranslatorEngine`](crate::TranslatorEngine).
#[derive(Debug, Clone, PartialEq)]
pub struct TranslationRequest {
    pub segment_id: SegmentId,
    pub purpose: TranslationPurpose,
    pub source_language: Option<Language>,
    /// Language the translation must be written in.
    pub target_language: TranslationLanguage,
    pub text: String,
    pub start: Duration,
    pub end: Duration,
    /// Previously finalized (original, translation) pairs, oldest first.
    pub context: Vec<(String, String)>,
}

impl TranslationRequest {
    pub fn instant(segment_id: SegmentId, text: impl Into<String>) -> Self {
        Self {
            segment_id,
            purpose: TranslationPurpose::Instant,
            source_language: None,
            target_language: TranslationLanguage::default(),
            text: text.into(),
            start: Duration::ZERO,
            end: Duration::ZERO,
            context: Vec::new(),
        }
    }

    pub fn final_(segment_id: SegmentId, text: impl Into<String>) -> Self {
        Self {
            purpose: TranslationPurpose::Final,
            ..Self::instant(segment_id, text)
        }
    }

    pub fn with_context(mut self, context: Vec<(String, String)>) -> Self {
        self.context = context;
        self
    }

    pub fn with_timing(mut self, start: Duration, end: Duration) -> Self {
        self.start = start;
        self.end = end;
        self
    }

    pub fn with_language(mut self, language: Option<Language>) -> Self {
        self.source_language = language;
        self
    }

    pub fn with_target(mut self, target: TranslationLanguage) -> Self {
        self.target_language = target;
        self
    }

    /// True when the requested output language equals the spoken source
    /// language, so the "translation" is really a transcription cleanup.
    pub fn is_same_language(&self) -> bool {
        self.source_language.as_ref() == Some(&self.target_language.language())
    }
}

/// Successful translation output.
#[derive(Debug, Clone, PartialEq)]
pub struct TranslationOutput {
    pub segment_id: SegmentId,
    pub stage: SubtitleStage,
    /// Translated text in the request's target language. The field name is
    /// kept for wire compatibility with the extension (`vietnamese`).
    pub vietnamese: String,
}

/// Sliding window of finalized segments supplied as context.
///
/// The default policy keeps the previous two finalized segments (SPEC §8.4).
#[derive(Debug, Clone)]
pub struct TranslationContext {
    capacity: usize,
    entries: VecDeque<(String, String)>,
}

impl TranslationContext {
    /// Default number of previous finalized segments included as context.
    pub const DEFAULT_CAPACITY: usize = 2;

    pub fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::with_capacity(capacity),
        }
    }

    pub fn push(&mut self, original: impl Into<String>, vietnamese: impl Into<String>) {
        if self.capacity == 0 {
            return;
        }
        if self.entries.len() == self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back((original.into(), vietnamese.into()));
    }

    /// Oldest-first snapshot, ready to attach to a request.
    pub fn snapshot(&self) -> Vec<(String, String)> {
        self.entries.iter().cloned().collect()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl Default for TranslationContext {
    fn default() -> Self {
        Self::new(Self::DEFAULT_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn context_keeps_only_most_recent_entries() {
        let mut context = TranslationContext::default();
        context.push("a", "1");
        context.push("b", "2");
        context.push("c", "3");
        assert_eq!(context.len(), 2);
        assert_eq!(
            context.snapshot(),
            vec![
                ("b".to_owned(), "2".to_owned()),
                ("c".to_owned(), "3".to_owned())
            ]
        );
    }

    #[test]
    fn zero_capacity_context_stays_empty() {
        let mut context = TranslationContext::new(0);
        context.push("a", "1");
        assert!(context.is_empty());
    }

    #[test]
    fn purpose_maps_to_stage() {
        assert_eq!(TranslationPurpose::Instant.stage(), SubtitleStage::Instant);
        assert_eq!(TranslationPurpose::Final.stage(), SubtitleStage::Final);
    }

    #[test]
    fn final_request_builder_sets_purpose() {
        let request = TranslationRequest::final_(SegmentId::FIRST, "hi")
            .with_context(vec![("x".into(), "y".into())]);
        assert_eq!(request.purpose, TranslationPurpose::Final);
        assert_eq!(request.context.len(), 1);
    }

    #[test]
    fn target_language_defaults_to_vietnamese_and_is_settable() {
        let request = TranslationRequest::instant(SegmentId::FIRST, "hi");
        assert_eq!(
            request.target_language,
            TranslationLanguage::Vietnamese
        );
        let request = request.with_target(TranslationLanguage::Japanese);
        assert_eq!(request.target_language, TranslationLanguage::Japanese);
    }

    #[test]
    fn same_language_is_detected_from_the_source_hint() {
        let request = TranslationRequest::instant(SegmentId::FIRST, "hi")
            .with_language(Some(Language::Japanese))
            .with_target(TranslationLanguage::Japanese);
        assert!(request.is_same_language());
        let request = request.with_target(TranslationLanguage::Vietnamese);
        assert!(!request.is_same_language());
        // Without a source hint nothing can be claimed to be the same.
        let request = TranslationRequest::instant(SegmentId::FIRST, "hi");
        assert!(!request.is_same_language());
    }
}
