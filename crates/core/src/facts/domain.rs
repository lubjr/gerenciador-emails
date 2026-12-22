//! Domains: lower case, Punycode, the registrable part, and finding them
//! in addresses, links and shown text.

/// Second-level suffixes under which people register names, so that
/// `loja.com.br` and not `com.br` is the registrable domain. A short list
/// kept in code: the countries the client deals with, not the whole public
/// suffix list.
const SUFFIXES: &[&str] = &[
    "com.br", "net.br", "org.br", "gov.br", "edu.br", "art.br", "app.br", "blog.br", "dev.br",
    "eco.br", "emp.br", "ind.br", "inf.br", "jus.br", "leg.br", "mil.br", "coop.br", "co.uk",
    "org.uk", "ac.uk", "gov.uk", "me.uk", "ltd.uk", "plc.uk", "com.au", "net.au", "org.au",
    "com.ar", "com.mx", "com.pt", "co.jp", "co.nz", "co.za", "com.co", "com.uy", "com.py",
];

/// A domain in lower case, each label with non-ASCII letters written in
/// Punycode (`pão.example` becomes `xn--po-sia.example`). The trailing dot
/// of a fully qualified name is dropped. `None` when it is not a domain.
pub fn normalize(domain: &str) -> Option<String> {
    let domain = domain.trim().trim_end_matches('.');
    if domain.is_empty() {
        return None;
    }
    let mut labels = Vec::new();
    for label in domain.split('.') {
        let label: String = label.chars().flat_map(char::to_lowercase).collect();
        let valid = !label.is_empty()
            && label
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_');
        if !valid {
            return None;
        }
        if label.is_ascii() {
            labels.push(label);
        } else {
            labels.push(format!("xn--{}", punycode(&label)?));
        }
    }
    Some(labels.join("."))
}

/// The part of `domain` someone registers: the last two labels, or the last
/// three under a suffix of [`SUFFIXES`].
pub fn registrable(domain: &str) -> String {
    let labels: Vec<&str> = domain.split('.').collect();
    let keep =
        if labels.len() >= 3 && SUFFIXES.contains(&labels[labels.len() - 2..].join(".").as_str()) {
            3
        } else {
            2
        };
    labels[labels.len().saturating_sub(keep)..].join(".")
}

/// The domain of an email address: what comes after the last `@`.
pub fn of_address(address: &str) -> Option<String> {
    let (_, domain) = address.trim().rsplit_once('@')?;
    normalize(domain.trim_end_matches('>'))
}

/// The host of a link's destination, for `http`, `https` and `mailto`
/// links. A relative link has none.
pub fn of_link(target: &str) -> Option<String> {
    let target = target.trim();
    let lower = target.to_ascii_lowercase();
    if lower.starts_with("mailto:") {
        let address = target["mailto:".len()..].split(['?', ',']).next();
        return of_address(address.unwrap_or_default());
    }
    let rest = if lower.starts_with("http://") || lower.starts_with("https://") {
        &target[target.find("://")? + 3..]
    } else {
        target.strip_prefix("//")?
    };
    let authority = rest.split(['/', '?', '#', '\\']).next().unwrap_or_default();
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host);
    let host = if host.starts_with('[') {
        host.split_inclusive(']').next().unwrap_or(host)
    } else {
        host.split(':').next().unwrap_or(host)
    };
    if host.starts_with('[') {
        return Some(host.to_owned());
    }
    normalize(host)
}

/// The first domain the text of a link shows, such as the host of
/// `https://www.bank.example/x` or `www.bank.example`. `None` when the text
/// shows no domain, like "Clique aqui".
pub fn shown_in(text: &str) -> Option<String> {
    text.split_whitespace().find_map(|word| {
        let word = word.trim_matches(|c: char| "<>()[]{}\"'.,;:!?".contains(c));
        if word.contains("://") || word.to_ascii_lowercase().starts_with("mailto:") {
            return of_link(word);
        }
        if word.contains('@') {
            return of_address(word);
        }
        let host = word.split(['/', '?', '#']).next().unwrap_or_default();
        let labels: Vec<&str> = host.split('.').collect();
        let last = labels.last().copied().unwrap_or_default();
        let looks_like_one = labels.len() >= 2
            && labels.iter().all(|label| {
                !label.is_empty() && label.chars().all(|c| c.is_alphanumeric() || c == '-')
            })
            && last.chars().count() >= 2
            && last.chars().all(char::is_alphabetic);
        if looks_like_one {
            normalize(host)
        } else {
            None
        }
    })
}

const BASE: u32 = 36;
const T_MIN: u32 = 1;
const T_MAX: u32 = 26;
const SKEW: u32 = 38;
const DAMP: u32 = 700;

fn adapt(delta: u32, points: u32, first: bool) -> u32 {
    let mut delta = if first { delta / DAMP } else { delta / 2 };
    delta += delta / points;
    let mut k = 0;
    while delta > ((BASE - T_MIN) * T_MAX) / 2 {
        delta /= BASE - T_MIN;
        k += BASE;
    }
    k + (BASE - T_MIN + 1) * delta / (delta + SKEW)
}

const fn threshold(k: u32, bias: u32) -> u32 {
    if k <= bias {
        T_MIN
    } else if k >= bias + T_MAX {
        T_MAX
    } else {
        k - bias
    }
}

/// The domain with every `xn--` label written back in Unicode, so a label
/// in another alphabet can be compared with a known one. A label that is
/// not valid Punycode is kept as it is.
pub fn unicode(domain: &str) -> String {
    domain
        .split('.')
        .map(|label| {
            label
                .strip_prefix("xn--")
                .and_then(decode)
                .unwrap_or_else(|| label.to_owned())
        })
        .collect::<Vec<_>>()
        .join(".")
}

/// One Punycode label without the `xn--` prefix, decoded (RFC 3492).
fn decode(label: &str) -> Option<String> {
    let (basic, extended) = match label.rfind('-') {
        Some(at) => (&label[..at], &label[at + 1..]),
        None => ("", label),
    };
    if !basic.is_ascii() {
        return None;
    }
    let mut output: Vec<char> = basic.chars().collect();
    let (mut n, mut i, mut bias) = (128_u32, 0_u32, 72_u32);
    let mut digits = extended.bytes().peekable();
    while digits.peek().is_some() {
        let start = i;
        let mut weight = 1_u32;
        let mut k = BASE;
        loop {
            let digit = match digits.next()? {
                byte @ b'a'..=b'z' => u32::from(byte - b'a'),
                byte @ b'A'..=b'Z' => u32::from(byte - b'A'),
                byte @ b'0'..=b'9' => u32::from(byte - b'0') + 26,
                _ => return None,
            };
            i = i.checked_add(digit.checked_mul(weight)?)?;
            let t = threshold(k, bias);
            if digit < t {
                break;
            }
            weight = weight.checked_mul(BASE - t)?;
            k += BASE;
        }
        let length = u32::try_from(output.len()).ok()? + 1;
        bias = adapt(i - start, length, start == 0);
        n = n.checked_add(i / length)?;
        i %= length;
        output.insert(usize::try_from(i).ok()?, char::from_u32(n)?);
        i += 1;
    }
    Some(output.into_iter().collect())
}

/// Punycode of one label (RFC 3492), without the `xn--` prefix.
fn punycode(label: &str) -> Option<String> {
    fn digit(value: u32) -> char {
        let byte = if value < 26 {
            b'a' + value as u8
        } else {
            b'0' + (value - 26) as u8
        };
        char::from(byte)
    }
    let input: Vec<u32> = label.chars().map(u32::from).collect();
    let mut output: String = label.chars().filter(char::is_ascii).collect();
    let basic = u32::try_from(output.len()).ok()?;
    if basic > 0 {
        output.push('-');
    }
    let (mut n, mut delta, mut bias, mut handled) = (128_u32, 0_u32, 72_u32, basic);
    let total = u32::try_from(input.len()).ok()?;
    while handled < total {
        let m = input.iter().copied().filter(|&c| c >= n).min()?;
        delta = delta.checked_add((m - n).checked_mul(handled + 1)?)?;
        n = m;
        for &c in &input {
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c == n {
                let mut q = delta;
                let mut k = BASE;
                loop {
                    let t = threshold(k, bias);
                    if q < t {
                        break;
                    }
                    output.push(digit(t + (q - t) % (BASE - t)));
                    q = (q - t) / (BASE - t);
                    k += BASE;
                }
                output.push(digit(q));
                bias = adapt(delta, handled + 1, handled == basic);
                delta = 0;
                handled += 1;
            }
        }
        delta = delta.checked_add(1)?;
        n = n.checked_add(1)?;
    }
    Some(output)
}
