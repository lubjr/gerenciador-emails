//! The Outlook side of the mail connector: delta reads, folders and moves,
//! with Graph's errors told in the connector's terms (RF04, RN07, RNF06,
//! Arq 5.2, 5.4, 5.5).
//!
//! Deleting for good is compiled in only with the `permanent-delete`
//! feature. Without it, [`OutlookConnector::delete_permanently`] answers
//! [`ConnectorError::DeleteDisabled`] and no code can reach Graph's
//! `permanentDelete` (RF19, RN02, Arq 5.6, 15 T5).

use std::future::Future;
#[cfg(feature = "permanent-delete")]
use std::time::Duration;

use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Mutex;
#[cfg(feature = "permanent-delete")]
use tokio::time::Instant;
use triador_connector_api::{
    ConnectorError, ConnectorResult, DeltaCursor, DeltaPage, FolderId, MailConnector,
    MessageDetails, MessageId, MoveOutcome, OffsetDateTime, SystemFolder,
};

use crate::auth::{AccessToken, AuthError, SavedSession, Session};
use crate::delta;
use crate::graph::{GraphClient, GraphError, GraphRequest, segment};
use crate::message::read_messages;

/// Hands out a valid access token for each call.
pub trait TokenSource: Send + Sync {
    /// A token that is valid now.
    fn access_token(&self) -> impl Future<Output = Result<AccessToken, AuthError>> + Send;
}

impl TokenSource for Mutex<Session> {
    async fn access_token(&self) -> Result<AccessToken, AuthError> {
        self.lock().await.access_token().await.cloned()
    }
}

impl TokenSource for SavedSession {
    async fn access_token(&self) -> Result<AccessToken, AuthError> {
        SavedSession::access_token(self).await
    }
}

/// Outlook through Microsoft Graph.
#[derive(Debug)]
pub struct OutlookConnector<T> {
    graph: GraphClient,
    tokens: T,
}

#[derive(Deserialize)]
struct Folders {
    value: Vec<Folder>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Folder {
    id: String,
    display_name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Location {
    parent_folder_id: String,
}

impl<T: TokenSource> OutlookConnector<T> {
    /// A connector that calls Graph through `graph` with tokens from
    /// `tokens`.
    pub fn new(graph: GraphClient, tokens: T) -> Self {
        Self { graph, tokens }
    }

    /// Reads one page of changes in `folder`. When the cursor expired, the
    /// error is [`ConnectorError::CursorExpired`] and the next read starts
    /// again with no cursor. With no cursor, `since` keeps the read to the
    /// messages that arrived at or after it.
    pub async fn read_changes(
        &self,
        folder: &FolderId,
        cursor: Option<&DeltaCursor>,
        since: Option<OffsetDateTime>,
    ) -> ConnectorResult<DeltaPage> {
        let token = self.token().await?;
        delta::read_changes(&self.graph, &token, folder, cursor, since)
            .await
            .map_err(|error| match error {
                GraphError::Status { status: 410, .. } => ConnectorError::CursorExpired,
                error => connector_error(error),
            })
    }

    /// Reads the details of each message, in `$batch` calls of up to 20,
    /// one result per message and in the same order.
    pub async fn read_details(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<MessageDetails>>> {
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        let token = self.token().await?;
        let answers = read_messages(&self.graph, &token, messages)
            .await
            .map_err(connector_error)?;
        Ok(answers
            .into_iter()
            .map(|answer| answer.map_err(connector_error))
            .collect())
    }

    /// The ID of a folder every mailbox has, by Graph's well-known name for
    /// it (`inbox`, `deleteditems`).
    pub async fn system_folder(&self, folder: SystemFolder) -> ConnectorResult<FolderId> {
        let name = match folder {
            SystemFolder::Inbox => "inbox",
            SystemFolder::DeletedItems => "deleteditems",
        };
        let token = self.token().await?;
        let lookup = GraphRequest::get(format!("me/mailFolders/{name}?$select=id"));
        let answer = self
            .graph
            .send(&token, &lookup)
            .await
            .map_err(connector_error)?;
        answer["id"]
            .as_str()
            .map(FolderId::new)
            .ok_or_else(|| ConnectorError::Unexpected("a folder without an ID".into()))
    }

    /// How many messages in `folder` arrived at or after `since`, by the
    /// count Graph gives with the same filter the first delta read uses.
    pub async fn count_since(
        &self,
        folder: &FolderId,
        since: OffsetDateTime,
    ) -> ConnectorResult<u64> {
        let filter = delta::received_since(since).map_err(connector_error)?;
        let token = self.token().await?;
        let count = GraphRequest::get(format!(
            "me/mailFolders/{}/messages?$filter={}&$count=true&$top=1&$select=id",
            segment(folder.as_str()),
            segment(&filter)
        ));
        let answer = self
            .graph
            .send(&token, &count)
            .await
            .map_err(connector_error)?;
        answer["@odata.count"]
            .as_u64()
            .ok_or_else(|| ConnectorError::Unexpected("a message list without its count".into()))
    }

    /// Returns the folder called `name` at the top of the mailbox, creating
    /// it when it does not exist yet. A repeat finds the folder it made and
    /// creates nothing.
    pub async fn ensure_folder(&self, name: &str) -> ConnectorResult<FolderId> {
        let token = self.token().await?;
        if let Some(folder) = self.find_folder(&token, name).await? {
            return Ok(folder);
        }
        let create = GraphRequest::with_body(
            Method::POST,
            "me/mailFolders",
            json!({ "displayName": name }),
        );
        match self.graph.send(&token, &create).await {
            Ok(created) => created["id"]
                .as_str()
                .map(FolderId::new)
                .ok_or_else(|| ConnectorError::Unexpected("a new folder without an ID".into())),
            // Made by someone else since the lookup: use theirs.
            Err(GraphError::Status { status: 409, .. }) => {
                self.find_folder(&token, name).await?.ok_or_else(|| {
                    ConnectorError::Unexpected("the folder exists but was not found".into())
                })
            }
            Err(error) => Err(connector_error(error)),
        }
    }

    async fn find_folder(
        &self,
        token: &AccessToken,
        name: &str,
    ) -> ConnectorResult<Option<FolderId>> {
        let filter = format!("displayName eq '{}'", name.replace('\'', "''"));
        let lookup = GraphRequest::get(format!(
            "me/mailFolders?$filter={}&$select=id,displayName",
            segment(&filter)
        ));
        let answer = self
            .graph
            .send(token, &lookup)
            .await
            .map_err(connector_error)?;
        let folders: Folders = serde_json::from_value(answer)
            .map_err(|_| ConnectorError::Unexpected("not a folder list".into()))?;
        Ok(folders
            .value
            .into_iter()
            .find(|folder| folder.display_name.eq_ignore_ascii_case(name))
            .map(|folder| FolderId::new(folder.id)))
    }

    /// The folder that holds `folder`. A folder that no longer exists
    /// answers [`ConnectorError::NotFound`].
    pub async fn folder_parent(&self, folder: &FolderId) -> ConnectorResult<FolderId> {
        let token = self.token().await?;
        let lookup = GraphRequest::get(format!(
            "me/mailFolders/{}?$select=parentFolderId",
            segment(folder.as_str())
        ));
        let answer = self
            .graph
            .send(&token, &lookup)
            .await
            .map_err(connector_error)?;
        let location: Location = serde_json::from_value(answer)
            .map_err(|_| ConnectorError::Unexpected("a folder without its parent".into()))?;
        Ok(FolderId::new(location.parent_folder_id))
    }

    /// Moves `message` to `folder`, after checking where it is: a repeat
    /// answers [`MoveOutcome::AlreadyThere`] and sends no move.
    ///
    /// Pass the folder's ID as [`Self::ensure_folder`] gives it, not a
    /// well-known name such as `inbox`, so the check can match.
    pub async fn move_message(
        &self,
        message: &MessageId,
        folder: &FolderId,
    ) -> ConnectorResult<MoveOutcome> {
        let token = self.token().await?;
        let path = format!("me/messages/{}", segment(message.as_str()));
        let check = GraphRequest::get(format!("{path}?$select=parentFolderId"));
        let answer = self
            .graph
            .send(&token, &check)
            .await
            .map_err(connector_error)?;
        let location: Location = serde_json::from_value(answer)
            .map_err(|_| ConnectorError::Unexpected("a message without its folder".into()))?;
        if location.parent_folder_id == folder.as_str() {
            return Ok(MoveOutcome::AlreadyThere);
        }
        let move_to = GraphRequest::with_body(
            Method::POST,
            format!("{path}/move"),
            json!({ "destinationId": folder.as_str() }),
        );
        self.graph
            .send(&token, &move_to)
            .await
            .map_err(connector_error)?;
        Ok(MoveOutcome::Moved)
    }

    /// Moves each message to its folder through `$batch`, up to 20 moves a
    /// call, and gives back one result per move, in the same order. Graph
    /// waits and sends again only the moves it throttled; one it still
    /// throttles comes back as [`ConnectorError::RateLimited`] in its own
    /// place, and a gone message as [`ConnectorError::NotFound`].
    ///
    /// Unlike [`move_message`](Self::move_message), nothing is read first:
    /// the queue asks [`locate_messages`](Self::locate_messages) just
    /// before, and Graph leaves a message moved to the folder it is in
    /// where it is, so a repeat moves nothing.
    pub async fn move_messages(
        &self,
        moves: &[(MessageId, FolderId)],
    ) -> ConnectorResult<Vec<ConnectorResult<MoveOutcome>>> {
        if moves.is_empty() {
            return Ok(Vec::new());
        }
        let token = self.token().await?;
        let requests: Vec<GraphRequest> = moves
            .iter()
            .map(|(message, folder)| {
                GraphRequest::with_body(
                    Method::POST,
                    format!("me/messages/{}/move", segment(message.as_str())),
                    json!({ "destinationId": folder.as_str() }),
                )
            })
            .collect();
        let answers = self
            .graph
            .send_batch(&token, &requests)
            .await
            .map_err(connector_error)?;
        Ok(answers
            .into_iter()
            .map(|answer| answer.map(|_| MoveOutcome::Moved).map_err(connector_error))
            .collect())
    }

    /// The folder each message is in now, through `$batch`, up to 20 a
    /// call, reading only `parentFolderId`. One result per message, in the
    /// same order; a gone message gives [`ConnectorError::NotFound`].
    pub async fn locate_messages(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<FolderId>>> {
        if messages.is_empty() {
            return Ok(Vec::new());
        }
        let token = self.token().await?;
        let requests: Vec<GraphRequest> = messages
            .iter()
            .map(|message| {
                GraphRequest::get(format!(
                    "me/messages/{}?$select=parentFolderId",
                    segment(message.as_str())
                ))
            })
            .collect();
        let answers = self
            .graph
            .send_batch(&token, &requests)
            .await
            .map_err(connector_error)?;
        Ok(answers
            .into_iter()
            .map(|answer| {
                let answer = answer.map_err(connector_error)?;
                let location: Location = serde_json::from_value(answer).map_err(|_| {
                    ConnectorError::Unexpected("a message without its folder".into())
                })?;
                Ok(FolderId::new(location.parent_folder_id))
            })
            .collect())
    }

    /// Deletes `message` for good, without passing through Deleted Items.
    /// A repeat answers [`ConnectorError::NotFound`].
    #[cfg(feature = "permanent-delete")]
    pub async fn delete_permanently(&self, message: &MessageId) -> ConnectorResult<()> {
        let token = self.token().await?;
        let delete = GraphRequest {
            method: Method::POST,
            path: format!("me/messages/{}/permanentDelete", segment(message.as_str())),
            body: None,
        };
        self.graph
            .send(&token, &delete)
            .await
            .map_err(connector_error)?;
        Ok(())
    }

    /// Without the `permanent-delete` feature nothing is deleted: the answer
    /// is always [`ConnectorError::DeleteDisabled`], and Graph is not called.
    #[cfg(not(feature = "permanent-delete"))]
    pub async fn delete_permanently(&self, _message: &MessageId) -> ConnectorResult<()> {
        Err(ConnectorError::DeleteDisabled)
    }

    /// Proves that deleting for good works, on a draft made for the proof:
    /// creates the draft, deletes it for good and checks it left Drafts. It
    /// never touches any other message (RF30, Arq 14 P4). Outlook may take a few
    /// seconds to really delete, so the check looks again after 1, 2, 4, 8
    /// and 15 s, 30 s in all, and answers how long the draft took to go. On
    /// failure it says which step stopped, so the owner knows whether the
    /// draft was left behind.
    #[cfg(feature = "permanent-delete")]
    pub async fn prove_permanent_delete(&self) -> Result<Duration, DeleteProofError> {
        self.prove_permanent_delete_waiting(&DELETE_CHECK_WAITS)
            .await
    }

    /// [`Self::prove_permanent_delete`] with the pauses given, so tests don't
    /// wait for real.
    #[cfg(feature = "permanent-delete")]
    async fn prove_permanent_delete_waiting(
        &self,
        waits: &[Duration],
    ) -> Result<Duration, DeleteProofError> {
        let failed = |stage| move |error| DeleteProofError { stage, error };
        let draft = self
            .create_test_draft()
            .await
            .map_err(failed(DeleteProofStage::Create))?;
        self.delete_permanently(&draft)
            .await
            .map_err(failed(DeleteProofStage::Delete))?;
        let check = failed(DeleteProofStage::Check);
        let deleted = Instant::now();
        let mut waits = waits.iter();
        loop {
            let token = self.token().await.map_err(check)?;
            match self.is_in_drafts(&token, &draft).await {
                Ok(false) => return Ok(deleted.elapsed()),
                Ok(true) => {}
                Err(error) => return Err(check(connector_error(error))),
            }
            let Some(&wait) = waits.next() else {
                return Err(check(ConnectorError::Unexpected(format!(
                    "the draft is still in Drafts after {} s",
                    deleted.elapsed().as_secs()
                ))));
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// Whether the draft is still listed in Drafts. A message deleted for
    /// good can still be found by its ID for a while, because Outlook keeps
    /// it in a hidden folder, so the proof looks at Drafts itself. Graph
    /// can't filter messages by ID, so the folder is listed with only the
    /// IDs, page by page; the other drafts' IDs are compared and dropped,
    /// never kept or shown. A Drafts folder that isn't there counts as gone.
    #[cfg(feature = "permanent-delete")]
    async fn is_in_drafts(
        &self,
        token: &AccessToken,
        draft: &MessageId,
    ) -> Result<bool, GraphError> {
        #[derive(Deserialize)]
        struct Page {
            value: Vec<Listed>,
            #[serde(rename = "@odata.nextLink")]
            next_link: Option<String>,
        }
        #[derive(Deserialize)]
        struct Listed {
            id: String,
        }

        let mut path = "me/mailFolders/drafts/messages?$select=id&$top=100".to_owned();
        for _ in 0..DRAFTS_MAX_PAGES {
            let answer = match self.graph.send(token, &GraphRequest::get(path)).await {
                Err(GraphError::NotFound) => return Ok(false),
                answer => answer?,
            };
            let page: Page = serde_json::from_value(answer)
                .map_err(|_| GraphError::BadAnswer("a Drafts page without IDs".into()))?;
            if page.value.iter().any(|listed| listed.id == draft.as_str()) {
                return Ok(true);
            }
            match page.next_link {
                Some(link) => path = self.graph.relative(&link)?,
                None => return Ok(false),
            }
        }
        Err(GraphError::BadAnswer(format!(
            "Drafts has more than {DRAFTS_MAX_PAGES} pages"
        )))
    }

    /// Creates a draft with invented text, made only for tests, and checks
    /// that Graph made it a draft. It sits in Drafts until a test moves or
    /// deletes it.
    pub async fn create_test_draft(&self) -> ConnectorResult<MessageId> {
        let token = self.token().await?;
        let draft = GraphRequest::with_body(
            Method::POST,
            "me/messages",
            json!({
                "subject": TEST_DRAFT_SUBJECT,
                "body": { "contentType": "text", "content": "Made by a Triador test. Safe to delete." },
            }),
        );
        let created = self
            .graph
            .send(&token, &draft)
            .await
            .map_err(connector_error)?;
        if created["isDraft"].as_bool() != Some(true) {
            return Err(ConnectorError::Unexpected(
                "the test message is not a draft".into(),
            ));
        }
        created["id"]
            .as_str()
            .map(MessageId::new)
            .ok_or_else(|| ConnectorError::Unexpected("a new draft without an ID".into()))
    }

    /// Whether the signed-in account is `address`, by its sign-in name or
    /// its mail address, ignoring case. The account's address never leaves
    /// this method.
    pub async fn is_signed_in_as(&self, address: &str) -> ConnectorResult<bool> {
        let token = self.token().await?;
        let me = GraphRequest::get("me?$select=userPrincipalName,mail");
        let answer = self
            .graph
            .send(&token, &me)
            .await
            .map_err(connector_error)?;
        let wanted = address.trim();
        Ok(["userPrincipalName", "mail"].iter().any(|field| {
            answer[field]
                .as_str()
                .is_some_and(|value| value.trim().eq_ignore_ascii_case(wanted))
        }))
    }

    /// The signed-in account's ID at Microsoft: stable, and not its
    /// address, so the database can tell accounts apart without keeping
    /// who the person is.
    pub async fn account_id(&self) -> ConnectorResult<String> {
        let token = self.token().await?;
        let me = GraphRequest::get("me?$select=id");
        let answer = self
            .graph
            .send(&token, &me)
            .await
            .map_err(connector_error)?;
        answer["id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| ConnectorError::Unexpected("an account without an ID".into()))
    }

    async fn token(&self) -> ConnectorResult<AccessToken> {
        self.tokens.access_token().await.map_err(sign_in_error)
    }
}

impl<T: TokenSource> MailConnector for OutlookConnector<T> {
    async fn read_changes(
        &self,
        folder: &FolderId,
        cursor: Option<&DeltaCursor>,
        since: Option<OffsetDateTime>,
    ) -> ConnectorResult<DeltaPage> {
        OutlookConnector::read_changes(self, folder, cursor, since).await
    }

    async fn read_details(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<MessageDetails>>> {
        OutlookConnector::read_details(self, messages).await
    }

    async fn system_folder(&self, folder: SystemFolder) -> ConnectorResult<FolderId> {
        OutlookConnector::system_folder(self, folder).await
    }

    async fn count_since(&self, folder: &FolderId, since: OffsetDateTime) -> ConnectorResult<u64> {
        OutlookConnector::count_since(self, folder, since).await
    }

    async fn ensure_folder(&self, name: &str) -> ConnectorResult<FolderId> {
        OutlookConnector::ensure_folder(self, name).await
    }

    async fn folder_parent(&self, folder: &FolderId) -> ConnectorResult<FolderId> {
        OutlookConnector::folder_parent(self, folder).await
    }

    async fn move_message(
        &self,
        message: &MessageId,
        folder: &FolderId,
    ) -> ConnectorResult<MoveOutcome> {
        OutlookConnector::move_message(self, message, folder).await
    }

    async fn move_messages(
        &self,
        moves: &[(MessageId, FolderId)],
    ) -> ConnectorResult<Vec<ConnectorResult<MoveOutcome>>> {
        OutlookConnector::move_messages(self, moves).await
    }

    async fn locate_messages(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<FolderId>>> {
        OutlookConnector::locate_messages(self, messages).await
    }

    // The port asks for this method whenever its own feature is on, even in
    // a build where this crate's is off, such as a test of another crate.
    // Then the method is the one that never deletes.
    triador_connector_api::with_permanent_delete! {
        async fn delete_permanently(&self, message: &MessageId) -> ConnectorResult<()> {
            OutlookConnector::delete_permanently(self, message).await
        }
    }
}

/// Graph's errors in the connector's terms.
fn connector_error(error: GraphError) -> ConnectorError {
    match error {
        GraphError::Throttled { retry_after, .. } => ConnectorError::RateLimited { retry_after },
        GraphError::Unavailable { .. } | GraphError::Network(_) => ConnectorError::Offline,
        GraphError::NotFound => ConnectorError::NotFound,
        GraphError::Unauthorized => ConnectorError::SignInNeeded,
        other => ConnectorError::Unexpected(other.to_string()),
    }
}

/// OAuth error codes that mean the stored sign-in no longer works.
const SIGN_IN_GONE: [&str; 4] = [
    "invalid_grant",
    "interaction_required",
    "consent_required",
    "login_required",
];

fn sign_in_error(error: AuthError) -> ConnectorError {
    match error {
        AuthError::TokenRefused(code) if SIGN_IN_GONE.contains(&code.as_str()) => {
            ConnectorError::SignInNeeded
        }
        // Another code is a setup problem, such as a wrong client ID: trying
        // again would fail the same way.
        AuthError::TokenUnreachable(_) => ConnectorError::Offline,
        AuthError::NotSignedIn | AuthError::Denied(_) => ConnectorError::SignInNeeded,
        other => ConnectorError::Unexpected(other.to_string()),
    }
}

/// The subject of the drafts made by [`OutlookConnector::create_test_draft`].
pub const TEST_DRAFT_SUBJECT: &str = "Triador: test draft";

/// The most pages of Drafts read in one look, so a loop on a bad link ends.
#[cfg(feature = "permanent-delete")]
const DRAFTS_MAX_PAGES: usize = 50;

/// The pauses between the looks that check a deleted draft is gone:
/// Outlook may answer the delete before the draft really goes.
#[cfg(feature = "permanent-delete")]
const DELETE_CHECK_WAITS: [Duration; 5] = [
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
    Duration::from_secs(8),
    Duration::from_secs(15),
];

/// The step of the delete proof that stopped.
#[cfg(feature = "permanent-delete")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteProofStage {
    /// Making the test draft. Nothing was left behind.
    Create,
    /// Deleting the test draft. The draft may still be in Drafts.
    Delete,
    /// Checking that the draft is gone. The draft may still be in Drafts.
    Check,
}

/// Why the delete proof stopped, and at which step.
#[cfg(feature = "permanent-delete")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeleteProofError {
    /// The step that stopped.
    pub stage: DeleteProofStage,
    /// What went wrong.
    pub error: ConnectorError,
}

#[cfg(feature = "permanent-delete")]
impl std::fmt::Display for DeleteProofError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let stage = match self.stage {
            DeleteProofStage::Create => "creating the test draft",
            DeleteProofStage::Delete => "deleting the test draft",
            DeleteProofStage::Check => "checking the test draft is gone",
        };
        write!(f, "stopped while {stage}: {}", self.error)
    }
}

#[cfg(feature = "permanent-delete")]
impl std::error::Error for DeleteProofError {}

#[cfg(test)]
mod tests;
