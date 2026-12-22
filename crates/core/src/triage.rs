//! The triage in layers (Arq 6.1) and the decision rules (Arq 6.2).
//!
//! An email goes through the layers in order. The first one that decides
//! ends the triage; the others can only add signals for the layers after
//! them and for the AI. When no layer decides, the AI is asked, with every
//! signal found, and [`decide_with_ai`] turns its answer into the decision.
//!
//! Nothing here touches the network, the disk or the clock: the layers get
//! what they need already read, and the caller does the calling.

mod answer;
mod cutoffs;
pub mod headers;
pub mod lists;
pub mod local;
pub(crate) mod patterns;
pub mod protected;
pub mod security;

use std::fmt;

pub use answer::{AiAnswer, decide_with_ai};
pub use cutoffs::{CutoffError, Cutoffs, DEFAULT_CUTOFF};

use crate::category::{Category, EmailKind};
use crate::sensitive::Sensitive;

/// Where a decision or a signal came from, in the order the layers run
/// (Arq 6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Layer {
    /// Layer 1: sender authentication, imitations, links and requests for
    /// passwords or data.
    Security,
    /// Layer 2: the "sempre importante" and "sempre tirar da caixa" lists.
    Lists,
    /// Layer 3: protected subjects and access codes (RN10, RN11).
    Protected,
    /// Layer 4: bulk-mail headers. Only gives signals (RN09).
    Headers,
    /// Layer 5: the person's own corrections (RN04).
    LocalRules,
    /// Layer 6: the AI.
    Ai,
    /// Not a layer that looks at the email: the monthly cost cap (M3-16),
    /// which sends to Vale uma olhada an email that would need the AI,
    /// without calling it. Its rules are M3-16's.
    CostCap,
}

impl Layer {
    /// The layers that run before the AI, in order.
    pub const BEFORE_AI: [Self; 5] = [
        Self::Security,
        Self::Lists,
        Self::Protected,
        Self::Headers,
        Self::LocalRules,
    ];

    /// A short name that never changes, for storing which layer decided.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Security => "seguranca",
            Self::Lists => "listas",
            Self::Protected => "protegidos",
            Self::Headers => "cabecalho",
            Self::LocalRules => "regras-locais",
            Self::Ai => "ia",
            Self::CostCap => "teto",
        }
    }

    /// The layer of a code, as [`code`](Self::code) writes it.
    pub fn from_code(code: &str) -> Option<Self> {
        Self::BEFORE_AI
            .into_iter()
            .chain([Self::Ai, Self::CostCap])
            .find(|layer| layer.code() == code)
    }
}

/// What a signal says about the email, for the decision rules.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Mark {
    /// Information only, such as "tem link de descadastro".
    Plain,
    /// The email may matter: it never goes to Promoções e avisos (RN01).
    Importance,
    /// A protected subject, such as a bill or an action on the person's
    /// account: the email never goes to the quarantine (RN10). It also
    /// counts as a sign of importance.
    Protected,
    /// A technical sign of a scam from layer 1, such as a failed SPF: lets
    /// the AI's Perigosos through below the cutoff, and keeps its
    /// Importante and Promoções e avisos in Vale uma olhada.
    TechnicalScam,
}

/// Something a layer noticed and the next layers and the AI should know.
///
/// The text is a short sentence written by the app, never text taken from
/// the email: it is `&'static str`, so it can only come from the code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Signal {
    layer: Layer,
    mark: Mark,
    text: &'static str,
}

impl Signal {
    /// A signal of `layer`.
    pub const fn new(layer: Layer, mark: Mark, text: &'static str) -> Self {
        Self { layer, mark, text }
    }

    /// The layer that gave it.
    pub const fn layer(&self) -> Layer {
        self.layer
    }

    /// What it says about the email.
    pub const fn mark(&self) -> Mark {
        self.mark
    }

    /// The sentence that goes to the AI.
    pub const fn text(&self) -> &'static str {
        self.text
    }

    /// Whether it keeps the email out of Promoções e avisos (RN01).
    pub const fn is_importance(&self) -> bool {
        matches!(self.mark, Mark::Importance | Mark::Protected)
    }

    /// Whether it keeps the email out of the quarantine (RN10).
    pub const fn is_protected(&self) -> bool {
        matches!(self.mark, Mark::Protected)
    }

    /// Whether it is a technical sign of a scam.
    pub const fn is_technical_scam(&self) -> bool {
        matches!(self.mark, Mark::TechnicalScam)
    }
}

/// What the triage decided about one email.
#[derive(Clone, PartialEq)]
pub struct Decision {
    /// The category.
    pub category: Category,
    /// The layer that decided.
    pub layer: Layer,
    /// How sure the AI was, from 0 to 1, when the AI decided.
    pub confidence: Option<f64>,
    /// A short reason in Portuguese, shown to the person (RF11). The AI's
    /// may quote the email, so it is shown as plain text and kept out of
    /// `Debug`.
    pub reason: String,
    /// The kind of email (P7).
    pub kind: EmailKind,
    /// An access or verification code, which leaves the inbox some hours
    /// after it arrives (RN11, M3-14). Only layer 3 says so.
    pub code: bool,
}

impl fmt::Debug for Decision {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Decision")
            .field("category", &self.category)
            .field("layer", &self.layer)
            .field("confidence", &self.confidence)
            .field("reason", &Sensitive::new(&self.reason))
            .field("kind", &self.kind)
            .field("code", &self.code)
            .finish()
    }
}

/// A decision made by a layer before the AI. The reason is written by the
/// app, so it never quotes the email.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Verdict {
    /// The category.
    pub category: Category,
    /// The kind of email.
    pub kind: EmailKind,
    /// The reason shown to the person.
    pub reason: &'static str,
    /// An access or verification code (RN11).
    pub code: bool,
}

impl Verdict {
    fn by(self, layer: Layer) -> Decision {
        Decision {
            category: self.category,
            layer,
            confidence: None,
            reason: self.reason.to_owned(),
            kind: self.kind,
            code: self.code,
        }
    }
}

/// What one layer found in an email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finding {
    /// Nothing to say.
    Nothing,
    /// Signals for the next layers and the AI. The layer does not decide.
    Signals(Vec<Signal>),
    /// The layer decides, and the triage ends here.
    Decides(Verdict),
}

/// One layer of the triage, over the email as `E` describes it.
pub trait Check<E: ?Sized> {
    /// Which layer it is. A check of [`Layer::Ai`] or [`Layer::CostCap`] is
    /// never run: both are the caller's.
    fn layer(&self) -> Layer;

    /// Looks at the email, with the signals the earlier layers gave.
    fn check(&self, email: &E, signals: &[Signal]) -> Finding;
}

/// Where the triage ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Triage {
    /// A layer decided.
    Decided(Decision),
    /// No layer decided: ask the AI, with these signals, and pass its
    /// answer to [`decide_with_ai`].
    NeedsAi(Vec<Signal>),
}

/// Runs the layers over the email in the order of [`Layer::BEFORE_AI`],
/// whatever the order of `checks`. Checks of the same layer run in the
/// order given. The first that decides ends the triage.
pub fn run<E: ?Sized>(email: &E, checks: &[&dyn Check<E>]) -> Triage {
    let mut signals = Vec::new();
    for layer in Layer::BEFORE_AI {
        for check in checks.iter().filter(|check| check.layer() == layer) {
            match check.check(email, &signals) {
                Finding::Nothing => {}
                Finding::Signals(found) => signals.extend(found),
                Finding::Decides(verdict) => return Triage::Decided(verdict.by(layer)),
            }
        }
    }
    Triage::NeedsAi(signals)
}

#[cfg(test)]
mod tests;
