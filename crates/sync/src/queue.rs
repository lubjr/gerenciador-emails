//! The executor of the operation queue: after each sync round, it sends
//! the moves the app made, in order, so the provider ends as the app shows
//! (Arq 5.4, 14 P6).
//!
//! Each move is checked against where the delta last saw the email:
//!
//! - still in the folder the move leaves: the move is sent, and marked done
//!   once the provider answers;
//! - already in the folder it goes to, as when the app closed between the
//!   provider's move and the mark: marked done, nothing sent;
//! - in another followed folder, or gone: the person moved it in Outlook
//!   first, so their move wins and the app shows the email where the
//!   provider has it;
//! - out of the followed folders, with the delta not saying where: the
//!   provider is asked where the email is, and the move counts as done only
//!   if it is in the folder the move goes to.
//!
//! A dropped connection or a sign-in request stops the queue with the move
//! still pending, for the next round. A short wait asked by the provider is
//! waited, then the move is sent again. Nothing here logs.

use std::future::Future;
use std::time::Duration;

use triador_connector_api::{ConnectorError, MailConnector, OffsetDateTime};
use triador_store::Connection;
use triador_store::mirror::AccountId;
use triador_store::queue::{self, PendingMove, ProviderPlace};

use crate::round::SyncError;

/// The longest wait asked by the provider that the queue waits itself.
/// A longer one stops the queue, for whoever schedules the next round.
pub const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// How many times one move is sent after the provider asked to wait.
pub const TRIES_AFTER_A_WAIT: u32 = 3;

/// Waits, so the queue can follow a provider's "retry after". The app
/// passes the async runtime's sleep; tests pass one that only records.
pub trait Sleep {
    /// Waits for `duration`.
    fn sleep(&self, duration: Duration) -> impl Future<Output = ()> + Send;
}

/// What the queue did, in counts only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueSummary {
    /// Moves the provider made, now marked done by the app.
    pub done: u32,
    /// Moves dropped because the person moved the email first, or it is
    /// gone.
    pub discarded: u32,
    /// Moves dropped because the provider refused them with an error the
    /// queue does not handle. The email shows where the provider has it.
    pub failed: u32,
    /// Waits asked by the provider and waited.
    pub waits: u32,
}

/// Sends the pending moves of `account`, oldest first.
///
/// `now` marks when each move ended. Run it after a sync round, so the
/// place of each email is fresh.
pub async fn run_queue<C: MailConnector, S: Sleep>(
    connector: &C,
    sleeper: &S,
    connection: &mut Connection,
    account: AccountId,
    now: OffsetDateTime,
) -> Result<QueueSummary, SyncError> {
    let mut summary = QueueSummary::default();
    while let Some(pending) = queue::next_pending(connection, account)? {
        match pending.place {
            ProviderPlace::Destination => {
                queue::finish_move(connection, pending.id, now)?;
                summary.done += 1;
            }
            ProviderPlace::Elsewhere => {
                queue::discard_move(connection, pending.id, now)?;
                summary.discarded += 1;
            }
            ProviderPlace::Unknown => match where_now(connector, &pending).await? {
                Some(true) => {
                    queue::finish_move(connection, pending.id, now)?;
                    summary.done += 1;
                }
                Some(false) => {
                    queue::discard_move(connection, pending.id, now)?;
                    summary.discarded += 1;
                }
                None => {
                    queue::discard_move(connection, pending.id, now)?;
                    summary.failed += 1;
                }
            },
            ProviderPlace::Origin => {
                let sent = send(connector, sleeper, &pending, &mut summary).await;
                match sent {
                    Ok(()) => {
                        queue::finish_move(connection, pending.id, now)?;
                        summary.done += 1;
                    }
                    Err(ConnectorError::NotFound) => {
                        queue::discard_move(connection, pending.id, now)?;
                        summary.discarded += 1;
                    }
                    Err(
                        error @ (ConnectorError::Offline
                        | ConnectorError::RateLimited { .. }
                        | ConnectorError::SignInNeeded),
                    ) => return Err(error.into()),
                    // The same error would come back every round and hold
                    // every move after it.
                    Err(_) => {
                        queue::discard_move(connection, pending.id, now)?;
                        summary.failed += 1;
                    }
                }
            }
        }
    }
    Ok(summary)
}

/// Whether the provider has the email in the folder the move goes to,
/// asked with one read of its details. A gone email answers `false`; an
/// error the queue does not handle answers `None`.
async fn where_now<C: MailConnector>(
    connector: &C,
    pending: &PendingMove,
) -> Result<Option<bool>, SyncError> {
    let mut answers = connector
        .read_details(std::slice::from_ref(&pending.email))
        .await?;
    match answers.pop() {
        Some(Ok(details)) => Ok(Some(details.folder == pending.destination)),
        Some(Err(ConnectorError::NotFound)) => Ok(Some(false)),
        Some(Err(
            error @ (ConnectorError::Offline
            | ConnectorError::RateLimited { .. }
            | ConnectorError::SignInNeeded),
        )) => Err(error.into()),
        Some(Err(_)) | None => Ok(None),
    }
}

/// Sends one move, waiting when the provider asks for a short wait.
async fn send<C: MailConnector, S: Sleep>(
    connector: &C,
    sleeper: &S,
    pending: &PendingMove,
    summary: &mut QueueSummary,
) -> Result<(), ConnectorError> {
    let mut waits = 0;
    loop {
        match connector
            .move_message(&pending.email, &pending.destination)
            .await
        {
            Ok(_) => return Ok(()),
            Err(ConnectorError::RateLimited {
                retry_after: Some(wait),
            }) if wait <= LONGEST_WAIT && waits < TRIES_AFTER_A_WAIT => {
                sleeper.sleep(wait).await;
                waits += 1;
                summary.waits += 1;
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(test)]
mod tests;
