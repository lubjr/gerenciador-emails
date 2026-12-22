//! What the triage knows about an email, read once from what the mirror
//! keeps, the same way in the app and in the eval tool (Arq 6.1, 6.3).
//!
//! Every piece of the email is [`Sensitive`], so none of it reaches a log
//! or `Debug`.

mod auth;
pub(crate) mod domain;
mod html;
mod snippet;
mod style;

pub use auth::{Authentication, Check, Status};
pub use snippet::{MASK, SNIPPET_LIMIT};

use crate::sensitive::Sensitive;

/// What the mirror keeps of an email, as the triage reads it.
#[derive(Debug, Clone, Copy)]
pub struct MailParts<'a> {
    /// The sender's display name, which can be empty.
    pub sender_name: &'a str,
    /// The sender's address.
    pub sender_address: &'a str,
    /// The subject.
    pub subject: &'a str,
    /// The body as the provider sent it.
    pub body: &'a str,
    /// Whether the body is HTML.
    pub body_is_html: bool,
    /// The `List-Unsubscribe` header, when there is one.
    pub list_unsubscribe: Option<&'a str>,
    /// The `Precedence` header, when there is one.
    pub precedence: Option<&'a str>,
    /// The `Authentication-Results` headers, newest first.
    pub authentication_results: &'a [String],
}

/// A link in the body: the text shown and where it leads.
#[derive(Clone, PartialEq, Eq)]
pub struct Link {
    /// The text the person sees.
    pub text: String,
    /// The destination, as written.
    pub target: String,
    /// The domain the text shows, when it shows one.
    pub shown_domain: Option<String>,
    /// The domain of the destination, when it has one.
    pub target_domain: Option<String>,
}

impl Link {
    /// A link with its domains read from the text and the destination.
    pub fn new(text: &str, target: &str) -> Self {
        Self {
            text: text.to_owned(),
            target: target.to_owned(),
            shown_domain: domain::shown_in(text),
            target_domain: domain::of_link(target),
        }
    }

    /// Whether the text shows one domain and the link leads to another
    /// registrable domain.
    pub fn misleads(&self) -> bool {
        match (&self.shown_domain, &self.target_domain) {
            (Some(shown), Some(target)) => {
                domain::registrable(shown) != domain::registrable(target)
            }
            _ => false,
        }
    }
}

/// The text and the destination come from the email, so `Debug` hides
/// them, and the domains too.
impl std::fmt::Debug for Link {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Link")
            .field("text", &Sensitive::new(()))
            .field("target", &Sensitive::new(()))
            .field("misleads", &self.misleads())
            .finish()
    }
}

/// What the triage knows about one email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailFacts {
    /// The sender's display name, which can be empty.
    pub sender_name: Sensitive<String>,
    /// The sender's address.
    pub sender_address: Sensitive<String>,
    /// The sender's domain, in lower case and Punycode. Empty when the
    /// address has none.
    pub domain: Sensitive<String>,
    /// The part of the domain someone registered, such as `loja.com.br`
    /// for `mail.loja.com.br`.
    pub registrable_domain: Sensitive<String>,
    /// The subject.
    pub subject: Sensitive<String>,
    /// The plain text of the body, without scripts, styles or comments.
    pub text: Sensitive<String>,
    /// The links of the body, in order.
    pub links: Sensitive<Vec<Link>>,
    /// SPF, DKIM and DMARC from the header Microsoft added.
    pub authentication: Authentication,
    /// The `List-Unsubscribe` header, when there is one.
    pub list_unsubscribe: Sensitive<Option<String>>,
    /// The `Precedence` header, when there is one. None says nothing: the
    /// emails mirrored before it was kept have none.
    pub precedence: Sensitive<Option<String>>,
}

impl EmailFacts {
    /// Reads the facts of an email.
    pub fn read(parts: MailParts<'_>) -> Self {
        let domain = domain::of_address(parts.sender_address).unwrap_or_default();
        let (text, links) = if parts.body_is_html {
            html::read(parts.body)
        } else {
            html::read_text(parts.body)
        };
        Self {
            sender_name: Sensitive::new(parts.sender_name.trim().to_owned()),
            sender_address: Sensitive::new(parts.sender_address.trim().to_owned()),
            registrable_domain: Sensitive::new(domain::registrable(&domain)),
            domain: Sensitive::new(domain),
            subject: Sensitive::new(parts.subject.to_owned()),
            text: Sensitive::new(text),
            links: Sensitive::new(links),
            authentication: Authentication::read(parts.authentication_results),
            list_unsubscribe: Sensitive::new(parts.list_unsubscribe.map(str::to_owned)),
            precedence: Sensitive::new(parts.precedence.map(str::to_owned)),
        }
    }

    /// The piece of the text that goes to the AI: without the signature or
    /// the quoted history, long numbers masked, at most [`SNIPPET_LIMIT`]
    /// characters (Arq 7.4, RN08).
    pub fn snippet(&self) -> String {
        snippet::snippet(self.text.expose())
    }

    /// Facts given piece by piece, for tests.
    pub fn builder() -> Builder {
        Builder::default()
    }
}

/// Builds facts without reading an email, for the tests of the layers.
#[derive(Debug, Clone, Default)]
pub struct Builder {
    name: String,
    address: String,
    subject: String,
    text: String,
    links: Vec<Link>,
    spf: Option<(Status, String)>,
    dkim: Option<(Status, String)>,
    dmarc: Option<(Status, String)>,
    list_unsubscribe: Option<String>,
    precedence: Option<String>,
}

impl Builder {
    /// The sender.
    #[must_use]
    pub fn sender(mut self, name: &str, address: &str) -> Self {
        name.clone_into(&mut self.name);
        address.clone_into(&mut self.address);
        self
    }

    /// The subject.
    #[must_use]
    pub fn subject(mut self, subject: &str) -> Self {
        subject.clone_into(&mut self.subject);
        self
    }

    /// The plain text of the body.
    #[must_use]
    pub fn text(mut self, text: &str) -> Self {
        text.clone_into(&mut self.text);
        self
    }

    /// A link with its shown text and destination.
    #[must_use]
    pub fn link(mut self, text: &str, target: &str) -> Self {
        self.links.push(Link::new(text, target));
        self
    }

    /// The SPF result, about `domain`.
    #[must_use]
    pub fn spf(mut self, status: Status, domain: &str) -> Self {
        self.spf = Some((status, domain.to_owned()));
        self
    }

    /// The DKIM result, about `domain`.
    #[must_use]
    pub fn dkim(mut self, status: Status, domain: &str) -> Self {
        self.dkim = Some((status, domain.to_owned()));
        self
    }

    /// The DMARC result, about `domain`.
    #[must_use]
    pub fn dmarc(mut self, status: Status, domain: &str) -> Self {
        self.dmarc = Some((status, domain.to_owned()));
        self
    }

    /// The `List-Unsubscribe` header.
    #[must_use]
    pub fn list_unsubscribe(mut self, value: &str) -> Self {
        self.list_unsubscribe = Some(value.to_owned());
        self
    }

    /// The `Precedence` header.
    #[must_use]
    pub fn precedence(mut self, value: &str) -> Self {
        self.precedence = Some(value.to_owned());
        self
    }

    /// The facts.
    pub fn build(self) -> EmailFacts {
        let check = |given: Option<(Status, String)>| {
            given.map_or_else(Check::absent, |(status, domain)| Check {
                status,
                domain: Sensitive::new(domain::normalize(&domain)),
            })
        };
        let domain = domain::of_address(&self.address).unwrap_or_default();
        EmailFacts {
            sender_name: Sensitive::new(self.name),
            sender_address: Sensitive::new(self.address),
            registrable_domain: Sensitive::new(domain::registrable(&domain)),
            domain: Sensitive::new(domain),
            subject: Sensitive::new(self.subject),
            text: Sensitive::new(self.text),
            links: Sensitive::new(self.links),
            authentication: Authentication {
                spf: check(self.spf),
                dkim: check(self.dkim),
                dmarc: check(self.dmarc),
            },
            list_unsubscribe: Sensitive::new(self.list_unsubscribe),
            precedence: Sensitive::new(self.precedence),
        }
    }
}

#[cfg(test)]
mod tests;
