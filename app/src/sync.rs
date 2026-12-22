//! The sync inside the app: started at launch when a sign-in is saved, run
//! by the scheduler with or without the window, steered by the window.
//!
//! Without a saved sign-in, or without the configuration file, nothing
//! runs: signing in from the interface comes in M7. The logs carry only
//! counts.

use std::sync::{Arc, Mutex, OnceLock};

use tauri::{AppHandle, Manager, Runtime};
use triador_ai::Classifier;
use triador_connector_api::{ConnectorResult, MailConnector};
use triador_store::Connection;
use triador_store::mirror::{self, AccountId};
use triador_sync::folders::FolderNames;
use triador_sync::round::SyncError;
use triador_sync::schedule::{
    Clock, Command, MailRound, Round, RoundReport, SchedulerHandle, SchedulerState,
};

use triador_sync::triage::Triage;

use crate::status::{self, SyncStatus};

/// What the app keeps while the sync runs.
pub struct SyncState {
    /// Steers the scheduler.
    pub handle: SchedulerHandle,
    /// A connection of its own for the status, so it never waits on a
    /// round.
    pub status: Mutex<Connection>,
    /// The account, once the first round found it.
    pub account: Arc<OnceLock<AccountId>>,
}

/// Where the account's ID at the provider comes from.
pub trait AccountSource {
    /// The signed-in account's ID at the provider.
    fn account_id(&self) -> impl std::future::Future<Output = ConnectorResult<String>> + Send;
}

/// The app's round: on its first run it finds the account, which needs the
/// network, then runs the full round. Until then it waits like any round
/// that could not reach the provider.
pub struct AppRound<C, A, K> {
    waiting: Option<Parts<C, A, K>>,
    ready: Option<MailRound<C, A, K>>,
    account: Arc<OnceLock<AccountId>>,
}

/// Everything a [`MailRound`] needs but the account.
pub struct Parts<C, A, K> {
    /// The mail provider.
    pub connector: C,
    /// The triage, with the AI when the app has its key and settings.
    pub triage: Triage<A, K>,
    /// The time port.
    pub clock: K,
    /// The round's own connection.
    pub connection: Connection,
    /// The app folders' names.
    pub names: FolderNames,
    /// How many days back the first organization reads.
    pub first_organization_days: u32,
}

impl<C, A, K> AppRound<C, A, K> {
    /// A round that finds the account first, and publishes it in `account`.
    pub fn new(parts: Parts<C, A, K>, account: Arc<OnceLock<AccountId>>) -> Self {
        Self {
            waiting: Some(parts),
            ready: None,
            account,
        }
    }
}

impl<C, A, K> Round for AppRound<C, A, K>
where
    C: MailConnector + AccountSource + Send + Sync,
    A: Classifier + Send + Sync,
    K: Clock + Send + Sync,
{
    async fn run(&mut self) -> Result<RoundReport, SyncError> {
        if let Some(parts) = &mut self.waiting {
            let id = parts.connector.account_id().await?;
            let account = mirror::ensure_account(&parts.connection, "outlook", &id)?;
            let _ = self.account.set(account);
            if let Some(parts) = self.waiting.take() {
                self.ready = Some(MailRound {
                    connector: parts.connector,
                    triage: parts.triage,
                    clock: parts.clock,
                    connection: parts.connection,
                    account,
                    names: parts.names,
                    first_organization_days: parts.first_organization_days,
                });
            }
        }
        match &mut self.ready {
            Some(round) => round.run().await,
            None => Ok(RoundReport::default()),
        }
    }
}

/// The window opened: a round now, then the open rhythm.
pub fn window_opened<R: Runtime>(app: &AppHandle<R>) {
    if let Some(sync) = app.try_state::<SyncState>() {
        sync.handle.send(Command::WindowOpened);
    }
}

/// The window closed: the sync goes on, at the closed rhythm.
pub fn window_closed<R: Runtime>(app: &AppHandle<R>) {
    if let Some(sync) = app.try_state::<SyncState>() {
        sync.handle.send(Command::WindowClosed);
    }
}

/// The interface's view of the sync, only numbers and fixed words. With no
/// sync running, an empty status.
#[tauri::command]
pub fn sync_status<R: Runtime>(app: AppHandle<R>) -> Result<SyncStatus, String> {
    let Some(sync) = app.try_state::<SyncState>() else {
        return Ok(SyncStatus::default());
    };
    let connection = sync
        .status
        .lock()
        .map_err(|_| "the status connection is unusable".to_owned())?;
    status::read(
        &connection,
        sync.account.get().copied(),
        sync.handle.state(),
    )
    .map_err(|error| error.to_string())
}

/// Logs each change of the scheduler's state, counts only, with the AI's
/// cost this month and its cap, until it ends.
pub async fn log_rounds(
    mut state: tokio::sync::watch::Receiver<SchedulerState>,
    monthly_cap_usd: f64,
) {
    while state.changed().await.is_ok() {
        let now = *state.borrow_and_update();
        tracing::info!(
            rounds_done = now.rounds_done,
            rounds_stopped = now.rounds_stopped,
            last_stop = ?now.last_stop,
            waiting_for_sign_in = now.waiting_for_sign_in,
            failed_details = now.failed_details,
            triaged_by_layers = now.last_triage.by_layers,
            triaged_by_ai = now.last_triage.by_ai,
            ai_fallbacks = now.last_triage.fallbacks,
            left_pending = now.last_triage.left_pending,
            ai_tokens = now.last_triage.tokens,
            expired_codes = now.last_expired_codes,
            ai_capped_by_month = now.last_triage.capped,
            month_cost_usd = now.month_spend_micro_usd as f64 / 1_000_000.0,
            monthly_cap_usd,
            capped_until = now.capped_until.map(|date| date.to_string()),
            "sync round"
        );
    }
}

/// Starts the sync if a sign-in is saved and the configuration is there,
/// and manages its state in `app`. Otherwise it says why in the log.
pub fn start<R: Runtime>(app: &AppHandle<R>, window_open: bool) {
    match windows::start(app, window_open) {
        Ok(Some(state)) => {
            app.manage(state);
            tracing::info!("sync started");
        }
        Ok(None) => {}
        Err(reason) => tracing::warn!(%reason, "sync not started"),
    }
}

#[cfg(windows)]
mod windows {
    use triador_ai::credential::ApiKeyVault;
    use triador_ai::gemini::GeminiClassifier;
    use triador_connector_outlook::auth::SavedSession;
    use triador_connector_outlook::connector::{OutlookConnector, TokenSource};
    use triador_connector_outlook::graph::GraphClient;
    use triador_store::{KeyVault, database_path, open_with_vault};
    use triador_sync::schedule::{RuntimeClock, scheduler};

    use super::*;
    use crate::config::{AppConfig, ConfigError};

    impl<T: TokenSource> AccountSource for OutlookConnector<T> {
        async fn account_id(&self) -> ConnectorResult<String> {
            OutlookConnector::account_id(self).await
        }
    }

    pub fn start<R: Runtime>(
        app: &AppHandle<R>,
        window_open: bool,
    ) -> Result<Option<SyncState>, String> {
        let dir = app
            .path()
            .app_config_dir()
            .map_err(|error| error.to_string())?;
        let config = match AppConfig::read(&dir) {
            Ok(config) => config,
            Err(ConfigError::Missing) => {
                tracing::info!("no configuration file; sync stays off");
                return Ok(None);
            }
            Err(error) => return Err(error.to_string()),
        };
        let session = SavedSession::windows(config.outlook.clone()).map_err(|e| e.to_string())?;
        if !session.is_saved().map_err(|error| error.to_string())? {
            tracing::info!("no sign-in saved; sync stays off");
            return Ok(None);
        }
        let path = database_path().map_err(|error| error.to_string())?;
        let vault = KeyVault::windows().map_err(|error| error.to_string())?;
        let round_connection = open_with_vault(&path, &vault).map_err(|e| e.to_string())?;
        let status = open_with_vault(&path, &vault).map_err(|error| error.to_string())?;
        let account = Arc::new(OnceLock::new());
        let triage = ai_triage(&config);
        let parts = Parts {
            connector: OutlookConnector::new(GraphClient::default(), session),
            triage,
            clock: RuntimeClock,
            connection: round_connection,
            names: config.folder_names(),
            first_organization_days: config.first_organization_days,
        };
        let round = AppRound::new(parts, Arc::clone(&account));
        let (scheduler, handle) = scheduler(round, RuntimeClock, config.rhythm(), window_open);
        tauri::async_runtime::spawn(scheduler.run());
        tauri::async_runtime::spawn(log_rounds(
            handle.subscribe(),
            config.triage_settings().monthly_cap_usd,
        ));
        Ok(Some(SyncState {
            handle,
            status: Mutex::new(status),
            account,
        }))
    }

    /// The triage with the AI when the configuration names its project and
    /// the vault has its key. Otherwise only layers 1 to 5 decide, and the
    /// log says why, without the key.
    fn ai_triage(config: &AppConfig) -> Triage<GeminiClassifier, RuntimeClock> {
        let settings = config.triage_settings();
        let Some(ai) = &config.ai else {
            tracing::info!("no AI settings; the triage runs layers 1 to 5 only");
            return Triage::layers_only(RuntimeClock, settings);
        };
        let credential = match ApiKeyVault::windows().and_then(|vault| vault.load()) {
            Ok(Some(credential)) => credential,
            Ok(None) => {
                tracing::info!("no AI key in the vault; the triage runs layers 1 to 5 only");
                return Triage::layers_only(RuntimeClock, settings);
            }
            Err(error) => {
                tracing::warn!(%error, "the AI key could not be read; the triage runs layers 1 to 5 only");
                return Triage::layers_only(RuntimeClock, settings);
            }
        };
        match GeminiClassifier::new(ai, credential) {
            Ok(classifier) => Triage::new(classifier, RuntimeClock, settings),
            Err(error) => {
                tracing::warn!(%error, "the AI could not start; the triage runs layers 1 to 5 only");
                Triage::layers_only(RuntimeClock, settings)
            }
        }
    }
}

/// Off Windows there is no credential store for the app: the sync is a
/// Windows feature, and other systems only build the shell.
#[cfg(not(windows))]
mod windows {
    use tauri::{AppHandle, Runtime};

    use super::SyncState;

    pub fn start<R: Runtime>(
        _app: &AppHandle<R>,
        _window_open: bool,
    ) -> Result<Option<SyncState>, String> {
        tracing::info!("sync runs on Windows only");
        Ok(None)
    }
}

#[cfg(test)]
mod tests;
