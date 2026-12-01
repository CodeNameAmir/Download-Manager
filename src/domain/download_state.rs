use std::fmt;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::domain::errors::DomainError;

/// Lifecycle state of a download item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DownloadState {
    Queued,
    Preparing,
    Downloading,
    Pausing,
    Paused,
    Retrying,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadState {
    /// Returns the canonical lowercase string representation of this state.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Preparing => "preparing",
            Self::Downloading => "downloading",
            Self::Pausing => "pausing",
            Self::Paused => "paused",
            Self::Retrying => "retrying",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Returns a human-readable, capitalized state label for display in the UI.
    pub fn display_name(&self) -> &'static str {
        match self {
            Self::Queued => "Queued",
            Self::Preparing => "Preparing",
            Self::Downloading => "Downloading",
            Self::Pausing => "Pausing",
            Self::Paused => "Paused",
            Self::Retrying => "Retrying",
            Self::Completed => "Completed",
            Self::Failed => "Failed",
            Self::Cancelled => "Cancelled",
        }
    }

    /// Returns `true` if the download is currently in an active/in-flight state.
    pub fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Preparing | Self::Downloading | Self::Pausing | Self::Retrying
        )
    }

    /// Returns `true` if the download has reached a terminal state and cannot transition further.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Completed | Self::Cancelled)
    }

    /// Checks whether transitioning from `self` to `next` is permitted by the state machine.
    pub fn can_transition_to(&self, next: DownloadState) -> bool {
        match self {
            Self::Completed | Self::Cancelled => false,
            Self::Failed => matches!(next, Self::Queued | Self::Preparing | Self::Cancelled),
            Self::Paused => matches!(next, Self::Queued | Self::Preparing | Self::Cancelled),
            Self::Downloading => matches!(
                next,
                Self::Pausing
                    | Self::Paused
                    | Self::Retrying
                    | Self::Completed
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Pausing => matches!(
                next,
                Self::Paused | Self::Completed | Self::Failed | Self::Cancelled
            ),
            Self::Preparing => matches!(
                next,
                Self::Downloading
                    | Self::Pausing
                    | Self::Paused
                    | Self::Retrying
                    | Self::Failed
                    | Self::Cancelled
            ),
            Self::Queued => matches!(next, Self::Preparing | Self::Paused | Self::Cancelled),
            Self::Retrying => matches!(
                next,
                Self::Preparing
                    | Self::Downloading
                    | Self::Pausing
                    | Self::Paused
                    | Self::Failed
                    | Self::Cancelled
            ),
        }
    }

    /// Attempts to transition `self` to `next`, returning an error if the transition is invalid.
    pub fn transition_to(&mut self, next: DownloadState) -> Result<(), DomainError> {
        if self.can_transition_to(next) {
            *self = next;
            Ok(())
        } else {
            Err(DomainError::InvalidStateTransition {
                from: *self,
                to: next,
            })
        }
    }
}

impl fmt::Display for DownloadState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for DownloadState {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "queued" => Ok(Self::Queued),
            "preparing" => Ok(Self::Preparing),
            "downloading" => Ok(Self::Downloading),
            "pausing" => Ok(Self::Pausing),
            "paused" => Ok(Self::Paused),
            "retrying" => Ok(Self::Retrying),
            "completed" => Ok(Self::Completed),
            "failed" => Ok(Self::Failed),
            "cancelled" => Ok(Self::Cancelled),
            other => Err(DomainError::ValidationError(format!(
                "unknown download state: '{other}'"
            ))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL_STATES: [DownloadState; 9] = [
        DownloadState::Queued,
        DownloadState::Preparing,
        DownloadState::Downloading,
        DownloadState::Pausing,
        DownloadState::Paused,
        DownloadState::Retrying,
        DownloadState::Completed,
        DownloadState::Failed,
        DownloadState::Cancelled,
    ];

    #[test]
    fn terminal_states_cannot_transition() {
        for terminal in [DownloadState::Completed, DownloadState::Cancelled] {
            assert!(terminal.is_terminal());
            assert!(!terminal.is_active());
            for target in ALL_STATES {
                assert!(
                    !terminal.can_transition_to(target),
                    "{terminal} should not transition to {target}"
                );
                let mut state = terminal;
                assert!(state.transition_to(target).is_err());
                assert_eq!(state, terminal);
            }
        }
    }

    #[test]
    fn active_and_terminal_flags() {
        assert!(DownloadState::Preparing.is_active());
        assert!(DownloadState::Downloading.is_active());
        assert!(DownloadState::Pausing.is_active());
        assert!(DownloadState::Retrying.is_active());

        assert!(!DownloadState::Queued.is_active());
        assert!(!DownloadState::Paused.is_active());
        assert!(!DownloadState::Failed.is_active());
        assert!(!DownloadState::Completed.is_active());
        assert!(!DownloadState::Cancelled.is_active());

        for non_terminal in [
            DownloadState::Queued,
            DownloadState::Preparing,
            DownloadState::Downloading,
            DownloadState::Pausing,
            DownloadState::Paused,
            DownloadState::Retrying,
            DownloadState::Failed,
        ] {
            assert!(!non_terminal.is_terminal());
        }
    }

    #[test]
    fn queued_transitions() {
        assert!(DownloadState::Queued.can_transition_to(DownloadState::Preparing));
        assert!(DownloadState::Queued.can_transition_to(DownloadState::Paused));
        assert!(DownloadState::Queued.can_transition_to(DownloadState::Cancelled));
        assert!(!DownloadState::Queued.can_transition_to(DownloadState::Downloading));
        assert!(!DownloadState::Queued.can_transition_to(DownloadState::Completed));
        assert!(!DownloadState::Queued.can_transition_to(DownloadState::Failed));
        assert!(!DownloadState::Queued.can_transition_to(DownloadState::Queued));
    }

    #[test]
    fn preparing_transitions() {
        for valid in [
            DownloadState::Downloading,
            DownloadState::Pausing,
            DownloadState::Paused,
            DownloadState::Retrying,
            DownloadState::Failed,
            DownloadState::Cancelled,
        ] {
            assert!(DownloadState::Preparing.can_transition_to(valid));
        }
        for invalid in [
            DownloadState::Queued,
            DownloadState::Preparing,
            DownloadState::Completed,
        ] {
            assert!(!DownloadState::Preparing.can_transition_to(invalid));
        }
    }

    #[test]
    fn downloading_transitions() {
        for valid in [
            DownloadState::Pausing,
            DownloadState::Paused,
            DownloadState::Retrying,
            DownloadState::Completed,
            DownloadState::Failed,
            DownloadState::Cancelled,
        ] {
            assert!(DownloadState::Downloading.can_transition_to(valid));
        }
        for invalid in [
            DownloadState::Queued,
            DownloadState::Preparing,
            DownloadState::Downloading,
        ] {
            assert!(!DownloadState::Downloading.can_transition_to(invalid));
        }
    }

    #[test]
    fn pausing_transitions() {
        for valid in [
            DownloadState::Paused,
            DownloadState::Completed,
            DownloadState::Failed,
            DownloadState::Cancelled,
        ] {
            assert!(DownloadState::Pausing.can_transition_to(valid));
        }
        for invalid in [
            DownloadState::Queued,
            DownloadState::Preparing,
            DownloadState::Downloading,
            DownloadState::Pausing,
            DownloadState::Retrying,
        ] {
            assert!(!DownloadState::Pausing.can_transition_to(invalid));
        }
    }

    #[test]
    fn paused_and_failed_transitions() {
        for source in [DownloadState::Paused, DownloadState::Failed] {
            for valid in [
                DownloadState::Queued,
                DownloadState::Preparing,
                DownloadState::Cancelled,
            ] {
                assert!(source.can_transition_to(valid));
            }
            for invalid in [
                DownloadState::Downloading,
                DownloadState::Pausing,
                DownloadState::Paused,
                DownloadState::Retrying,
                DownloadState::Completed,
                DownloadState::Failed,
            ] {
                assert!(!source.can_transition_to(invalid));
            }
        }
    }

    #[test]
    fn retrying_transitions() {
        for valid in [
            DownloadState::Preparing,
            DownloadState::Downloading,
            DownloadState::Pausing,
            DownloadState::Paused,
            DownloadState::Failed,
            DownloadState::Cancelled,
        ] {
            assert!(DownloadState::Retrying.can_transition_to(valid));
        }
        for invalid in [
            DownloadState::Queued,
            DownloadState::Retrying,
            DownloadState::Completed,
        ] {
            assert!(!DownloadState::Retrying.can_transition_to(invalid));
        }
    }

    #[test]
    fn transition_to_mutates_on_success() {
        let mut state = DownloadState::Queued;
        assert!(state.transition_to(DownloadState::Preparing).is_ok());
        assert_eq!(state, DownloadState::Preparing);

        assert!(state.transition_to(DownloadState::Downloading).is_ok());
        assert_eq!(state, DownloadState::Downloading);

        assert!(state.transition_to(DownloadState::Completed).is_ok());
        assert_eq!(state, DownloadState::Completed);

        let err = state.transition_to(DownloadState::Queued).unwrap_err();
        assert!(matches!(
            err,
            DomainError::InvalidStateTransition {
                from: DownloadState::Completed,
                to: DownloadState::Queued
            }
        ));
    }

    #[test]
    fn display_from_str_and_serde_roundtrip() {
        for state in ALL_STATES {
            let s = state.as_str();
            assert_eq!(state.to_string(), s);
            assert_eq!(state.display_name().to_ascii_lowercase(), s);
            assert_eq!(DownloadState::from_str(s).unwrap(), state);
            assert_eq!(
                DownloadState::from_str(&s.to_ascii_uppercase()).unwrap(),
                state
            );

            let json = serde_json::to_string(&state).unwrap();
            let parsed: DownloadState = serde_json::from_str(&json).unwrap();
            assert_eq!(parsed, state);
        }

        assert!(DownloadState::from_str("unknown").is_err());
    }
}
