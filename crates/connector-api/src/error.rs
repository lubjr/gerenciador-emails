//! Errors every mail connector reports in the same terms.

use std::error::Error;
use std::fmt;
use std::time::Duration;

/// Why a connector call failed.
///
/// More cases may come with other providers, so match with a wildcard arm.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConnectorError {
    /// The provider asked to slow down. Retry after `retry_after` when it
    /// says how long to wait.
    RateLimited {
        /// How long the provider asked to wait, when it said.
        retry_after: Option<Duration>,
    },
    /// The message or folder no longer exists at the provider.
    NotFound,
    /// The provider could not be reached.
    Offline,
    /// The sign-in is gone or was refused: the person has to sign in again.
    SignInNeeded,
    /// The delta cursor expired. Read the folder again from the start,
    /// passing no cursor.
    CursorExpired,
    /// Deleting for good is off in this build: it was made without the
    /// `permanent-delete` feature, as every alpha build is.
    DeleteDisabled,
    /// The provider answered something the connector does not handle. The
    /// text says what, without any message content.
    Unexpected(String),
}

impl fmt::Display for ConnectorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RateLimited {
                retry_after: Some(wait),
            } => write!(
                f,
                "the mail provider asked to retry in {} s",
                wait.as_secs()
            ),
            Self::RateLimited { retry_after: None } => {
                f.write_str("the mail provider asked to slow down")
            }
            Self::NotFound => f.write_str("the message or folder was not found"),
            Self::Offline => f.write_str("the mail provider could not be reached"),
            Self::SignInNeeded => f.write_str("the mail account has to be signed in again"),
            Self::CursorExpired => {
                f.write_str("the change cursor expired: the folder has to be read again")
            }
            Self::DeleteDisabled => f.write_str("deleting for good is turned off in this version"),
            Self::Unexpected(what) => write!(f, "unexpected answer from the mail provider: {what}"),
        }
    }
}

impl Error for ConnectorError {}

/// Result of a connector call.
pub type ConnectorResult<T> = Result<T, ConnectorError>;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_message_says_how_long_to_wait() {
        let error = ConnectorError::RateLimited {
            retry_after: Some(Duration::from_secs(2)),
        };

        assert_eq!(error.to_string(), "the mail provider asked to retry in 2 s");
    }

    #[test]
    fn every_case_has_a_message() {
        let cases = [
            ConnectorError::RateLimited { retry_after: None },
            ConnectorError::NotFound,
            ConnectorError::Offline,
            ConnectorError::SignInNeeded,
            ConnectorError::CursorExpired,
            ConnectorError::DeleteDisabled,
            ConnectorError::Unexpected("status 400".into()),
        ];

        for case in cases {
            assert!(!case.to_string().is_empty());
        }
    }
}
