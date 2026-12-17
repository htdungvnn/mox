//! Subtitle event contract exchanged between the pipeline and presentation
//! clients (browser extension, UI history), plus the tracker that enforces the
//! revision rules.
//!
//! Rules enforced here:
//!
//! 1. Instant may be revised, but revisions increase monotonically.
//! 2. Final supersedes Instant for the same segment.
//! 3. Stale revisions are rejected.
//! 4. Final content is never overwritten by provisional output.
//! 5. Events from other sessions are rejected by the subscriber.

use std::{
    collections::{BTreeMap, HashMap},
    time::Duration,
};

use serde::{Deserialize, Serialize};

use crate::{
    ids::{Revision, SegmentId, SessionId},
    language::Language,
};

/// Version of the wire protocol carried by every subtitle event.
///
/// Bump this whenever the event schema changes incompatibly. The bridge and
/// the browser extension validate it before processing a message.
pub const PROTOCOL_VERSION: u32 = 1;

/// Translation stage a subtitle event belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleStage {
    /// Fast provisional translation shown at the bottom of the video.
    Instant,
    /// Stable, context-aware translation shown in the right-side panel.
    Final,
}

impl SubtitleStage {
    pub fn is_final(self) -> bool {
        self == SubtitleStage::Final
    }
}

/// Processing state of a subtitle event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleState {
    /// Provisional text that may still be revised.
    Provisional,
    /// Final text that must not be revised.
    Finalized,
}

impl SubtitleState {
    /// The only state a final-stage event may carry.
    pub const FINAL: SubtitleState = SubtitleState::Finalized;
}

/// One subtitle update for one segment and stage.
///
/// Field order matches the schema documented in `docs/SPEC.md` §10.1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleEvent {
    /// Always `"subtitle"`; lets clients discriminate the message type.
    pub r#type: SubtitleType,
    pub protocol_version: u32,
    pub session_id: SessionId,
    pub segment_id: SegmentId,
    pub stage: SubtitleStage,
    pub revision: Revision,
    pub start_ms: u64,
    pub end_ms: u64,
    pub language: Option<Language>,
    pub original: String,
    pub vietnamese: String,
    pub state: SubtitleState,
    /// Optional processing timeline (SPEC §18.3). Absent in events built by
    /// older paths, so clients must treat it as optional.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<SubtitleTiming>,
}

/// Per-stage processing timeline for one subtitle event.
///
/// Every field is milliseconds since the session started, so a client can
/// compute the latency of each pipeline stage and the end-to-end total
/// without sharing a clock with the engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubtitleTiming {
    /// Audio capture of the segment's first sample.
    pub capture_ms: u64,
    /// Silero VAD marked the segment's speech run closed.
    pub vad_ms: u64,
    /// The stage's transcript was finalized by whisper.cpp.
    pub stt_ms: u64,
    /// The stage's translation completed.
    pub translation_ms: u64,
    /// The event was handed to the loopback bridge.
    pub delivered_ms: u64,
}

impl SubtitleTiming {
    /// Speech recognition latency: segment close to whisper decode.
    pub fn stt_latency(&self) -> Duration {
        Duration::from_millis(self.stt_ms.saturating_sub(self.vad_ms))
    }

    /// Translation latency after the transcript was available.
    pub fn translation_latency(&self) -> Duration {
        Duration::from_millis(self.translation_ms.saturating_sub(self.stt_ms))
    }

    /// End-to-end latency from the first captured sample to bridge delivery.
    pub fn end_to_end(&self) -> Duration {
        Duration::from_millis(self.delivered_ms.saturating_sub(self.capture_ms))
    }
}

/// Marker for the `type` field of subtitle messages.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleType {
    #[default]
    Subtitle,
}

impl SubtitleEvent {
    /// Create a provisional Instant event.
    #[allow(clippy::too_many_arguments)] // Mirrors the documented wire schema.
    pub fn instant(
        session_id: SessionId,
        segment_id: SegmentId,
        revision: Revision,
        start: Duration,
        end: Duration,
        language: Option<Language>,
        original: impl Into<String>,
        vietnamese: impl Into<String>,
    ) -> Self {
        Self {
            r#type: SubtitleType::Subtitle,
            protocol_version: PROTOCOL_VERSION,
            session_id,
            segment_id,
            stage: SubtitleStage::Instant,
            revision,
            start_ms: millis(start),
            end_ms: millis(end),
            language,
            original: original.into(),
            vietnamese: vietnamese.into(),
            state: SubtitleState::Provisional,
            timing: None,
        }
    }

    /// Create a finalized Final event. Final events are always in the
    /// `finalized` state.
    #[allow(clippy::too_many_arguments)] // Mirrors the documented wire schema.
    pub fn final_(
        session_id: SessionId,
        segment_id: SegmentId,
        revision: Revision,
        start: Duration,
        end: Duration,
        language: Option<Language>,
        original: impl Into<String>,
        vietnamese: impl Into<String>,
    ) -> Self {
        Self {
            r#type: SubtitleType::Subtitle,
            protocol_version: PROTOCOL_VERSION,
            session_id,
            segment_id,
            stage: SubtitleStage::Final,
            revision,
            start_ms: millis(start),
            end_ms: millis(end),
            language,
            original: original.into(),
            vietnamese: vietnamese.into(),
            state: SubtitleState::Finalized,
            timing: None,
        }
    }

    /// Structural validation applied by the bridge before delivery.
    pub fn validate(&self) -> Result<(), String> {
        if self.protocol_version != PROTOCOL_VERSION {
            return Err(format!(
                "unsupported protocol version {} (expected {PROTOCOL_VERSION})",
                self.protocol_version
            ));
        }
        if self.end_ms < self.start_ms {
            return Err("end_ms precedes start_ms".to_owned());
        }
        if self.stage == SubtitleStage::Final && self.state != SubtitleState::Finalized {
            return Err("final stage events must be finalized".to_owned());
        }
        Ok(())
    }

    /// True when this event carries no usable Vietnamese text.
    pub fn is_empty_translation(&self) -> bool {
        self.vietnamese.trim().is_empty()
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

/// Outcome of feeding an event into a [`SegmentTracker`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyOutcome {
    /// The event was accepted and should be presented.
    Accepted,
    /// The event belongs to another session.
    ForeignSession,
    /// The segment already has a final event; provisional updates are refused.
    AlreadyFinal,
    /// The revision is not newer than the last accepted one.
    StaleRevision,
    /// The event failed structural validation.
    Invalid,
}

impl ApplyOutcome {
    pub fn is_accepted(self) -> bool {
        self == ApplyOutcome::Accepted
    }
}

#[derive(Debug, Clone, Copy)]
struct SegmentRecord {
    last_revision: Revision,
    finalized: bool,
}

/// Per-session bookkeeping that decides whether an incoming event may be
/// applied. It never stores the subtitle text itself.
#[derive(Debug, Clone)]
pub struct SegmentTracker {
    session_id: SessionId,
    segments: HashMap<SegmentId, SegmentRecord>,
}

impl SegmentTracker {
    pub fn new(session_id: SessionId) -> Self {
        Self {
            session_id,
            segments: HashMap::new(),
        }
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub fn is_finalized(&self, segment: SegmentId) -> bool {
        self.segments.get(&segment).is_some_and(|r| r.finalized)
    }

    /// Decide whether `event` may be applied, updating internal state when it
    /// is accepted.
    pub fn apply(&mut self, event: &SubtitleEvent) -> ApplyOutcome {
        if event.session_id != self.session_id {
            return ApplyOutcome::ForeignSession;
        }
        if event.validate().is_err() {
            return ApplyOutcome::Invalid;
        }

        match self.segments.get(&event.segment_id).copied() {
            Some(record) if record.finalized => ApplyOutcome::AlreadyFinal,
            Some(record) if event.revision <= record.last_revision => ApplyOutcome::StaleRevision,
            _ => {
                self.segments.insert(
                    event.segment_id,
                    SegmentRecord {
                        last_revision: event.revision,
                        finalized: event.stage == SubtitleStage::Final,
                    },
                );
                ApplyOutcome::Accepted
            }
        }
    }
}

/// Ordered Final translation history for the right-side panel.
#[derive(Debug, Clone, Default)]
pub struct FinalHistory {
    entries: BTreeMap<SegmentId, SubtitleEvent>,
    capacity: usize,
}

impl FinalHistory {
    /// Keep at most `capacity` finalized entries (SPEC §12.5: 3–5 recent entries).
    pub fn new(capacity: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            capacity: capacity.max(1),
        }
    }

    /// Insert a finalized event, returning `false` when it was ignored.
    pub fn push(&mut self, event: SubtitleEvent) -> bool {
        if event.stage != SubtitleStage::Final || event.state != SubtitleState::Finalized {
            return false;
        }
        if let Some(existing) = self.entries.get(&event.segment_id) {
            if event.revision <= existing.revision {
                return false;
            }
        }
        self.entries.insert(event.segment_id, event);
        while self.entries.len() > self.capacity {
            let oldest = *self.entries.keys().next().expect("non-empty");
            self.entries.remove(&oldest);
        }
        true
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Entries in chronological (segment id) order.
    pub fn iter(&self) -> impl Iterator<Item = &SubtitleEvent> {
        self.entries.values()
    }

    pub fn latest(&self) -> Option<&SubtitleEvent> {
        self.entries.values().next_back()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> SessionId {
        SessionId::new("session-1")
    }

    fn instant(segment: u64, revision: u32) -> SubtitleEvent {
        SubtitleEvent::instant(
            session(),
            SegmentId::new(segment),
            Revision::new(revision),
            Duration::from_millis(100),
            Duration::from_millis(900),
            Some(Language::English),
            "hello world",
            "xin chào",
        )
    }

    fn final_(segment: u64, revision: u32) -> SubtitleEvent {
        SubtitleEvent::final_(
            session(),
            SegmentId::new(segment),
            Revision::new(revision),
            Duration::from_millis(100),
            Duration::from_millis(900),
            Some(Language::English),
            "hello world",
            "xin chào thế giới",
        )
    }

    #[test]
    fn instant_revisions_increase_monotonically() {
        let mut tracker = SegmentTracker::new(session());
        assert_eq!(tracker.apply(&instant(1, 1)), ApplyOutcome::Accepted);
        assert_eq!(tracker.apply(&instant(1, 2)), ApplyOutcome::Accepted);
        assert_eq!(tracker.apply(&instant(1, 2)), ApplyOutcome::StaleRevision);
        assert_eq!(tracker.apply(&instant(1, 1)), ApplyOutcome::StaleRevision);
    }

    #[test]
    fn final_supersedes_instant_and_blocks_further_instant() {
        let mut tracker = SegmentTracker::new(session());
        assert!(tracker.apply(&instant(1, 1)).is_accepted());
        assert!(tracker.apply(&final_(1, 2)).is_accepted());
        assert!(tracker.is_finalized(SegmentId::new(1)));
        assert_eq!(tracker.apply(&instant(1, 3)), ApplyOutcome::AlreadyFinal);
        assert_eq!(tracker.apply(&final_(1, 3)), ApplyOutcome::AlreadyFinal);
    }

    #[test]
    fn foreign_session_events_are_rejected() {
        let mut tracker = SegmentTracker::new(session());
        let mut event = instant(1, 1);
        event.session_id = SessionId::new("other-session");
        assert_eq!(tracker.apply(&event), ApplyOutcome::ForeignSession);
    }

    #[test]
    fn final_stage_requires_finalized_state() {
        let mut event = final_(1, 1);
        event.state = SubtitleState::Provisional;
        assert!(event.validate().is_err());
        let mut tracker = SegmentTracker::new(session());
        assert_eq!(tracker.apply(&event), ApplyOutcome::Invalid);
    }

    #[test]
    fn protocol_version_mismatch_is_invalid() {
        let mut event = instant(1, 1);
        event.protocol_version = PROTOCOL_VERSION + 1;
        assert!(event.validate().is_err());
    }

    #[test]
    fn final_history_keeps_chronological_bounded_window() {
        let mut history = FinalHistory::new(3);
        for segment in 1..=5 {
            assert!(history.push(final_(segment, 1)));
        }
        assert_eq!(history.len(), 3);
        let ids: Vec<u64> = history.iter().map(|e| e.segment_id.get()).collect();
        assert_eq!(ids, vec![3, 4, 5]);
        assert_eq!(
            history.latest().map(|e| e.segment_id),
            Some(SegmentId::new(5))
        );
    }

    #[test]
    fn final_history_rejects_duplicate_and_provisional_events() {
        let mut history = FinalHistory::new(5);
        assert!(history.push(final_(1, 1)));
        assert!(!history.push(final_(1, 1)));
        assert!(!history.push(instant(2, 1)));
    }

    #[test]
    fn event_serializes_with_spec_field_names() {
        let json = serde_json::to_value(instant(42, 2)).expect("serialize");
        assert_eq!(json["type"], "subtitle");
        assert_eq!(json["protocol_version"], PROTOCOL_VERSION);
        assert_eq!(json["session_id"], "session-1");
        assert_eq!(json["segment_id"], 42);
        assert_eq!(json["stage"], "instant");
        assert_eq!(json["revision"], 2);
        assert_eq!(json["start_ms"], 100);
        assert_eq!(json["end_ms"], 900);
        assert_eq!(json["language"]["kind"], "english");
        assert_eq!(json["original"], "hello world");
        assert_eq!(json["vietnamese"], "xin chào");
        assert_eq!(json["state"], "provisional");

        let parsed: SubtitleEvent = serde_json::from_value(json).expect("deserialize");
        assert_eq!(parsed, instant(42, 2));
    }
}
