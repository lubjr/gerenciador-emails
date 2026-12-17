//! Provider identifiers wrapped in their own types, so a folder id can never
//! be passed where a message id is expected.

use std::fmt;

/// Identifies one message at the mail provider.
///
/// For Outlook this is the immutable id, so it stays the same when the
/// message moves between folders (Arq 5.2).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MessageId(String);

/// Identifies one folder at the mail provider.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FolderId(String);

macro_rules! provider_id {
    ($name:ident) => {
        impl $name {
            /// Wraps an id exactly as the provider returned it.
            pub fn new(id: impl Into<String>) -> Self {
                Self(id.into())
            }

            /// The id as the provider expects it back.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }
    };
}

provider_id!(MessageId);
provider_id!(FolderId);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_keep_the_provider_value() {
        let message = MessageId::new("AAMkAGI2");
        let folder = FolderId::new("AQMkADAw");

        assert_eq!(message.as_str(), "AAMkAGI2");
        assert_eq!(folder.to_string(), "AQMkADAw");
    }

    #[test]
    fn equal_values_are_the_same_id() {
        assert_eq!(MessageId::new("a"), MessageId::new(String::from("a")));
        assert_ne!(FolderId::new("a"), FolderId::new("b"));
    }
}
