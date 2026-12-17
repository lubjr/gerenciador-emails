//! The Outlook side of the mail connector: delta reads, folders and moves,
//! with Graph's errors told in the connector's terms (RF04, RN07, RNF06,
//! Arq 5.2, 5.4, 5.5).
//!
//! Deleting for good is compiled in only with the `permanent-delete`
//! feature. Without it, [`OutlookConnector::delete_permanently`] answers
//! [`ConnectorError::DeleteDisabled`] and no code can reach Graph's
//! `permanentDelete` (RF19, RN02, Arq 5.6, 15 T5).

use std::future::Future;

use oauth2::AccessToken;
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Mutex;
use triador_connector_api::{
    ConnectorError, ConnectorResult, DeltaCursor, DeltaPage, FolderId, MailConnector, MessageId,
    MoveOutcome,
};

use crate::auth::{AuthError, Session};
use crate::delta;
use crate::graph::{GraphClient, GraphError, GraphRequest, segment};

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
    /// again with no cursor.
    pub async fn read_changes(
        &self,
        folder: &FolderId,
        cursor: Option<&DeltaCursor>,
    ) -> ConnectorResult<DeltaPage> {
        let token = self.token().await?;
        delta::read_changes(&self.graph, &token, folder, cursor)
            .await
            .map_err(|error| match error {
                GraphError::Status { status: 410, .. } => ConnectorError::CursorExpired,
                error => connector_error(error),
            })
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
    /// creates the draft, deletes it for good and checks it is gone. It never
    /// touches any other message (RF30, Arq 14 P4). On failure it says which
    /// step stopped, so the owner knows whether the draft was left behind.
    #[cfg(feature = "permanent-delete")]
    pub async fn prove_permanent_delete(&self) -> Result<(), DeleteProofError> {
        let failed = |stage| move |error| DeleteProofError { stage, error };
        let draft = self
            .create_test_draft()
            .await
            .map_err(failed(DeleteProofStage::Create))?;
        self.delete_permanently(&draft)
            .await
            .map_err(failed(DeleteProofStage::Delete))?;
        let check = failed(DeleteProofStage::Check);
        let token = self.token().await.map_err(check)?;
        let look = GraphRequest::get(format!(
            "me/messages/{}?$select=id",
            segment(draft.as_str())
        ));
        match self.graph.send(&token, &look).await {
            Err(GraphError::NotFound) => Ok(()),
            Ok(_) => Err(check(ConnectorError::Unexpected(
                "the draft is still there".into(),
            ))),
            Err(error) => Err(check(connector_error(error))),
        }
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

    async fn token(&self) -> ConnectorResult<AccessToken> {
        self.tokens.access_token().await.map_err(sign_in_error)
    }
}

impl<T: TokenSource> MailConnector for OutlookConnector<T> {
    async fn read_changes(
        &self,
        folder: &FolderId,
        cursor: Option<&DeltaCursor>,
    ) -> ConnectorResult<DeltaPage> {
        OutlookConnector::read_changes(self, folder, cursor).await
    }

    async fn ensure_folder(&self, name: &str) -> ConnectorResult<FolderId> {
        OutlookConnector::ensure_folder(self, name).await
    }

    async fn move_message(
        &self,
        message: &MessageId,
        folder: &FolderId,
    ) -> ConnectorResult<MoveOutcome> {
        OutlookConnector::move_message(self, message, folder).await
    }

    #[cfg(feature = "permanent-delete")]
    async fn delete_permanently(&self, message: &MessageId) -> ConnectorResult<()> {
        OutlookConnector::delete_permanently(self, message).await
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
