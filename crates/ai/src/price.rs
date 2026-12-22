//! A model's list price, for the cost of the calls (Arq 7.1, RF31).

use crate::classifier::TokenUsage;
use crate::config::Model;

/// A model's list price in US dollars per million tokens (Arq 7.1).
/// Thinking is billed as output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    /// Per million input tokens.
    pub input: f64,
    /// Per million output and thinking tokens.
    pub output: f64,
}

impl Price {
    /// The price the architecture lists for the model.
    pub const fn of(model: Model) -> Self {
        match model {
            Model::Flash35Lite => Self {
                input: 0.30,
                output: 2.50,
            },
            Model::Flash25Lite => Self {
                input: 0.10,
                output: 0.40,
            },
        }
    }

    /// The list price of a reference model (Google's announcement of
    /// Gemini 3.5 Flash, May 2026).
    #[cfg(feature = "reference-model")]
    pub const fn reference(model: crate::gemini::ReferenceModel) -> Self {
        match model {
            crate::gemini::ReferenceModel::Flash35 => Self {
                input: 1.50,
                output: 9.00,
            },
        }
    }

    /// The cost of the tokens, in US dollars.
    pub fn cost(self, usage: TokenUsage) -> f64 {
        let input = usage.input as f64 * self.input;
        let output = (usage.output + usage.thinking) as f64 * self.output;
        (input + output) / 1_000_000.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thinking_is_billed_as_output() {
        let price = Price::of(Model::Flash35Lite);
        let usage = TokenUsage {
            input: 1_000_000,
            output: 500_000,
            thinking: 500_000,
        };
        assert!((price.cost(usage) - 2.80).abs() < 1e-9);
    }
}
