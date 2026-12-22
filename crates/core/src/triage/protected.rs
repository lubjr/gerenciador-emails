//! Layer 3: protected subjects and access codes (RN10, RN11, D21, D22,
//! Arq 6.1).
//!
//! An email whose subject, or the start of its text, has one of the
//! expressions of `patterns.txt`, outside the bits of a promotion that
//! the file lists, is protected: payments, bills, invoices,
//! PIX and cost alerts; an action on the person's account, such as a new
//! sign-in, a changed password or a domain about to expire. A protected
//! email goes to Importante and never to the quarantine. Access and
//! verification codes go to Importante too, marked as codes, so that they
//! leave the inbox some hours later (M3-14).
//!
//! A fake bill is the most common scam (Arq 6.2), so nothing is protected
//! once layer 1 decided Perigosos, and an email with a technical sign of a
//! scam is not decided here: the layer only adds its signal and the AI
//! decides, with the rules of [`decide_with_ai`](super::decide_with_ai).

use super::lists::Protects;
use super::patterns::{has_phrase, patterns, without, words};
use super::{Check, Finding, Layer, Mark, Signal, Verdict};
use crate::category::{Category, EmailKind};
use crate::facts::EmailFacts;

/// An email about money: a payment, a bill, an invoice, PIX, a cost alert.
pub const MONEY: Signal = Signal::new(
    Layer::Protected,
    Mark::Protected,
    "o e-mail fala de pagamento, cobrança, fatura ou nota fiscal",
);
/// An email about an action on the person's account.
pub const ACCOUNT: Signal = Signal::new(
    Layer::Protected,
    Mark::Protected,
    "o e-mail fala de uma ação na conta da pessoa, como senha alterada ou novo acesso",
);
/// An email that looks like an access or verification code. A code is not
/// protected (RN11), but it matters while it is valid.
pub const CODE: Signal = Signal::new(
    Layer::Protected,
    Mark::Importance,
    "o e-mail parece trazer um código de acesso ou de verificação",
);

/// How many characters of the text are looked at, besides the subject. A
/// bill says what it is at the start; a promotion's footer often lists
/// the ways to pay.
pub const START_OF_TEXT: usize = 400;

/// What a protected email is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Subject {
    /// An access or verification code (RN11).
    Code,
    /// A payment, a bill, an invoice, PIX or a cost alert (RN10).
    Money,
    /// An action on the person's account (RN10, D21).
    Account,
}

impl Subject {
    /// The signal it gives when the layer does not decide.
    pub const fn signal(self) -> Signal {
        match self {
            Self::Code => CODE,
            Self::Money => MONEY,
            Self::Account => ACCOUNT,
        }
    }

    const fn verdict(self) -> Verdict {
        match self {
            Self::Code => Verdict {
                category: Category::Importante,
                kind: EmailKind::ContaESeguranca,
                reason: "É um código de acesso: fica na caixa enquanto vale.",
                code: true,
            },
            Self::Money => Verdict {
                category: Category::Importante,
                kind: EmailKind::Dinheiro,
                reason: "Fala de pagamento ou cobrança, que sempre fica à vista.",
                code: false,
            },
            Self::Account => Verdict {
                category: Category::Importante,
                kind: EmailKind::ContaESeguranca,
                reason: "Fala de uma mudança na sua conta, que sempre fica à vista.",
                code: false,
            },
        }
    }
}

/// What the email is about, if it is protected or a code. A code comes
/// first: RN10 leaves codes to RN11, even when they mention a payment.
pub fn subject(facts: &EmailFacts) -> Option<Subject> {
    matching(facts).map(|(subject, _)| subject)
}

/// What the email is about and the expression of `patterns.txt` that
/// caught it, for the evaluation to show which expression protected a
/// promotion by mistake. The expression is the app's, never the email's.
pub fn matching(facts: &EmailFacts) -> Option<(Subject, &'static str)> {
    let patterns = patterns();
    let start: String = facts.text.expose().chars().take(START_OF_TEXT).collect();
    let parts = [facts.subject.expose().as_str(), start.as_str()]
        .map(|part| without(&words(part), &patterns.exceptions));
    let first = |list: &'static [String]| {
        list.iter()
            .find(|phrase| parts.iter().any(|part| has_phrase(part, phrase)))
            .map(String::as_str)
    };
    [
        (Subject::Code, &patterns.codes),
        (Subject::Money, &patterns.money),
        (Subject::Account, &patterns.account),
    ]
    .into_iter()
    .find_map(|(subject, list)| first(list).map(|phrase| (subject, phrase)))
}

/// The protected layer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Protected;

impl Protected {
    /// The layer.
    pub const fn new() -> Self {
        Self
    }
}

/// "Sempre tirar da caixa" asks this layer first (RN10, D36). A code counts
/// too, so it stays in sight while it is valid (RN11).
impl Protects for Protected {
    fn protects(&self, facts: &EmailFacts) -> bool {
        subject(facts).is_some()
    }
}

impl Check<EmailFacts> for Protected {
    fn layer(&self) -> Layer {
        Layer::Protected
    }

    fn check(&self, facts: &EmailFacts, signals: &[Signal]) -> Finding {
        let Some(subject) = subject(facts) else {
            return Finding::Nothing;
        };
        if signals.iter().any(Signal::is_technical_scam) {
            Finding::Signals(vec![subject.signal()])
        } else {
            Finding::Decides(subject.verdict())
        }
    }
}

#[cfg(test)]
mod tests;
