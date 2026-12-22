//! The `sync_status` command: counts per folder, the first organization's
//! progress and the scheduler's state, only numbers and fixed words, for
//! the interface of M4.

use serde::Serialize;
use triador_store::classifications;
use triador_store::first_organization::{self, OrganizationState};
use triador_store::mirror::{self, AccountId, FolderRole};
use triador_store::queue;
use triador_store::{Connection, StoreError};
use triador_sync::schedule::{LastStop, SchedulerState};

/// What the interface reads about the sync.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    /// Whether the sync runs: a sign-in is saved and the configuration is
    /// there.
    pub running: bool,
    /// Emails the app shows in each followed folder.
    pub folders: Vec<FolderCount>,
    /// The first organization, once it started.
    pub first_organization: Option<OrganizationStatus>,
    /// Moves still waiting to reach Outlook.
    pub pending_moves: u64,
    /// Emails in the inbox waiting for the triage.
    pub pending_triage: u64,
    /// Emails whose triage stopped on a configuration error, until the
    /// configuration changes.
    pub stopped_triage: u64,
    /// When the AI comes back, as `YYYY-MM-DD`, if the month's cost
    /// reached the cap: until then the new emails that would need it go to
    /// Vale uma olhada (M3-16). The interface shows one discreet line and
    /// never the cost.
    pub ai_capped_until: Option<String>,
    /// Rounds that ended well since the app started.
    pub rounds_done: u64,
    /// Rounds that stopped since the app started.
    pub rounds_stopped: u64,
    /// Why the last round stopped, if it did.
    pub last_stop: Option<&'static str>,
    /// Whether the sync waits for the person to sign in again.
    pub waiting_for_sign_in: bool,
    /// New emails left out of the mirror since the app started, because
    /// their details failed.
    pub failed_details: u64,
}

/// How many emails the app shows in one folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCount {
    /// The folder's role: `inbox`, `look`, `promotions`, `dangerous` or
    /// `deleted`.
    pub folder: &'static str,
    /// Emails shown there.
    pub emails: u64,
}

/// The first organization's progress.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OrganizationStatus {
    /// `running`, `paused` or `finished`.
    pub state: &'static str,
    /// Emails sorted so far.
    pub done: u64,
    /// Emails expected.
    pub total: u64,
}

/// The status of `account`'s sync, with the scheduler's last state. With
/// no account resolved yet, only the scheduler's counts.
pub fn read(
    connection: &Connection,
    account: Option<AccountId>,
    scheduler: SchedulerState,
) -> Result<SyncStatus, StoreError> {
    let mut status = SyncStatus {
        running: true,
        rounds_done: scheduler.rounds_done,
        rounds_stopped: scheduler.rounds_stopped,
        last_stop: scheduler.last_stop.map(stop_word),
        waiting_for_sign_in: scheduler.waiting_for_sign_in,
        failed_details: scheduler.failed_details,
        ai_capped_until: scheduler.capped_until.map(|date| date.to_string()),
        ..SyncStatus::default()
    };
    let Some(account) = account else {
        return Ok(status);
    };
    status.folders = mirror::count_by_folder(connection, account)?
        .into_iter()
        .map(|(role, emails)| FolderCount {
            folder: role_word(role),
            emails,
        })
        .collect();
    status.first_organization =
        first_organization::progress(connection, account)?.map(|progress| OrganizationStatus {
            state: state_word(progress.state),
            done: progress.done,
            total: progress.total,
        });
    status.pending_moves = queue::pending_count(connection, account)?;
    let waiting = classifications::waiting(connection, account)?;
    status.pending_triage = waiting.pending;
    status.stopped_triage = waiting.stopped;
    Ok(status)
}

fn role_word(role: FolderRole) -> &'static str {
    match role {
        FolderRole::Inbox => "inbox",
        FolderRole::Look => "look",
        FolderRole::Promotions => "promotions",
        FolderRole::Dangerous => "dangerous",
        FolderRole::DeletedItems => "deleted",
    }
}

fn state_word(state: OrganizationState) -> &'static str {
    match state {
        OrganizationState::Running => "running",
        OrganizationState::Paused => "paused",
        OrganizationState::Finished => "finished",
    }
}

fn stop_word(stop: LastStop) -> &'static str {
    match stop {
        LastStop::Offline => "offline",
        LastStop::RateLimited => "rate-limited",
        LastStop::SignInNeeded => "sign-in-needed",
        LastStop::Error => "error",
    }
}

#[cfg(test)]
mod tests;
