//! SPF, DKIM and DMARC from the `Authentication-Results` header that
//! Microsoft's servers added.
//!
//! Microsoft stamps its checks in an `Authentication-Results` header with a
//! `compauth` field, its composite result, which other servers don't write.
//! Each server that handles a message adds its headers on top, so the one
//! Microsoft added on arrival is the first in the list. Headers further down
//! came before Microsoft, from servers the sender chose, and may be forged.
//! So only the first header counts, and only when it has `compauth`.

use crate::sensitive::Sensitive;

/// The result of one check, as the app uses it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    /// The check passed.
    Pass,
    /// The check failed, including SPF's soft fail.
    Fail,
    /// No result the app can use: not checked, no record, a temporary or
    /// permanent error, a neutral answer or DMARC's best guess.
    Absent,
}

/// One check and the domain it was about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    /// The result.
    pub status: Status,
    /// The domain checked: `smtp.mailfrom` for SPF, `header.d` for DKIM and
    /// `header.from` for DMARC.
    pub domain: Sensitive<Option<String>>,
}

impl Check {
    /// A check with no result.
    pub const fn absent() -> Self {
        Self {
            status: Status::Absent,
            domain: Sensitive::new(None),
        }
    }
}

/// SPF, DKIM and DMARC of one email.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authentication {
    /// SPF.
    pub spf: Check,
    /// DKIM.
    pub dkim: Check,
    /// DMARC.
    pub dmarc: Check,
}

impl Authentication {
    /// No result for any of the three.
    pub const fn absent() -> Self {
        Self {
            spf: Check::absent(),
            dkim: Check::absent(),
            dmarc: Check::absent(),
        }
    }

    /// Reads the checks from the email's `Authentication-Results` headers,
    /// in the order the server gave them, newest first.
    pub fn read(headers: &[String]) -> Self {
        match headers.first() {
            Some(first) if has_compauth(first) => parse(first),
            _ => Self::absent(),
        }
    }
}

fn has_compauth(header: &str) -> bool {
    header
        .split(';')
        .any(|clause| method(clause).is_some_and(|(name, _)| name == "compauth"))
}

fn parse(header: &str) -> Authentication {
    let mut found = Authentication::absent();
    for clause in header.split(';') {
        let Some((name, result)) = method(clause) else {
            continue;
        };
        let (check, property) = match name.as_str() {
            "spf" => (&mut found.spf, "smtp.mailfrom"),
            "dkim" => (&mut found.dkim, "header.d"),
            "dmarc" => (&mut found.dmarc, "header.from"),
            _ => continue,
        };
        if check.status != Status::Absent || check.domain.expose().is_some() {
            continue;
        }
        check.status = match (name.as_str(), result.as_str()) {
            (_, "pass") => Status::Pass,
            (_, "fail") | ("spf", "softfail") => Status::Fail,
            _ => Status::Absent,
        };
        check.domain = Sensitive::new(value(clause, property));
    }
    found
}

/// The method and its result, such as `("spf", "pass")`, in lower case.
fn method(clause: &str) -> Option<(String, String)> {
    let word = clause.split_whitespace().next()?;
    let (name, result) = word.split_once('=')?;
    Some((name.to_ascii_lowercase(), result.to_ascii_lowercase()))
}

/// The value of `property=` in the clause, outside comments, as a domain.
fn value(clause: &str, property: &str) -> Option<String> {
    let mut depth = 0_u32;
    let outside: String = clause
        .chars()
        .filter(|&c| {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth = depth.saturating_sub(1);
                    return false;
                }
                _ => {}
            }
            depth == 0
        })
        .collect();
    let wanted = format!("{property}=");
    let word = outside
        .split_whitespace()
        .find(|word| word.to_ascii_lowercase().starts_with(&wanted))?;
    let domain = &word[wanted.len()..];
    let domain = domain.rsplit_once('@').map_or(domain, |(_, domain)| domain);
    if domain.eq_ignore_ascii_case("none") {
        return None;
    }
    super::domain::normalize(domain)
}
