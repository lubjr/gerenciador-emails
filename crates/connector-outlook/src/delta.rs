//! Reading a folder by delta (RF02, RF05, Arq 5.3, 5.7, 15 T4).
//!
//! The delta only says which messages changed and where they are now. A
//! message the app does not have yet is then read once, in `$batch` groups
//! of up to 20, for its body, headers, web link and size. A message the app
//! already has, such as one that only changed folder, is not read again.

use std::collections::HashSet;

use oauth2::AccessToken;
use serde::Deserialize;
use triador_connector_api::{DeltaCursor, DeltaPage, FolderId, MessageChange, MessageId};

use crate::graph::{GraphClient, GraphError, GraphRequest, segment};
use crate::message::{MessageDetails, read_messages};

/// The delta only needs which message changed and the folder it is in.
const DELTA_SELECT: &str = "$select=id,parentFolderId";

#[derive(Deserialize)]
struct DeltaAnswer {
    value: Vec<DeltaItem>,
    #[serde(rename = "@odata.nextLink")]
    next_link: Option<String>,
    #[serde(rename = "@odata.deltaLink")]
    delta_link: Option<String>,
}

#[derive(Deserialize)]
struct DeltaItem {
    id: String,
    #[serde(rename = "parentFolderId")]
    parent_folder_id: Option<String>,
    #[serde(rename = "@removed")]
    removed: Option<serde_json::Value>,
}

/// Reads one page of changes in `folder`: a folder ID, or a well-known name
/// such as `inbox`.
///
/// Pass `None` for the first read, then the cursor of the page before. The
/// cursor is the link Graph gave, and it is refused if it points anywhere
/// but Graph.
pub async fn read_changes(
    graph: &GraphClient,
    token: &AccessToken,
    folder: &FolderId,
    cursor: Option<&DeltaCursor>,
) -> Result<DeltaPage, GraphError> {
    let path = match cursor {
        Some(cursor) => graph.relative(cursor.as_str())?,
        None => format!(
            "me/mailFolders/{}/messages/delta?{DELTA_SELECT}",
            segment(folder.as_str())
        ),
    };
    let answer: DeltaAnswer =
        serde_json::from_value(graph.send(token, &GraphRequest::get(path)).await?)
            .map_err(|_| GraphError::BadAnswer("not a delta page".into()))?;
    let changes = answer
        .value
        .into_iter()
        .map(change)
        .collect::<Result<_, _>>()?;
    let (cursor, has_more) = match (answer.next_link, answer.delta_link) {
        (Some(next), _) => (next, true),
        (None, Some(delta)) => (delta, false),
        (None, None) => {
            return Err(GraphError::BadAnswer(
                "a delta page without a next or delta link".into(),
            ));
        }
    };
    Ok(DeltaPage {
        changes,
        cursor: DeltaCursor::new(cursor),
        has_more,
    })
}

fn change(item: DeltaItem) -> Result<MessageChange, GraphError> {
    let id = MessageId::new(item.id);
    if item.removed.is_some() {
        return Ok(MessageChange::Removed { id });
    }
    let folder = item
        .parent_folder_id
        .ok_or_else(|| GraphError::BadAnswer("a delta item without its folder".into()))?;
    Ok(MessageChange::Present {
        id,
        folder: FolderId::new(folder),
    })
}

/// One delta page, plus the details of the messages on it that the app did
/// not have yet.
#[derive(Debug)]
pub struct ChangesRead {
    /// The page as the delta sent it.
    pub page: DeltaPage,
    /// One entry per new message, in the order the delta sent them.
    pub new_messages: Vec<(MessageId, Result<MessageDetails, GraphError>)>,
}

/// Reads one page of changes in `folder` and the details of each message on
/// it that `is_known` says the app does not have yet.
///
/// A message that only moved or changed is known, so it costs no extra read.
pub async fn read_changes_and_new_messages(
    graph: &GraphClient,
    token: &AccessToken,
    folder: &FolderId,
    cursor: Option<&DeltaCursor>,
    is_known: impl Fn(&MessageId) -> bool,
) -> Result<ChangesRead, GraphError> {
    let page = read_changes(graph, token, folder, cursor).await?;
    let mut seen = HashSet::new();
    let new: Vec<MessageId> = page
        .changes
        .iter()
        .filter_map(|change| match change {
            MessageChange::Present { id, .. } => Some(id),
            MessageChange::Removed { .. } => None,
        })
        .filter(|id| !is_known(id) && seen.insert(*id))
        .cloned()
        .collect();
    let details = if new.is_empty() {
        Vec::new()
    } else {
        read_messages(graph, token, &new).await?
    };
    Ok(ChangesRead {
        page,
        new_messages: new.into_iter().zip(details).collect(),
    })
}

#[cfg(test)]
mod tests;
