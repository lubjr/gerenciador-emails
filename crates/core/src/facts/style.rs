//! What an inline style says about whether its text can be seen.
//!
//! Scams hide text from the person to fool a classifier or to slip an
//! instruction to the AI. Only inline styles and the `hidden` attribute are
//! read: an email's style sheets reach the reader's app in many ways, and
//! the inline ones are what the scams use.

/// A colour as red, green and blue, or fully transparent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Color {
    /// An opaque colour.
    Rgb(u8, u8, u8),
    /// No colour at all: text in it can't be seen.
    Transparent,
}

/// The white of an email's page when nothing says otherwise and the email
/// has no style sheet that could set another.
pub const PAGE: Color = Color::Rgb(255, 255, 255);
/// The black of text when nothing says otherwise.
pub const TEXT: Color = Color::Rgb(0, 0, 0);

/// What one element's inline style and attributes say.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    /// The element and what it holds are not shown.
    pub hides: bool,
    /// The text colour it sets.
    pub color: Option<Color>,
    /// The background colour it sets.
    pub background: Option<Color>,
}

/// An element's attributes that bear on whether its text is seen.
#[derive(Debug, Clone, Copy, Default)]
pub struct Attributes<'a> {
    /// The `style` attribute.
    pub style: Option<&'a str>,
    /// Whether it has the `hidden` attribute.
    pub hidden: bool,
    /// The `bgcolor` attribute, read on `body`, `table`, `tr`, `td`, `th`
    /// and `div`, where emails in dark mode set their background.
    pub bgcolor: Option<&'a str>,
    /// The `color` attribute of a `font` element.
    pub font_color: Option<&'a str>,
}

/// Reads what an element's attributes say. The `style` attribute wins over
/// `bgcolor` and `color`, as in a browser.
pub fn read(attributes: Attributes<'_>) -> Style {
    let mut found = Style {
        hides: attributes.hidden,
        color: attributes.font_color.and_then(color),
        background: attributes.bgcolor.and_then(color),
    };
    for declaration in attributes.style.unwrap_or_default().split(';') {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let property = property.trim().to_ascii_lowercase();
        let value = value
            .to_ascii_lowercase()
            .replace("!important", "")
            .trim()
            .to_owned();
        match property.as_str() {
            "display" if value == "none" => found.hides = true,
            "visibility" if value == "hidden" || value == "collapse" => found.hides = true,
            "font-size" if is_zero(&value) => found.hides = true,
            "opacity" if is_zero(&value) => found.hides = true,
            "color" => found.color = color(&value).or(found.color),
            "background-color" => found.background = color(&value).or(found.background),
            "background" => {
                found.background = value
                    .split_whitespace()
                    .find_map(color)
                    .or(found.background);
            }
            _ => {}
        }
    }
    found
}

/// Whether text in `color` disappears on `background`: a transparent
/// colour, or the same colour as a known background.
pub fn invisible(color: Color, background: Option<Color>) -> bool {
    color == Color::Transparent || Some(color) == background
}

/// Zero in any unit: `0`, `0px`, `0.0em`, `0%`.
fn is_zero(value: &str) -> bool {
    let number = value.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
    !number.is_empty() && number.parse::<f64>().is_ok_and(|n| n == 0.0)
}

/// A colour written as a name, `#rgb`, `#rrggbb`, `#rrggbbaa`, `rgb()` or
/// `rgba()`. `None` for anything else, which the reader then ignores.
fn color(value: &str) -> Option<Color> {
    let lower = value.trim().to_ascii_lowercase();
    let value = lower.as_str();
    match value {
        "transparent" => return Some(Color::Transparent),
        "white" => return Some(Color::Rgb(255, 255, 255)),
        "black" => return Some(Color::Rgb(0, 0, 0)),
        _ => {}
    }
    // Old attributes such as bgcolor also take six digits without the '#'.
    let bare = value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit());
    if let Some(hex) = value.strip_prefix('#').or(bare.then_some(value)) {
        let digit = |at: usize, width: usize| u8::from_str_radix(hex.get(at..at + width)?, 16).ok();
        return match hex.len() {
            3 => Some(Color::Rgb(
                digit(0, 1)? * 17,
                digit(1, 1)? * 17,
                digit(2, 1)? * 17,
            )),
            6 => Some(Color::Rgb(digit(0, 2)?, digit(2, 2)?, digit(4, 2)?)),
            8 if digit(6, 2)? == 0 => Some(Color::Transparent),
            8 => Some(Color::Rgb(digit(0, 2)?, digit(2, 2)?, digit(4, 2)?)),
            _ => None,
        };
    }
    let inner = value
        .strip_prefix("rgba(")
        .or_else(|| value.strip_prefix("rgb("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner
        .split([',', ' ', '/'])
        .filter(|p| !p.is_empty())
        .collect();
    let channel = |part: &str| part.trim().parse::<u8>().ok();
    match parts.as_slice() {
        [r, g, b] => Some(Color::Rgb(channel(r)?, channel(g)?, channel(b)?)),
        [r, g, b, alpha] if is_zero(alpha) => {
            channel(r)?;
            channel(g)?;
            channel(b)?;
            Some(Color::Transparent)
        }
        [r, g, b, _] => Some(Color::Rgb(channel(r)?, channel(g)?, channel(b)?)),
        _ => None,
    }
}
