//! The words and domains the triage looks for, kept in `patterns.txt` so the
//! product owner can review them without reading code.
//!
//! The file has sections, each a name in brackets followed by one
//! expression per line. Lines that start with `#` are comments. Every
//! expression is kept in lower case and without accents, the way
//! [`fold`] reads the email.

use std::sync::LazyLock;

use super::security::lookalike::fold;

/// The file, read when the app is built.
const TEXT: &str = include_str!("patterns.txt");

/// The sections of the file, by name in lower case and without accents.
const MONEY: &str = "dinheiro";
const ACCOUNT: &str = "conta";
const CODES: &str = "codigo";
const EXCEPTIONS: &str = "nao protege";
const MARKETING: &str = "marketing";
const NO_REPLY: &str = "sem resposta";
const REQUESTS: &str = "pedido de dados";
const PUBLIC_DOMAINS: &str = "dominios publicos";

/// The expressions of each section.
#[derive(Debug, Default)]
pub(crate) struct Patterns {
    /// Payments, bills, invoices and PIX (RN10).
    pub(crate) money: Vec<String>,
    /// An action on the person's account (RN10, D21).
    pub(crate) account: Vec<String>,
    /// Access and verification codes (RN11).
    pub(crate) codes: Vec<String>,
    /// Bits of a promotion that hold one of the expressions above, taken
    /// out before the comparison.
    pub(crate) exceptions: Vec<String>,
    /// Marketing words in a subject (RN09).
    pub(crate) marketing: Vec<String>,
    /// Bits of the address of a sender that takes no replies.
    pub(crate) no_reply: Vec<String>,
    /// Requests for a password, card details or a code (layer 1).
    pub(crate) requests: Vec<String>,
    /// Email domains where anyone can open an address.
    pub(crate) public_domains: Vec<String>,
}

static PATTERNS: LazyLock<Patterns> = LazyLock::new(|| read(TEXT).0);

/// The patterns of `patterns.txt`.
pub(crate) fn patterns() -> &'static Patterns {
    &PATTERNS
}

/// Reads a patterns file: the patterns, and every line it could not place,
/// which the tests require to be none.
fn read(text: &str) -> (Patterns, Vec<String>) {
    let mut patterns = Patterns::default();
    let mut problems = Vec::new();
    let mut section: Option<&mut Vec<String>> = None;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            section = match fold(name.trim()).as_str() {
                MONEY => Some(&mut patterns.money),
                ACCOUNT => Some(&mut patterns.account),
                CODES => Some(&mut patterns.codes),
                EXCEPTIONS => Some(&mut patterns.exceptions),
                MARKETING => Some(&mut patterns.marketing),
                NO_REPLY => Some(&mut patterns.no_reply),
                REQUESTS => Some(&mut patterns.requests),
                PUBLIC_DOMAINS => Some(&mut patterns.public_domains),
                _ => {
                    problems.push(format!("unknown section {line}"));
                    None
                }
            };
            continue;
        }
        let Some(entries) = section.as_deref_mut() else {
            problems.push(format!("outside a section: {line}"));
            continue;
        };
        let entry = words(line);
        if entries.contains(&entry) {
            problems.push(format!("twice: {line}"));
        } else {
            entries.push(entry);
        }
    }
    (patterns, problems)
}

/// Text as the patterns are compared with it: in lower case, without
/// accents, and with every run of spaces and line breaks as one space.
pub(crate) fn words(text: &str) -> String {
    fold(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `words` with every whole-word appearance of each phrase replaced by a
/// mark that no expression holds, so that nothing matches across it.
pub(crate) fn without(words: &str, phrases: &[String]) -> String {
    let mut words = words.to_owned();
    for phrase in phrases {
        while let Some(start) = find_phrase(&words, phrase) {
            words.replace_range(start..start + phrase.len(), "|");
        }
    }
    words
}

/// Whether `phrase` appears in `words` as whole words: the characters next
/// to it, if any, are not letters or digits. A phrase with no letter or
/// digit, such as `%`, counts anywhere. Both come from [`words`].
pub(crate) fn has_phrase(words: &str, phrase: &str) -> bool {
    find_phrase(words, phrase).is_some()
}

fn find_phrase(words: &str, phrase: &str) -> Option<usize> {
    if phrase.is_empty() {
        return None;
    }
    let symbol = !phrase.chars().any(char::is_alphanumeric);
    words
        .match_indices(phrase)
        .map(|(start, _)| start)
        .find(|&start| {
            if symbol {
                return true;
            }
            let end = start + phrase.len();
            let before = words[..start].chars().next_back();
            let after = words[end..].chars().next();
            !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_file_has_every_section_and_nothing_else() {
        let (patterns, problems) = read(TEXT);
        assert_eq!(problems, Vec::<String>::new());
        for (name, entries) in [
            (MONEY, &patterns.money),
            (ACCOUNT, &patterns.account),
            (CODES, &patterns.codes),
            (EXCEPTIONS, &patterns.exceptions),
            (MARKETING, &patterns.marketing),
            (NO_REPLY, &patterns.no_reply),
            (REQUESTS, &patterns.requests),
            (PUBLIC_DOMAINS, &patterns.public_domains),
        ] {
            assert!(!entries.is_empty(), "{name} is empty");
            for entry in entries {
                assert_eq!(*entry, words(entry), "{entry}");
                assert!(!entry.is_empty());
            }
        }
    }

    #[test]
    fn accents_case_and_spaces_do_not_matter() {
        let (patterns, problems) =
            read("[Código]\n  Código  de   Acesso \n[dinheiro]\nCobrança da\n");
        assert!(problems.is_empty());
        assert_eq!(patterns.codes, ["codigo de acesso"]);
        assert_eq!(patterns.money, ["cobranca da"]);
        assert_eq!(words("Sua\n FATURA  fechou"), "sua fatura fechou");
    }

    #[test]
    fn a_misplaced_or_repeated_line_is_a_problem() {
        let (_, problems) = read("boleto\n[outra]\nx\n[conta]\nnovo acesso\nNovo Acesso\n");
        assert_eq!(problems.len(), 4, "{problems:?}");
    }

    #[test]
    fn a_phrase_counts_only_as_whole_words() {
        assert!(has_phrase("seu boleto do mes", "boleto do"));
        assert!(has_phrase("nf-e emitida", "nf-e"));
        assert!(has_phrase("pague: seu boleto.", "seu boleto"));
        assert!(!has_phrase("seu boletos", "seu boleto"));
        assert!(!has_phrase("reboleto do", "boleto do"));
        assert!(!has_phrase("payment due", ""));
        assert!(has_phrase("10% no pix", "%"));
        assert!(has_phrase("ate 50%off", "%"));
    }

    #[test]
    fn an_exception_takes_out_only_its_own_words() {
        let exceptions = ["garanta seus ingressos".to_owned()];
        let text = without("garanta seus ingressos do show", &exceptions);
        assert_eq!(text, "| do show");
        assert!(!has_phrase(&text, "seus ingressos do"));
        let both = "seus ingressos do show seguem. garanta seus ingressos do outro";
        assert!(has_phrase(&without(both, &exceptions), "seus ingressos do"));
        assert_eq!(
            without("regaranta seus ingressos", &exceptions),
            "regaranta seus ingressos"
        );
    }
}
