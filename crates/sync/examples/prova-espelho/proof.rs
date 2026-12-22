//! Mirror proof for the owner: signs in to the Outlook test account, runs
//! the first organization and the sync rounds into the app's own database,
//! and reports, by folder, the database against the mailbox (Arq 9.3, 10).
//!
//! Built on Windows by CI as `prova-espelho.exe`, without the
//! `permanent-delete` feature. How to run it: `docs/prova-espelho.md`.
//!
//! It uses the app's database file, the app's database key and the app's
//! saved sign-in, so the app goes on from where the proof stopped. It
//! refuses to work on any account but the test account given on each run,
//! and it never prints or stores that address, a subject, a sender or a
//! body. Nothing is logged.

#[path = "steps.rs"]
mod steps;
#[cfg(test)]
#[path = "tests.rs"]
mod tests;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use keyring_core::CredentialStore;
use serde::Deserialize;
use tokio::sync::Mutex;
use triador_ai::config::GeminiConfig;
use triador_ai::credential::Credential;
use triador_ai::gemini::GeminiClassifier;
use triador_ai::price::Price;
use triador_connector_api::{ConnectorError, OffsetDateTime};
use triador_connector_outlook::auth::{
    AuthConfig, AuthError, RefreshTokenVault, SavedSession, open_in_browser, sign_in,
};
use triador_connector_outlook::connector::{OutlookConnector, TokenSource};
use triador_connector_outlook::graph::GraphClient;
use triador_core::sensitive::Sensitive;
use triador_core::triage::Cutoffs;
use triador_store::mirror;
use triador_store::{Connection, KeyVault, StoreError, open_with_vault};
use triador_sync::first_organization::DEFAULT_DAYS;
use triador_sync::folders::FolderNames;
use triador_sync::schedule::RuntimeClock;
use triador_sync::triage::{Triage, TriageSettings};

use self::steps::{Mirror, Watcher, explain_connector};

const ACCOUNT_VARIABLE: &str = "TRIADOR_CONTA_TESTE";

/// The access token for Vertex AI, never on the command line (M3-17).
const TOKEN_VARIABLE: &str = "TRIADOR_VERTEX_TOKEN";

/// The app's folder, the same identifier Tauri uses for its own files.
const APP_FOLDER: &str = "io.github.lubjr.triador";
const CONFIG_FILE: &str = "config.json";

/// How long a connection waits for the other one to finish writing.
const BUSY_WAIT: Duration = Duration::from_secs(10);

/// How often the progress is looked at while the organization runs.
const PROGRESS_EVERY: Duration = Duration::from_millis(500);

const USAGE: &str = "\
Uso: prova-espelho <comando> --conta <endereço da conta de teste> [--config <arquivo>]

Comandos:
  login         abre o navegador para entrar na conta de teste
  organizar     faz a primeira organização da Caixa de Entrada (P e Enter pausam)
  retomar       continua a primeira organização pausada
  sincronizar   roda uma rodada de sincronização em todas as pastas acompanhadas
  triar         classifica os e-mails que esperam na Caixa de Entrada e move no Outlook
                (com --esperar, para antes de mover, para você mexer num e-mail à mão)
  relatorio     compara, por pasta, o banco com o Outlook, e mostra a triagem
  limpar        apaga deste computador o banco, a chave do banco e o login

A conta também pode vir da variável TRIADOR_CONTA_TESTE.
O triar usa a IA com um token de acesso na variável TRIADOR_VERTEX_TOKEN.
O arquivo de configuração padrão é o do app:
%APPDATA%\\io.github.lubjr.triador\\config.json";

/// What the owner asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    Login,
    Organize,
    Resume,
    Sync,
    Triage,
    Report,
    Clean,
}

impl Command {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "login" => Self::Login,
            "organizar" => Self::Organize,
            "retomar" => Self::Resume,
            "sincronizar" => Self::Sync,
            "triar" => Self::Triage,
            "relatorio" | "relatório" => Self::Report,
            "limpar" => Self::Clean,
            _ => return None,
        })
    }
}

/// The command line, read.
#[derive(Debug, PartialEq, Eq)]
struct Args {
    command: Command,
    account: Option<String>,
    config: Option<PathBuf>,
    /// Stop before the moves, so the owner can move an email by hand.
    wait: bool,
}

fn parse_args(words: &[String], account_variable: Option<String>) -> Result<Args, String> {
    let mut command = None;
    let mut account = account_variable.filter(|value| !value.trim().is_empty());
    let mut config = None;
    let mut wait = false;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--conta" => {
                account = Some(
                    words
                        .next()
                        .ok_or("falta o endereço depois de --conta")?
                        .clone(),
                )
            }
            "--config" => {
                config = Some(PathBuf::from(
                    words.next().ok_or("falta o arquivo depois de --config")?,
                ))
            }
            "--esperar" => wait = true,
            other if command.is_none() => {
                command =
                    Some(Command::parse(other).ok_or(format!("comando desconhecido: {other}"))?);
            }
            other => return Err(format!("não entendi: {other}")),
        }
    }
    let command = command.ok_or("falta o comando")?;
    if wait && command != Command::Triage {
        return Err("--esperar só vale para o triar".into());
    }
    Ok(Args {
        command,
        account,
        config,
        wait,
    })
}

/// What the proof reads from the app's `config.json`. Only `outlook` is
/// required; the rhythm, which a single run does not use, is left out.
/// The triage reads `ai` and `triage` as the app does.
#[derive(Debug, Deserialize)]
struct ProofConfig {
    outlook: AuthConfig,
    #[serde(default)]
    folders: Option<Folders>,
    #[serde(default = "default_days")]
    first_organization_days: u32,
    #[serde(default)]
    ai: Option<GeminiConfig>,
    #[serde(default)]
    triage: TriageValues,
}

/// How the triage calls the AI, as the app reads it.
#[derive(Debug, Deserialize)]
struct TriageValues {
    #[serde(default = "default_calls")]
    ai_calls_at_once: usize,
    #[serde(default)]
    cutoffs: Option<Cutoffs>,
    #[serde(default = "default_code_hours")]
    code_hours: u64,
    #[serde(default = "default_cap")]
    monthly_cap_usd: f64,
    #[serde(default)]
    price: Option<PriceValues>,
}

#[derive(Debug, Clone, Copy, Deserialize)]
struct PriceValues {
    input: f64,
    output: f64,
}

impl Default for TriageValues {
    fn default() -> Self {
        Self {
            ai_calls_at_once: default_calls(),
            cutoffs: None,
            code_hours: default_code_hours(),
            monthly_cap_usd: default_cap(),
            price: None,
        }
    }
}

fn default_calls() -> usize {
    TriageSettings::default().concurrency
}

fn default_code_hours() -> u64 {
    TriageSettings::default().code_life.as_secs() / 3600
}

fn default_cap() -> f64 {
    TriageSettings::default().monthly_cap_usd
}

#[derive(Debug, Deserialize)]
struct Folders {
    look: String,
    promotions: String,
    dangerous: String,
}

fn default_days() -> u32 {
    DEFAULT_DAYS
}

impl ProofConfig {
    /// The triage's settings, as the app's: the price of the configured
    /// model when the file names none.
    fn triage_settings(&self) -> TriageSettings {
        TriageSettings {
            concurrency: self.triage.ai_calls_at_once,
            cutoffs: self.triage.cutoffs.unwrap_or_default(),
            code_life: Duration::from_secs(self.triage.code_hours * 3600),
            monthly_cap_usd: self.triage.monthly_cap_usd,
            price: match self.triage.price {
                Some(price) => Price {
                    input: price.input,
                    output: price.output,
                },
                None => Price::of(self.ai.as_ref().map(|ai| ai.model).unwrap_or_default()),
            },
            ..TriageSettings::default()
        }
    }

    fn folder_names(&self) -> FolderNames {
        match &self.folders {
            Some(folders) => FolderNames {
                look: folders.look.clone(),
                promotions: folders.promotions.clone(),
                dangerous: folders.dangerous.clone(),
            },
            None => FolderNames::default(),
        }
    }
}

fn read_config(path: &Path) -> Result<ProofConfig, String> {
    let text = std::fs::read_to_string(path).map_err(|_| {
        format!(
            "Não achei o arquivo de configuração {}.\n\
             Crie esse arquivo com o client ID do app no Entra, assim:\n\
             {{ \"outlook\": {{ \"client_id\": \"...\" }} }}\n\
             Ou indique outro arquivo com --config.",
            path.display()
        )
    })?;
    let config: ProofConfig = serde_json::from_str(&text).map_err(|error| {
        format!(
            "O arquivo {} não está no formato esperado (linha {}, coluna {}).\n\
             O mínimo é: {{ \"outlook\": {{ \"client_id\": \"...\" }} }}",
            path.display(),
            error.line(),
            error.column()
        )
    })?;
    if config.first_organization_days == 0 {
        return Err(format!(
            "No arquivo {}, first_organization_days tem de ser maior que zero.",
            path.display()
        ));
    }
    let triage = &config.triage;
    let money_ok = |value: f64| value.is_finite() && value >= 0.0;
    if triage.ai_calls_at_once == 0
        || triage.code_hours == 0
        || !money_ok(triage.monthly_cap_usd)
        || triage
            .price
            .is_some_and(|price| !money_ok(price.input) || !money_ok(price.output))
    {
        return Err(format!(
            "No arquivo {}, a parte \"triage\" tem um valor que não vale: ai_calls_at_once e \
             code_hours maiores que zero, monthly_cap_usd e price sem valor negativo.",
            path.display()
        ));
    }
    if let Some(ai) = &config.ai
        && GeminiConfig::new(ai.project_id.clone(), ai.region, ai.model).is_err()
    {
        return Err(format!(
            "No arquivo {}, o project_id da parte \"ai\" não é um ID de projeto do Google Cloud.",
            path.display()
        ));
    }
    Ok(config)
}

/// The app's configuration file: `%APPDATA%\io.github.lubjr.triador\config.json`
/// on Windows.
fn app_config_path() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join(APP_FOLDER).join(CONFIG_FILE))
}

/// Where the proof keeps things: the same credential store and database
/// file as the app.
struct Place {
    store: Arc<CredentialStore>,
    database: PathBuf,
    graph: GraphClient,
    /// Set when the owner asks to pause the first organization.
    pause: Arc<AtomicBool>,
    /// Where the progress lines go while the organization runs.
    progress_out: Arc<dyn Fn() -> Box<dyn Write + Send> + Send + Sync>,
    /// The access token for Vertex AI, from the environment.
    vertex_token: Option<Sensitive<String>>,
}

impl Place {
    fn key_vault(&self) -> Result<KeyVault, String> {
        KeyVault::new(&self.store).map_err(database_problem)
    }

    fn token_vault(&self) -> Result<RefreshTokenVault, String> {
        RefreshTokenVault::new(&self.store).map_err(explain)
    }

    fn open_database(&self) -> Result<Connection, String> {
        let connection =
            open_with_vault(&self.database, &self.key_vault()?).map_err(database_problem)?;
        connection
            .busy_timeout(BUSY_WAIT)
            .map_err(|error| database_problem(error.into()))?;
        Ok(connection)
    }
}

#[tokio::main]
pub async fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let mut out = std::io::stdout();
    if words.is_empty() || words.iter().any(|word| word == "--help" || word == "ajuda") {
        let _ = writeln!(out, "{USAGE}");
        return ExitCode::SUCCESS;
    }
    let args = match parse_args(&words, std::env::var(ACCOUNT_VARIABLE).ok()) {
        Ok(args) => args,
        Err(problem) => {
            let _ = writeln!(out, "{problem}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let place = match windows_place() {
        Ok(place) => Place {
            vertex_token: vertex_token(std::env::var(TOKEN_VARIABLE).ok()),
            ..place
        },
        Err(problem) => {
            let _ = writeln!(out, "{problem}");
            return ExitCode::FAILURE;
        }
    };
    if matches!(args.command, Command::Organize | Command::Resume) {
        listen_for_pause(Arc::clone(&place.pause));
    }
    let mut input = std::io::stdin().lock();
    let code = run(&args, place, &mut input, &mut out).await;
    ExitCode::from(code)
}

/// Turns on `pause` when the owner types P and Enter.
fn listen_for_pause(pause: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let Ok(line) = line else { return };
            if line.trim().eq_ignore_ascii_case("p") {
                pause.store(true, Ordering::SeqCst);
            }
        }
    });
}

#[cfg(windows)]
fn windows_place() -> Result<Place, String> {
    let store: Arc<CredentialStore> = windows_native_keyring_store::Store::new()
        .map_err(|error| format!("Não deu para abrir o Gerenciador de Credenciais: {error}"))?;
    Ok(Place {
        store,
        database: triador_store::database_path().map_err(database_problem)?,
        graph: GraphClient::default(),
        pause: Arc::new(AtomicBool::new(false)),
        progress_out: Arc::new(|| Box::new(std::io::stdout())),
        vertex_token: None,
    })
}

/// The access token, when the variable holds one.
fn vertex_token(value: Option<String>) -> Option<Sensitive<String>> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .map(Sensitive::new)
}

#[cfg(not(windows))]
fn windows_place() -> Result<Place, String> {
    Err("A prova roda no Windows, onde o app guarda o banco e o login.".into())
}

/// Runs one command and answers the exit code.
async fn run(args: &Args, place: Place, input: &mut dyn BufRead, out: &mut dyn Write) -> u8 {
    match try_run(args, place, input, out).await {
        Ok(true) => 0,
        Ok(false) => 1,
        Err(problem) => {
            let _ = writeln!(out, "{problem}");
            1
        }
    }
}

/// `Ok(false)` when the command could not do its part and said why.
async fn try_run(
    args: &Args,
    place: Place,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<bool, String> {
    let path = match &args.config {
        Some(path) => path.clone(),
        None => app_config_path().ok_or("Não achei a pasta de configuração do Windows.")?,
    };
    let config = read_config(&path)?;
    let account = args.account.as_deref().map(str::trim).ok_or(NO_ACCOUNT)?;
    // The AI is checked before anything reaches Microsoft or the database.
    let ai = match args.command {
        Command::Triage => Some(classifier(&config, &path, place.vertex_token.clone())?),
        _ => None,
    };

    if args.command == Command::Login {
        let _ = writeln!(
            out,
            "Entre na conta de teste na janela do navegador que vai abrir."
        );
        let session = sign_in(&config.outlook, place.token_vault()?, open_in_browser)
            .await
            .map_err(explain)?;
        let connector = OutlookConnector::new(place.graph.clone(), Mutex::new(session));
        if !is_test_account(&connector, account).await? {
            place.token_vault()?.forget().map_err(explain)?;
            return Err(WRONG_ACCOUNT_AFTER_LOGIN.into());
        }
        let _ = writeln!(out, "Login feito. A conta conectada é a conta de teste.");
        return Ok(true);
    }

    let session = SavedSession::new(config.outlook.clone(), &place.store);
    let saved = session.is_saved().map_err(explain)?;
    let connector = OutlookConnector::new(place.graph.clone(), session);

    if args.command == Command::Clean {
        // A saved sign-in that still works has to be the test account's.
        // One that no longer works cannot say whose it is, and cleaning
        // only removes what is on this computer.
        if saved {
            match connector.is_signed_in_as(account).await {
                Ok(true) | Err(ConnectorError::SignInNeeded) => {}
                Ok(false) => return Err(WRONG_ACCOUNT.into()),
                Err(error) => {
                    return Err(format!(
                        "Não deu para conferir a conta: {}. Nada foi apagado.",
                        explain_connector(&error)
                    ));
                }
            }
        }
        return steps::clean(
            &place.database,
            &place.key_vault()?,
            &place.token_vault()?,
            input,
            out,
        );
    }

    if !saved {
        return Err(NO_SIGN_IN.into());
    }
    if !is_test_account(&connector, account).await? {
        return Err(WRONG_ACCOUNT.into());
    }
    let provider_id = connector
        .account_id()
        .await
        .map_err(|error| format!("Não deu para ler a conta: {}", explain_connector(&error)))?;
    let mut connection = place.open_database()?;
    let account_id =
        mirror::ensure_account(&connection, "outlook", &provider_id).map_err(database_problem)?;
    let names = config.folder_names();
    let mirror = Mirror {
        connector: &connector,
        connection: &mut connection,
        account: account_id,
        names: &names,
    };
    let now = OffsetDateTime::now_utc();
    match args.command {
        Command::Login | Command::Clean => unreachable!("handled above"),
        Command::Organize | Command::Resume => {
            let watch = || {
                Ok(Watcher::start(
                    place.open_database()?,
                    account_id,
                    Arc::clone(&place.pause),
                    (place.progress_out)(),
                    PROGRESS_EVERY,
                ))
            };
            steps::organize_command(
                mirror,
                &RuntimeClock,
                config.first_organization_days,
                now,
                args.command == Command::Resume,
                &watch,
                out,
            )
            .await
        }
        Command::Sync => steps::sync_command(mirror, &RuntimeClock, now, out).await,
        Command::Triage => {
            let ai = ai.ok_or("a IA não foi preparada")?;
            let triage = Triage::new(ai, RuntimeClock, config.triage_settings());
            let wait: Option<&mut dyn BufRead> = if args.wait { Some(input) } else { None };
            steps::triage_command(mirror, &triage, &RuntimeClock, now, wait, out).await
        }
        Command::Report => steps::report(mirror, &config.triage_settings(), now, out).await,
    }
}

/// The AI of the configuration, with the access token of the environment.
fn classifier(
    config: &ProofConfig,
    path: &Path,
    token: Option<Sensitive<String>>,
) -> Result<GeminiClassifier, String> {
    let ai = config.ai.as_ref().ok_or_else(|| {
        format!(
            "O arquivo {} não tem a parte \"ai\", com o projeto do Google Cloud.\n\
             Acrescente, ao lado de \"outlook\":\n\
             \"ai\": {{ \"project_id\": \"triador-teste\", \"region\": \"us\" }}",
            path.display()
        )
    })?;
    let token = token.ok_or(NO_TOKEN)?;
    GeminiClassifier::new(ai, Credential::AccessToken(token))
        .map_err(|error| format!("Não deu para preparar a IA: {error}"))
}

const NO_TOKEN: &str = "Falta o token de acesso do Google Cloud.\n\
                        1. No Cloud Shell do projeto triador-teste, rode: gcloud auth print-access-token\n\
                        2. No PowerShell, rode: $env:TRIADOR_VERTEX_TOKEN = \"<cole o token aqui>\"\n\
                        3. Rode o triar de novo na mesma janela. O token vale por uma hora.";

async fn is_test_account<T: TokenSource>(
    connector: &OutlookConnector<T>,
    account: &str,
) -> Result<bool, String> {
    connector.is_signed_in_as(account).await.map_err(|error| {
        format!(
            "Não deu para conferir a conta: {}",
            explain_connector(&error)
        )
    })
}

const NO_ACCOUNT: &str = "Falta a conta de teste. Passe --conta <endereço> ou defina a \
                          variável TRIADOR_CONTA_TESTE.";

const NO_SIGN_IN: &str = "Nenhuma conta conectada.\n\
                          Rode primeiro: prova-espelho login --conta <endereço da conta de teste>\n\
                          Depois rode o comando de novo.";

const WRONG_ACCOUNT: &str = "A conta conectada não é a conta de teste informada. Nada foi \
                             feito. Para trocar de conta, rode: prova-espelho login --conta \
                             <endereço>";

const WRONG_ACCOUNT_AFTER_LOGIN: &str = "A conta que entrou não é a conta de teste informada. \
                                         O login foi descartado e nada foi feito.";

/// What to do about a sign-in problem, in the owner's words.
fn explain(error: AuthError) -> String {
    match error {
        AuthError::NotSignedIn => NO_SIGN_IN.into(),
        AuthError::TokenRefused(code)
            if ["invalid_grant", "interaction_required"].contains(&code.as_str()) =>
        {
            "O login guardado não vale mais. Rode: prova-espelho login --conta <endereço>".into()
        }
        AuthError::TimedOut => {
            "O login não foi concluído a tempo. Rode prova-espelho login de novo.".into()
        }
        AuthError::Denied(_) => "O login foi recusado na página da Microsoft.".into(),
        other => format!("O login falhou: {other}"),
    }
}

/// What to do about a database problem, in the owner's words.
fn database_problem(error: StoreError) -> String {
    match error {
        StoreError::KeyMissing => "O banco do Triador existe, mas a chave dele não está no \
                                   Gerenciador de Credenciais, então ninguém consegue ler esse \
                                   banco. Rode prova-espelho limpar e comece de novo."
            .into(),
        other => format!("O banco falhou: {other}"),
    }
}
