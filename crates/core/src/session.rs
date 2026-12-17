//! Session lifecycle state machine and status types.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::ids::SessionId;

/// Lifecycle state of the local AI engine (SPEC §13.8, rust skill §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineStatus {
    /// Nothing has been started yet.
    Idle,
    /// Workers are being spawned and models loaded.
    Starting,
    /// Capture and inference are active.
    Running,
    /// Capture is suspended but the session is retained.
    Paused,
    /// Workers are shutting down.
    Stopping,
    /// The session ended cleanly.
    Stopped,
    /// Startup or a worker failed; the message explains why.
    Failed,
}

/// Connection state of the browser presentation client (SPEC §11.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserConnectionStatus {
    /// No extension has connected.
    #[default]
    Disconnected,
    /// An extension is completing the pairing handshake.
    Pairing,
    /// An authenticated extension is receiving subtitles.
    Connected,
    /// The connection dropped; the client is retrying.
    Reconnecting,
    /// Authentication was refused.
    AuthenticationFailed,
    /// The paired session expired and must be re-established.
    SessionExpired,
}

impl BrowserConnectionStatus {
    pub fn is_connected(self) -> bool {
        matches!(self, BrowserConnectionStatus::Connected)
    }

    pub fn label(self) -> &'static str {
        match self {
            BrowserConnectionStatus::Disconnected => "Waiting for Extension",
            BrowserConnectionStatus::Pairing => "Pairing Extension",
            BrowserConnectionStatus::Connected => "Extension Connected",
            BrowserConnectionStatus::Reconnecting => "Extension Reconnecting",
            BrowserConnectionStatus::AuthenticationFailed => "Extension Auth Failed",
            BrowserConnectionStatus::SessionExpired => "Extension Session Expired",
        }
    }
}

/// Illegal lifecycle transition.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum SessionTransitionError {
    #[error("cannot {action} while the engine is {current:?}")]
    Illegal {
        action: &'static str,
        current: EngineStatus,
    },
}

/// Session state machine.
///
/// Allowed transitions:
///
/// ```text
/// Idle -> Starting -> Running <-> Paused
///              |         |
///              v         v
///           Failed    Stopping -> Stopped
///                          ^
///                    (from Idle/Stopped too)
/// ```
#[derive(Debug, Clone)]
pub struct TranslationSession {
    id: SessionId,
    status: EngineStatus,
    browser: BrowserConnectionStatus,
    failure: Option<String>,
}

impl TranslationSession {
    /// Begin a new session. The session id is supplied by the caller so the
    /// core crate stays free of a random/UUID dependency.
    pub fn start(id: SessionId) -> Result<Self, SessionTransitionError> {
        let mut session = Self {
            id,
            status: EngineStatus::Idle,
            browser: BrowserConnectionStatus::Disconnected,
            failure: None,
        };
        session.transition(EngineStatus::Starting, "start")?;
        Ok(session)
    }

    pub fn id(&self) -> &SessionId {
        &self.id
    }

    pub fn status(&self) -> EngineStatus {
        self.status
    }

    pub fn browser(&self) -> BrowserConnectionStatus {
        self.browser
    }

    /// Failure message, present only in the `Failed` state.
    pub fn failure(&self) -> Option<&str> {
        self.failure.as_deref()
    }

    /// Workers and models are ready; capture and inference may run.
    pub fn mark_running(&mut self) -> Result<(), SessionTransitionError> {
        self.transition(EngineStatus::Running, "mark running")
    }

    pub fn pause(&mut self) -> Result<(), SessionTransitionError> {
        self.transition(EngineStatus::Paused, "pause")
    }

    pub fn resume(&mut self) -> Result<(), SessionTransitionError> {
        self.transition(EngineStatus::Running, "resume")
    }

    pub fn stop(&mut self) -> Result<(), SessionTransitionError> {
        match self.status {
            EngineStatus::Idle | EngineStatus::Stopped => Ok(()),
            EngineStatus::Running | EngineStatus::Paused | EngineStatus::Failed => {
                self.transition(EngineStatus::Stopping, "stop")?;
                self.transition(EngineStatus::Stopped, "finish stopping")
            }
            EngineStatus::Starting => {
                self.transition(EngineStatus::Stopping, "stop")?;
                self.transition(EngineStatus::Stopped, "finish stopping")
            }
            EngineStatus::Stopping => self.transition(EngineStatus::Stopped, "finish stopping"),
        }
    }

    /// Record a failure. Allowed from any non-terminal state.
    pub fn fail(&mut self, message: impl Into<String>) {
        self.failure = Some(message.into());
        self.status = EngineStatus::Failed;
    }

    pub fn set_browser(&mut self, browser: BrowserConnectionStatus) {
        self.browser = browser;
    }

    /// True when subtitle streaming should be active.
    pub fn is_streaming(&self) -> bool {
        self.status == EngineStatus::Running && self.browser.is_connected()
    }

    fn transition(
        &mut self,
        next: EngineStatus,
        action: &'static str,
    ) -> Result<(), SessionTransitionError> {
        if !self.status.can_transition_to(next) {
            return Err(SessionTransitionError::Illegal {
                action,
                current: self.status,
            });
        }
        self.status = next;
        if next != EngineStatus::Failed {
            self.failure = None;
        }
        Ok(())
    }
}

impl EngineStatus {
    /// Whether a transition from `self` to `next` is legal.
    pub fn can_transition_to(self, next: EngineStatus) -> bool {
        use EngineStatus::*;
        matches!(
            (self, next),
            (Idle, Starting | Stopping)
                | (Starting, Running | Stopping | Failed)
                | (Running, Paused | Stopping | Failed)
                | (Paused, Running | Stopping | Failed)
                | (Stopping, Stopped | Failed)
                | (Stopped, Starting | Stopping)
                | (Failed, Starting | Stopping)
        )
    }

    pub fn is_active(self) -> bool {
        matches!(self, EngineStatus::Running | EngineStatus::Paused)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> TranslationSession {
        TranslationSession::start(SessionId::new("s1")).expect("start")
    }

    #[test]
    fn happy_path_start_pause_resume_stop() {
        let mut s = session();
        assert_eq!(s.status(), EngineStatus::Starting);
        s.mark_running().expect("running");
        s.pause().expect("pause");
        s.resume().expect("resume");
        s.stop().expect("stop");
        assert_eq!(s.status(), EngineStatus::Stopped);
    }

    #[test]
    fn cannot_pause_before_running() {
        let mut s = session();
        assert_eq!(
            s.pause(),
            Err(SessionTransitionError::Illegal {
                action: "pause",
                current: EngineStatus::Starting
            })
        );
    }

    #[test]
    fn cannot_resume_unless_paused() {
        let mut s = session();
        s.mark_running().expect("running");
        assert!(s.resume().is_err());
    }

    #[test]
    fn failure_is_recorded_and_recoverable() {
        let mut s = session();
        s.fail("audio device missing");
        assert_eq!(s.status(), EngineStatus::Failed);
        assert_eq!(s.failure(), Some("audio device missing"));
        s.stop().expect("stop from failed");
        assert_eq!(s.status(), EngineStatus::Stopped);
        assert_eq!(s.failure(), None);
    }

    #[test]
    fn streaming_requires_running_and_connected_browser() {
        let mut s = session();
        s.mark_running().expect("running");
        assert!(!s.is_streaming());
        s.set_browser(BrowserConnectionStatus::Connected);
        assert!(s.is_streaming());
        s.pause().expect("pause");
        assert!(!s.is_streaming());
    }
}
