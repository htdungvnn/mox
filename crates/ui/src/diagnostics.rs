//! Structured runtime logging and realtime pipeline status.
//!
//! The runtime records one [`LogEntry`] per real pipeline event (audio,
//! VAD, IPC, STT, Qwen, bridge, extension, errors) into a shared
//! [`LogSink`]. The Live Diagnostics screen reads that sink; nothing here
//! invents events, and raw audio or authentication material is never
//! recorded (see [`LogEntry::redact`]).

use std::{
    collections::VecDeque,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

/// Maximum entries retained: the buffer is bounded so a long session cannot
/// grow memory without limit.
pub const LOG_CAPACITY: usize = 2_000;

/// Longest message kept per entry; longer text is elided.
const MAX_MESSAGE_CHARS: usize = 400;

/// Log severity, ordered from least to most severe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Info,
    Warning,
    Error,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Info => "INFO",
            Severity::Warning => "WARN",
            Severity::Error => "ERROR",
        }
    }
}

/// Pipeline component that produced an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Component {
    Audio,
    Vad,
    Ipc,
    Stt,
    Qwen,
    Bridge,
    Extension,
    System,
}

impl Component {
    /// Every component, in pipeline order (used for the status row).
    pub const ALL: [Component; 8] = [
        Component::Audio,
        Component::Vad,
        Component::Ipc,
        Component::Stt,
        Component::Qwen,
        Component::Bridge,
        Component::Extension,
        Component::System,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Component::Audio => "AUDIO",
            Component::Vad => "VAD",
            Component::Ipc => "IPC",
            Component::Stt => "STT",
            Component::Qwen => "QWEN",
            Component::Bridge => "BRIDGE",
            Component::Extension => "EXTENSION",
            Component::System => "SYSTEM",
        }
    }

    /// Short name shown on the status chips.
    pub fn short_label(self) -> &'static str {
        match self {
            Component::Audio => "Audio",
            Component::Vad => "VAD",
            Component::Ipc => "IPC",
            Component::Stt => "Whisper",
            Component::Qwen => "Qwen",
            Component::Bridge => "Bridge",
            Component::Extension => "Extension",
            Component::System => "System",
        }
    }
}

/// One structured log entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// Wall-clock milliseconds since the Unix epoch.
    pub timestamp_ms: u128,
    pub severity: Severity,
    pub component: Component,
    pub session_id: Option<String>,
    pub segment_id: Option<u64>,
    pub message: String,
}

impl LogEntry {
    /// `HH:MM:SS.mmm` in local time (falls back to UTC without a zone).
    pub fn time_label(&self) -> String {
        let timestamp = jiff::Timestamp::from_millisecond(
            i64::try_from(self.timestamp_ms).unwrap_or(i64::MAX),
        );
        let Ok(timestamp) = timestamp else {
            return "--:--:--.---".to_owned();
        };
        let zoned = match jiff::tz::TimeZone::try_system() {
            Ok(zone) => timestamp.to_zoned(zone),
            Err(_) => timestamp.to_zoned(jiff::tz::TimeZone::UTC),
        };
        zoned.strftime("%H:%M:%S.%3f").to_string()
    }

    /// Full line used for display, copying, and export.
    pub fn line(&self) -> String {
        let mut line = format!(
            "{} {:<5} {:<9}",
            self.time_label(),
            self.severity.label(),
            self.component.label()
        );
        if let Some(session) = &self.session_id {
            line.push_str(&format!(" session={session}"));
        }
        if let Some(segment) = self.segment_id {
            line.push_str(&format!(" segment=#{segment}"));
        }
        line.push(' ');
        line.push_str(&self.message);
        line
    }
}

/// Redact secrets and raw audio from text before it is logged, copied, or
/// exported.
///
/// Only textual material ever reaches the logger (audio is never formatted),
/// so this guards against tokens, pairing codes, and long base64 blobs that
/// could be embedded in an error string.
pub fn redact(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for word in text.split_inclusive(char::is_whitespace) {
        let trimmed = word.trim_end();
        let suffix = &word[trimmed.len()..];
        let looks_secret = trimmed.len() >= 16
            && trimmed
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '-' | '_'))
            && trimmed.chars().any(|c| c.is_ascii_digit())
            && trimmed.chars().any(|c| c.is_ascii_alphabetic());
        if looks_secret {
            out.push_str("[redacted]");
            out.push_str(suffix);
        } else {
            out.push_str(word);
        }
    }
    out
}

/// Filter applied to the log console.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeverityFilter {
    All,
    Info,
    Warning,
    Error,
}

impl SeverityFilter {
    pub fn label(self) -> &'static str {
        match self {
            SeverityFilter::All => "All",
            SeverityFilter::Info => "Info",
            SeverityFilter::Warning => "Warning",
            SeverityFilter::Error => "Error",
        }
    }

    pub fn matches(self, severity: Severity) -> bool {
        match self {
            SeverityFilter::All => true,
            SeverityFilter::Info => severity == Severity::Info,
            SeverityFilter::Warning => severity == Severity::Warning,
            SeverityFilter::Error => severity == Severity::Error,
        }
    }
}

/// Shared bounded log buffer. Cheap to clone; every holder sees the same
/// entries.
#[derive(Clone)]
pub struct LogSink {
    inner: Arc<LogInner>,
}

struct LogInner {
    entries: Mutex<VecDeque<LogEntry>>,
    /// Entries appended since the UI last acknowledged them (drives repaint).
    generation: AtomicU64,
    /// Cleared by the user: entries are hidden, the buffer keeps rolling.
    cleared: AtomicBool,
    session_id: Mutex<Option<String>>,
}

impl Default for LogSink {
    fn default() -> Self {
        Self::new()
    }
}

impl LogSink {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(LogInner {
                entries: Mutex::new(VecDeque::with_capacity(64)),
                generation: AtomicU64::new(0),
                cleared: AtomicBool::new(false),
                session_id: Mutex::new(None),
            }),
        }
    }

    /// Append one entry, evicting the oldest when full.
    pub fn push(&self, entry: LogEntry) {
        let Ok(mut entries) = self.inner.entries.lock() else {
            return;
        };
        if entries.len() >= LOG_CAPACITY {
            entries.pop_front();
        }
        entries.push_back(entry);
        self.inner.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// Record an event for `component`, stamping the current time, severity,
    /// session, and (optionally) segment.
    pub fn log(
        &self,
        severity: Severity,
        component: Component,
        segment_id: Option<u64>,
        message: impl AsRef<str>,
    ) {
        let message = redact(message.as_ref());
        let message: String = message.chars().take(MAX_MESSAGE_CHARS).collect();
        let session_id = self
            .inner
            .session_id
            .lock()
            .ok()
            .and_then(|session| session.clone());
        self.push(LogEntry {
            timestamp_ms: now_ms(),
            severity,
            component,
            session_id,
            segment_id,
            message,
        });
    }

    /// Start a new session: reset the buffer and tag later entries with it.
    pub fn begin_session(&self, session_id: &str) {
        if let Ok(mut entries) = self.inner.entries.lock() {
            entries.clear();
        }
        if let Ok(mut session) = self.inner.session_id.lock() {
            *session = Some(session_id.to_owned());
        }
        self.inner.cleared.store(false, Ordering::Relaxed);
        self.inner.generation.fetch_add(1, Ordering::Relaxed);
    }

    /// Forget the session tag (after Stop).
    pub fn end_session(&self) {
        if let Ok(mut session) = self.inner.session_id.lock() {
            *session = None;
        }
    }

    /// Increments whenever entries change; the UI compares it to repaint only
    /// when something new arrived.
    pub fn generation(&self) -> u64 {
        self.inner.generation.load(Ordering::Relaxed)
    }

    /// Hide everything logged so far (new entries still appear).
    pub fn clear(&self) {
        self.inner.cleared.store(true, Ordering::Relaxed);
        self.inner.generation.fetch_add(1, Ordering::Relaxed);
    }

    pub fn is_cleared(&self) -> bool {
        self.inner.cleared.load(Ordering::Relaxed)
    }

    /// Snapshot of the retained entries, oldest first.
    pub fn entries(&self) -> Vec<LogEntry> {
        self.inner
            .entries
            .lock()
            .map(|entries| entries.iter().cloned().collect())
            .unwrap_or_default()
    }

    /// Entries matching the console filters, oldest first.
    pub fn filtered(
        &self,
        severity: SeverityFilter,
        component: Option<Component>,
    ) -> Vec<LogEntry> {
        self.entries()
            .into_iter()
            .filter(|entry| severity.matches(entry.severity))
            .filter(|entry| component.is_none_or(|wanted| entry.component == wanted))
            .collect()
    }
}

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or_default()
}

/// Status of one pipeline component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentStatus {
    /// Never seen activity this run.
    Waiting,
    /// Events are arriving normally.
    Active,
    /// The last event was a warning or an error.
    Error,
    /// The component is gone (extension/bridge disconnected, helper dead).
    Disconnected,
}

impl ComponentStatus {
    pub fn label(self) -> &'static str {
        match self {
            ComponentStatus::Waiting => "Waiting",
            ComponentStatus::Active => "Active",
            ComponentStatus::Error => "Error",
            ComponentStatus::Disconnected => "Disconnected",
        }
    }
}

/// Live state for one component, derived only from observed events.
#[derive(Debug, Clone)]
pub struct ComponentHealth {
    pub component: Component,
    pub status: ComponentStatus,
    pub last_activity: Option<Instant>,
    pub events: u64,
    pub last_error: Option<String>,
}

/// Derives per-component health from the log stream.
///
/// This is a fold over real entries, not a separate source of truth: a
/// component is Active only because an event from it was logged.
#[derive(Debug, Default)]
pub struct PipelineMonitor {
    health: Vec<ComponentHealth>,
    last_seen_generation: u64,
}

impl PipelineMonitor {
    pub fn new() -> Self {
        Self {
            health: Component::ALL
                .iter()
                .map(|&component| ComponentHealth {
                    component,
                    status: ComponentStatus::Waiting,
                    last_activity: None,
                    events: 0,
                    last_error: None,
                })
                .collect(),
            last_seen_generation: 0,
        }
    }

    pub fn health(&self) -> &[ComponentHealth] {
        &self.health
    }

    pub fn get(&self, component: Component) -> &ComponentHealth {
        &self.health[Component::ALL
            .iter()
            .position(|&c| c == component)
            .unwrap_or(Component::ALL.len() - 1)]
    }

    /// Fold newly logged entries into the statuses. Cheap when nothing is new.
    pub fn refresh(&mut self, sink: &LogSink) {
        let generation = sink.generation();
        if generation == self.last_seen_generation {
            return;
        }
        self.last_seen_generation = generation;
        let now = Instant::now();
        for entry in sink.entries() {
            let Some(health) = self
                .health
                .iter_mut()
                .find(|health| health.component == entry.component)
            else {
                continue;
            };
            health.events += 1;
            health.last_activity = Some(now);
            match entry.severity {
                Severity::Error => {
                    health.status = ComponentStatus::Error;
                    health.last_error = Some(entry.message.clone());
                }
                Severity::Warning => {
                    if health.status != ComponentStatus::Error {
                        health.status = ComponentStatus::Error;
                        health.last_error = Some(entry.message.clone());
                    }
                }
                Severity::Info => {
                    if health.status != ComponentStatus::Error {
                        health.status = ComponentStatus::Active;
                    }
                }
            }
        }
        if sink.is_cleared() {
            // A cleared console starts a fresh picture; counts reset so the
            // row reflects what is visible, not stale history.
            for health in &mut self.health {
                health.events = 0;
                health.last_error = None;
                if health.status == ComponentStatus::Error {
                    health.status = ComponentStatus::Waiting;
                }
            }
        }
    }

    /// Force a component's state from an authoritative source (bridge or
    /// extension connectivity), overriding the log-derived guess.
    pub fn set_status(&mut self, component: Component, status: ComponentStatus) {
        if let Some(health) = self
            .health
            .iter_mut()
            .find(|health| health.component == component)
        {
            health.status = status;
        }
    }
}

/// Console presentation state shared by the view and its tests.
#[derive(Debug, Clone)]
pub struct ConsoleState {
    pub severity: SeverityFilter,
    pub component: Option<Component>,
    /// Auto-scroll to the newest entry unless the user paused it.
    pub auto_scroll: bool,
    /// A short-lived confirmation ("Copied!", "Exported").
    pub notice: Option<(String, Instant)>,
}

impl Default for ConsoleState {
    fn default() -> Self {
        Self {
            severity: SeverityFilter::All,
            component: None,
            auto_scroll: true,
            notice: None,
        }
    }
}

impl ConsoleState {
    /// Whether a notice is still visible.
    pub fn notice_text(&self) -> Option<&str> {
        self.notice.as_ref().and_then(|(text, until)| {
            if Instant::now() < *until {
                Some(text.as_str())
            } else {
                None
            }
        })
    }

    /// Show a confirmation for a short while.
    pub fn flash(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now() + Duration::from_millis(1500)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(severity: Severity, component: Component, message: &str) -> LogEntry {
        LogEntry {
            timestamp_ms: 1_700_000_000_123,
            severity,
            component,
            session_id: Some("session-1-0".to_owned()),
            segment_id: Some(42),
            message: message.to_owned(),
        }
    }

    #[test]
    fn buffer_is_bounded_and_keeps_newest() {
        let sink = LogSink::new();
        for index in 0..LOG_CAPACITY + 10 {
            sink.push(entry(Severity::Info, Component::Audio, &format!("e{index}")));
        }
        let entries = sink.entries();
        assert_eq!(entries.len(), LOG_CAPACITY);
        assert_eq!(entries.last().unwrap().message, format!("e{}", LOG_CAPACITY + 9));
    }

    #[test]
    fn filters_apply_to_severity_and_component() {
        let sink = LogSink::new();
        sink.push(entry(Severity::Info, Component::Audio, "a"));
        sink.push(entry(Severity::Warning, Component::Vad, "b"));
        sink.push(entry(Severity::Error, Component::Stt, "c"));
        assert_eq!(sink.filtered(SeverityFilter::All, None).len(), 3);
        assert_eq!(sink.filtered(SeverityFilter::Error, None).len(), 1);
        assert_eq!(
            sink.filtered(SeverityFilter::All, Some(Component::Vad)).len(),
            1
        );
    }

    #[test]
    fn secrets_are_redacted() {
        let text = "token 9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08 sent";
        let redacted = redact(text);
        assert!(!redacted.contains("9f86d081"));
        assert!(redacted.contains("[redacted]"));
        assert!(redacted.contains("sent"));
    }

    #[test]
    fn normal_words_and_ids_survive_redaction() {
        let text = "segment #42 sent to helper in 12ms (stt-23489.sock)";
        assert_eq!(redact(text), text);
    }

    #[test]
    fn line_contains_every_structured_field() {
        let line = entry(Severity::Warning, Component::Ipc, "backlog").line();
        assert!(line.contains("WARN"));
        assert!(line.contains("IPC"));
        assert!(line.contains("session=session-1-0"));
        assert!(line.contains("segment=#42"));
        assert!(line.contains("backlog"));
        assert!(line.starts_with(|c: char| c.is_ascii_digit()));
    }

    #[test]
    fn monitor_marks_components_from_real_events_only() {
        let sink = LogSink::new();
        let mut monitor = PipelineMonitor::new();
        monitor.refresh(&sink);
        assert_eq!(
            monitor.get(Component::Audio).status,
            ComponentStatus::Waiting,
            "nothing logged yet: no component may claim activity"
        );
        sink.push(entry(Severity::Info, Component::Audio, "frame"));
        monitor.refresh(&sink);
        assert_eq!(monitor.get(Component::Audio).status, ComponentStatus::Active);
        assert_eq!(monitor.get(Component::Audio).events, 1);
        sink.push(entry(Severity::Error, Component::Stt, "decode failed"));
        monitor.refresh(&sink);
        assert_eq!(monitor.get(Component::Stt).status, ComponentStatus::Error);
        assert_eq!(
            monitor.get(Component::Stt).last_error.as_deref(),
            Some("decode failed")
        );
        assert_eq!(monitor.get(Component::Vad).status, ComponentStatus::Waiting);
    }

    #[test]
    fn session_tagging_and_clearing() {
        let sink = LogSink::new();
        sink.begin_session("session-9-1");
        sink.log(Severity::Info, Component::Audio, None, "frame");
        assert_eq!(
            sink.entries().last().unwrap().session_id.as_deref(),
            Some("session-9-1")
        );
        sink.clear();
        assert!(sink.is_cleared());
        sink.end_session();
        sink.log(Severity::Info, Component::Audio, None, "frame");
        assert_eq!(sink.entries().last().unwrap().session_id, None);
    }

    #[test]
    fn console_notice_expires() {
        let mut state = ConsoleState::default();
        state.flash("Copied!");
        assert_eq!(state.notice_text(), Some("Copied!"));
        state.notice = Some(("Copied!".to_owned(), Instant::now()));
        assert_eq!(state.notice_text(), None);
    }
}
