//! Dual-layer translation coordination.
//!
//! Phase 1 provides:
//!
//! - The prompt contract from SPEC §8.3.
//! - The [`TranslationCoordinator`] scheduler policy: bounded queues, Final
//!   priority, and cancellation of superseded Instant work.
//!
//! The llama.cpp binding is integrated in Phase 4.

#![forbid(unsafe_code)]

use std::collections::VecDeque;

use mox_core::{
    ids::{Revision, SegmentId},
    subtitle::SubtitleStage,
    TranslationRequest,
};

/// Instruction prefix shared by Instant and Final requests.
pub const TRANSLATION_INSTRUCTION: &str = "Translate the supplied speech transcript into natural \
conversational Vietnamese.\n\
Preserve meaning, tone, slang, profanity, terminology, and relevant context.\n\
Do not intentionally censor, omit, judge, or invent information.\n\
Return only the Vietnamese subtitle text.";

/// Build the full prompt for a request.
///
/// Context pairs are rendered oldest-first as previous turns so the model can
/// follow the conversation without seeing the whole transcript.
pub fn build_prompt(request: &TranslationRequest) -> String {
    let mut prompt = String::with_capacity(256);
    prompt.push_str(TRANSLATION_INSTRUCTION);
    prompt.push_str("\n\n");
    if !request.context.is_empty() {
        prompt.push_str("Previous context:\n");
        for (original, vietnamese) in &request.context {
            prompt.push_str("Original: ");
            prompt.push_str(original);
            prompt.push('\n');
            prompt.push_str("Vietnamese: ");
            prompt.push_str(vietnamese);
            prompt.push('\n');
        }
        prompt.push('\n');
    }
    prompt.push_str("Transcript:\n");
    prompt.push_str(&request.text);
    prompt.push('\n');
    prompt.push_str(match request.purpose {
        mox_core::translation::TranslationPurpose::Instant => {
            "Produce a concise provisional Vietnamese subtitle."
        }
        mox_core::translation::TranslationPurpose::Final => {
            "Produce the final natural Vietnamese subtitle."
        }
    });
    prompt
}

/// A request waiting for the shared translation model.
#[derive(Debug, Clone, PartialEq)]
pub struct QueuedRequest {
    pub request: TranslationRequest,
    pub revision: Revision,
}

/// Bounded scheduler implementing the SPEC §9.4 policy:
///
/// - Final work is always dequeued before Instant work (no Final starvation).
/// - Only the newest Instant request per segment is kept.
/// - The queue has a hard capacity; the oldest Instant entries are evicted
///   first when full.
#[derive(Debug)]
pub struct TranslationCoordinator {
    finals: VecDeque<QueuedRequest>,
    instants: VecDeque<QueuedRequest>,
    capacity: usize,
    next_revision: Revision,
    dropped: u64,
}

impl TranslationCoordinator {
    pub fn new(capacity: usize) -> Self {
        Self {
            finals: VecDeque::new(),
            instants: VecDeque::new(),
            capacity: capacity.max(1),
            next_revision: Revision::INITIAL,
            dropped: 0,
        }
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn len(&self) -> usize {
        self.finals.len() + self.instants.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Enqueue a request, returning the revision assigned to it.
    pub fn submit(&mut self, request: TranslationRequest) -> Revision {
        let revision = self.next_revision;
        self.next_revision = self.next_revision.next();

        if request.purpose.stage() == SubtitleStage::Final {
            // A final request supersedes any pending instant work for the
            // same segment.
            self.instants
                .retain(|q| q.request.segment_id != request.segment_id);
            self.push_final(QueuedRequest { request, revision });
        } else {
            if self
                .finals
                .iter()
                .any(|q| q.request.segment_id == request.segment_id)
            {
                // Segment already finalized; provisional work is obsolete.
                self.dropped += 1;
                return revision;
            }
            // Replace the previous instant revision for this segment.
            self.instants
                .retain(|q| q.request.segment_id != request.segment_id);
            self.push_instant(QueuedRequest { request, revision });
        }
        revision
    }

    /// Cancel all pending Instant work for `segment`.
    pub fn cancel_instant(&mut self, segment: SegmentId) -> usize {
        let before = self.instants.len();
        self.instants.retain(|q| q.request.segment_id != segment);
        before - self.instants.len()
    }

    /// Pop the next request: Final first, then Instant.
    #[allow(clippy::should_implement_trait)] // This is a work queue, not an iterator.
    pub fn next(&mut self) -> Option<QueuedRequest> {
        self.finals
            .pop_front()
            .or_else(|| self.instants.pop_front())
    }

    pub fn pending_finals(&self) -> usize {
        self.finals.len()
    }

    pub fn pending_instants(&self) -> usize {
        self.instants.len()
    }

    fn push_final(&mut self, item: QueuedRequest) {
        if self.len() >= self.capacity {
            self.evict_for_final();
        }
        self.finals.push_back(item);
    }

    fn push_instant(&mut self, item: QueuedRequest) {
        if self.len() >= self.capacity {
            // Drop the oldest instant; finals are never evicted for instants.
            if self.instants.pop_front().is_some() {
                self.dropped += 1;
            } else {
                self.dropped += 1;
                return;
            }
        }
        self.instants.push_back(item);
    }

    fn evict_for_final(&mut self) {
        // Prefer dropping an Instant; only drop a Final when none is queued.
        if self.instants.pop_front().is_none() {
            self.finals.pop_front();
        }
        self.dropped += 1;
    }
}

impl Default for TranslationCoordinator {
    fn default() -> Self {
        Self::new(8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(segment: u64) -> TranslationRequest {
        TranslationRequest::final_(SegmentId::new(segment), "text")
    }

    fn instant(segment: u64) -> TranslationRequest {
        TranslationRequest::instant(SegmentId::new(segment), "partial")
    }

    #[test]
    fn finals_are_served_before_instants() {
        let mut coordinator = TranslationCoordinator::new(8);
        coordinator.submit(instant(1));
        coordinator.submit(request(2));
        let next = coordinator.next().expect("work");
        assert_eq!(next.request.segment_id, SegmentId::new(2));
        let next = coordinator.next().expect("work");
        assert_eq!(next.request.segment_id, SegmentId::new(1));
    }

    #[test]
    fn newer_instant_replaces_older_revision() {
        let mut coordinator = TranslationCoordinator::new(8);
        let first = coordinator.submit(instant(1));
        let second = coordinator.submit(instant(1));
        assert!(second > first);
        assert_eq!(coordinator.pending_instants(), 1);
        let queued = coordinator.next().expect("work");
        assert_eq!(queued.revision, second);
    }

    #[test]
    fn final_supersedes_pending_instant_for_same_segment() {
        let mut coordinator = TranslationCoordinator::new(8);
        coordinator.submit(instant(1));
        coordinator.submit(request(1));
        assert_eq!(coordinator.pending_instants(), 0);
        assert_eq!(coordinator.pending_finals(), 1);
    }

    #[test]
    fn instant_after_final_is_dropped() {
        let mut coordinator = TranslationCoordinator::new(8);
        coordinator.submit(request(1));
        coordinator.submit(instant(1));
        assert_eq!(coordinator.pending_instants(), 0);
        assert_eq!(coordinator.dropped(), 1);
    }

    #[test]
    fn queue_is_bounded() {
        let mut coordinator = TranslationCoordinator::new(2);
        for segment in 1..=5 {
            coordinator.submit(instant(segment));
        }
        assert_eq!(coordinator.len(), 2);
        assert!(coordinator.dropped() >= 3);
    }

    #[test]
    fn final_is_never_evicted_for_instant() {
        let mut coordinator = TranslationCoordinator::new(1);
        coordinator.submit(request(1));
        coordinator.submit(instant(2));
        assert_eq!(coordinator.pending_finals(), 1);
        assert_eq!(coordinator.pending_instants(), 0);
    }

    #[test]
    fn cancel_instant_removes_pending_work() {
        let mut coordinator = TranslationCoordinator::new(8);
        coordinator.submit(instant(1));
        coordinator.submit(instant(2));
        assert_eq!(coordinator.cancel_instant(SegmentId::new(1)), 1);
        assert_eq!(coordinator.pending_instants(), 1);
    }

    #[test]
    fn prompt_contains_instruction_context_and_transcript() {
        let request = TranslationRequest::final_(SegmentId::FIRST, "これはペンです")
            .with_context(vec![("前の文".into(), "Câu trước.".into())]);
        let prompt = build_prompt(&request);
        assert!(prompt.starts_with("Translate the supplied speech transcript"));
        assert!(prompt.contains("Previous context:"));
        assert!(prompt.contains("Câu trước."));
        assert!(prompt.contains("これはペンです"));
    }
}
