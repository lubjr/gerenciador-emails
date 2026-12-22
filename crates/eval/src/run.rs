//! Runs the AI layer alone over the base (M1-11).
//!
//! Each case goes to the classifier with its sender, its subject and the
//! start of its text, with no signals from the other layers. A full quota
//! or an unavailable provider is tried again a few times; wrong settings
//! and a refused credential stop the run at once, since trying again
//! would not help.

use std::time::Duration;

use triador_ai::{Classification, Classifier, ClassifyError, Input};

use crate::base::{Case, Category};

/// How long to wait before trying a case again.
#[derive(Debug, Clone, Copy)]
pub struct Retry {
    /// Tries per case, the first one included.
    pub tries: u32,
    /// The wait after a full quota, when the provider does not say.
    pub quota_wait: Duration,
    /// The first wait after an unavailable provider. It doubles each time.
    pub unavailable_wait: Duration,
}

impl Default for Retry {
    fn default() -> Self {
        Self {
            tries: 4,
            quota_wait: Duration::from_secs(10),
            unavailable_wait: Duration::from_secs(2),
        }
    }
}

/// What the classifier said about one case.
#[derive(Debug, Clone)]
pub struct Outcome {
    /// The case's ID in the base.
    pub id: String,
    /// The category the case should land in.
    pub expected: Category,
    /// Whether the client finds it useful.
    pub useful: bool,
    /// Left out of the targets.
    pub doubtful: bool,
    /// The classifier's answer.
    pub classification: Classification,
}

/// Why the run stopped before the end.
#[derive(Debug)]
pub struct Stopped {
    /// The case being classified.
    pub case: String,
    /// The classifier's error.
    pub error: ClassifyError,
}

impl std::fmt::Display for Stopped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "stopped at case {}: {}", self.case, self.error)
    }
}

impl std::error::Error for Stopped {}

/// The classifier's input for a case: a full email's facts, with its
/// domain, SPF, DKIM and snippet (M3-10), or a short case's sender,
/// subject and preview.
pub fn input(case: &Case) -> Input {
    if let Some(facts) = case.facts() {
        return Input::from_facts(&facts);
    }
    Input::new(
        case.sender.as_str(),
        case.subject.as_str(),
        case.preview.as_deref().unwrap_or(""),
    )
}

/// Classifies every case, in order.
pub async fn evaluate<C: Classifier>(
    classifier: &C,
    cases: &[Case],
    retry: Retry,
) -> Result<Vec<Outcome>, Stopped> {
    let mut outcomes = Vec::with_capacity(cases.len());
    for case in cases {
        let classification = classify(classifier, case, retry)
            .await
            .map_err(|error| Stopped {
                case: case.id.clone(),
                error,
            })?;
        outcomes.push(Outcome {
            id: case.id.clone(),
            expected: case.expected,
            useful: case.useful,
            doubtful: case.doubtful,
            classification,
        });
    }
    Ok(outcomes)
}

/// Classifies one case, trying again after a full quota or an unavailable
/// provider.
pub async fn classify<C: Classifier>(
    classifier: &C,
    case: &Case,
    retry: Retry,
) -> Result<Classification, ClassifyError> {
    classify_input(classifier, &input(case), retry).await
}

/// Classifies one input, trying again after a full quota or an unavailable
/// provider.
pub async fn classify_input<C: Classifier>(
    classifier: &C,
    input: &Input,
    retry: Retry,
) -> Result<Classification, ClassifyError> {
    let mut unavailable_wait = retry.unavailable_wait;
    let mut tries = 1;
    loop {
        let wait = match classifier.classify(input).await {
            Ok(classification) => return Ok(classification),
            Err(error) if tries >= retry.tries => return Err(error),
            Err(ClassifyError::QuotaExceeded { retry_after }) => {
                retry_after.unwrap_or(retry.quota_wait)
            }
            Err(ClassifyError::Unavailable) => {
                let wait = unavailable_wait;
                unavailable_wait *= 2;
                wait
            }
            Err(error) => return Err(error),
        };
        tries += 1;
        tokio::time::sleep(wait).await;
    }
}

/// The regions tried, in order, and what each answered.
#[derive(Debug, Default)]
pub struct RegionCheck<R> {
    /// The regions where the model did not answer, with the error.
    pub refused: Vec<(R, ClassifyError)>,
    /// The first region where it answered.
    pub chosen: Option<R>,
}

/// Finds the first region where the model answers, by classifying `probe`
/// there. A region that answers 400 or 404 does not offer the model (or the
/// settings are wrong there), so the next one is tried. Any other error
/// stops the search, since the next region would fail the same way.
pub async fn choose_region<R: Copy, C: Classifier>(
    regions: &[R],
    make: impl Fn(R) -> Result<C, ClassifyError>,
    probe: &Case,
    retry: Retry,
) -> Result<(RegionCheck<R>, Option<C>), ClassifyError> {
    let mut check = RegionCheck {
        refused: Vec::new(),
        chosen: None,
    };
    for &region in regions {
        let classifier = make(region)?;
        match classify(&classifier, probe, retry).await {
            Ok(_) => {
                check.chosen = Some(region);
                return Ok((check, Some(classifier)));
            }
            Err(error) if error.is_configuration() => check.refused.push((region, error)),
            Err(error) => return Err(error),
        }
    }
    Ok((check, None))
}

#[cfg(test)]
mod tests;
