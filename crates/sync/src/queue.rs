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
//! The moves to send go up to 20 in one call (Graph's `$batch`), each
//! answer handled on its own (M3-15). Just before each call, one more
//! `$batch` reads where each of those emails is now, and only those still
//! in the folder the move leaves are moved: one the person moved since the
//! delta stays where they put it, and its move is dropped. A dropped connection or a sign-in
//! request stops the queue with the moves still pending, for the next
//! round. A short wait asked by the provider is waited, then only the
//! moves it held are sent again. Nothing here logs.

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use triador_connector_api::{ConnectorError, FolderId, MailConnector, MessageId, OffsetDateTime};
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

/// The most moves sent in one call to the provider: one Graph `$batch`.
pub const BATCH: u32 = 20;

/// Sends the pending moves of `account`, oldest first, up to [`BATCH`] in
/// one call to the provider (Arq 5.4).
///
/// Each move is checked against the delta first, as before; only those
/// still in the folder they leave are sent. Each answer is handled on its
/// own: done, dropped when the email is gone or the provider refuses it,
/// or sent again after a short wait the provider asked for. A batch holds
/// each email once, so two moves of the same email still run in order.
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
    loop {
        let pending = queue::pending_moves(connection, account, BATCH)?;
        if pending.is_empty() {
            return Ok(summary);
        }
        let mut emails = HashSet::new();
        let mut to_send = Vec::new();
        for pending in pending {
            // A later move of an email already in the batch waits for the
            // next one, from where this one leaves it.
            if !emails.insert(pending.email.clone()) {
                break;
            }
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
                ProviderPlace::Origin => to_send.push(pending),
            }
        }
        if !to_send.is_empty() {
            send(connector, sleeper, connection, to_send, now, &mut summary).await?;
        }
    }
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

/// Sends the moves in one call, and handles each answer on its own. The
/// moves the provider asked to wait for are sent again, alone, after a
/// short wait; a long wait, a dropped connection or a sign-in request
/// stops the queue with them still pending.
async fn send<C: MailConnector, S: Sleep>(
    connector: &C,
    sleeper: &S,
    connection: &mut Connection,
    mut waiting: Vec<PendingMove>,
    now: OffsetDateTime,
    summary: &mut QueueSummary,
) -> Result<(), SyncError> {
    let mut waits = 0;
    loop {
        waiting = still_at_origin(connector, connection, waiting, now, summary).await?;
        if waiting.is_empty() {
            return Ok(());
        }
        let moves: Vec<(MessageId, FolderId)> = waiting
            .iter()
            .map(|pending| (pending.email.clone(), pending.destination.clone()))
            .collect();
        let answers = match connector.move_messages(&moves).await {
            Ok(answers) if answers.len() == moves.len() => answers,
            Ok(_) => {
                return Err(SyncError::Provider(ConnectorError::Unexpected(
                    "answers for a different number of moves".into(),
                )));
            }
            Err(ConnectorError::RateLimited {
                retry_after: Some(wait),
            }) if wait <= LONGEST_WAIT && waits < TRIES_AFTER_A_WAIT => {
                sleeper.sleep(wait).await;
                waits += 1;
                summary.waits += 1;
                continue;
            }
            Err(
                error @ (ConnectorError::Offline
                | ConnectorError::RateLimited { .. }
                | ConnectorError::SignInNeeded),
            ) => return Err(error.into()),
            // The same error would come back every round and hold every
            // move after these.
            Err(_) => {
                for pending in waiting {
                    queue::discard_move(connection, pending.id, now)?;
                    summary.failed += 1;
                }
                return Ok(());
            }
        };
        let mut again = Vec::new();
        let mut longest: Option<Duration> = None;
        let mut stop: Option<ConnectorError> = None;
        for (pending, answer) in waiting.into_iter().zip(answers) {
            match answer {
                Ok(_) => {
                    queue::finish_move(connection, pending.id, now)?;
                    summary.done += 1;
                }
                Err(ConnectorError::NotFound) => {
                    queue::discard_move(connection, pending.id, now)?;
                    summary.discarded += 1;
                }
                Err(ConnectorError::RateLimited { retry_after }) => {
                    match retry_after {
                        Some(wait) if wait <= LONGEST_WAIT => {
                            longest = longest.max(Some(wait));
                        }
                        _ => stop = Some(ConnectorError::RateLimited { retry_after }),
                    }
                    again.push(pending);
                }
                Err(error @ (ConnectorError::Offline | ConnectorError::SignInNeeded)) => {
                    stop = Some(error);
                }
                Err(_) => {
                    queue::discard_move(connection, pending.id, now)?;
                    summary.failed += 1;
                }
            }
        }
        if let Some(error) = stop {
            return Err(error.into());
        }
        let Some(wait) = longest else {
            return Ok(());
        };
        if waits >= TRIES_AFTER_A_WAIT {
            return Err(SyncError::RateLimited {
                retry_after: Some(wait),
            });
        }
        sleeper.sleep(wait).await;
        waits += 1;
        summary.waits += 1;
        waiting = again;
    }
}

/// Reads where each email of `waiting` is now, in one call, and keeps only
/// the moves of those still in the folder the move leaves. The others end
/// here: in the folder the move goes to, done; moved by the person since
/// the delta or gone, dropped, so the app never takes an email from where
/// the person put it; an error the queue does not handle, dropped as
/// failed. A dropped connection or a sign-in request stops the queue with
/// the moves still pending.
async fn still_at_origin<C: MailConnector>(
    connector: &C,
    connection: &mut Connection,
    waiting: Vec<PendingMove>,
    now: OffsetDateTime,
    summary: &mut QueueSummary,
) -> Result<Vec<PendingMove>, SyncError> {
    let emails: Vec<MessageId> = waiting
        .iter()
        .map(|pending| pending.email.clone())
        .collect();
    let places = match connector.locate_messages(&emails).await {
        Ok(places) if places.len() == emails.len() => places,
        Ok(_) => {
            return Err(SyncError::Provider(ConnectorError::Unexpected(
                "places for a different number of emails".into(),
            )));
        }
        Err(
            error @ (ConnectorError::Offline
            | ConnectorError::RateLimited { .. }
            | ConnectorError::SignInNeeded),
        ) => return Err(error.into()),
        // Nothing is moved without knowing where it is.
        Err(_) => {
            for pending in waiting {
                queue::discard_move(connection, pending.id, now)?;
                summary.failed += 1;
            }
            return Ok(Vec::new());
        }
    };
    let mut to_move = Vec::new();
    let mut stop = None;
    for (pending, place) in waiting.into_iter().zip(places) {
        match place {
            Ok(folder) if folder == pending.origin => to_move.push(pending),
            Ok(folder) if folder == pending.destination => {
                queue::finish_move(connection, pending.id, now)?;
                summary.done += 1;
            }
            Ok(_) | Err(ConnectorError::NotFound) => {
                queue::discard_move(connection, pending.id, now)?;
                summary.discarded += 1;
            }
            Err(
                error @ (ConnectorError::Offline
                | ConnectorError::RateLimited { .. }
                | ConnectorError::SignInNeeded),
            ) => stop = Some(error),
            Err(_) => {
                queue::discard_move(connection, pending.id, now)?;
                summary.failed += 1;
            }
        }
    }
    match stop {
        Some(error) => Err(error.into()),
        None => Ok(to_move),
    }
}

#[cfg(test)]
mod tests;
