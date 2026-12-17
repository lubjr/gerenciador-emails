//! Why a Graph call failed.

use std::error::Error;
use std::fmt;
use std::time::Duration;

/// Why a Graph call failed. Only status codes and Graph's error codes are
/// kept: never a URL, a body or a token.
#[derive(Debug)]
#[non_exhaustive]
pub enum GraphError {
    /// Still throttled (429) when the retries ran out.
    Throttled {
        /// Tries made, the first one included.
        attempts: u32,
        /// The last wait Graph asked for, when it said.
        retry_after: Option<Duration>,
    },
    /// Still unavailable (503 or 504) when the retries ran out.
    Unavailable {
        /// Tries made, the first one included.
        attempts: u32,
    },
    /// The item does not exist (404).
    NotFound,
    /// The access token was refused (401).
    Unauthorized,
    /// Any other error status, with Graph's error code when it sent one.
    Status {
        /// The HTTP status.
        status: u16,
        /// Graph's `error.code`, such as `ErrorAccessDenied`.
        code: Option<String>,
    },
    /// The path would leave the Graph address.
    InvalidPath,
    /// Graph could not be reached.
    Network(reqwest::Error),
    /// The answer was not what Graph sends.
    BadAnswer(String),
}

impl fmt::Display for GraphError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Throttled { attempts, .. } => {
                write!(f, "Graph was still throttling (429) after {attempts} tries")
            }
            Self::Unavailable { attempts } => {
                write!(
                    f,
                    "Graph was still unavailable (503 or 504) after {attempts} tries"
                )
            }
            Self::NotFound => f.write_str("Graph did not find the item (404)"),
            Self::Unauthorized => f.write_str("Graph refused the access token (401)"),
            Self::Status {
                status,
                code: Some(code),
            } => write!(f, "Graph answered {status} ({code})"),
            Self::Status { status, code: None } => write!(f, "Graph answered {status}"),
            Self::InvalidPath => f.write_str("the path does not stay inside Graph"),
            Self::Network(_) => f.write_str("Graph could not be reached"),
            Self::BadAnswer(why) => write!(f, "unexpected answer from Graph: {why}"),
        }
    }
}

impl Error for GraphError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Network(error) => Some(error),
            _ => None,
        }
    }
}
