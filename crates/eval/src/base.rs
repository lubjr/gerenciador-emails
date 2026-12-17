//! The evaluation base in `fixtures/base.toml`.
//!
//! Every case says which category it should land in and which rule
//! justifies that. Senders and subjects are invented: the repository is
//! public, so no real sender or subject may appear in the file.

use serde::Deserialize;

/// The base as it is kept in the repository.
const BASE: &str = include_str!("../fixtures/base.toml");

/// Where a case came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// One of the client's examples, anonymized.
    Cliente,
    /// A short case we wrote ourselves.
    Nossos,
}

/// The category the app should give the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Category {
    /// Importante.
    Importante,
    /// Vale uma olhada.
    ValeUmaOlhada,
    /// Promoções e avisos.
    PromocoesEAvisos,
    /// Perigosos.
    Perigosos,
}

/// One example message and what the triage should do with it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    /// Short unique name.
    pub id: String,
    /// Where the case came from.
    pub source: Source,
    /// Invented sender.
    pub sender: String,
    /// Invented subject.
    pub subject: String,
    /// Start of the text, when the case has one.
    #[serde(default)]
    pub preview: Option<String>,
    /// The client's group or kind.
    pub group: String,
    /// Whether the client finds it useful.
    pub useful: bool,
    /// The category the app should give it.
    pub expected: Category,
    /// The rule that justifies the expected category.
    pub rule: String,
    /// Left out of the targets until the doubt is settled.
    #[serde(default)]
    pub doubtful: bool,
    /// A remark, when there is one.
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    case: Vec<Case>,
}

/// Why the base could not be loaded.
#[derive(Debug)]
pub struct BaseError(String);

impl std::fmt::Display for BaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the evaluation base is invalid: {}", self.0)
    }
}

impl std::error::Error for BaseError {}

/// Loads the base kept in the repository.
pub fn load() -> Result<Vec<Case>, BaseError> {
    parse(BASE)
}

/// Reads a base from TOML text and checks that every case is complete.
pub fn parse(text: &str) -> Result<Vec<Case>, BaseError> {
    let file: File = toml::from_str(text).map_err(|e| BaseError(e.to_string()))?;
    let mut seen = std::collections::HashSet::new();
    for case in &file.case {
        if !seen.insert(case.id.as_str()) {
            return Err(BaseError(format!("case {} appears twice", case.id)));
        }
        for (field, value) in [
            ("sender", &case.sender),
            ("subject", &case.subject),
            ("group", &case.group),
            ("rule", &case.rule),
        ] {
            if value.trim().is_empty() {
                return Err(BaseError(format!("case {} has no {field}", case.id)));
            }
        }
    }
    Ok(file.case)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Vec<Case> {
        load().expect("the base loads")
    }

    fn client(useful: bool) -> usize {
        base()
            .iter()
            .filter(|c| c.source == Source::Cliente && c.useful == useful)
            .count()
    }

    #[test]
    fn has_the_clients_fifteen_useful_and_thirty_six_useless() {
        assert_eq!(client(true), 15);
        assert_eq!(client(false), 36);
    }

    #[test]
    fn has_at_least_ten_cases_of_our_own() {
        let ours = base().iter().filter(|c| c.source == Source::Nossos).count();
        assert!(ours >= 10, "only {ours} cases of our own");
    }

    #[test]
    fn only_the_round_summary_is_doubtful() {
        let doubtful: Vec<_> = base().into_iter().filter(|c| c.doubtful).collect();
        assert_eq!(doubtful.len(), 1);
        let case = &doubtful[0];
        assert_eq!(case.source, Source::Cliente);
        assert!(case.note.as_deref().is_some_and(|n| n.contains("P9")));
    }

    #[test]
    fn useful_mail_never_lands_in_promotions() {
        for case in base().iter().filter(|c| c.useful) {
            assert_ne!(case.expected, Category::PromocoesEAvisos, "{}", case.id);
        }
    }

    #[test]
    fn covers_the_protected_subjects_and_scams() {
        let base = base();
        let has = |rule: &str| base.iter().any(|c| c.rule.starts_with(rule));
        assert!(has("RN10"));
        assert!(has("RN11"));
        assert!(base.iter().any(|c| c.expected == Category::Perigosos));
    }

    #[test]
    fn a_repeated_id_is_refused() {
        let one = "[[case]]\nid = \"a\"\nsource = \"nossos\"\nsender = \"s\"\nsubject = \"t\"\ngroup = \"g\"\nuseful = true\nexpected = \"importante\"\nrule = \"r\"\n";
        assert!(parse(one).is_ok());
        let error = parse(&format!("{one}{one}")).unwrap_err();
        assert!(error.to_string().contains("twice"));
    }

    #[test]
    fn a_case_without_a_rule_is_refused() {
        let text = "[[case]]\nid = \"a\"\nsource = \"nossos\"\nsender = \"s\"\nsubject = \"t\"\ngroup = \"g\"\nuseful = true\nexpected = \"importante\"\nrule = \" \"\n";
        assert!(parse(text).unwrap_err().to_string().contains("no rule"));
    }

    #[test]
    fn an_unknown_category_is_refused() {
        let text = "[[case]]\nid = \"a\"\nsource = \"nossos\"\nsender = \"s\"\nsubject = \"t\"\ngroup = \"g\"\nuseful = true\nexpected = \"urgente\"\nrule = \"r\"\n";
        assert!(parse(text).is_err());
    }
}
