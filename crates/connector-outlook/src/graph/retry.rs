//! How long to wait before trying a throttled or unavailable call again.

use std::time::Duration;

/// Retry rules for 429 and 503 answers.
///
/// Each wait is at least what `Retry-After` asked for and at least double
/// the one before, so a call that keeps failing backs off harder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryPolicy {
    /// Tries in total, the first one included.
    pub max_attempts: u32,
    /// The wait after the first failed try, when Graph does not ask for more.
    pub first_delay: Duration,
    /// The longest wait. A `Retry-After` beyond it ends the retries, and the
    /// error carries it so the caller can try again later.
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 5,
            first_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(60),
        }
    }
}

impl RetryPolicy {
    /// The wait after try number `attempt` (counted from 1) failed, or `None`
    /// when it is time to give up.
    pub fn wait(&self, attempt: u32, retry_after: Option<Duration>) -> Option<Duration> {
        if attempt >= self.max_attempts {
            return None;
        }
        let asked = retry_after.unwrap_or_default();
        if asked > self.max_delay {
            return None;
        }
        let doubled = self
            .first_delay
            .saturating_mul(2u32.saturating_pow(attempt - 1))
            .min(self.max_delay);
        Some(doubled.max(asked))
    }
}
