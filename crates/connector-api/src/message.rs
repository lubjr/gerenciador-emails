//! What a connector gives for one message, and the folders every mailbox
//! has.

use time::OffsetDateTime;
use triador_core::sensitive::Sensitive;

use crate::{FolderId, MessageId};

/// What the app keeps of a new message. Everything the person wrote or
/// received is [`Sensitive`], so it never reaches a log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageDetails {
    /// The message.
    pub id: MessageId,
    /// The folder it is in.
    pub folder: FolderId,
    /// The subject.
    pub subject: Sensitive<String>,
    /// The sender's name and address, when there is a sender.
    pub from: Sensitive<Option<Sender>>,
    /// When it arrived.
    pub received_at: OffsetDateTime,
    /// The start of the body, as the provider cuts it.
    pub preview: Sensitive<String>,
    /// Whether it has attachments.
    pub has_attachments: bool,
    /// The whole body.
    pub body: Sensitive<Body>,
    /// The link that opens it in the provider's web app (P8).
    pub web_link: Sensitive<String>,
    /// Its size in bytes, when the provider gives it (P9).
    pub size: Option<u64>,
    /// The `List-Unsubscribe` header, when there is one.
    pub list_unsubscribe: Sensitive<Option<String>>,
    /// The `Precedence` header, such as `bulk` or `list`, when there is one.
    pub precedence: Sensitive<Option<String>>,
    /// Every `Authentication-Results` header, in order.
    pub authentication_results: Sensitive<Vec<String>>,
}

/// Who sent a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sender {
    /// The display name, which can be empty.
    pub name: String,
    /// The email address.
    pub address: String,
}

/// A message body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    /// `true` for HTML, `false` for plain text.
    pub is_html: bool,
    /// The body as the provider sent it.
    pub content: String,
}

/// A folder every mailbox has, found by the provider's own name for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemFolder {
    /// The inbox.
    Inbox,
    /// Deleted items.
    DeletedItems,
}
