//! One read per new message: body, headers, web link and size (Arq 5.3,
//! 14 P8, P9, 15 T4).

use serde::Deserialize;
use triador_connector_api::{FolderId, MessageId};
use triador_core::sensitive::Sensitive;

use crate::graph::{GraphClient, GraphError, GraphRequest, segment};
use oauth2::AccessToken;

/// The message size property (`PR_MESSAGE_SIZE`, tag `0x0E08`), which Graph
/// only gives as an extended property (P9). Graph writes it back as
/// `Integer 0xe08`, so it is compared by number.
const SIZE_TAG: u32 = 0x0E08;

/// Exactly the fields the app keeps, already escaped for a URL.
const MESSAGE_QUERY: &str = "$select=subject,from,receivedDateTime,bodyPreview,hasAttachments,\
body,webLink,internetMessageHeaders,parentFolderId\
&$expand=singleValueExtendedProperties($filter=id%20eq%20'Integer%200x0E08')";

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
    /// When it arrived, as Graph sends it (ISO 8601 in UTC).
    pub received_at: String,
    /// The start of the body, as Graph cuts it.
    pub preview: Sensitive<String>,
    /// Whether it has attachments.
    pub has_attachments: bool,
    /// The whole body.
    pub body: Sensitive<Body>,
    /// The link that opens it in Outlook on the web (P8).
    pub web_link: Sensitive<String>,
    /// Its size in bytes, when Graph gives it (P9).
    pub size: Option<u64>,
    /// The `List-Unsubscribe` header, when there is one.
    pub list_unsubscribe: Sensitive<Option<String>>,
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
    /// The body as Graph sent it.
    pub content: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    id: String,
    parent_folder_id: String,
    #[serde(default)]
    subject: Option<String>,
    #[serde(default)]
    from: Option<Recipient>,
    received_date_time: String,
    #[serde(default)]
    body_preview: String,
    #[serde(default)]
    has_attachments: bool,
    body: AnswerBody,
    web_link: String,
    #[serde(default)]
    internet_message_headers: Vec<Header>,
    #[serde(default)]
    single_value_extended_properties: Vec<Property>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Recipient {
    email_address: Address,
}

#[derive(Deserialize)]
struct Address {
    #[serde(default)]
    name: String,
    #[serde(default)]
    address: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnswerBody {
    content_type: String,
    #[serde(default)]
    content: String,
}

#[derive(Deserialize)]
struct Header {
    name: String,
    value: String,
}

#[derive(Deserialize)]
struct Property {
    id: String,
    value: String,
}

/// Reads the details of each message in `ids`, in `$batch` calls of up to
/// 20, and gives back one result per message, in the same order.
pub async fn read_messages(
    graph: &GraphClient,
    token: &AccessToken,
    ids: &[MessageId],
) -> Result<Vec<Result<MessageDetails, GraphError>>, GraphError> {
    let requests: Vec<GraphRequest> = ids
        .iter()
        .map(|id| {
            GraphRequest::get(format!(
                "me/messages/{}?{MESSAGE_QUERY}",
                segment(id.as_str())
            ))
        })
        .collect();
    let answers = graph.send_batch(token, &requests).await?;
    Ok(answers
        .into_iter()
        .map(|answer| answer.and_then(details))
        .collect())
}

fn is_size(id: &str) -> bool {
    id.strip_prefix("Integer 0x")
        .and_then(|tag| u32::from_str_radix(tag, 16).ok())
        == Some(SIZE_TAG)
}

fn details(value: serde_json::Value) -> Result<MessageDetails, GraphError> {
    let answer: Answer =
        serde_json::from_value(value).map_err(|_| GraphError::BadAnswer("not a message".into()))?;
    let headers = |name: &str| {
        answer
            .internet_message_headers
            .iter()
            .filter(|header| header.name.eq_ignore_ascii_case(name))
            .map(|header| header.value.clone())
            .collect::<Vec<_>>()
    };
    let list_unsubscribe = headers("List-Unsubscribe").into_iter().next();
    let authentication_results = headers("Authentication-Results");
    let size = answer
        .single_value_extended_properties
        .iter()
        .find(|property| is_size(&property.id))
        .and_then(|property| property.value.parse().ok());
    Ok(MessageDetails {
        id: MessageId::new(answer.id),
        folder: FolderId::new(answer.parent_folder_id),
        subject: Sensitive::new(answer.subject.unwrap_or_default()),
        from: Sensitive::new(answer.from.map(|from| Sender {
            name: from.email_address.name,
            address: from.email_address.address,
        })),
        received_at: answer.received_date_time,
        preview: Sensitive::new(answer.body_preview),
        has_attachments: answer.has_attachments,
        body: Sensitive::new(Body {
            is_html: answer.body.content_type.eq_ignore_ascii_case("html"),
            content: answer.body.content,
        }),
        web_link: Sensitive::new(answer.web_link),
        size,
        list_unsubscribe: Sensitive::new(list_unsubscribe),
        authentication_results: Sensitive::new(authentication_results),
    })
}
