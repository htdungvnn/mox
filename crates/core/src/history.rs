//! Finalized transcript history and export formatting.

use std::{fmt::Write as _, time::Duration};

use crate::{
    ids::{SegmentId, SessionId},
    language::Language,
    subtitle::{SubtitleEvent, SubtitleStage},
};

/// One finalized subtitle record.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct FinalTranscriptEntry {
    pub session_id: SessionId,
    pub segment_id: SegmentId,
    pub language: Option<Language>,
    pub start: Duration,
    pub end: Duration,
    pub original: String,
    pub vietnamese: String,
}

impl FinalTranscriptEntry {
    /// Build an entry from a finalized `Final` subtitle event.
    pub fn from_event(event: &SubtitleEvent) -> Option<Self> {
        if event.stage != SubtitleStage::Final {
            return None;
        }
        Some(Self {
            session_id: event.session_id.clone(),
            segment_id: event.segment_id,
            language: event.language.clone(),
            start: Duration::from_millis(event.start_ms),
            end: Duration::from_millis(event.end_ms),
            original: event.original.clone(),
            vietnamese: event.vietnamese.clone(),
        })
    }
}

/// Chronologically ordered, de-duplicated finalized transcript.
#[derive(Debug, Clone, Default)]
pub struct TranscriptHistory {
    entries: Vec<FinalTranscriptEntry>,
}

impl TranscriptHistory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Append an entry, replacing an earlier record for the same segment and
    /// keeping the list sorted by segment id.
    pub fn push(&mut self, entry: FinalTranscriptEntry) {
        match self
            .entries
            .binary_search_by_key(&entry.segment_id, |e| e.segment_id)
        {
            Ok(index) => self.entries[index] = entry,
            Err(index) => self.entries.insert(index, entry),
        }
    }

    pub fn entries(&self) -> &[FinalTranscriptEntry] {
        &self.entries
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

    /// Plain-text export: one timestamped block per entry.
    pub fn export_txt(&self) -> String {
        let mut out = String::new();
        for entry in &self.entries {
            let _ = writeln!(
                out,
                "[{} - {}] {}",
                format_timestamp(entry.start, TimestampPrecision::Seconds),
                format_timestamp(entry.end, TimestampPrecision::Seconds),
                entry.vietnamese
            );
        }
        out
    }

    /// SRT export using session-relative capture timestamps.
    ///
    /// Exported timestamps are relative to the capture session, not to the
    /// browser's media timeline.
    pub fn export_srt(&self) -> String {
        let mut out = String::new();
        for (index, entry) in self.entries.iter().enumerate() {
            let end = if entry.end > entry.start {
                entry.end
            } else {
                entry.start
            };
            let _ = writeln!(out, "{}", index + 1);
            let _ = writeln!(
                out,
                "{} --> {}",
                format_timestamp(entry.start, TimestampPrecision::Millis),
                format_timestamp(end, TimestampPrecision::Millis)
            );
            let _ = writeln!(out, "{}", entry.vietnamese);
            let _ = writeln!(out);
        }
        out
    }
}

/// Timestamp granularity for exports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimestampPrecision {
    Seconds,
    Millis,
}

/// Format a duration as `HH:MM:SS` or `HH:MM:SS,mmm` (SRT style).
pub fn format_timestamp(duration: Duration, precision: TimestampPrecision) -> String {
    let total_ms = u64::try_from(duration.as_millis()).unwrap_or(u64::MAX);
    let hours = total_ms / 3_600_000;
    let minutes = (total_ms % 3_600_000) / 60_000;
    let seconds = (total_ms % 60_000) / 1_000;
    let millis = total_ms % 1_000;
    match precision {
        TimestampPrecision::Seconds => format!("{hours:02}:{minutes:02}:{seconds:02}"),
        TimestampPrecision::Millis => {
            format!("{hours:02}:{minutes:02}:{seconds:02},{millis:03}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(segment: u64, start_ms: u64, end_ms: u64, text: &str) -> FinalTranscriptEntry {
        FinalTranscriptEntry {
            session_id: SessionId::new("s"),
            segment_id: SegmentId::new(segment),
            language: Some(Language::English),
            start: Duration::from_millis(start_ms),
            end: Duration::from_millis(end_ms),
            original: "orig".into(),
            vietnamese: text.into(),
        }
    }

    #[test]
    fn history_keeps_chronological_order_and_dedupes() {
        let mut history = TranscriptHistory::new();
        history.push(entry(2, 2_000, 3_000, "two"));
        history.push(entry(1, 0, 1_000, "one"));
        history.push(entry(2, 2_000, 3_000, "two-updated"));
        let ids: Vec<u64> = history
            .entries()
            .iter()
            .map(|e| e.segment_id.get())
            .collect();
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(history.entries()[1].vietnamese, "two-updated");
    }

    #[test]
    fn srt_export_is_valid_and_ordered() {
        let mut history = TranscriptHistory::new();
        history.push(entry(2, 2_500, 4_000, "hai"));
        history.push(entry(1, 0, 2_000, "một"));
        let srt = history.export_srt();
        assert_eq!(
            srt,
            "1\n00:00:00,000 --> 00:00:02,000\nmột\n\n2\n00:00:02,500 --> 00:00:04,000\nhai\n\n"
        );
    }

    #[test]
    fn srt_export_keeps_zero_length_and_empty_translations() {
        let mut history = TranscriptHistory::new();
        history.push(entry(1, 1_000, 1_000, ""));
        let srt = history.export_srt();
        assert!(srt.contains("00:00:01,000 --> 00:00:01,000"));
    }

    #[test]
    fn txt_export_lists_each_entry() {
        let mut history = TranscriptHistory::new();
        history.push(entry(1, 0, 1_000, "một"));
        assert_eq!(history.export_txt(), "[00:00:00 - 00:00:01] một\n");
    }

    #[test]
    fn timestamp_formatting_handles_hours() {
        let d = Duration::from_millis(3_725_678);
        assert_eq!(format_timestamp(d, TimestampPrecision::Seconds), "01:02:05");
        assert_eq!(
            format_timestamp(d, TimestampPrecision::Millis),
            "01:02:05,678"
        );
    }
}
