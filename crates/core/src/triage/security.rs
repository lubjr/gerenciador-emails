//! Layer 1: the technical signs of a scam that the AI alone does not see
//! (RF22, US06, Arq 6.1).
//!
//! Five signs: a failed authentication that a forward does not explain; a
//! sender that passes for a known one; a domain that looks like a known
//! one; a link that shows a known domain, or asks for data, and leads to
//! another; and a request for a password, a card or a code, which only
//! counts next to another sign. Two signs from separate evidence, or a
//! failed check with a request for data, decide Perigosos. One sign goes on to the
//! next layers and to the AI. The reason says "possível golpe" and never
//! promises certainty (RN06).

mod lookalike;

use super::{Check, Finding, Layer, Mark, Signal, Verdict};
use crate::category::{Category, EmailKind};
use crate::facts::{EmailFacts, Link, Status, domain};

/// DMARC failed, or SPF failed without DKIM passing.
pub const FAILED_CHECK: Signal = Signal::new(
    Layer::Security,
    Mark::TechnicalScam,
    "o remetente não passou na verificação de autenticação (SPF, DKIM ou DMARC)",
);
/// A display name like a known sender's, from another domain, or a known
/// domain that failed its checks.
pub const IMITATED_SENDER: Signal = Signal::new(
    Layer::Security,
    Mark::TechnicalScam,
    "o remetente se passa por um remetente conhecido",
);
/// A domain that looks like a known one.
pub const LOOKALIKE_DOMAIN: Signal = Signal::new(
    Layer::Security,
    Mark::TechnicalScam,
    "o domínio do remetente é parecido com o de um remetente conhecido",
);
/// A link that shows a known domain, or sits in an email that asks for
/// data, and leads to another registrable domain.
pub const MISLEADING_LINK: Signal = Signal::new(
    Layer::Security,
    Mark::TechnicalScam,
    "um link mostra um endereço e leva a outro domínio",
);
/// A request for a password, card details or a code, next to another sign.
pub const DATA_REQUEST: Signal = Signal::new(
    Layer::Security,
    Mark::TechnicalScam,
    "o e-mail pede senha, dados de cartão ou código",
);

/// Words that ask for a password, card details or a code, compared in
/// lower case and without accents.
const REQUESTS: &[&str] = &[
    "sua senha",
    "senha atual",
    "confirme a senha",
    "informe a senha",
    "your password",
    "numero do cartao",
    "dados do cartao",
    "cartao de credito",
    "codigo de seguranca",
    "cvv",
    "card number",
    "security code",
    "atualize seus dados",
    "confirme seus dados",
    "atualize o cadastro",
    "atualizar o cadastro",
    "atualize o cartao",
    "atualizar o cartao",
    "verify your account",
    "update your payment",
    "informe o codigo",
    "envie o codigo",
    "send us the code",
    "faca login",
    "faca o login",
    "entre na sua conta",
    "acesse sua conta",
    "log in to your account",
    "sign in to your account",
];

/// The senders the person knows: those of the lists and those that already
/// sent an email that passed SPF and DKIM and landed in Importante. The
/// caller builds it; the core only compares.
#[derive(Debug, Clone, Default)]
pub struct KnownSenders {
    known: Vec<Known>,
}

#[derive(Debug, Clone)]
struct Known {
    /// The display name's skeleton, empty for a domain alone.
    name: String,
    /// The registrable domain.
    domain: String,
    /// The skeleton of the registrable domain's name, without its suffix.
    brand: String,
}

impl KnownSenders {
    /// No known sender.
    pub fn new() -> Self {
        Self::default()
    }

    /// A known sender, by display name (which can be empty) and address.
    pub fn add(&mut self, name: &str, address: &str) {
        if let Some(domain) = domain::of_address(address) {
            self.push(name, &domain);
        }
    }

    /// A known domain, such as one of a list.
    pub fn add_domain(&mut self, domain: &str) {
        if let Some(domain) = domain::normalize(domain) {
            self.push("", &domain);
        }
    }

    fn push(&mut self, name: &str, domain: &str) {
        let domain = domain::registrable(domain);
        let brand = lookalike::skeleton(&domain::unicode(lookalike::name_of(&domain)));
        self.known.push(Known {
            name: lookalike::skeleton(name),
            domain,
            brand,
        });
    }

    fn knows_domain(&self, domain: &str) -> bool {
        self.known.iter().any(|known| known.domain == domain)
    }
}

/// The security layer, over the known senders.
#[derive(Debug, Clone, Copy)]
pub struct Security<'a> {
    known: &'a KnownSenders,
}

impl<'a> Security<'a> {
    /// The layer, comparing senders with `known`.
    pub const fn new(known: &'a KnownSenders) -> Self {
        Self { known }
    }

    /// Every sign the email shows, in the order of the module's list. Each
    /// sign comes from its own evidence, so one fact never counts twice.
    pub fn signals(&self, facts: &EmailFacts) -> Vec<Signal> {
        let failed = failed_check(facts);
        let domain = facts.registrable_domain.expose();
        let known_domain = !domain.is_empty() && self.known.knows_domain(domain);
        let named = self.name_imitates(facts, domain);
        // A known domain that fails its checks is a forged sender: that one
        // fact is the imitation, not a failed check besides.
        let forged = known_domain && failed;
        let lookalike = !known_domain && self.looks_like_known(facts.domain.expose(), domain);
        let asks = asks_for_data(facts);
        let misleading = facts
            .links
            .expose()
            .iter()
            .any(|link| self.misleads(link, facts, failed, asks));
        let mut found: Vec<Signal> = [
            (failed && !forged, FAILED_CHECK),
            (named || forged, IMITATED_SENDER),
            (lookalike, LOOKALIKE_DOMAIN),
            (misleading, MISLEADING_LINK),
        ]
        .into_iter()
        .filter_map(|(present, signal)| present.then_some(signal))
        .collect();
        if !found.is_empty() && asks {
            found.push(DATA_REQUEST);
        }
        found
    }

    /// Whether a link misleads: it shows a known domain, or one that looks
    /// like a known one, or the email asks for a login or data, and it leads
    /// to another registrable domain. A newsletter whose own domain is
    /// shown, passed DKIM or DMARC, and whose link goes through a click
    /// tracker does not count.
    fn misleads(&self, link: &Link, facts: &EmailFacts, failed: bool, asks: bool) -> bool {
        if !link.misleads() {
            return false;
        }
        let Some(shown) = &link.shown_domain else {
            return false;
        };
        let shown_registrable = domain::registrable(shown);
        let auth = &facts.authentication;
        let authenticated =
            !failed && (auth.dkim.status == Status::Pass || auth.dmarc.status == Status::Pass);
        let own = shown_registrable == *facts.registrable_domain.expose() && authenticated;
        let known = self.known.knows_domain(&shown_registrable)
            || self.looks_like_known(shown, &shown_registrable);
        !own && (known || asks)
    }

    /// Whether the display name is a known sender's, or holds a known
    /// brand, while no known sender with that name uses this domain.
    fn name_imitates(&self, facts: &EmailFacts, domain: &str) -> bool {
        let name = lookalike::skeleton(facts.sender_name.expose());
        if name.len() < 4 {
            return false;
        }
        let mut matching = self.known.known.iter().filter(|known| {
            (!known.name.is_empty() && lookalike::close(&name, &known.name))
                || (known.brand.len() >= 5 && name.contains(&known.brand))
        });
        let first = matching.next();
        first.is_some()
            && first
                .into_iter()
                .chain(matching)
                .all(|known| known.domain != domain)
    }

    /// Whether an unknown domain looks like a known one: a label that
    /// spells a known brand, or a name one letter away from it.
    fn looks_like_known(&self, full: &str, registrable: &str) -> bool {
        if registrable.is_empty() {
            return false;
        }
        let name = lookalike::skeleton(&domain::unicode(lookalike::name_of(registrable)));
        let labels: Vec<String> = domain::unicode(full)
            .split('.')
            .map(lookalike::skeleton)
            .collect();
        self.known.known.iter().any(|known| {
            known.brand.len() >= 4
                && (labels.contains(&known.brand) || lookalike::close(&name, &known.brand))
        })
    }
}

/// A failed authentication that a forward does not explain: DMARC failed,
/// or SPF failed and DKIM did not pass. A forwarded email fails SPF and
/// still passes DKIM and DMARC, so that is no sign.
fn failed_check(facts: &EmailFacts) -> bool {
    let auth = &facts.authentication;
    auth.dmarc.status == Status::Fail
        || (auth.spf.status == Status::Fail && auth.dkim.status != Status::Pass)
}

fn asks_for_data(facts: &EmailFacts) -> bool {
    let text = lookalike::fold(&format!(
        "{} {}",
        facts.subject.expose(),
        facts.text.expose()
    ));
    REQUESTS.iter().any(|request| text.contains(request))
}

impl Check<EmailFacts> for Security<'_> {
    fn layer(&self) -> Layer {
        Layer::Security
    }

    fn check(&self, facts: &EmailFacts, _signals: &[Signal]) -> Finding {
        let found = self.signals(facts);
        if found.len() < 2 {
            return if found.is_empty() {
                Finding::Nothing
            } else {
                Finding::Signals(found)
            };
        }
        let reason = if found.contains(&IMITATED_SENDER) {
            "Possível golpe: o remetente se passa por alguém que você conhece."
        } else if found.contains(&LOOKALIKE_DOMAIN) {
            "Possível golpe: o endereço do remetente imita o de alguém que você conhece."
        } else if found.contains(&MISLEADING_LINK) {
            "Possível golpe: um link mostra um endereço e leva a outro."
        } else {
            "Possível golpe: o remetente não passou na verificação e o e-mail pede seus dados."
        };
        Finding::Decides(Verdict {
            category: Category::Perigosos,
            kind: EmailKind::Golpe,
            reason,
        })
    }
}

#[cfg(test)]
mod tests;
