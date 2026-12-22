//! Layer 4: the signs of bulk mail (RN09, Arq 6.1).
//!
//! An unsubscribe link, a `Precedence` of `bulk` or `list`, a sender that
//! takes no replies and marketing words in the subject. The layer never
//! decides: the same sender sends useful and useless email, such as a
//! code repository's failed build and its blog, so the signs only go on to
//! the decision rules and the AI. The words are in the "marketing" and
//! "sem resposta" sections of `patterns.txt`.

use super::patterns::{has_phrase, patterns, words};
use super::{Check, Finding, Layer, Mark, Signal};
use crate::facts::EmailFacts;

/// The email has a `List-Unsubscribe` header.
pub const UNSUBSCRIBE: Signal = Signal::new(
    Layer::Headers,
    Mark::Plain,
    "o e-mail tem link de descadastro (List-Unsubscribe)",
);
/// The `Precedence` header says bulk mail or a mailing list.
pub const BULK: Signal = Signal::new(
    Layer::Headers,
    Mark::Plain,
    "o cabeçalho Precedence diz envio em massa ou lista",
);
/// The sender takes no replies, such as `noreply@`.
pub const NO_REPLY: Signal = Signal::new(
    Layer::Headers,
    Mark::Plain,
    "o remetente é um endereço que não recebe resposta",
);
/// The subject has marketing words, such as "desconto" or "oferta".
pub const MARKETING: Signal = Signal::new(
    Layer::Headers,
    Mark::Plain,
    "o assunto tem palavras de marketing, como desconto ou oferta",
);

/// The headers layer.
#[derive(Debug, Clone, Copy, Default)]
pub struct Headers;

impl Headers {
    /// The layer.
    pub const fn new() -> Self {
        Self
    }

    /// Every sign the email shows, in the order of the module's list.
    pub fn signals(&self, facts: &EmailFacts) -> Vec<Signal> {
        [
            (unsubscribes(facts), UNSUBSCRIBE),
            (bulk(facts), BULK),
            (no_reply(facts), NO_REPLY),
            (marketing(facts), MARKETING),
        ]
        .into_iter()
        .filter_map(|(present, signal)| present.then_some(signal))
        .collect()
    }
}

fn unsubscribes(facts: &EmailFacts) -> bool {
    facts
        .list_unsubscribe
        .expose()
        .as_deref()
        .is_some_and(|value| !value.trim().is_empty())
}

/// `bulk` or `list`. No header, or an empty one, says nothing: the emails
/// mirrored before the header was kept have none, and that does not make
/// them personal.
fn bulk(facts: &EmailFacts) -> bool {
    facts.precedence.expose().as_deref().is_some_and(|value| {
        let value = value.trim();
        value.eq_ignore_ascii_case("bulk") || value.eq_ignore_ascii_case("list")
    })
}

fn no_reply(facts: &EmailFacts) -> bool {
    let address = facts.sender_address.expose();
    let Some((local, _)) = address.rsplit_once('@') else {
        return false;
    };
    let local = words(local);
    patterns()
        .no_reply
        .iter()
        .any(|bit| local.contains(bit.as_str()))
}

fn marketing(facts: &EmailFacts) -> bool {
    !marketing_words(facts).is_empty()
}

/// The marketing expressions of `patterns.txt` that the subject has, for
/// the evaluation to show which ones gave the signal. The expressions are
/// the app's, never the email's.
pub fn marketing_words(facts: &EmailFacts) -> Vec<&'static str> {
    let subject = words(facts.subject.expose());
    patterns()
        .marketing
        .iter()
        .filter(|phrase| has_phrase(&subject, phrase))
        .map(String::as_str)
        .collect()
}

impl Check<EmailFacts> for Headers {
    fn layer(&self) -> Layer {
        Layer::Headers
    }

    fn check(&self, facts: &EmailFacts, _signals: &[Signal]) -> Finding {
        let found = self.signals(facts);
        if found.is_empty() {
            Finding::Nothing
        } else {
            Finding::Signals(found)
        }
    }
}

#[cfg(test)]
mod tests;
