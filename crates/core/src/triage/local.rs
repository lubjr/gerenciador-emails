//! Layer 5: the person's own corrections (RN04, Arq 6.1).
//!
//! A local rule is a sender's address and a subject pattern: the subject in
//! lower case, without accents, numbers, dates or punctuation, and without
//! "Re:" or "Fwd:" in front. An email from that address whose subject has
//! that pattern goes to the rule's category without the AI. The same
//! sender with another pattern is not caught, because one sender sends
//! useful and useless email (RN09).
//!
//! The earlier layers still come first: Perigosos of layer 1 and the
//! protected subjects of layer 3 decide before a rule is looked at (RN03,
//! RN10). A rule also does not decide when layer 1 found a technical sign
//! of a scam, unless it says Perigosos, nor take an email with a sign of
//! importance to Promoções e avisos: then it only adds a signal, and the
//! AI decides.
//!
//! The weights of Arq 6.4 and the writing of rules are M6's. Here the
//! caller reads the rules; in M3 the table is empty and the tests add
//! rules by hand.

use super::security::lookalike::fold;
use super::{Check, Finding, Layer, Mark, Signal, Verdict};
use crate::category::{Category, EmailKind};
use crate::facts::EmailFacts;

/// A rule says Importante, but the triage goes on.
pub const RULE_IMPORTANT: Signal = Signal::new(
    Layer::LocalRules,
    Mark::Importance,
    "a pessoa já marcou um e-mail parecido deste remetente como importante",
);
/// A rule says another category, but the triage goes on.
pub const RULE_OTHER: Signal = Signal::new(
    Layer::LocalRules,
    Mark::Plain,
    "a pessoa já corrigiu um e-mail parecido deste remetente",
);

/// Month names, which change from one bill to the next like the numbers.
const MONTHS: &[&str] = &[
    "janeiro",
    "fevereiro",
    "marco",
    "abril",
    "maio",
    "junho",
    "julho",
    "agosto",
    "setembro",
    "outubro",
    "novembro",
    "dezembro",
    "january",
    "february",
    "march",
    "april",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];

/// What a reply or a forward puts before the subject.
const PREFIXES: &[&str] = &["re", "res", "fw", "fwd", "enc", "tr", "aw", "wg"];

/// The pattern of a subject: in lower case, without accents, numbers,
/// month names or punctuation, without "Re:" or "Fwd:" in front, and with
/// one space between words. "Sua fatura de dezembro: R$ 210,00" and
/// "Re: Sua fatura de janeiro: R$ 198,40" have the same pattern, "sua
/// fatura de r".
pub fn subject_pattern(subject: &str) -> String {
    let mut rest = fold(subject);
    loop {
        let trimmed = rest.trim_start();
        let Some((head, tail)) = trimmed.split_once(':') else {
            break;
        };
        if !PREFIXES.contains(&head.trim()) {
            break;
        }
        rest = tail.to_owned();
    }
    rest.split(|c: char| !c.is_alphabetic())
        .filter(|word| !word.is_empty() && !MONTHS.contains(word))
        .collect::<Vec<_>>()
        .join(" ")
}

/// One rule.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    sender: String,
    pattern: String,
    category: Category,
}

/// The person's rules, as the caller read them.
#[derive(Debug, Clone, Default)]
pub struct LocalRules {
    rules: Vec<Rule>,
}

/// A sender's address as the rules keep it: trimmed and in lower case.
/// `None` when it is not an address.
pub fn sender_of(address: &str) -> Option<String> {
    let address = address.trim().to_lowercase();
    match address.rsplit_once('@') {
        Some((local, domain)) if !local.is_empty() && domain.contains('.') => Some(address),
        _ => None,
    }
}

impl LocalRules {
    /// No rules.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a rule for a sender's address and a subject, or the pattern of
    /// one. A rule for the same sender and pattern is replaced. Returns
    /// `false`, and keeps nothing, when the address is not one or the
    /// subject has no pattern left, such as a subject of numbers only: a
    /// rule with an empty pattern would catch the sender's every email of
    /// that kind (RN09).
    pub fn add(&mut self, address: &str, subject: &str, category: Category) -> bool {
        let Some(sender) = sender_of(address) else {
            return false;
        };
        let pattern = subject_pattern(subject);
        if pattern.is_empty() {
            return false;
        }
        self.rules
            .retain(|rule| rule.sender != sender || rule.pattern != pattern);
        self.rules.push(Rule {
            sender,
            pattern,
            category,
        });
        true
    }

    /// The category of the rule for this sender and subject, if any.
    pub fn category_of(&self, address: &str, subject: &str) -> Option<Category> {
        let sender = sender_of(address)?;
        let pattern = subject_pattern(subject);
        self.rules
            .iter()
            .find(|rule| rule.sender == sender && rule.pattern == pattern)
            .map(|rule| rule.category)
    }
}

/// The local rules layer.
#[derive(Debug, Clone, Copy)]
pub struct Local<'a> {
    rules: &'a LocalRules,
}

impl<'a> Local<'a> {
    /// The layer over `rules`.
    pub const fn new(rules: &'a LocalRules) -> Self {
        Self { rules }
    }
}

impl Check<EmailFacts> for Local<'_> {
    fn layer(&self) -> Layer {
        Layer::LocalRules
    }

    fn check(&self, facts: &EmailFacts, signals: &[Signal]) -> Finding {
        let Some(category) = self
            .rules
            .category_of(facts.sender_address.expose(), facts.subject.expose())
        else {
            return Finding::Nothing;
        };
        let scam = signals.iter().any(Signal::is_technical_scam);
        let important = signals.iter().any(Signal::is_importance);
        let held = (scam && category != Category::Perigosos)
            || (important && category == Category::PromocoesEAvisos);
        if held {
            let signal = if category == Category::Importante {
                RULE_IMPORTANT
            } else {
                RULE_OTHER
            };
            return Finding::Signals(vec![signal]);
        }
        Finding::Decides(Verdict {
            category,
            kind: EmailKind::Outro,
            reason: "Você já corrigiu um e-mail parecido deste remetente.",
            code: false,
        })
    }
}

#[cfg(test)]
mod tests;
