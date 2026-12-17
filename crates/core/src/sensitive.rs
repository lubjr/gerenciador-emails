//! A wrapper that hides a value whenever it is formatted.

use std::fmt;

/// The text that [`Sensitive`] prints in place of its value.
pub const REDACTED: &str = "[redacted]";

/// Holds a value that must never reach a log, such as an email subject,
/// a sender address, a message body, a token or text sent to the AI.
///
/// `Debug` and `Display` always print [`REDACTED`], whatever the value and
/// whatever the format options. The value is only reachable through
/// [`Sensitive::expose`] or [`Sensitive::into_inner`], so every read is
/// visible in the code.
///
/// ```
/// use triador_core::sensitive::Sensitive;
///
/// let subject = Sensitive::new("Your invoice is due");
/// assert_eq!(format!("{subject}"), "[redacted]");
/// assert_eq!(format!("{subject:?}"), "[redacted]");
/// assert_eq!(*subject.expose(), "Your invoice is due");
/// ```
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Sensitive<T>(T);

impl<T> Sensitive<T> {
    /// Wraps a value.
    pub const fn new(value: T) -> Self {
        Self(value)
    }

    /// Borrows the value. Never pass it to a log.
    pub const fn expose(&self) -> &T {
        &self.0
    }

    /// Takes the value out. Never pass it to a log.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Sensitive<T> {
    fn from(value: T) -> Self {
        Self::new(value)
    }
}

impl<T> fmt::Debug for Sensitive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl<T> fmt::Display for Sensitive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

#[cfg(test)]
mod tests {
    use super::{REDACTED, Sensitive};

    const SECRET: &str = "Fatura vencida de dezembro";

    #[test]
    fn debug_never_shows_the_value() {
        let value = Sensitive::new(SECRET);
        assert_eq!(format!("{value:?}"), REDACTED);
        assert_eq!(format!("{value:#?}"), REDACTED);
    }

    #[test]
    fn display_never_shows_the_value() {
        let value = Sensitive::new(SECRET.to_owned());
        assert_eq!(format!("{value}"), REDACTED);
        assert_eq!(value.to_string(), REDACTED);
    }

    #[test]
    fn format_options_never_show_the_value() {
        let value = Sensitive::new(SECRET);
        for text in [
            format!("{value:>40}"),
            format!("{value:<40?}"),
            format!("{value:.3}"),
            format!("{value:#?}"),
        ] {
            assert!(!text.contains("Fatura"), "leaked: {text}");
        }
    }

    #[test]
    fn values_of_any_type_are_hidden() {
        let token = Sensitive::new(vec![0x4f_u8, 0x6b]);
        let count = Sensitive::new(42_u32);
        assert_eq!(format!("{token:?}"), REDACTED);
        assert_eq!(format!("{count} {count:?}"), "[redacted] [redacted]");
    }

    #[test]
    fn derived_debug_of_a_struct_hides_the_field() {
        #[derive(Debug)]
        #[allow(dead_code)]
        struct Message {
            id: u64,
            subject: Sensitive<String>,
            sender: Option<Sensitive<String>>,
        }

        let message = Message {
            id: 7,
            subject: Sensitive::new(SECRET.to_owned()),
            sender: Some(Sensitive::new("ana@example.com".to_owned())),
        };
        let text = format!("{message:?} {message:#?}");
        assert!(text.contains("id: 7"));
        assert!(!text.contains("Fatura"), "leaked: {text}");
        assert!(!text.contains("example.com"), "leaked: {text}");
    }

    #[test]
    fn the_value_is_reachable_on_purpose() {
        let value = Sensitive::from(SECRET.to_owned());
        assert_eq!(value.expose(), SECRET);
        assert_eq!(value.into_inner(), SECRET);
    }
}
