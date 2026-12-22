//! The lowest confidences that let the AI move an email out of sight.

use std::fmt;

use serde::Deserialize;

/// The cutoff when the configuration gives none (RN01, M1-11). It starts
/// conservative and is tuned with the measurements (RF31).
pub const DEFAULT_CUTOFF: f64 = 0.85;

/// The lowest cutoff the configuration may give. Below half, the AI would
/// hide emails it is less sure of than not.
const LOWEST: f64 = 0.5;

/// The AI's confidence an email needs to go to Promoções e avisos or, with
/// no technical sign of a scam, to Perigosos.
///
/// Read from the configuration; each one left out is [`DEFAULT_CUTOFF`]:
///
/// ```
/// use triador_core::triage::Cutoffs;
///
/// let cutoffs: Cutoffs = serde_json::from_str(r#"{ "promotions": 0.9 }"#).unwrap();
/// assert_eq!(cutoffs.promotions(), 0.9);
/// assert_eq!(cutoffs.danger(), 0.85);
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(try_from = "Raw")]
pub struct Cutoffs {
    promotions: f64,
    danger: f64,
}

impl Cutoffs {
    /// Cutoffs given in code. Each must be between 0.5 and 1.
    pub fn new(promotions: f64, danger: f64) -> Result<Self, CutoffError> {
        for value in [promotions, danger] {
            if !(LOWEST..=1.0).contains(&value) {
                return Err(CutoffError);
            }
        }
        Ok(Self { promotions, danger })
    }

    /// The cutoff for Promoções e avisos.
    pub const fn promotions(self) -> f64 {
        self.promotions
    }

    /// The cutoff for Perigosos without a technical sign of a scam.
    pub const fn danger(self) -> f64 {
        self.danger
    }
}

impl Default for Cutoffs {
    fn default() -> Self {
        Self {
            promotions: DEFAULT_CUTOFF,
            danger: DEFAULT_CUTOFF,
        }
    }
}

/// A cutoff outside 0.5 to 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutoffError;

impl fmt::Display for CutoffError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a cutoff must be between {LOWEST} and 1")
    }
}

impl std::error::Error for CutoffError {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default = "default_cutoff")]
    promotions: f64,
    #[serde(default = "default_cutoff")]
    danger: f64,
}

const fn default_cutoff() -> f64 {
    DEFAULT_CUTOFF
}

impl TryFrom<Raw> for Cutoffs {
    type Error = CutoffError;

    fn try_from(raw: Raw) -> Result<Self, Self::Error> {
        Self::new(raw.promotions, raw.danger)
    }
}
