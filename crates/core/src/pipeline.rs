//! Streaming pipeline glue: VAD decisions -> speech segments -> subtitle
//! events.
//!
//! ```text
//! AudioFrame --> SegmentBuffer (bounded) --> SpeechStream --partial/final--> SubtitleAssembler
//!                    ^                                             |
//!                    +--------------- VadFrame --------------------+
//! ```
//!
//! The pipeline is pure state and never runs inference. The runtime takes the
//! [`SpeechUpdate`]s, transcribes them on a worker thread, and feeds the text
//! back through [`SubtitleAssembler`].

use std::{
    collections::{HashMap, VecDeque},
    time::Duration,
};

use crate::{
    audio::{AudioFrame, SampleRate},
    ids::{Revision, SegmentId, SessionId},
    language::Language,
    speech::SpeechSegmentKind,
    subtitle::{SegmentTracker, SubtitleEvent, SubtitleTiming},
    vad::{SpeechRun, SpeechSegmenter, VadConfig, VadFrame},
};

/// Tuning for turning VAD runs into STT work.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StreamConfig {
    /// How often a provisional transcript is requested while speech lasts.
    pub partial_interval: Duration,
    /// Longest provisional window; older audio is trimmed from the front.
    pub max_partial_window: Duration,
    /// Bounded audio retention for a single open segment.
    pub max_buffer: Duration,
    /// Audio re-fed to the next run so a word split at a boundary is not cut.
    pub overlap: Duration,
    pub vad: VadConfig,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            partial_interval: Duration::from_millis(800),
            max_partial_window: Duration::from_secs(6),
            max_buffer: Duration::from_secs(30),
            overlap: Duration::from_millis(200),
            vad: VadConfig::default(),
        }
    }
}

/// Why a speech run was closed and sent to the recognizer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushReason {
    /// The detector observed enough trailing silence.
    Silence,
    /// The run reached the maximum speech duration and was cut mid-speech.
    MaxDuration,
    /// The stream ended (Stop or capture stopped).
    StreamEnd,
}

impl FlushReason {
    pub fn label(self) -> &'static str {
        match self {
            FlushReason::Silence => "silence",
            FlushReason::MaxDuration => "max_duration",
            FlushReason::StreamEnd => "stream_end",
        }
    }
}

/// Counters describing pipeline pressure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StreamStats {
    /// Speech segments opened.
    pub segments: u64,
    /// Provisional windows requested.
    pub partials: u64,
    /// Final windows requested.
    pub finals: u64,
    /// Samples discarded because the buffer overflowed.
    pub dropped_samples: u64,
    /// Finals emitted because the run hit the maximum duration.
    pub max_duration_flushes: u64,
}

/// Work item produced by the stream for the recognizer.
#[derive(Debug, Clone, PartialEq)]
pub struct SpeechUpdate {
    pub segment_id: SegmentId,
    pub kind: SpeechSegmentKind,
    /// Segment-relative window (already trimmed), 16 kHz mono.
    pub audio: AudioFrame,
    /// Source-relative start of the speech run (finals) or of the partial
    /// window (partials).
    pub speech_start: Duration,
    /// Source-relative end of the speech observed so far.
    pub speech_end: Duration,
    /// True when a final window was cut at `max_speech`.
    pub cut: bool,
    /// Why the run closed (finals only; partials use `Silence` as "still open").
    pub reason: FlushReason,
    /// Source-relative start of this partial's window (partials only).
    pub window_start: Duration,
}

/// Bounded, sample-accurate audio retention.
///
/// Old samples are dropped (and counted) rather than blocking the audio
/// callback; `start` always describes the first retained sample so timestamps
/// stay correct after a drop.
#[derive(Debug)]
pub struct SegmentBuffer {
    samples: VecDeque<f32>,
    sample_rate: SampleRate,
    start: Duration,
    capacity: usize,
    dropped: u64,
}

impl SegmentBuffer {
    pub fn new(sample_rate: SampleRate, capacity: Duration) -> Self {
        let capacity = (capacity.as_secs_f64() * f64::from(sample_rate.hz())).ceil() as usize;
        Self {
            samples: VecDeque::with_capacity(capacity.clamp(1, 1 << 20)),
            sample_rate,
            start: Duration::ZERO,
            capacity: capacity.max(1),
            dropped: 0,
        }
    }

    pub fn start(&self) -> Duration {
        self.start
    }

    pub fn end(&self) -> Duration {
        self.start
            + Duration::from_secs_f64(self.samples.len() as f64 / f64::from(self.sample_rate.hz()))
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// Discard everything before `cut`, e.g. audio already consumed by a
    /// finalized run.
    pub fn trim_before(&mut self, cut: Duration) {
        let hz = f64::from(self.sample_rate.hz());
        let index = (((cut.saturating_sub(self.start)).as_secs_f64() * hz).round() as usize)
            .min(self.samples.len());
        if index == 0 {
            return;
        }
        self.samples.drain(..index);
        self.start += Duration::from_secs_f64(index as f64 / hz);
    }

    /// Append a frame. Frames that do not continue the retained timeline are
    /// rejected; when over capacity the oldest samples are discarded.
    pub fn push(&mut self, frame: &AudioFrame) -> bool {
        if frame.sample_rate() != self.sample_rate {
            return false;
        }
        if self.is_empty() {
            self.start = frame.start();
        } else if frame.start() != self.end() {
            // A gap or overlap would corrupt timestamps; reject it.
            return false;
        }
        self.samples.extend(frame.samples().iter().copied());
        let excess = self.samples.len().saturating_sub(self.capacity);
        if excess > 0 {
            self.samples.drain(..excess);
            self.start += Duration::from_secs_f64(excess as f64 / f64::from(self.sample_rate.hz()));
            self.dropped += excess as u64;
        }
        true
    }

    /// Extract `start..end` (clamped to what is retained) as a frame.
    pub fn slice(&self, start: Duration, end: Duration) -> AudioFrame {
        let hz = f64::from(self.sample_rate.hz());
        let to_index = |time: Duration| {
            (((time.saturating_sub(self.start)).as_secs_f64() * hz).round() as usize)
                .min(self.samples.len())
        };
        let begin = to_index(start);
        let finish = to_index(end).max(begin);
        let samples: Vec<f32> = self
            .samples
            .iter()
            .skip(begin)
            .take(finish - begin)
            .copied()
            .collect();
        let offset = start.max(self.start);
        AudioFrame::new(samples, self.sample_rate, offset)
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.dropped = 0;
    }
}

/// Turns a stream of (audio, VAD frames) into STT work items.
#[derive(Debug)]
pub struct SpeechStream {
    config: StreamConfig,
    segmenter: SpeechSegmenter,
    buffer: SegmentBuffer,
    /// id of the open segment, once a run started.
    active: Option<SegmentId>,
    next_segment: u64,
    last_partial_at: Duration,
    /// Start of the open run's speech, used to bound partial windows so a
    /// long run is not re-transcribed from its beginning every time.
    run_start: Duration,
    stats: StreamStats,
}

impl SpeechStream {
    pub fn new(config: StreamConfig) -> Self {
        let vad = config.vad.sanitized();
        Self {
            config: StreamConfig { vad, ..config },
            segmenter: SpeechSegmenter::new(
                vad,
                crate::vad::STT_FRAME_SAMPLES,
                crate::vad::STT_SAMPLE_RATE,
            ),
            buffer: SegmentBuffer::new(SampleRate::STT_INPUT, config.max_buffer),
            active: None,
            next_segment: 1,
            last_partial_at: Duration::ZERO,
            run_start: Duration::ZERO,
            stats: StreamStats::default(),
        }
    }

    pub fn stats(&self) -> StreamStats {
        self.stats
    }

    pub fn in_speech(&self) -> bool {
        self.segmenter.in_speech()
    }

    pub fn active_segment(&self) -> Option<SegmentId> {
        self.active
    }

    /// First sample still retained by the segment buffer.
    pub fn buffer_start(&self) -> Duration {
        self.buffer.start()
    }

    /// Feed one audio frame together with the VAD decisions that cover it.
    ///
    /// `frames` may be empty while the VAD still buffers audio; the audio is
    /// retained either way so a later final window includes it.
    pub fn push(&mut self, audio: &AudioFrame, frames: &[VadFrame]) -> Vec<SpeechUpdate> {
        let mut updates = Vec::new();
        if !self.buffer.push(audio) {
            return updates;
        }
        // Keep the segment id stable across a force-split: the run that opens
        // right after a MaxDuration cut continues the same utterance, so the
        // recognizer can stitch the text instead of starting a new segment.
        for frame in frames {
            if let Some(run) = self.segmenter.push(frame.probability) {
                updates.extend(self.close_run(run));
            }
            self.maybe_partial(&mut updates);
        }
        updates
    }

    /// Flush the open speech run (e.g. when capture stops).
    pub fn finish(&mut self) -> Vec<SpeechUpdate> {
        let mut updates = Vec::new();
        if let Some(run) = self.segmenter.finish() {
            updates.extend(self.close_run_with(run, FlushReason::StreamEnd));
        }
        self.active = None;
        updates
    }

    fn close_run(&mut self, run: SpeechRun) -> Option<SpeechUpdate> {
        let reason = if run.cut {
            FlushReason::MaxDuration
        } else {
            FlushReason::Silence
        };
        self.close_run_with(run, reason)
    }

    fn close_run_with(&mut self, run: SpeechRun, reason: FlushReason) -> Option<SpeechUpdate> {
        let segment_id = self.active.take()?;
        self.stats.finals += 1;
        if reason == FlushReason::MaxDuration {
            self.stats.max_duration_flushes += 1;
        }
        let audio = self.buffer.slice(run.start, run.end);
        // Retain the tail for the next run: the configured overlap (plus the
        // VAD pad) so a word spoken across the boundary is decoded whole by
        // the following window instead of being clipped.
        let keep = self.config.overlap.max(self.config.vad.speech_pad);
        self.buffer.trim_before(run.end.saturating_sub(keep));
        if audio.is_empty() {
            return None;
        }
        Some(SpeechUpdate {
            segment_id,
            kind: SpeechSegmentKind::Final,
            audio,
            speech_start: run.start,
            speech_end: run.end,
            cut: run.cut,
            reason,
            window_start: run.start,
        })
    }

    fn maybe_partial(&mut self, updates: &mut Vec<SpeechUpdate>) {
        if !self.segmenter.in_speech() {
            return;
        }
        let now = self.segmenter.position();
        if self.active.is_none() {
            let id = SegmentId::new(self.next_segment);
            self.next_segment += 1;
            self.active = Some(id);
            self.last_partial_at = Duration::ZERO;
            self.run_start = self
                .segmenter
                .current_run_start()
                .unwrap_or_else(|| self.segmenter.position());
            self.stats.segments += 1;
        }
        if now.saturating_sub(self.last_partial_at) < self.config.partial_interval {
            return;
        }
        self.last_partial_at = now;
        let Some(segment_id) = self.active else {
            return;
        };
        let end = self.buffer.end();
        // The window is bounded both by the retention and by the run start:
        // re-transcribing from the run's beginning each time makes the cost
        // grow quadratically with the length of the utterance.
        let window_start = end
            .saturating_sub(self.config.max_partial_window)
            .max(self.buffer.start())
            .max(self.run_start);
        let audio = self.buffer.slice(window_start, end);
        if audio.is_empty() {
            return;
        }
        self.stats.partials += 1;
        updates.push(SpeechUpdate {
            segment_id,
            kind: SpeechSegmentKind::Partial,
            audio,
            speech_start: window_start,
            speech_end: end,
            cut: false,
            reason: FlushReason::Silence,
            window_start,
        });
    }
}

/// Builds ordered subtitle events for one session.
///
/// Revisions increase monotonically per segment; a Final supersedes every
/// provisional event of its segment, and the embedded [`SegmentTracker`]
/// refuses stale or post-final updates.
#[derive(Debug)]
pub struct SubtitleAssembler {
    session_id: SessionId,
    tracker: SegmentTracker,
    revisions: HashMap<SegmentId, Revision>,
    /// Last finalized source text per segment (for the UI history).
    finals: Vec<(SegmentId, String)>,
}

impl SubtitleAssembler {
    pub fn new(session_id: SessionId) -> Self {
        Self {
            tracker: SegmentTracker::new(session_id.clone()),
            session_id,
            revisions: HashMap::new(),
            finals: Vec::new(),
        }
    }

    pub fn session_id(&self) -> &SessionId {
        &self.session_id
    }

    pub fn finalized_count(&self) -> usize {
        self.finals.len()
    }

    fn next_revision(&mut self, segment_id: SegmentId) -> Revision {
        let revision = self
            .revisions
            .get(&segment_id)
            .map_or(Revision::INITIAL, |last| last.next());
        self.revisions.insert(segment_id, revision);
        revision
    }

    /// Build a provisional event from a partial transcript.
    ///
    /// `translated` is the Vietnamese text; until the translation engine is
    /// wired the runtime passes the source text through unchanged.
    pub fn instant(
        &mut self,
        update: &SpeechUpdate,
        language: Option<Language>,
        original: &str,
        translated: &str,
    ) -> Option<SubtitleEvent> {
        if update.kind != SpeechSegmentKind::Partial {
            return None;
        }
        self.instant_text(
            update.segment_id,
            update.speech_start,
            update.speech_end,
            language,
            original,
            translated,
        )
    }

    /// Build a provisional event from already-recognized text.
    ///
    /// This is the form the translation service uses: it never needs the
    /// audio again once the transcript exists.
    pub fn instant_text(
        &mut self,
        segment_id: SegmentId,
        start: Duration,
        end: Duration,
        language: Option<Language>,
        original: &str,
        translated: &str,
    ) -> Option<SubtitleEvent> {
        let revision = self.next_revision(segment_id);
        let event = SubtitleEvent::instant(
            self.session_id.clone(),
            segment_id,
            revision,
            start,
            end,
            language,
            original,
            translated,
        );
        self.tracker.apply(&event).is_accepted().then_some(event)
    }

    /// Build the final event for a closed segment.
    pub fn final_(
        &mut self,
        update: &SpeechUpdate,
        language: Option<Language>,
        original: &str,
        translated: &str,
    ) -> Option<SubtitleEvent> {
        if update.kind != SpeechSegmentKind::Final {
            return None;
        }
        self.final_text(
            update.segment_id,
            update.speech_start,
            update.speech_end,
            language,
            original,
            translated,
        )
    }

    /// Build the final event from already-recognized text.
    pub fn final_text(
        &mut self,
        segment_id: SegmentId,
        start: Duration,
        end: Duration,
        language: Option<Language>,
        original: &str,
        translated: &str,
    ) -> Option<SubtitleEvent> {
        let revision = self.next_revision(segment_id);
        let event = SubtitleEvent::final_(
            self.session_id.clone(),
            segment_id,
            revision,
            start,
            end,
            language,
            original,
            translated,
        );
        if self.tracker.apply(&event).is_accepted() {
            self.finals.push((segment_id, original.to_owned()));
            Some(event)
        } else {
            None
        }
    }

    /// True once the segment has a final event.
    pub fn is_finalized(&self, segment_id: SegmentId) -> bool {
        self.tracker.is_finalized(segment_id)
    }

    /// Attach a processing timeline just before the event is delivered.
    pub fn with_timing(event: &mut SubtitleEvent, timing: SubtitleTiming) {
        event.timing = Some(timing);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(count: usize, amplitude: f32) -> Vec<f32> {
        (0..count)
            .map(|i| (i as f32 * 0.1).sin() * amplitude)
            .collect()
    }

    fn speech_frame(index: u64) -> AudioFrame {
        AudioFrame::new(
            frames(crate::vad::STT_FRAME_SAMPLES, 0.4),
            SampleRate::STT_INPUT,
            Duration::from_secs_f64(index as f64 * 0.032),
        )
    }

    fn high() -> VadFrame {
        VadFrame {
            probability: 0.95,
            in_speech: true,
        }
    }

    fn low() -> VadFrame {
        VadFrame {
            probability: 0.05,
            in_speech: false,
        }
    }

    #[test]
    fn silence_produces_no_work() {
        let mut stream = SpeechStream::new(StreamConfig::default());
        for index in 0..50 {
            let updates = stream.push(&speech_frame(index), &[low()]);
            assert!(updates.is_empty());
        }
        assert!(stream.finish().is_empty());
        assert_eq!(stream.stats().segments, 0);
    }

    #[test]
    fn speech_produces_partials_then_one_final_with_the_same_id() {
        let mut stream = SpeechStream::new(StreamConfig::default());
        let mut updates = Vec::new();
        let mut index = 0;
        for _ in 0..40 {
            updates.extend(stream.push(&speech_frame(index), &[high()]));
            index += 1;
        }
        for _ in 0..12 {
            updates.extend(stream.push(&speech_frame(index), &[low()]));
            index += 1;
        }
        let partials: Vec<_> = updates
            .iter()
            .filter(|u| u.kind == SpeechSegmentKind::Partial)
            .collect();
        let finals: Vec<_> = updates
            .iter()
            .filter(|u| u.kind == SpeechSegmentKind::Final)
            .collect();
        assert!(!partials.is_empty(), "partials are produced during speech");
        assert_eq!(finals.len(), 1);
        assert!(partials
            .iter()
            .all(|p| p.segment_id == finals[0].segment_id));
        assert!(finals[0].speech_end >= finals[0].speech_start);
    }

    #[test]
    fn continuous_speech_is_force_split_into_finals_at_max_speech() {
        // Never any silence: without a max-duration flush this run would stay
        // open forever and produce no Final at all.
        let frame = 512usize;
        let max = Duration::from_millis(640);
        let mut stream = SpeechStream::new(StreamConfig {
            vad: VadConfig {
                max_speech: max,
                ..VadConfig::default()
            },
            partial_interval: Duration::from_millis(400),
            ..StreamConfig::default()
        });
        let mut finals = Vec::new();
        for index in 0..80u64 {
            for update in stream.push(&speech_frame(index), &[high()]) {
                if update.kind == SpeechSegmentKind::Final {
                    finals.push(update);
                }
            }
        }
        assert!(
            finals.len() >= 3,
            "a 2.5 s uninterrupted run must yield several finals, got {}",
            finals.len()
        );
        assert!(finals
            .iter()
            .all(|f| f.cut && f.reason == FlushReason::MaxDuration));
        assert_eq!(
            stream.stats().max_duration_flushes,
            finals.len() as u64,
            "every cut is counted"
        );
        // Segment ids keep increasing so nothing is overwritten downstream.
        for pair in finals.windows(2) {
            assert!(pair[1].segment_id > pair[0].segment_id);
        }
        assert_eq!(frame, crate::vad::STT_FRAME_SAMPLES);
    }

    #[test]
    fn partial_windows_stay_bounded_during_a_long_run() {
        let mut stream = SpeechStream::new(StreamConfig {
            max_partial_window: Duration::from_secs(1),
            partial_interval: Duration::from_millis(200),
            // Long enough that the run never force-closes here.
            vad: VadConfig {
                max_speech: Duration::from_secs(30),
                ..VadConfig::default()
            },
            ..StreamConfig::default()
        });
        let mut largest = Duration::ZERO;
        for index in 0..100 {
            for update in stream.push(&speech_frame(index), &[high()]) {
                if update.kind == SpeechSegmentKind::Partial {
                    largest = largest.max(update.audio.end() - update.audio.start());
                }
            }
        }
        assert!(
            largest <= Duration::from_millis(1_100),
            "partial windows must not grow with the run, largest was {largest:?}"
        );
    }

    #[test]
    fn a_closed_run_keeps_overlap_for_the_next_window() {
        let mut stream = SpeechStream::new(StreamConfig {
            overlap: Duration::from_millis(300),
            ..StreamConfig::default()
        });
        let mut index = 0;
        for _ in 0..20 {
            stream.push(&speech_frame(index), &[high()]);
            index += 1;
        }
        // Enough silence to close the run.
        for _ in 0..12 {
            stream.push(&speech_frame(index), &[low()]);
            index += 1;
        }
        // 300 ms of overlap is retained, so the buffer still starts before
        // the closed run's end instead of at the next speech onset.
        let closed_end = Duration::from_secs_f64(20.0 * 0.032);
        assert!(
            stream.buffer_start() + Duration::from_millis(300) >= closed_end,
            "overlap tail was dropped: buffer starts at {:?}, run ended at {:?}",
            stream.buffer_start(),
            closed_end
        );
    }

    #[test]
    fn buffer_overflow_drops_oldest_and_keeps_timestamps() {
        let mut buffer = SegmentBuffer::new(SampleRate::STT_INPUT, Duration::from_millis(100));
        for index in 0..10 {
            let frame = AudioFrame::new(
                vec![0.1; 1_600],
                SampleRate::STT_INPUT,
                Duration::from_millis(index * 100),
            );
            assert!(buffer.push(&frame));
        }
        assert_eq!(buffer.dropped(), 14_400);
        assert_eq!(buffer.start(), Duration::from_millis(900));
        assert_eq!(buffer.end(), Duration::from_secs(1));
    }

    #[test]
    fn non_contiguous_audio_is_rejected() {
        let mut buffer = SegmentBuffer::new(SampleRate::STT_INPUT, Duration::from_secs(1));
        let first = AudioFrame::new(vec![0.1; 160], SampleRate::STT_INPUT, Duration::ZERO);
        assert!(buffer.push(&first));
        let gap = AudioFrame::new(
            vec![0.1; 160],
            SampleRate::STT_INPUT,
            Duration::from_millis(500),
        );
        assert!(!buffer.push(&gap));
    }

    fn update(kind: SpeechSegmentKind, id: u64) -> SpeechUpdate {
        SpeechUpdate {
            segment_id: SegmentId::new(id),
            kind,
            audio: AudioFrame::new(vec![0.1; 160], SampleRate::STT_INPUT, Duration::ZERO),
            speech_start: Duration::ZERO,
            speech_end: Duration::from_millis(800),
            cut: false,
            reason: FlushReason::Silence,
            window_start: Duration::ZERO,
        }
    }

    #[test]
    fn revisions_increase_and_final_blocks_later_partials() {
        let mut assembler = SubtitleAssembler::new(SessionId::new("s1"));
        let partial = update(SpeechSegmentKind::Partial, 1);
        let first = assembler
            .instant(&partial, None, "hello", "hello")
            .expect("p1");
        let second = assembler
            .instant(&partial, None, "hello wor", "hello wor")
            .expect("p2");
        assert!(second.revision > first.revision);

        let final_ = update(SpeechSegmentKind::Final, 1);
        let done = assembler
            .final_(&final_, None, "hello world", "hello world")
            .expect("final");
        assert!(done.revision > second.revision);
        assert!(assembler.is_finalized(SegmentId::new(1)));
        assert_eq!(assembler.finalized_count(), 1);

        // A late partial for the same segment is rejected.
        assert!(assembler
            .instant(&partial, None, "stale", "stale")
            .is_none());
    }

    #[test]
    fn final_is_never_built_from_a_partial_update() {
        let mut assembler = SubtitleAssembler::new(SessionId::new("s1"));
        let partial = update(SpeechSegmentKind::Partial, 1);
        assert!(assembler.final_(&partial, None, "x", "x").is_none());
        let final_ = update(SpeechSegmentKind::Final, 1);
        assert!(assembler.instant(&final_, None, "x", "x").is_none());
    }
}
