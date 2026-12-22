//! The piece of the text that goes to the AI (Arq 7.4, RN08).
//!
//! Only what the AI needs: the text without the signature or the quoted
//! history of earlier messages, with every long number masked, cut to
//! [`SNIPPET_LIMIT`] characters.

/// How many characters of the text go to the AI, at most (Arq 7.4).
pub const SNIPPET_LIMIT: usize = 1500;

/// What stands in for a long number.
pub const MASK: &str = "[número]";

/// How many digits make a number long enough to mask: a CPF, a CNPJ, a
/// card, an account, a phone or an access code.
const LONG_NUMBER: usize = 6;

/// Lines that start a signature, compared in lower case: the delimiter
/// `--`, a mobile app's line and the usual closings. Everything from the
/// first one on is left out.
const SIGNATURE_STARTS: &[&str] = &[
    "enviado do meu",
    "enviado de meu",
    "enviado pelo",
    "sent from my",
    "get outlook for",
    "obter o outlook para",
];

/// Closings that, alone on a line after some text, start a signature.
/// "Obrigado" and "thanks" are left out: an email may start with them.
const CLOSINGS: &[&str] = &[
    "atenciosamente",
    "att",
    "abraços",
    "abraço",
    "abs",
    "cordialmente",
    "best regards",
    "kind regards",
    "regards",
    "cheers",
];

/// Lines that start the quoted history of earlier messages, compared in
/// lower case. Everything from the first one on is left out.
const HISTORY_MARKERS: &[&str] = &["original message", "mensagem original"];

/// The text as the AI gets it.
pub(crate) fn snippet(text: &str) -> String {
    let mut kept = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if starts_signature(trimmed, !kept.is_empty()) || starts_history(trimmed) {
            break;
        }
        if trimmed.starts_with('>') {
            continue;
        }
        kept.push(line);
    }
    let masked = mask_long_numbers(kept.join("\n").trim());
    match masked.char_indices().nth(SNIPPET_LIMIT) {
        Some((end, _)) => masked[..end].to_owned(),
        None => masked,
    }
}

fn starts_signature(line: &str, after_text: bool) -> bool {
    let lower = line.to_lowercase();
    if lower == "--"
        || lower.starts_with("-- ")
        || (lower.len() >= 4 && lower.chars().all(|c| c == '_'))
    {
        return true;
    }
    let bare = lower.trim_end_matches([',', '.', '!']).trim();
    SIGNATURE_STARTS
        .iter()
        .any(|start| lower.starts_with(start))
        || (after_text && CLOSINGS.contains(&bare))
}

/// "Em 10 de jan. de 2027, Fulano escreveu:", "On Mon, Jan 10, Fulano
/// wrote:" and "-----Original Message-----".
fn starts_history(line: &str) -> bool {
    let lower = line.to_lowercase();
    (lower.starts_with("em ") && lower.ends_with("escreveu:"))
        || (lower.starts_with("on ") && lower.ends_with("wrote:"))
        || HISTORY_MARKERS.iter().any(|marker| lower.contains(marker))
}

/// Replaces each run of digits with [`LONG_NUMBER`] digits or more, even
/// split by dots, dashes or single spaces, with [`MASK`].
fn mask_long_numbers(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_digit() {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // A run: digits, joined by one separator between two digits.
        let start = i;
        let mut end = i;
        let mut digits = 0;
        let mut j = i;
        while j < chars.len() {
            if chars[j].is_ascii_digit() {
                digits += 1;
                j += 1;
                end = j;
            } else if matches!(chars[j], '.' | '-' | ' ')
                && chars.get(j + 1).is_some_and(char::is_ascii_digit)
            {
                j += 1;
            } else {
                break;
            }
        }
        if digits >= LONG_NUMBER {
            out.push_str(MASK);
        } else {
            out.extend(&chars[start..end]);
        }
        i = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rn08_long_numbers_are_masked_short_ones_stay() {
        for (text, expected) in [
            ("CPF 123.456.789-09", "CPF [número]"),
            ("CNPJ 12.345.678/0001-90", "CNPJ [número]/[número]"),
            ("cartão 4111 1111 1111 1111", "cartão [número]"),
            ("conta 12345-6", "conta [número]"),
            ("ligue (11) 98765-4321", "ligue (11) [número]"),
            ("código 482913", "código [número]"),
            ("código 208 415", "código [número]"),
            ("pedido 12345", "pedido 12345"),
            ("R$ 2.318,55 em 10/01/2027", "R$ 2.318,55 em 10/01/2027"),
            ("dia 10 de 2027", "dia 10 de 2027"),
        ] {
            assert_eq!(mask_long_numbers(text), expected, "{text}");
        }
    }

    #[test]
    fn rn08_the_signature_is_left_out() {
        for text in [
            "Segue o relatório.\n--\nAna Souza\n(11) 3333-4444",
            "Segue o relatório.\nAtenciosamente,\nAna Souza\nDiretora",
            "Segue o relatório.\nEnviado do meu iPhone",
            "Segue o relatório.\nBest regards\nAna",
            "Segue o relatório.\n________\nAna Souza",
        ] {
            assert_eq!(snippet(text), "Segue o relatório.", "{text}");
        }
    }

    #[test]
    fn rn08_the_quoted_history_is_left_out() {
        for text in [
            "Pode ser amanhã.\nEm ter., 10 de jan. de 2027 às 10:00, Bruno escreveu:\nVamos marcar?",
            "Pode ser amanhã.\nOn Tue, Jan 10, 2027 at 10:00 AM Bruno wrote:\nShall we meet?",
            "Pode ser amanhã.\n-----Original Message-----\nFrom: Bruno",
            "Pode ser amanhã.\n----- Mensagem original -----\nDe: Bruno",
            "Pode ser amanhã.\n> Vamos marcar?\n> Bruno",
        ] {
            assert_eq!(snippet(text), "Pode ser amanhã.", "{text}");
        }
    }

    #[test]
    fn a_closing_inside_a_sentence_or_first_is_not_a_signature() {
        let text = "Obrigado pelo pagamento.\nAtenciosamente vamos responder.";
        assert_eq!(snippet(text), text);
        let first = "Abraço!\nSeu pedido saiu para entrega.";
        assert_eq!(snippet(first), first);
        let thanks = "Obrigado!\nSeu pedido saiu para entrega.";
        assert_eq!(snippet(thanks), thanks);
    }

    #[test]
    fn the_snippet_is_cut_at_fifteen_hundred_characters() {
        let long = "é".repeat(2000);
        assert_eq!(snippet(&long).chars().count(), SNIPPET_LIMIT);
        let numbers = format!("{} 1234567", "a".repeat(1490));
        let cut = snippet(&numbers);
        assert!(cut.chars().count() <= SNIPPET_LIMIT);
        assert!(!cut.contains("1234567"));
    }
}
