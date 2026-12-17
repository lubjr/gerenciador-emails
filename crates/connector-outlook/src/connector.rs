//! The Outlook side of the mail connector: delta reads, folders and moves,
//! with Graph's errors told in the connector's terms (RF04, RN07, RNF06,
//! Arq 5.2, 5.4, 5.5).
//!
//! The `MailConnector` trait itself is implemented once deleting for good
//! exists too (M1-06), so every method of the trait has a body.

use std::future::Future;

use oauth2::AccessToken;
use reqwest::Method;
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Mutex;
use triador_connector_api::{
    ConnectorError, ConnectorResult, DeltaCursor, DeltaPage, FolderId, MessageId, MoveOutcome,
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

    async fn token(&self) -> ConnectorResult<AccessToken> {
        self.tokens.access_token().await.map_err(sign_in_error)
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

#[cfg(test)]
mod tests;
