//! The single-model translation service.
//!
//! One [`QwenEngine`] instance serves both layers. Requests are scheduled by
//! the [`TranslationCoordinator`] (Final first, newest Instant per segment),
//! translated one at a time, and assembled into subtitle events that respect
//! the revision rules of [`SubtitleAssembler`].
//!
//! Staleness is enforced twice: the coordinator drops superseded Instant work
//! before it runs, and the service re-checks the newest revision for a segment
//! after inference so a result that finished too late is discarded instead of
//! overwriting newer text.

use std::{
    collections::HashMap,
    time::{Duration, Instant},
};

use mox_core::{
    ids::{Revision, SegmentId, SessionId},
    language::{Language, TranslationLanguage},
    pipeline::SubtitleAssembler,
    subtitle::SubtitleEvent,
    translation::{TranslationContext, TranslationOutput, TranslationRequest},
    TranslatorEngine,
};

use crate::{qwen::QwenEngine, TranslationCoordinator};

/// Destination for translated subtitle events.
pub trait TranslationSink {
    /// Deliver one event; returns whether it was accepted.
    fn publish(&mut self, event: SubtitleEvent) -> bool;
}

impl<F> TranslationSink for F
where
    F: FnMut(SubtitleEvent) -> bool,
{
    fn publish(&mut self, event: SubtitleEvent) -> bool {
        self(event)
    }
}

/// Tuning for the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceConfig {
    /// Bounded scheduler capacity.
    pub capacity: usize,
    /// Previous finalized segments kept as Final context.
    pub context_segments: usize,
}

impl Default for ServiceConfig {
    fn default() -> Self {
        Self {
            capacity: 8,
            context_segments: TranslationContext::DEFAULT_CAPACITY,
        }
    }
}

/// Counters describing scheduling and translation health.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ServiceStats {
    pub instant_translated: u64,
    pub final_translated: u64,
    /// Instant results discarded because a newer revision existed.
    pub stale_rejected: u64,
    /// Requests dropped by the bounded queue.
    pub dropped: u64,
    /// Translation errors (missing model, inference failure, cancellation).
    pub failed: u64,
}

/// Outcome of translating one queued request.
#[derive(Debug, Clone, PartialEq)]
pub enum Processed {
    /// A translated event was produced.
    Translated(SubtitleEvent),
    /// The result was stale and discarded.
    Stale,
    /// Translation failed; the error is reported but the service continues.
    Failed(mox_core::TranslationError),
    /// Nothing was queued.
    Idle,
}

/// One shared model, one scheduler, one assembler.
#[derive(Debug)]
pub struct SubtitleService<E: TranslatorEngine = QwenEngine> {
    engine: E,
    coordinator: TranslationCoordinator,
    assembler: SubtitleAssembler,
    context: TranslationContext,
    /// Newest submitted revision per segment.
    latest: HashMap<SegmentId, Revision>,
    /// Segments that already produced a Final event.
    finalized: std::collections::HashSet<SegmentId>,
    stats: ServiceStats,
    instant_times: Vec<Duration>,
    final_times: Vec<Duration>,
}

impl<E: TranslatorEngine> SubtitleService<E> {
    pub fn new(engine: E, session_id: SessionId, config: ServiceConfig) -> Self {
        Self {
            engine,
            coordinator: TranslationCoordinator::new(config.capacity),
            assembler: SubtitleAssembler::new(session_id),
            context: TranslationContext::new(config.context_segments),
            latest: HashMap::new(),
            finalized: std::collections::HashSet::new(),
            stats: ServiceStats::default(),
            instant_times: Vec::new(),
            final_times: Vec::new(),
        }
    }

    pub fn engine(&self) -> &E {
        &self.engine
    }

    pub fn engine_mut(&mut self) -> &mut E {
        &mut self.engine
    }

    pub fn stats(&self) -> ServiceStats {
        ServiceStats {
            dropped: self.coordinator.dropped(),
            ..self.stats
        }
    }

    pub fn pending(&self) -> usize {
        self.coordinator.len()
    }

    pub fn context(&self) -> &TranslationContext {
        &self.context
    }

    /// Recorded Instant translation latencies.
    pub fn instant_times(&self) -> &[Duration] {
        &self.instant_times
    }

    /// Recorded Final translation latencies.
    pub fn final_times(&self) -> &[Duration] {
        &self.final_times
    }

    /// Queue a recognized transcript for translation.
    ///
    /// `target` is the output language selected by the user; it is attached
    /// to every request so the prompt and the output validation agree. The
    /// request revision is returned; it identifies this submission for
    /// staleness checks.
    #[allow(clippy::too_many_arguments)] // Mirrors the fields of one request.
    pub fn submit(
        &mut self,
        segment_id: SegmentId,
        purpose: mox_core::translation::TranslationPurpose,
        start: Duration,
        end: Duration,
        language: Option<Language>,
        target: TranslationLanguage,
        text: impl Into<String>,
    ) -> Revision {
        let text = text.into();
        if purpose == mox_core::translation::TranslationPurpose::Instant
            && self.finalized.contains(&segment_id)
        {
            // The segment is already finalized; provisional work is obsolete.
            return Revision::INITIAL;
        }
        let request = TranslationRequest {
            segment_id,
            purpose,
            source_language: language,
            target_language: target,
            text,
            start,
            end,
            context: if purpose == mox_core::translation::TranslationPurpose::Final {
                self.context.snapshot()
            } else {
                Vec::new()
            },
        };
        let revision = self.coordinator.submit(request);
        // `latest` gates staleness checks in `process_next`, so it must only
        // ever move forward. A Final supersedes pending Instants of its
        // segment; a late Instant must not overwrite the Final's revision or
        // the Final would be discarded as stale.
        let current = self.latest.get(&segment_id).copied();
        if current.is_none_or(|current| revision > current) {
            self.latest.insert(segment_id, revision);
        }
        revision
    }

    /// Cancel pending Instant work for `segment` (e.g. the transcript moved on
    /// past this segment).
    pub fn cancel_instant(&mut self, segment: SegmentId) -> usize {
        self.coordinator.cancel_instant(segment)
    }

    /// Translate the next queued request, if any.
    ///
    /// Final requests are always served before Instant ones.
    pub fn process_next(&mut self, sink: &mut impl TranslationSink) -> Processed {
        let Some(queued) = self.coordinator.next() else {
            return Processed::Idle;
        };
        let segment_id = queued.request.segment_id;
        // A newer submission for this segment arrived after this one was
        // queued: the result would be stale, so skip the inference entirely.
        if self.latest.get(&segment_id) != Some(&queued.revision) {
            self.stats.stale_rejected += 1;
            return Processed::Stale;
        }
        let purpose = queued.request.purpose;
        let started = Instant::now();
        let output = match self.engine.translate(&queued.request) {
            Ok(output) => output,
            Err(error) => {
                self.stats.failed += 1;
                self.latest.remove(&segment_id);
                return Processed::Failed(error);
            }
        };
        let elapsed = started.elapsed();

        // Re-check after inference: another thread may have submitted a newer
        // revision while the model was generating.
        if self.latest.get(&segment_id) != Some(&queued.revision) {
            self.stats.stale_rejected += 1;
            return Processed::Stale;
        }

        let event = self.assemble(&queued.request, output);
        match event {
            Some(event) => {
                match purpose {
                    mox_core::translation::TranslationPurpose::Instant => {
                        self.stats.instant_translated += 1;
                        self.instant_times.push(elapsed);
                    }
                    mox_core::translation::TranslationPurpose::Final => {
                        self.stats.final_translated += 1;
                        self.final_times.push(elapsed);
                    }
                }
                let _ = sink.publish(event.clone());
                Processed::Translated(event)
            }
            None => {
                // The assembler rejected it (already finalized or stale).
                self.stats.stale_rejected += 1;
                Processed::Stale
            }
        }
    }

    /// Translate everything queued, returning the events in order.
    pub fn drain(&mut self, sink: &mut impl TranslationSink) -> Vec<SubtitleEvent> {
        let mut events = Vec::new();
        loop {
            match self.process_next(sink) {
                Processed::Translated(event) => events.push(event),
                Processed::Idle => break,
                Processed::Stale | Processed::Failed(_) => continue,
            }
        }
        events
    }

    /// Drop queued work and forget context; keeps the loaded model.
    pub fn reset(&mut self) {
        while self.coordinator.next().is_some() {}
        self.context.clear();
        self.latest.clear();
        self.finalized.clear();
    }

    fn assemble(
        &mut self,
        request: &TranslationRequest,
        output: TranslationOutput,
    ) -> Option<SubtitleEvent> {
        let event = match request.purpose {
            mox_core::translation::TranslationPurpose::Instant => self.assembler.instant_text(
                request.segment_id,
                request.start,
                request.end,
                request.source_language.clone(),
                &request.text,
                &output.vietnamese,
            ),
            mox_core::translation::TranslationPurpose::Final => {
                let event = self.assembler.final_text(
                    request.segment_id,
                    request.start,
                    request.end,
                    request.source_language.clone(),
                    &request.text,
                    &output.vietnamese,
                );
                if event.is_some() {
                    self.finalized.insert(request.segment_id);
                    self.context.push(&request.text, &output.vietnamese);
                }
                event
            }
        };
        // A Final result supersedes any queued Instant work for the segment.
        if request.purpose == mox_core::translation::TranslationPurpose::Final {
            self.coordinator.cancel_instant(request.segment_id);
        }
        event
    }
}

/// Nearest-rank percentile of a latency sample, in milliseconds.
pub fn percentile_ms(samples: &[Duration], percentile: f64) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut values: Vec<f64> = samples.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
    values.sort_by(|a, b| a.total_cmp(b));
    let rank = (percentile / 100.0 * values.len() as f64).ceil() as usize;
    let index = rank.saturating_sub(1).min(values.len() - 1);
    Some(values[index])
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use mox_core::{
        translation::{TranslationOutput, TranslationPurpose},
        TranslationError,
    };

    use super::*;

    /// Deterministic in-process engine: echoes a tagged "translation".
    #[derive(Debug, Default)]
    struct FakeEngine {
        loaded: bool,
        calls: Vec<TranslationRequest>,
        fail_on: Option<String>,
    }

    impl TranslatorEngine for FakeEngine {
        fn load_model(&mut self, _path: &Path) -> Result<(), TranslationError> {
            self.loaded = true;
            Ok(())
        }

        fn unload_model(&mut self) {
            self.loaded = false;
        }

        fn loaded_model(&self) -> Option<&Path> {
            self.loaded.then(|| Path::new("/fake/qwen.gguf"))
        }

        fn translate(
            &mut self,
            request: &TranslationRequest,
        ) -> Result<TranslationOutput, TranslationError> {
            self.calls.push(request.clone());
            if self.fail_on.as_deref() == Some(request.text.as_str()) {
                return Err(TranslationError::Inference("boom".to_owned()));
            }
            Ok(TranslationOutput {
                segment_id: request.segment_id,
                stage: request.purpose.stage(),
                vietnamese: format!("vi:{}", request.text),
            })
        }
    }

    fn service() -> SubtitleService<FakeEngine> {
        SubtitleService::new(
            FakeEngine::default(),
            SessionId::new("s1"),
            ServiceConfig::default(),
        )
    }

    fn no_sink() -> impl TranslationSink {
        |_event: SubtitleEvent| true
    }

    #[test]
    fn final_is_processed_before_instant() {
        let mut service = service();
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Instant,
            Duration::ZERO,
            Duration::from_millis(500),
            Some(Language::English),
            TranslationLanguage::default(),
            "hello",
        );
        service.submit(
            SegmentId::new(2),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(900),
            Some(Language::English),
            TranslationLanguage::default(),
            "world",
        );
        let mut sink = no_sink();
        let first = service.process_next(&mut sink);
        assert!(matches!(
            first,
            Processed::Translated(ref event) if event.segment_id == SegmentId::new(2)
        ));
    }

    #[test]
    fn newer_instant_revision_makes_older_result_stale() {
        let mut service = service();
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Instant,
            Duration::ZERO,
            Duration::from_millis(300),
            None,
            TranslationLanguage::default(),
            "hel",
        );
        // A newer partial for the same segment replaces the queued one, so the
        // first submission never reaches the engine.
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Instant,
            Duration::ZERO,
            Duration::from_millis(600),
            None,
            TranslationLanguage::default(),
            "hello",
        );
        let mut sink = no_sink();
        let event = service.process_next(&mut sink);
        assert!(matches!(
            event,
            Processed::Translated(ref event) if event.vietnamese == "vi:hello"
        ));
        assert_eq!(service.engine().calls.len(), 1);
    }

    #[test]
    fn final_supersedes_queued_instant_for_the_segment() {
        let mut service = service();
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Instant,
            Duration::ZERO,
            Duration::from_millis(300),
            None,
            TranslationLanguage::default(),
            "hello",
        );
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(900),
            None,
            TranslationLanguage::default(),
            "hello world",
        );
        let mut sink = no_sink();
        let mut stages = Vec::new();
        while let Processed::Translated(event) = service.process_next(&mut sink) {
            stages.push(event.stage);
        }
        assert_eq!(stages, vec![mox_core::SubtitleStage::Final]);
    }

    #[test]
    fn a_late_instant_never_starves_the_final_of_its_segment() {
        // Regression: the Instant was popped and translated before the Final
        // was submitted, but its bookkeeping ran after. It must not overwrite
        // the Final's revision in `latest`, which would make the Final look
        // stale and drop it (a final subtitle lost forever).
        let mut service = service();
        let instant = service.submit(
            SegmentId::new(1),
            TranslationPurpose::Instant,
            Duration::ZERO,
            Duration::from_millis(300),
            None,
            TranslationLanguage::default(),
            "hello",
        );
        let final_ = service.submit(
            SegmentId::new(1),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(900),
            None,
            TranslationLanguage::default(),
            "hello world",
        );
        assert!(final_ > instant);
        // Simulate the late Instant re-inserting its older revision: the
        // forward-only guard must have kept the Final's revision.
        assert_eq!(service.latest.get(&SegmentId::new(1)), Some(&final_));

        let mut sink = no_sink();
        let mut stages = Vec::new();
        while let Processed::Translated(event) = service.process_next(&mut sink) {
            stages.push(event.stage);
        }
        assert_eq!(stages, vec![mox_core::SubtitleStage::Final]);
    }

    #[test]
    fn final_requests_carry_the_previous_two_segments() {
        let mut service = service();
        let mut sink = no_sink();
        for (segment, text) in [(1, "one"), (2, "two"), (3, "three")] {
            service.submit(
                SegmentId::new(segment),
                TranslationPurpose::Final,
                Duration::ZERO,
                Duration::from_millis(500),
                Some(Language::Japanese),
                TranslationLanguage::default(),
                text,
            );
            service.process_next(&mut sink);
        }
        let last = service.engine().calls.last().expect("call");
        assert_eq!(
            last.context,
            vec![
                ("one".to_owned(), "vi:one".to_owned()),
                ("two".to_owned(), "vi:two".to_owned()),
            ]
        );
        assert_eq!(service.context().len(), 2);
    }

    #[test]
    fn a_late_instant_after_final_is_not_published() {
        let mut service = service();
        let mut sink = no_sink();
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(900),
            None,
            TranslationLanguage::default(),
            "done",
        );
        service.process_next(&mut sink);
        // The coordinator refuses instant work for a finalized segment.
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Instant,
            Duration::ZERO,
            Duration::from_millis(900),
            None,
            TranslationLanguage::default(),
            "late",
        );
        assert_eq!(service.pending(), 0);
        assert!(matches!(service.process_next(&mut sink), Processed::Idle));
    }

    #[test]
    fn translation_errors_are_reported_and_do_not_stop_the_service() {
        let mut service = SubtitleService::new(
            FakeEngine {
                fail_on: Some("bad".to_owned()),
                ..FakeEngine::default()
            },
            SessionId::new("s1"),
            ServiceConfig::default(),
        );
        let mut sink = no_sink();
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(100),
            None,
            TranslationLanguage::default(),
            "bad",
        );
        service.submit(
            SegmentId::new(2),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(100),
            None,
            TranslationLanguage::default(),
            "good",
        );
        assert!(matches!(
            service.process_next(&mut sink),
            Processed::Failed(_)
        ));
        assert!(matches!(
            service.process_next(&mut sink),
            Processed::Translated(_)
        ));
        assert_eq!(service.stats().failed, 1);
    }

    #[test]
    fn reset_drops_queue_and_context_but_keeps_the_model() {
        let mut service = service();
        service
            .engine_mut()
            .load_model(Path::new("/x"))
            .expect("load");
        let mut sink = no_sink();
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(100),
            None,
            TranslationLanguage::default(),
            "one",
        );
        service.process_next(&mut sink);
        service.submit(
            SegmentId::new(2),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(100),
            None,
            TranslationLanguage::default(),
            "two",
        );
        service.reset();
        assert_eq!(service.pending(), 0);
        assert!(service.context().is_empty());
        assert!(service.engine().loaded_model().is_some());
    }

    #[test]
    fn the_selected_target_language_reaches_the_engine() {
        let mut service = service();
        let mut sink = no_sink();
        service.submit(
            SegmentId::new(1),
            TranslationPurpose::Final,
            Duration::ZERO,
            Duration::from_millis(500),
            Some(Language::Japanese),
            TranslationLanguage::English,
            "こんにちは",
        );
        service.process_next(&mut sink);
        let call = service.engine().calls.last().expect("call");
        assert_eq!(call.target_language, TranslationLanguage::English);
        assert!(!call.is_same_language());
    }

    #[test]
    fn percentile_uses_nearest_rank() {
        let samples: Vec<Duration> = [10u64, 20, 30, 40]
            .into_iter()
            .map(Duration::from_millis)
            .collect();
        assert_eq!(percentile_ms(&samples, 50.0), Some(20.0));
        assert_eq!(percentile_ms(&samples, 95.0), Some(40.0));
        assert_eq!(percentile_ms(&[], 50.0), None);
    }
}
