//! What a classifier receives and returns.

use std::fmt;
use std::future::Future;
use std::time::Duration;

pub use triador_core::category::{Category, EmailKind};
pub use triador_core::facts::Status;
use triador_core::facts::{EmailFacts, SNIPPET_LIMIT};
use triador_core::sensitive::Sensitive;
use triador_core::triage::AiAnswer;

/// How many characters of the text go to the classifier, at most (Arq 7.4).
pub const BODY_LIMIT: usize = SNIPPET_LIMIT;

/// What goes to the classifier for one email: sender, the sender's domain,
/// SPF and DKIM, subject, the start of the text and the signals of the
/// earlier layers (Arq 6.1, layer 6; Arq 7.4).
///
/// Every piece of mail text is [`Sensitive`], so it never reaches a log.
#[derive(Debug, Clone)]
pub struct Input {
    sender: Sensitive<String>,
    domain: Sensitive<String>,
    spf: Status,
    dkim: Status,
    subject: Sensitive<String>,
    body: Sensitive<String>,
    signals: Vec<String>,
}

impl Input {
    /// An input with the body cut to [`BODY_LIMIT`] characters.
    pub fn new(sender: impl Into<String>, subject: impl Into<String>, body: &str) -> Self {
        let body = match body.char_indices().nth(BODY_LIMIT) {
            Some((end, _)) => &body[..end],
            None => body,
        };
        Self {
            sender: Sensitive::new(sender.into()),
            domain: Sensitive::new(String::new()),
            spf: Status::Absent,
            dkim: Status::Absent,
            subject: Sensitive::new(subject.into()),
            body: Sensitive::new(body.to_owned()),
            signals: Vec::new(),
        }
    }

    /// The input for an email read into facts: the sender's name and
    /// address, the domain, SPF and DKIM, the subject and the snippet of
    /// the text, without the signature, the quoted history or long numbers
    /// (M3-10).
    pub fn from_facts(facts: &EmailFacts) -> Self {
        let name = facts.sender_name.expose();
        let address = facts.sender_address.expose();
        let sender = if name.is_empty() {
            address.clone()
        } else {
            format!("{name} <{address}>")
        };
        Self::new(sender, facts.subject.expose().as_str(), &facts.snippet())
            .with_sender_domain(facts.domain.expose().as_str())
            .with_authentication(
                facts.authentication.spf.status,
                facts.authentication.dkim.status,
            )
    }

    /// The sender's domain.
    #[must_use]
    pub fn with_sender_domain(mut self, domain: impl Into<String>) -> Self {
        self.domain = Sensitive::new(domain.into());
        self
    }

    /// The results of SPF and DKIM.
    #[must_use]
    pub const fn with_authentication(mut self, spf: Status, dkim: Status) -> Self {
        self.spf = spf;
        self.dkim = dkim;
        self
    }

    /// Adds the signals computed by the earlier layers. Each one is a short
    /// description written by the app, such as "tem link de descadastro",
    /// never text taken from the email.
    #[must_use]
    pub fn with_signals(mut self, signals: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.signals.extend(signals.into_iter().map(Into::into));
        self
    }

    /// The sender.
    pub const fn sender(&self) -> &Sensitive<String> {
        &self.sender
    }

    /// The sender's domain, empty when it is not known.
    pub const fn sender_domain(&self) -> &Sensitive<String> {
        &self.domain
    }

    /// The result of SPF.
    pub const fn spf(&self) -> Status {
        self.spf
    }

    /// The result of DKIM.
    pub const fn dkim(&self) -> Status {
        self.dkim
    }

    /// The subject.
    pub const fn subject(&self) -> &Sensitive<String> {
        &self.subject
    }

    /// The start of the text, at most [`BODY_LIMIT`] characters.
    pub const fn body(&self) -> &Sensitive<String> {
        &self.body
    }

    /// The signals of the earlier layers.
    pub fn signals(&self) -> &[String] {
        &self.signals
    }
}

/// What the classifier decided about one email.
#[derive(Clone, PartialEq)]
pub struct Classification {
    /// The category.
    pub category: Category,
    /// How sure the classifier is, from 0 to 1.
    pub confidence: f64,
    /// A short reason in Portuguese, shown to the person (RF11). It may
    /// quote text the sender controls, so it is shown as plain text, never
    /// as HTML.
    pub reason: String,
    /// The kind of email (P7).
    pub kind: EmailKind,
    /// Set when the answer could not be used and the email went to
    /// "Vale uma olhada" by RN01.
    pub fallback: Option<Fallback>,
    /// The tokens the call used, for the cost (RF31).
    pub usage: TokenUsage,
}

impl Classification {
    /// The classification used when the answer can't be trusted: never hide
    /// the email (RN01).
    pub fn look_later(why: Fallback) -> Self {
        Self {
            category: Category::ValeUmaOlhada,
            confidence: 0.0,
            reason: "A IA não deu uma resposta clara, então o e-mail fica à vista.".to_owned(),
            kind: EmailKind::Outro,
            fallback: Some(why),
            usage: TokenUsage::default(),
        }
    }

    /// The answer as the domain's decision rules take it: one that went to
    /// "Vale uma olhada" by RN01 is unusable there too.
    pub fn answer(&self) -> AiAnswer {
        match self.fallback {
            Some(_) => AiAnswer::Unusable,
            None => AiAnswer::Usable {
                category: self.category,
                confidence: self.confidence,
                reason: self.reason.clone(),
                kind: self.kind,
            },
        }
    }
}

/// The reason may quote the email, so it is kept out of `Debug`.
impl fmt::Debug for Classification {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Classification")
            .field("category", &self.category)
            .field("confidence", &self.confidence)
            .field("reason", &Sensitive::new(&self.reason))
            .field("kind", &self.kind)
            .field("fallback", &self.fallback)
            .field("usage", &self.usage)
            .finish()
    }
}

/// Why an answer went to "Vale uma olhada" instead of being used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fallback {
    /// The provider's safety filters blocked the email or the answer. A
    /// scam may be blocked like this instead of being called dangerous.
    Blocked,
    /// The answer was cut off, broke the schema or could not be read.
    Unusable,
}

/// Tokens used by one call. Output and thinking tokens are both billed at
/// the output price.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TokenUsage {
    /// Tokens sent: instructions, schema and the email.
    pub input: u64,
    /// Tokens of the answer.
    pub output: u64,
    /// Tokens the model spent thinking.
    pub thinking: u64,
}

/// Why the classifier could not answer. The email stays where it is and is
/// classified again later.
#[derive(Debug)]
#[non_exhaustive]
pub enum ClassifyError {
    /// The provider's quota ran out for now (429).
    QuotaExceeded {
        /// How long the provider asked to wait, when it said.
        retry_after: Option<Duration>,
    },
    /// The credential was refused (401 or 403).
    CredentialRefused,
    /// The provider could not be reached or was unavailable (5xx).
    Unavailable,
    /// Any other error status from the provider. A 400 or 404 means the
    /// settings are wrong, for example a model the region does not offer:
    /// asking again will not help.
    Status(u16),
    /// The request could not be built.
    Unexpected(String),
}

impl fmt::Display for ClassifyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::QuotaExceeded { .. } => f.write_str("the AI quota ran out for now"),
            Self::CredentialRefused => f.write_str("the AI provider refused the credential"),
            Self::Unavailable => f.write_str("the AI provider could not be reached"),
            Self::Status(status) => write!(f, "the AI provider answered {status}"),
            Self::Unexpected(why) => write!(f, "the AI call failed: {why}"),
        }
    }
}

impl ClassifyError {
    /// Whether the error comes from wrong settings (400 or 404), so the
    /// email should not be sent again until the settings change.
    pub const fn is_configuration(&self) -> bool {
        matches!(self, Self::Status(400 | 404))
    }
}

impl std::error::Error for ClassifyError {}

/// Classifies one email. Implemented by the Gemini provider and by the fake
/// one used in tests and in CI.
pub trait Classifier {
    /// The model that answers, kept with each classification (RF31).
    fn model(&self) -> &str;

    /// Classifies the email. An answer that can't be used becomes
    /// [`Classification::look_later`], never an error.
    fn classify(
        &self,
        input: &Input,
    ) -> impl Future<Output = Result<Classification, ClassifyError>> + Send;
}

/// A borrowed classifier classifies like the one it borrows, so a caller
/// can keep it and still lend it out.
impl<C: Classifier + Sync> Classifier for &C {
    fn model(&self) -> &str {
        (**self).model()
    }

    fn classify(
        &self,
        input: &Input,
    ) -> impl Future<Output = Result<Classification, ClassifyError>> + Send {
        (**self).classify(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_is_cut_at_fifteen_hundred_characters() {
        let long = "ção".repeat(BODY_LIMIT);
        let input = Input::new("a", "b", &long);
        assert_eq!(input.body().expose().chars().count(), BODY_LIMIT);
        let short = Input::new("a", "b", "curto");
        assert_eq!(short.body().expose(), "curto");
    }

    #[test]
    fn debug_never_shows_the_email() {
        let input = Input::new(
            "remetente-inventado",
            "assunto-inventado",
            "texto-inventado",
        );
        let shown = format!("{input:?}");
        for text in [
            "remetente-inventado",
            "assunto-inventado",
            "texto-inventado",
        ] {
            assert!(!shown.contains(text), "{shown}");
        }
        let mut classification = Classification::look_later(Fallback::Unusable);
        classification.reason = "motivo-inventado".into();
        assert!(!format!("{classification:?}").contains("motivo-inventado"));
    }

    #[test]
    fn doubt_never_hides_an_email() {
        for why in [Fallback::Blocked, Fallback::Unusable] {
            let fallback = Classification::look_later(why);
            assert_eq!(fallback.category, Category::ValeUmaOlhada);
            assert_eq!(fallback.fallback, Some(why));
            assert!(!fallback.reason.to_lowercase().contains("incerteza"));
        }
    }

    #[test]
    fn a_fallback_is_unusable_for_the_domain() {
        for why in [Fallback::Blocked, Fallback::Unusable] {
            assert_eq!(Classification::look_later(why).answer(), AiAnswer::Unusable);
        }
        let answer = Classification {
            category: Category::Perigosos,
            confidence: 0.9,
            reason: "motivo".into(),
            kind: EmailKind::Golpe,
            fallback: None,
            usage: TokenUsage::default(),
        }
        .answer();
        assert_eq!(
            answer,
            AiAnswer::Usable {
                category: Category::Perigosos,
                confidence: 0.9,
                reason: "motivo".into(),
                kind: EmailKind::Golpe,
            }
        );
    }

    #[test]
    fn only_wrong_settings_are_configuration_errors() {
        assert!(ClassifyError::Status(400).is_configuration());
        assert!(ClassifyError::Status(404).is_configuration());
        assert!(!ClassifyError::Status(409).is_configuration());
        assert!(!ClassifyError::Unavailable.is_configuration());
        assert!(!ClassifyError::QuotaExceeded { retry_after: None }.is_configuration());
    }
}
