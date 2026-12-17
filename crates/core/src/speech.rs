//! Speech recognition output types.

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::{ids::SegmentId, language::Language};

/// Whether a speech segment is provisional or finalized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpeechSegmentKind {
    /// Partial recognition result, still subject to revision.
    Partial,
    /// Final recognition result; the transcript text is stable.
    Final,
}

/// One recognized speech segment with source-relative timing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpeechSegment {
    pub segment_id: SegmentId,
    pub kind: SpeechSegmentKind,
    pub start: Duration,
    pub end: Duration,
    pub language: Option<Language>,
    pub text: String,
}

impl SpeechSegment {
    pub fn duration(&self) -> Duration {
        self.end.saturating_sub(self.start)
    }

    pub fn is_final(&self) -> bool {
        self.kind == SpeechSegmentKind::Final
    }

    /// True when the segment carries no usable transcript.
    pub fn is_empty(&self) -> bool {
        self.text.trim().is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn segment(kind: SpeechSegmentKind, text: &str) -> SpeechSegment {
        SpeechSegment {
            segment_id: SegmentId::FIRST,
            kind,
            start: Duration::from_millis(500),
            end: Duration::from_millis(2_500),
            language: Some(Language::Japanese),
            text: text.to_owned(),
        }
    }

    #[test]
    fn duration_is_end_minus_start() {
        assert_eq!(
            segment(SpeechSegmentKind::Final, "hi").duration(),
            Duration::from_secs(2)
        );
    }

    #[test]
    fn blank_text_is_empty() {
        assert!(segment(SpeechSegmentKind::Partial, "   ").is_empty());
        assert!(!segment(SpeechSegmentKind::Partial, "ok").is_empty());
    }

    #[test]
    fn final_kind_is_reported() {
        assert!(segment(SpeechSegmentKind::Final, "x").is_final());
        assert!(!segment(SpeechSegmentKind::Partial, "x").is_final());
    }
}
