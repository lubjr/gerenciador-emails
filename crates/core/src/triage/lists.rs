//! Layer 2: the "sempre importante" and "sempre tirar da caixa" lists
//! (RF08, Arq 6.1).
//!
//! A sender on "sempre importante" goes to Importante, unless the security
//! layer found a technical sign of a scam: then the list only adds a sign
//! of importance and the AI decides, so Perigosos still wins (RN03). A
//! sender on "sempre tirar da caixa" goes to Promoções e avisos, unless the
//! email has a protected subject such as a bill, which the protected layer
//! keeps in Importante (RN10, D36), or a technical sign of a scam. An
//! address on a list wins over its domain on the other list. A public
//! email domain such as `gmail.com` goes on a list only as an address,
//! or a friend's "sempre importante" would be everyone's.

use super::patterns::patterns;
use super::security::KnownSenders;
use super::{Check, Finding, Layer, Mark, Signal, Verdict};
use crate::category::{Category, EmailKind};
use crate::facts::{EmailFacts, domain};

/// A sender on "sempre importante" whose email the list does not decide.
pub const LISTED_IMPORTANT: Signal = Signal::new(
    Layer::Lists,
    Mark::Importance,
    "o remetente está na lista sempre importante",
);
/// A sender on "sempre tirar da caixa" whose email the list does not decide.
pub const LISTED_REMOVE: Signal = Signal::new(
    Layer::Lists,
    Mark::Plain,
    "o remetente está na lista sempre tirar da caixa",
);

/// One of the two lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum List {
    /// "Sempre importante".
    AlwaysImportant,
    /// "Sempre tirar da caixa".
    AlwaysRemove,
}

impl List {
    /// A short name that never changes, for storing.
    pub const fn code(self) -> &'static str {
        match self {
            Self::AlwaysImportant => "important",
            Self::AlwaysRemove => "remove",
        }
    }

    /// The list of a stored name.
    pub fn from_code(code: &str) -> Option<Self> {
        [Self::AlwaysImportant, Self::AlwaysRemove]
            .into_iter()
            .find(|list| list.code() == code)
    }
}

/// Whether anyone can open an address on the domain, such as `gmail.com`
/// or `uol.com.br`, or one of its subdomains. The domains are in the
/// "domínios públicos" section of `patterns.txt`.
pub fn is_public_domain(domain: &str) -> bool {
    let domain = domain.trim().trim_end_matches('.').to_ascii_lowercase();
    patterns()
        .public_domains
        .iter()
        .any(|public| domain == *public || domain.ends_with(&format!(".{public}")))
}

/// Why a value can't go on a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListValueError {
    /// Neither an address nor a domain.
    Invalid,
    /// A public email domain such as `gmail.com`: only its addresses can
    /// go on a list.
    PublicDomain,
}

/// An address or a domain as the lists keep it, checked: a public email
/// domain is refused, its addresses are not.
pub fn checked(value: &str) -> Result<String, ListValueError> {
    let value = normalize(value).ok_or(ListValueError::Invalid)?;
    if !value.contains('@') && is_public_domain(&value) {
        return Err(ListValueError::PublicDomain);
    }
    Ok(value)
}

/// An address or a domain as the lists keep it: in lower case, the domain
/// in Punycode. `None` when it is neither.
pub fn normalize(value: &str) -> Option<String> {
    let value = value.trim();
    match value.rsplit_once('@') {
        Some(("", _)) => None,
        Some((local, _)) => {
            let domain = domain::of_address(value)?;
            Some(format!("{}@{domain}", local.to_lowercase()))
        }
        None => domain::normalize(value).filter(|domain| domain.contains('.')),
    }
}

/// The two lists, as the caller read them.
#[derive(Debug, Clone, Default)]
pub struct SenderLists {
    addresses: Vec<(String, List)>,
    domains: Vec<(String, List)>,
}

impl SenderLists {
    /// Empty lists.
    pub fn new() -> Self {
        Self::default()
    }

    /// Puts an address or a domain on a list. Returns `false`, and keeps
    /// nothing, when the value is neither, or is a public email domain such
    /// as `gmail.com`.
    pub fn add(&mut self, value: &str, list: List) -> bool {
        let Ok(value) = checked(value) else {
            return false;
        };
        let entries = if value.contains('@') {
            &mut self.addresses
        } else {
            &mut self.domains
        };
        entries.retain(|(kept, _)| *kept != value);
        entries.push((value, list));
        true
    }

    /// The list of a sender: the address's own, or else the list of its
    /// domain or of the closest parent domain on a list.
    pub fn list_of(&self, address: &str) -> Option<List> {
        let address = normalize(address)?;
        if let Some((_, list)) = self.addresses.iter().find(|(kept, _)| *kept == address) {
            return Some(*list);
        }
        let (_, domain) = address.rsplit_once('@')?;
        self.domains
            .iter()
            .filter(|(kept, _)| domain == kept || domain.ends_with(&format!(".{kept}")))
            .max_by_key(|(kept, _)| kept.len())
            .map(|(_, list)| *list)
    }

    /// Adds every sender of the lists to the known senders that the
    /// security layer compares with.
    pub fn add_known(&self, known: &mut KnownSenders) {
        for (address, _) in &self.addresses {
            known.add("", address);
        }
        for (domain, _) in &self.domains {
            known.add_domain(domain);
        }
    }
}

/// Whether an email has a protected subject (RN10). The protected layer
/// answers it; "sempre tirar da caixa" asks before it decides.
pub trait Protects {
    /// Whether the email has a protected subject.
    fn protects(&self, facts: &EmailFacts) -> bool;
}

/// The lists layer.
#[derive(Clone, Copy)]
pub struct Lists<'a> {
    lists: &'a SenderLists,
    protected: &'a dyn Protects,
}

impl<'a> Lists<'a> {
    /// The layer over `lists`, asking `protected` before it takes an email
    /// out of the inbox.
    pub fn new(lists: &'a SenderLists, protected: &'a dyn Protects) -> Self {
        Self { lists, protected }
    }
}

impl std::fmt::Debug for Lists<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lists")
            .field("lists", self.lists)
            .finish_non_exhaustive()
    }
}

impl Check<EmailFacts> for Lists<'_> {
    fn layer(&self) -> Layer {
        Layer::Lists
    }

    fn check(&self, facts: &EmailFacts, signals: &[Signal]) -> Finding {
        let Some(list) = self.lists.list_of(facts.sender_address.expose()) else {
            return Finding::Nothing;
        };
        let scam = signals.iter().any(Signal::is_technical_scam);
        match list {
            List::AlwaysImportant if scam => Finding::Signals(vec![LISTED_IMPORTANT]),
            List::AlwaysImportant => Finding::Decides(Verdict {
                category: Category::Importante,
                kind: EmailKind::Outro,
                reason: "O remetente está na sua lista sempre importante.",
                code: false,
            }),
            List::AlwaysRemove if scam || self.protected.protects(facts) => {
                Finding::Signals(vec![LISTED_REMOVE])
            }
            List::AlwaysRemove => Finding::Decides(Verdict {
                category: Category::PromocoesEAvisos,
                kind: EmailKind::Outro,
                reason: "O remetente está na sua lista sempre tirar da caixa.",
                code: false,
            }),
        }
    }
}

#[cfg(test)]
mod tests;
