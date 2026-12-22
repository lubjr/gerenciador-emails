//! The rules that turn the AI's answer into the decision (Arq 6.2).

use super::{Cutoffs, Decision, Layer, Signal};
use crate::category::{Category, EmailKind};

/// The reason when the AI's answer can't be used. The same words the AI
/// port uses, without "incerteza" (RN05).
const UNCLEAR: &str = "A IA não deu uma resposta clara, então o e-mail fica à vista.";

/// What the AI answered about one email.
#[derive(Clone, PartialEq)]
pub enum AiAnswer {
    /// An answer that follows the schema.
    Usable {
        /// The category the AI chose.
        category: Category,
        /// How sure it is, from 0 to 1.
        confidence: f64,
        /// Its reason, which may quote the email.
        reason: String,
        /// The kind of email.
        kind: EmailKind,
    },
    /// The answer was blocked, cut off or broke the schema.
    Unusable,
}

/// The reason may quote the email, so it is kept out of `Debug`.
impl std::fmt::Debug for AiAnswer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Usable {
                category,
                confidence,
                reason,
                kind,
            } => f
                .debug_struct("Usable")
                .field("category", category)
                .field("confidence", confidence)
                .field("reason", &crate::sensitive::Sensitive::new(reason))
                .field("kind", kind)
                .finish(),
            Self::Unusable => f.write_str("Unusable"),
        }
    }
}

/// Decides where the email goes from the AI's answer and the signals of the
/// earlier layers. In any doubt, the email stays in sight (RN01):
///
/// - Perigosos needs a technical sign of a scam, or a confidence of at
///   least the cutoff with no protected subject. A technical sign wins over
///   everything, "sempre importante" included (RN03), because a fake bill
///   is the most common scam (Arq 6.2).
/// - Promoções e avisos needs a confidence of at least the cutoff, no
///   sign of importance (RN01) and no technical sign of a scam. A protected
///   subject is a sign of importance, so it never goes there (RN10).
/// - Importante stays Importante, unless there is a technical sign of a
///   scam: a fake bill the AI took for a real one then goes to Vale uma
///   olhada, never to Importante nor to Promoções e avisos.
/// - Everything else that would leave the inbox goes to Vale uma olhada,
///   and so does an answer that can't be used.
pub fn decide_with_ai(answer: AiAnswer, signals: &[Signal], cutoffs: Cutoffs) -> Decision {
    let AiAnswer::Usable {
        category,
        confidence,
        reason,
        kind,
    } = answer
    else {
        return unclear();
    };
    if !(0.0..=1.0).contains(&confidence) {
        return unclear();
    }
    let important = signals.iter().any(Signal::is_importance);
    let protected = signals.iter().any(Signal::is_protected);
    let scam = signals.iter().any(Signal::is_technical_scam);
    let category = match category {
        Category::Perigosos if scam || (confidence >= cutoffs.danger() && !protected) => {
            Category::Perigosos
        }
        Category::PromocoesEAvisos if confidence >= cutoffs.promotions() && !important && !scam => {
            Category::PromocoesEAvisos
        }
        Category::Importante if !scam => Category::Importante,
        Category::Importante
        | Category::ValeUmaOlhada
        | Category::PromocoesEAvisos
        | Category::Perigosos => Category::ValeUmaOlhada,
    };
    Decision {
        category,
        layer: Layer::Ai,
        confidence: Some(confidence),
        reason,
        kind,
        code: false,
    }
}

fn unclear() -> Decision {
    Decision {
        category: Category::ValeUmaOlhada,
        layer: Layer::Ai,
        confidence: None,
        reason: UNCLEAR.to_owned(),
        kind: EmailKind::Outro,
        code: false,
    }
}
