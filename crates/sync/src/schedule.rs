//! The scheduler: when sync rounds run, so the mailbox is up to date when
//! the window opens without weighing on the computer (RNF14, Arq 5.3).
//!
//! - A round every minute with the window open, every five minutes
//!   without it, and one at once when the window opens.
//! - Never two rounds at the same time: asks made during a round add one
//!   more round, right after it, however many there were.
//! - After a dropped connection, the next try comes sooner and then later,
//!   doubling up to the normal interval.
//! - After a sign-in request, no round runs until the person signs in
//!   again, so the scheduler never asks in a loop.
//!
//! Time comes through the [`Clock`] port: the app's reads the system time,
//! so dates stay right after the computer sleeps, and tests run with a
//! paused clock.
//! Nothing here logs; the state the scheduler publishes holds only counts.

use std::future::Future;
use std::time::Duration;

use time::Date;
use tokio::sync::{mpsc, watch};
use triador_connector_api::{MailConnector, OffsetDateTime};
use triador_store::Connection;
use triador_store::classifications;
use triador_store::first_organization;
use triador_store::mirror::AccountId;

use triador_ai::Classifier;

use crate::first_organization::organize;
use crate::folders::{FolderNames, prepare_folders};
use crate::queue::{Sleep, run_queue};
use crate::round::{SyncError, sync_folders};
use crate::triage::{Triage, TriageSummary, retry_pending};

/// The time port: the current time and a way to wait.
pub trait Clock: Sleep {
    /// The time now.
    fn now(&self) -> OffsetDateTime;
}

/// The app's clock: the system time, read at each call, and the async
/// runtime's sleep. The time is never derived from the runtime, whose
/// clock may not count the time the computer slept while the app stayed
/// in the tray for days.
#[derive(Clone, Copy, Debug, Default)]
pub struct RuntimeClock;

impl RuntimeClock {
    /// The app's clock.
    pub fn new() -> Self {
        Self
    }
}

impl Sleep for RuntimeClock {
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

impl Clock for RuntimeClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }
}

/// A clock for tests: it reads the system time once and then follows the
/// runtime's time, so a test that pauses it controls the dates too.
#[cfg(test)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PausedClock {
    started_at: OffsetDateTime,
    started: tokio::time::Instant,
}

#[cfg(test)]
impl PausedClock {
    pub(crate) fn new() -> Self {
        Self {
            started_at: OffsetDateTime::now_utc(),
            started: tokio::time::Instant::now(),
        }
    }
}

#[cfg(test)]
impl Sleep for PausedClock {
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

#[cfg(test)]
impl Clock for PausedClock {
    fn now(&self) -> OffsetDateTime {
        self.started_at + self.started.elapsed()
    }
}

/// How often rounds run. The values come from the configuration.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rhythm {
    /// Between rounds with the window open.
    pub window_open: Duration,
    /// Between rounds without the window.
    pub window_closed: Duration,
    /// The first wait after a dropped connection. Each one after doubles,
    /// up to the normal interval.
    pub first_retry: Duration,
}

impl Default for Rhythm {
    fn default() -> Self {
        Self {
            window_open: Duration::from_secs(60),
            window_closed: Duration::from_secs(5 * 60),
            first_retry: Duration::from_secs(5),
        }
    }
}

/// One sync round, as the scheduler runs it.
pub trait Round {
    /// Runs one round.
    fn run(&mut self) -> impl Future<Output = Result<RoundReport, SyncError>> + Send;
}

/// What a round that ended well tells the scheduler, in counts only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RoundReport {
    /// New emails whose details failed on their own and stay out of the
    /// mirror.
    pub failed_details: u32,
    /// What the triage did, pending emails tried again included.
    pub triage: TriageSummary,
    /// Access codes whose time passed, queued for Promoções e avisos.
    pub expired_codes: u32,
    /// What the AI cost this month so far, in millionths of a US dollar.
    pub month_spend_micro_usd: u64,
    /// When the AI comes back, if the month's cost reached the cap.
    pub capped_until: Option<Date>,
}

/// What the app tells the scheduler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// The window opened: a round now, then the open rhythm.
    WindowOpened,
    /// The window closed: the closed rhythm.
    WindowClosed,
    /// A round now, as soon as none is running.
    SyncNow,
    /// The person signed in again after a sign-in request.
    SignedIn,
    /// Stop the scheduler.
    Shutdown,
}

/// Why the last round stopped, in words for the counts the app shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LastStop {
    /// The provider could not be reached.
    Offline,
    /// The provider asked to slow down.
    RateLimited,
    /// The person has to sign in again.
    SignInNeeded,
    /// Another error, from the provider or the database.
    Error,
}

/// What the scheduler publishes after each round.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SchedulerState {
    /// Rounds that ended well.
    pub rounds_done: u64,
    /// Rounds that stopped.
    pub rounds_stopped: u64,
    /// Why the last round stopped, if it did.
    pub last_stop: Option<LastStop>,
    /// Whether rounds wait for the person to sign in again.
    pub waiting_for_sign_in: bool,
    /// New emails left out of the mirror since the app started, because
    /// their details failed on their own.
    pub failed_details: u64,
    /// What the triage did in the last round that ended well.
    pub last_triage: TriageSummary,
    /// Access codes sent out of the inbox in the last round that ended
    /// well.
    pub last_expired_codes: u32,
    /// What the AI cost this month, as of the last round that ended well,
    /// in millionths of a US dollar.
    pub month_spend_micro_usd: u64,
    /// When the AI comes back, if the month's cost reached the cap, as of
    /// the last round that ended well.
    pub capped_until: Option<Date>,
}

/// What the app keeps to steer a running scheduler.
#[derive(Clone, Debug)]
pub struct SchedulerHandle {
    commands: mpsc::UnboundedSender<Command>,
    state: watch::Receiver<SchedulerState>,
}

impl SchedulerHandle {
    /// Tells the scheduler `command`. A scheduler that ended ignores it.
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// The state published after the last round.
    pub fn state(&self) -> SchedulerState {
        *self.state.borrow()
    }

    /// A receiver that wakes each time the state changes.
    pub fn subscribe(&self) -> watch::Receiver<SchedulerState> {
        self.state.clone()
    }
}

/// A scheduler ready to run, and the handle that steers it.
pub fn scheduler<R: Round, K: Clock>(
    round: R,
    clock: K,
    rhythm: Rhythm,
    window_open: bool,
) -> (Scheduler<R, K>, SchedulerHandle) {
    let (commands, inbox) = mpsc::unbounded_channel();
    let (publish, state) = watch::channel(SchedulerState::default());
    let scheduler = Scheduler {
        round,
        clock,
        rhythm,
        window_open,
        inbox,
        publish,
    };
    (scheduler, SchedulerHandle { commands, state })
}

/// Runs rounds until told to stop. Spawn [`Scheduler::run`] on the runtime.
pub struct Scheduler<R, K> {
    round: R,
    clock: K,
    rhythm: Rhythm,
    window_open: bool,
    inbox: mpsc::UnboundedReceiver<Command>,
    publish: watch::Sender<SchedulerState>,
}

/// What a command means between rounds.
enum Next {
    Round,
    Wait,
    Stop,
}

impl<R: Round, K: Clock> Scheduler<R, K> {
    /// Runs a round at once, then as the rhythm says, until a
    /// [`Command::Shutdown`] or until every handle is dropped.
    pub async fn run(mut self) {
        let mut state = SchedulerState::default();
        let mut retries: u32 = 0;
        loop {
            let outcome = self.round.run().await;
            let mut wait = self.interval();
            match outcome {
                Ok(report) => {
                    state.rounds_done += 1;
                    state.failed_details += u64::from(report.failed_details);
                    state.last_triage = report.triage;
                    state.last_expired_codes = report.expired_codes;
                    state.month_spend_micro_usd = report.month_spend_micro_usd;
                    state.capped_until = report.capped_until;
                    state.last_stop = None;
                    retries = 0;
                }
                Err(error) => {
                    state.rounds_stopped += 1;
                    let stop = stop_of(&error);
                    state.last_stop = Some(stop);
                    match error {
                        SyncError::Offline => {
                            wait = self.retry_wait(retries);
                            retries = retries.saturating_add(1);
                        }
                        SyncError::RateLimited {
                            retry_after: Some(asked),
                        } => wait = wait.max(asked),
                        SyncError::SignInNeeded => state.waiting_for_sign_in = true,
                        _ => {}
                    }
                }
            }
            self.publish.send_replace(state);

            // Asks made during the round add one more round, once.
            let mut again = false;
            while let Ok(command) = self.inbox.try_recv() {
                match apply(command, &mut self.window_open, &mut state) {
                    Next::Round => again = true,
                    Next::Wait => {}
                    Next::Stop => return,
                }
            }
            if state.waiting_for_sign_in {
                if !self.wait_for_sign_in(&mut state).await {
                    return;
                }
                continue;
            }
            if again {
                continue;
            }
            if !self.wait(wait, &mut state).await {
                return;
            }
        }
    }

    /// Waits `wait` or a command asking for a round. Answers `false` to
    /// stop.
    async fn wait(&mut self, wait: Duration, state: &mut SchedulerState) -> bool {
        let sleep = self.clock.sleep(wait);
        tokio::pin!(sleep);
        loop {
            tokio::select! {
                () = &mut sleep => return true,
                command = self.inbox.recv() => {
                    let Some(command) = command else { return false };
                    match apply(command, &mut self.window_open, state) {
                        Next::Round => return true,
                        Next::Wait => {}
                        Next::Stop => return false,
                    }
                }
            }
        }
    }

    /// Runs no round until the person signs in again. Answers `false` to
    /// stop.
    async fn wait_for_sign_in(&mut self, state: &mut SchedulerState) -> bool {
        while let Some(command) = self.inbox.recv().await {
            match command {
                Command::SignedIn => {
                    state.waiting_for_sign_in = false;
                    self.publish.send_replace(*state);
                    return true;
                }
                Command::Shutdown => return false,
                Command::WindowOpened => self.window_open = true,
                Command::WindowClosed => self.window_open = false,
                Command::SyncNow => {}
            }
        }
        false
    }

    fn interval(&self) -> Duration {
        if self.window_open {
            self.rhythm.window_open
        } else {
            self.rhythm.window_closed
        }
    }

    /// The wait after `retries` dropped connections in a row: the first
    /// retry, doubled each time, up to the normal interval.
    fn retry_wait(&self, retries: u32) -> Duration {
        let factor = 2_u32.saturating_pow(retries);
        self.rhythm
            .first_retry
            .saturating_mul(factor)
            .min(self.interval())
    }
}

/// What `command` means between rounds.
fn apply(command: Command, window_open: &mut bool, state: &mut SchedulerState) -> Next {
    match command {
        Command::WindowOpened => {
            *window_open = true;
            Next::Round
        }
        Command::WindowClosed => {
            *window_open = false;
            Next::Wait
        }
        Command::SyncNow => Next::Round,
        Command::SignedIn => {
            state.waiting_for_sign_in = false;
            Next::Round
        }
        Command::Shutdown => Next::Stop,
    }
}

fn stop_of(error: &SyncError) -> LastStop {
    match error {
        SyncError::Offline => LastStop::Offline,
        SyncError::RateLimited { .. } => LastStop::RateLimited,
        SyncError::SignInNeeded => LastStop::SignInNeeded,
        SyncError::Provider(_) | SyncError::Store(_) => LastStop::Error,
    }
}

/// The round the app runs: the folders checked, the pending emails tried
/// again, the first organization while it has not finished, every followed
/// folder read, the expired access codes sent out, then the queue.
pub struct MailRound<C, A, K> {
    /// The mail provider.
    pub connector: C,
    /// The triage, with the AI `A` and the clock to wait after a 429.
    pub triage: Triage<A, K>,
    /// The time port, also used to wait on the provider.
    pub clock: K,
    /// The app's database.
    pub connection: Connection,
    /// The account synced.
    pub account: AccountId,
    /// The app folders' names, from the configuration.
    pub names: FolderNames,
    /// How many days back the first organization reads.
    pub first_organization_days: u32,
}

impl<C, A, K> Round for MailRound<C, A, K>
where
    C: MailConnector + Send + Sync,
    A: Classifier + Send + Sync,
    K: Clock + Send + Sync,
{
    async fn run(&mut self) -> Result<RoundReport, SyncError> {
        let now = self.clock.now();
        prepare_folders(
            &self.connector,
            &mut self.connection,
            self.account,
            &self.names,
        )
        .await?;
        // The pending emails go before the new ones (M3-13).
        self.triage
            .start_round(&self.connection, self.account, now)?;
        let retried = retry_pending(&self.triage, &mut self.connection, self.account, now).await?;
        let organized = organize(
            &self.connector,
            &self.triage,
            &mut self.connection,
            self.account,
            now,
            self.first_organization_days,
        )
        .await?;
        // A folder read for the first time goes back as far as the first
        // organization, not over its whole history.
        let since = first_organization::progress(&self.connection, self.account)?
            .map(|progress| progress.since);
        let synced = sync_folders(
            &self.connector,
            &self.triage,
            &mut self.connection,
            self.account,
            since,
            self.clock.now(),
        )
        .await?;
        self.triage.finish_round(&self.connection, self.account)?;
        // The access codes whose hours passed leave the inbox (RN11).
        let expired_codes = classifications::queue_expired_codes(
            &mut self.connection,
            self.account,
            self.clock.now(),
        )?;
        run_queue(
            &self.connector,
            &self.clock,
            &mut self.connection,
            self.account,
            self.clock.now(),
        )
        .await?;
        let failed_details = synced
            .folders
            .iter()
            .map(|(_, folder)| folder.failed_details)
            .sum::<u32>()
            + organized.failed_details;
        let mut triage = retried;
        triage.add(organized.triage);
        triage.add(synced.triage);
        Ok(RoundReport {
            failed_details,
            triage,
            expired_codes,
            month_spend_micro_usd: self.triage.month_spend_micro_usd(),
            capped_until: self.triage.capped_until(),
        })
    }
}

#[cfg(test)]
mod tests;
