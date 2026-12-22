//! The mirror proof on an invented mailbox and a fake Microsoft. The
//! accounts, subjects and senders are invented.

use std::io::Cursor;
use std::sync::Mutex as StdMutex;

use serde_json::json;
use triador_connector_api::{
    Body, ConnectorResult, DeltaCursor, DeltaPage, FolderId, MailConnector, MessageChange,
    MessageDetails, MessageId, MoveOutcome, Sender, SystemFolder,
};
use triador_core::sensitive::Sensitive;
use triador_store::first_organization::{self, OrganizationState};
use triador_store::mirror::AccountId;
use triador_sync::queue::Sleep;
use url::Url;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use triador_ai::fake::FakeClassifier;
use triador_ai::{Category, Classification, EmailKind, TokenUsage};
use triador_sync::triage::Triage;

use crate::proof::steps::{organize_command, report, sync_command, triage_command};

const TEST_ACCOUNT: &str = "pessoa-de-teste@example.test";
const OTHER_ACCOUNT: &str = "outra-pessoa@example.test";

/// Words that are in every invented email and must never reach the output.
const EMAIL_TEXT: [&str; 6] = [
    "Assunto secreto",
    "Remetente Secreto",
    "segredo@exemplo.com.br",
    "Começo secreto",
    "Corpo secreto",
    "https://exemplo.invalid/",
];

fn words(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn command_line_is_read() {
    let args = parse_args(
        &words("relatorio --conta a@example.test --config x.json"),
        None,
    )
    .unwrap();
    assert_eq!(
        args,
        Args {
            command: Command::Report,
            account: Some("a@example.test".into()),
            config: Some(PathBuf::from("x.json")),
            wait: false,
        }
    );
    let from_variable = parse_args(&words("organizar"), Some("b@example.test".into())).unwrap();
    assert_eq!(from_variable.command, Command::Organize);
    assert_eq!(from_variable.account.as_deref(), Some("b@example.test"));
    assert_eq!(from_variable.config, None);
    for word in [
        "login",
        "retomar",
        "sincronizar",
        "triar",
        "relatório",
        "limpar",
    ] {
        assert!(parse_args(&words(word), None).is_ok(), "{word}");
    }
    assert!(parse_args(&words("triar --esperar"), None).unwrap().wait);
    assert!(parse_args(&words("relatorio --esperar"), None).is_err());
    assert!(parse_args(&words("apagar-tudo"), None).is_err());
    assert!(parse_args(&words("--conta a@example.test"), None).is_err());
    assert!(parse_args(&words("relatorio --conta"), None).is_err());
}

#[test]
fn the_app_configuration_is_read_and_a_bad_one_is_not_repeated() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(CONFIG_FILE);

    std::fs::write(&file, r#"{ "outlook": { "client_id": "abc" } }"#).unwrap();
    let config = read_config(&file).unwrap();
    assert_eq!(config.first_organization_days, DEFAULT_DAYS);
    assert_eq!(config.folder_names().look, FolderNames::default().look);

    // The app's whole file, rhythm included, is read too.
    std::fs::write(
        &file,
        r#"{ "outlook": { "client_id": "abc" },
             "folders": { "look": "Olhar", "promotions": "Ofertas", "dangerous": "Cuidado" },
             "first_organization_days": 7,
             "rhythm": { "window_open_seconds": 60, "window_closed_seconds": 300, "first_retry_seconds": 5 } }"#,
    )
    .unwrap();
    let config = read_config(&file).unwrap();
    assert_eq!(config.first_organization_days, 7);
    assert_eq!(config.folder_names().promotions, "Ofertas");

    std::fs::write(
        &file,
        "{ \"outlook\": { \"client\": \"conteudo-do-arquivo\" } }",
    )
    .unwrap();
    let problem = read_config(&file).unwrap_err();
    assert!(problem.contains("linha 1"), "{problem}");
    assert!(!problem.contains("conteudo-do-arquivo"), "{problem}");

    std::fs::write(
        &file,
        r#"{ "outlook": { "client_id": "abc" }, "first_organization_days": 0 }"#,
    )
    .unwrap();
    assert!(read_config(&file).is_err());

    let missing = read_config(&dir.path().join("nenhum.json")).unwrap_err();
    assert!(missing.contains("client_id"), "{missing}");
}

// --- The commands on an invented mailbox -----------------------------------

/// An invented mailbox. Each folder's delta returns its emails a few at a
/// time, then only what arrives after.
struct Mailbox {
    state: StdMutex<State>,
    page_size: usize,
    /// How long each delta page takes, so a pause can land in the middle.
    page_delay: Duration,
}

struct State {
    /// Every email, in arrival order: id, folder, days before now.
    emails: Vec<(String, String, i64)>,
    folders: Vec<String>,
    /// The days each folder's delta was started with.
    since: std::collections::HashMap<String, Option<OffsetDateTime>>,
}

fn now() -> OffsetDateTime {
    OffsetDateTime::from_unix_timestamp(1_797_768_000).unwrap()
}

impl Mailbox {
    fn new(inbox: usize) -> Self {
        let emails = (0..inbox)
            .map(|n| (format!("m{n}"), "inbox".to_owned(), 1))
            .collect();
        Self {
            state: StdMutex::new(State {
                emails,
                folders: vec!["inbox".into(), "deleted".into()],
                since: std::collections::HashMap::new(),
            }),
            page_size: 2,
            page_delay: Duration::ZERO,
        }
    }

    fn deliver(&self, id: &str, folder: &str, days_ago: i64) {
        self.state
            .lock()
            .unwrap()
            .emails
            .push((id.into(), folder.into(), days_ago));
    }

    fn received(days_ago: i64) -> OffsetDateTime {
        now() - Duration::from_secs(u64::try_from(days_ago).unwrap() * 24 * 60 * 60)
    }
}

impl MailConnector for Mailbox {
    async fn read_changes(
        &self,
        folder: &FolderId,
        cursor: Option<&DeltaCursor>,
        since: Option<OffsetDateTime>,
    ) -> ConnectorResult<DeltaPage> {
        tokio::time::sleep(self.page_delay).await;
        let mut state = self.state.lock().unwrap();
        // The days asked at the start hold for the whole delta, as in Graph.
        if cursor.is_none() {
            state.since.insert(folder.as_str().to_owned(), since);
        }
        let since = state.since.get(folder.as_str()).copied().flatten();
        let in_folder = |from: usize| -> Vec<MessageChange> {
            state.emails[from..]
                .iter()
                .filter(|(_, at, days)| {
                    at == folder.as_str()
                        && since.is_none_or(|since| Self::received(*days) >= since)
                })
                .map(|(id, at, _)| MessageChange::Present {
                    id: MessageId::new(id),
                    folder: FolderId::new(at),
                })
                .collect()
        };
        // "start:<n>" goes on reading the first snapshot from its n-th
        // change; "after:<n>" reads what arrived after the n-th email.
        let (all, skip) = match cursor.map(DeltaCursor::as_str) {
            None => (in_folder(0), 0),
            Some(text) if text.starts_with("start:") => {
                let skip = text["start:".len()..].parse().unwrap();
                (in_folder(0), skip)
            }
            Some(text) => {
                let from: usize = text["after:".len()..].parse().unwrap();
                (in_folder(from), 0)
            }
        };
        let rest: Vec<_> = all.into_iter().skip(skip).collect();
        let has_more = rest.len() > self.page_size;
        let changes: Vec<_> = rest.into_iter().take(self.page_size).collect();
        let cursor = if has_more {
            format!("start:{}", skip + changes.len())
        } else {
            format!("after:{}", state.emails.len())
        };
        Ok(DeltaPage {
            changes,
            cursor: DeltaCursor::new(cursor),
            has_more,
        })
    }

    async fn read_details(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<MessageDetails>>> {
        let state = self.state.lock().unwrap();
        Ok(messages
            .iter()
            .map(|id| {
                let (_, folder, days) = state
                    .emails
                    .iter()
                    .find(|(known, _, _)| known == id.as_str())
                    .ok_or(ConnectorError::NotFound)?;
                Ok(invented(id, folder, Self::received(*days)))
            })
            .collect())
    }

    async fn system_folder(&self, folder: SystemFolder) -> ConnectorResult<FolderId> {
        Ok(FolderId::new(match folder {
            SystemFolder::Inbox => "inbox",
            SystemFolder::DeletedItems => "deleted",
        }))
    }

    async fn count_since(&self, folder: &FolderId, since: OffsetDateTime) -> ConnectorResult<u64> {
        let state = self.state.lock().unwrap();
        Ok(state
            .emails
            .iter()
            .filter(|(_, at, days)| at == folder.as_str() && Self::received(*days) >= since)
            .count() as u64)
    }

    async fn ensure_folder(&self, name: &str) -> ConnectorResult<FolderId> {
        let mut state = self.state.lock().unwrap();
        if !state.folders.iter().any(|known| known == name) {
            state.folders.push(name.into());
        }
        Ok(FolderId::new(name))
    }

    async fn folder_parent(&self, _folder: &FolderId) -> ConnectorResult<FolderId> {
        Ok(FolderId::new("root"))
    }

    async fn move_message(
        &self,
        message: &MessageId,
        folder: &FolderId,
    ) -> ConnectorResult<MoveOutcome> {
        let mut state = self.state.lock().unwrap();
        let email = state
            .emails
            .iter_mut()
            .find(|(id, _, _)| id == message.as_str())
            .ok_or(ConnectorError::NotFound)?;
        email.1 = folder.as_str().to_owned();
        Ok(MoveOutcome::Moved)
    }

    async fn move_messages(
        &self,
        moves: &[(MessageId, FolderId)],
    ) -> ConnectorResult<Vec<ConnectorResult<MoveOutcome>>> {
        let mut results = Vec::with_capacity(moves.len());
        for (message, folder) in moves {
            results.push(self.move_message(message, folder).await);
        }
        Ok(results)
    }

    async fn locate_messages(
        &self,
        messages: &[MessageId],
    ) -> ConnectorResult<Vec<ConnectorResult<FolderId>>> {
        let state = self.state.lock().unwrap();
        Ok(messages
            .iter()
            .map(|message| {
                state
                    .emails
                    .iter()
                    .find(|(id, _, _)| id == message.as_str())
                    .map(|(_, folder, _)| FolderId::new(folder))
                    .ok_or(ConnectorError::NotFound)
            })
            .collect())
    }
}

fn invented(id: &MessageId, folder: &str, received_at: OffsetDateTime) -> MessageDetails {
    MessageDetails {
        id: id.clone(),
        folder: FolderId::new(folder),
        subject: Sensitive::new(format!("Assunto secreto {}", id.as_str())),
        from: Sensitive::new(Some(Sender {
            name: "Remetente Secreto".into(),
            address: "segredo@exemplo.com.br".into(),
        })),
        received_at,
        preview: Sensitive::new("Começo secreto".into()),
        has_attachments: false,
        body: Sensitive::new(Body {
            is_html: false,
            content: "Corpo secreto".into(),
        }),
        web_link: Sensitive::new("https://exemplo.invalid/".into()),
        size: Some(1200),
        list_unsubscribe: Sensitive::new(None),
        precedence: Sensitive::new(None),
        authentication_results: Sensitive::new(vec!["spf=pass".into()]),
    }
}

struct NoWait;

impl Sleep for NoWait {
    async fn sleep(&self, _duration: Duration) {}
}

/// The app's database, open, with the credential store that keeps its key.
struct Database {
    dir: tempfile::TempDir,
    store: Arc<CredentialStore>,
    connection: Connection,
    account: AccountId,
}

impl Database {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store: Arc<CredentialStore> = keyring_core::mock::Store::new().unwrap();
        let connection = open_with_vault(
            &dir.path().join("triador.db"),
            &KeyVault::new(&store).unwrap(),
        )
        .unwrap();
        let account = mirror::ensure_account(&connection, "outlook", "id-inventado").unwrap();
        Self {
            dir,
            store,
            connection,
            account,
        }
    }

    fn path(&self) -> PathBuf {
        self.dir.path().join("triador.db")
    }

    fn second_connection(&self) -> Connection {
        let connection =
            open_with_vault(&self.path(), &KeyVault::new(&self.store).unwrap()).unwrap();
        connection.busy_timeout(BUSY_WAIT).unwrap();
        connection
    }

    fn state(&self) -> Option<(OrganizationState, u64, u64)> {
        first_organization::progress(&self.connection, self.account)
            .unwrap()
            .map(|progress| (progress.state, progress.done, progress.total))
    }
}

/// Output written from another thread, read back by the test.
#[derive(Clone, Default)]
struct Shared(Arc<StdMutex<Vec<u8>>>);

impl Write for Shared {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Shared {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

fn assert_no_email_text(text: &str) {
    for words in EMAIL_TEXT {
        assert!(!text.contains(words), "{words} in:\n{text}");
    }
}

async fn organize_in(
    mailbox: &Mailbox,
    database: &mut Database,
    resume: bool,
    pause: &Arc<AtomicBool>,
    progress: &Shared,
) -> (bool, String) {
    let names = FolderNames::default();
    let second = StdMutex::new(Some(database.second_connection()));
    let account = database.account;
    let watch = || {
        Ok(Watcher::start(
            second.lock().unwrap().take().unwrap(),
            account,
            Arc::clone(pause),
            Box::new(progress.clone()),
            Duration::from_millis(5),
        ))
    };
    let mut out = Vec::new();
    let mirror = Mirror {
        connector: mailbox,
        connection: &mut database.connection,
        account,
        names: &names,
    };
    let done = organize_command(mirror, &NoWait, 30, now(), resume, &watch, &mut out)
        .await
        .unwrap();
    (done, String::from_utf8(out).unwrap())
}

async fn run_report(mailbox: &Mailbox, database: &mut Database) -> String {
    let names = FolderNames::default();
    let mut out = Vec::new();
    let mirror = Mirror {
        connector: mailbox,
        connection: &mut database.connection,
        account: database.account,
        names: &names,
    };
    report(mirror, &TriageSettings::default(), now(), &mut out)
        .await
        .unwrap();
    String::from_utf8(out).unwrap()
}

async fn run_sync(mailbox: &Mailbox, database: &mut Database) -> (bool, String) {
    let names = FolderNames::default();
    let mut out = Vec::new();
    let mirror = Mirror {
        connector: mailbox,
        connection: &mut database.connection,
        account: database.account,
        names: &names,
    };
    let done = sync_command(mirror, &NoWait, now(), &mut out)
        .await
        .unwrap();
    (done, String::from_utf8(out).unwrap())
}

#[tokio::test]
async fn the_report_compares_each_folder_and_never_shows_email_text() {
    let mailbox = Mailbox::new(5);
    // Older than the 30 days: Outlook, the delta and the database all leave
    // it out.
    mailbox.deliver("antigo", "inbox", 40);
    let mut database = Database::new();
    let progress = Shared::default();
    let pause = Arc::new(AtomicBool::new(false));

    let (_, organized) = organize_in(&mailbox, &mut database, false, &pause, &progress).await;
    mailbox.deliver("depois", "inbox", 0);
    mailbox.deliver("lixo", "deleted", 2);
    let (_, synced) = run_sync(&mailbox, &mut database).await;
    let text = run_report(&mailbox, &mut database).await;

    assert!(
        text.contains("- Caixa de Entrada: banco 6, Outlook 6, primeira delta 6 nova(s); confere"),
        "{text}"
    );
    assert!(
        text.contains("- Itens Excluídos: banco 1, Outlook 1, primeira delta 1 nova(s); confere"),
        "{text}"
    );
    assert!(
        text.contains("- Vale uma olhada: banco 0, Outlook 0"),
        "{text}"
    );
    assert!(
        text.contains("- fila: 0 movimento(s) pendente(s)"),
        "{text}"
    );
    assert!(text.contains("terminada, 5 de 5"), "{text}");
    for output in [&organized, &synced, &text, &progress.text()] {
        assert_no_email_text(output);
    }
}

#[tokio::test]
async fn the_report_shows_a_folder_that_does_not_match() {
    let mailbox = Mailbox::new(2);
    let mut database = Database::new();
    let pause = Arc::new(AtomicBool::new(false));
    organize_in(&mailbox, &mut database, false, &pause, &Shared::default()).await;
    // Arrives after the last round: the database does not have it yet.
    mailbox.deliver("novo", "inbox", 0);

    let text = run_report(&mailbox, &mut database).await;

    assert!(
        text.contains("banco 2, Outlook 3, primeira delta 3 nova(s); não confere"),
        "{text}"
    );
}

#[tokio::test]
async fn the_report_before_the_first_organization_says_what_to_do() {
    let mailbox = Mailbox::new(2);
    let mut database = Database::new();

    let text = run_report(&mailbox, &mut database).await;

    assert!(text.contains("prova-espelho organizar"), "{text}");
    assert!(!text.contains("banco"), "{text}");
}

#[tokio::test]
async fn p_pauses_the_first_organization_and_resume_finishes_it() {
    let mut mailbox = Mailbox::new(8);
    mailbox.page_delay = Duration::from_millis(100);
    let mut database = Database::new();
    let progress = Shared::default();
    let pause = Arc::new(AtomicBool::new(true));

    let (_, first) = organize_in(&mailbox, &mut database, false, &pause, &progress).await;

    let (state, done, total) = database.state().unwrap();
    assert_eq!(state, OrganizationState::Paused, "{first}");
    assert!(done < total, "{done} de {total}");
    assert!(first.contains("prova-espelho retomar"), "{first}");
    assert!(
        progress.text().contains("Pausa pedida"),
        "{}",
        progress.text()
    );

    // Organizing again does not go on by itself: it says to resume.
    let (_, again) = organize_in(&mailbox, &mut database, false, &pause, &progress).await;
    assert!(again.contains("está pausada"), "{again}");
    assert_eq!(database.state().unwrap().1, done);

    let (_, resumed) = organize_in(&mailbox, &mut database, true, &pause, &progress).await;
    assert_eq!(
        database.state(),
        Some((OrganizationState::Finished, 8, 8)),
        "{resumed}"
    );
    assert!(resumed.contains("terminada, 8 de 8"), "{resumed}");
}

#[tokio::test]
async fn resume_and_sync_wait_for_the_first_organization() {
    let mailbox = Mailbox::new(2);
    let mut database = Database::new();
    let pause = Arc::new(AtomicBool::new(false));

    let (done, resumed) =
        organize_in(&mailbox, &mut database, true, &pause, &Shared::default()).await;
    assert!(!done);
    assert!(resumed.contains("ainda não começou"), "{resumed}");

    let (done, synced) = run_sync(&mailbox, &mut database).await;
    assert!(!done);
    assert!(synced.contains("prova-espelho organizar"), "{synced}");
    assert_eq!(database.state(), None);
}

#[tokio::test]
async fn a_sync_round_reads_what_arrived_after_the_organization() {
    let mailbox = Mailbox::new(3);
    let mut database = Database::new();
    let pause = Arc::new(AtomicBool::new(false));
    organize_in(&mailbox, &mut database, false, &pause, &Shared::default()).await;
    mailbox.deliver("novo-1", "inbox", 0);
    mailbox.deliver("novo-2", "inbox", 0);

    let (done, text) = run_sync(&mailbox, &mut database).await;

    assert!(done);
    assert!(
        text.contains("- Caixa de Entrada: 1 página(s), 2 novo(s)"),
        "{text}"
    );
    assert_no_email_text(&text);
}

#[test]
fn cleaning_asks_first_and_then_removes_the_database_the_key_and_the_sign_in() {
    let database = Database::new();
    let path = database.path();
    let Database {
        dir: _dir,
        store,
        connection,
        ..
    } = database;
    drop(connection);
    let tokens = RefreshTokenVault::new(&store).unwrap();
    keyring_core::Entry::new_in_store(&store, APP_FOLDER, "outlook-refresh-token")
        .unwrap()
        .set_password("refresh-saved")
        .unwrap();
    assert!(tokens.is_saved().unwrap());

    let mut out = Vec::new();
    let kept = steps::clean(
        &path,
        &KeyVault::new(&store).unwrap(),
        &tokens,
        &mut Cursor::new("não\n"),
        &mut out,
    )
    .unwrap();
    assert!(!kept);
    assert!(path.exists());
    assert!(tokens.is_saved().unwrap());

    let cleaned = steps::clean(
        &path,
        &KeyVault::new(&store).unwrap(),
        &tokens,
        &mut Cursor::new("sim\n"),
        &mut out,
    )
    .unwrap();
    assert!(cleaned);
    assert!(!path.exists());
    assert!(!tokens.is_saved().unwrap());
    let key = keyring_core::Entry::new_in_store(&store, APP_FOLDER, "database-key")
        .unwrap()
        .get_secret();
    assert!(matches!(key, Err(keyring_core::Error::NoEntry)));
    let text = String::from_utf8(out).unwrap();
    assert!(text.contains("Nada foi apagado"), "{text}");
    assert!(text.contains("Apagados"), "{text}");
}

// --- The whole command against a fake Microsoft ------------------------------

struct Fake {
    server: MockServer,
    store: Arc<CredentialStore>,
    dir: tempfile::TempDir,
    token: Option<Sensitive<String>>,
}

impl Fake {
    async fn start() -> Self {
        let fake = Self {
            server: MockServer::start().await,
            store: keyring_core::mock::Store::new().unwrap(),
            dir: tempfile::tempdir().unwrap(),
            token: None,
        };
        fake.write_config("");
        fake
    }

    /// The configuration file, with `more` after the Outlook part.
    fn write_config(&self, more: &str) {
        std::fs::write(
            self.dir.path().join(CONFIG_FILE),
            format!(
                r#"{{ "outlook": {{ "client_id": "test-client", "authority": "{}/consumers/" }}{more} }}"#,
                self.server.uri()
            ),
        )
        .unwrap();
    }

    /// The AI's part of the configuration, as the app has it.
    fn with_ai(self) -> Self {
        self.write_config(r#", "ai": { "project_id": "projeto-inventado", "region": "us" }"#);
        self
    }

    fn with_token(mut self) -> Self {
        self.token = Some(Sensitive::new("token-inventado".to_owned()));
        self
    }

    /// Saves a refresh token where the vault keeps it, as a past login did.
    fn signed_in(self) -> Self {
        keyring_core::Entry::new_in_store(&self.store, APP_FOLDER, "outlook-refresh-token")
            .unwrap()
            .set_password("refresh-saved")
            .unwrap();
        self
    }

    async fn account(&self, address: &str) {
        Mock::given(method("POST"))
            .and(path("/consumers/oauth2/v2.0/token"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "token_type": "Bearer",
                "access_token": "access-one",
                "expires_in": 3600,
            })))
            .mount(&self.server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1.0/me"))
            .respond_with(ResponseTemplate::new(200).set_body_json(
                json!({ "userPrincipalName": address, "mail": address, "id": "id-inventado" }),
            ))
            .mount(&self.server)
            .await;
    }

    fn database(&self) -> PathBuf {
        self.dir.path().join("dados").join("triador.db")
    }

    async fn run(&self, line: &str, input: &str) -> (u8, String) {
        let mut args = parse_args(&words(line), None).unwrap();
        args.config = Some(self.dir.path().join(CONFIG_FILE));
        let place = Place {
            store: Arc::clone(&self.store),
            database: self.database(),
            graph: GraphClient::with_base(
                Url::parse(&format!("{}/v1.0/", self.server.uri())).unwrap(),
            ),
            pause: Arc::new(AtomicBool::new(false)),
            progress_out: Arc::new(|| Box::new(std::io::sink())),
            vertex_token: self.token.clone(),
        };
        let mut out = Vec::new();
        let code = run(&args, place, &mut Cursor::new(input.to_owned()), &mut out).await;
        let text = String::from_utf8(out).unwrap();
        assert!(
            !text.contains(TEST_ACCOUNT) && !text.contains(OTHER_ACCOUNT),
            "{text}"
        );
        (code, text)
    }
}

#[tokio::test]
async fn report_without_login_says_what_to_do() {
    let fake = Fake::start().await;

    let (code, text) = fake
        .run(&format!("relatorio --conta {TEST_ACCOUNT}"), "")
        .await;

    assert_eq!(code, 1);
    assert!(text.contains("Nenhuma conta conectada"), "{text}");
    assert!(text.contains("prova-espelho login --conta"), "{text}");
    assert!(fake.server.received_requests().await.unwrap().is_empty());
    assert!(!fake.database().exists());
}

#[tokio::test]
async fn another_account_is_refused_before_the_database_opens() {
    let fake = Fake::start().await.signed_in();
    fake.account(OTHER_ACCOUNT).await;

    for command in ["organizar", "sincronizar", "relatorio", "limpar"] {
        let (code, text) = fake
            .run(&format!("{command} --conta {TEST_ACCOUNT}"), "sim\n")
            .await;
        assert_eq!(code, 1, "{command}");
        assert!(text.contains("não é a conta de teste"), "{command}: {text}");
    }
    assert!(!fake.database().exists());
}

#[tokio::test]
async fn a_missing_account_is_asked_for() {
    let fake = Fake::start().await;

    let (code, text) = fake.run("relatorio", "").await;

    assert_eq!(code, 1);
    assert!(text.contains("Falta a conta de teste"), "{text}");
}

#[tokio::test]
async fn the_test_account_reaches_the_database() {
    let fake = Fake::start().await.signed_in();
    fake.account(TEST_ACCOUNT).await;

    let (code, text) = fake
        .run(&format!("relatorio --conta {TEST_ACCOUNT}"), "")
        .await;

    // No first organization yet: the report says to run it, and the
    // database now exists, with its key in the credential store.
    assert_eq!(code, 1, "{text}");
    assert!(text.contains("é a conta de teste"), "{text}");
    assert!(text.contains("prova-espelho organizar"), "{text}");
    assert!(fake.database().exists());
}

// --- The triage ---------------------------------------------------------------

/// A reason the fake AI gives: it must never reach the output.
const AI_REASON: &str = "Motivo secreto da IA";

/// A fake AI that sends every email to Promoções e avisos.
fn promotions_ai() -> FakeClassifier {
    FakeClassifier::always(Classification {
        category: Category::PromocoesEAvisos,
        confidence: 0.95,
        reason: AI_REASON.into(),
        kind: EmailKind::Promocao,
        fallback: None,
        usage: TokenUsage {
            input: 1000,
            output: 50,
            thinking: 0,
        },
    })
}

async fn run_triage(
    mailbox: &Mailbox,
    database: &mut Database,
    wait: Option<&mut dyn BufRead>,
) -> (bool, String) {
    let names = FolderNames::default();
    let mut out = Vec::new();
    let mirror = Mirror {
        connector: mailbox,
        connection: &mut database.connection,
        account: database.account,
        names: &names,
    };
    let triage = Triage::new(promotions_ai(), NoWait, TriageSettings::default());
    let done = triage_command(mirror, &triage, &NoWait, now(), wait, &mut out)
        .await
        .unwrap();
    (done, String::from_utf8(out).unwrap())
}

fn in_mailbox_folder(mailbox: &Mailbox, folder: &str) -> usize {
    let state = mailbox.state.lock().unwrap();
    state
        .emails
        .iter()
        .filter(|(_, at, _)| at == folder)
        .count()
}

#[tokio::test]
async fn triar_sorts_what_waits_and_moves_it_in_outlook() {
    let mailbox = Mailbox::new(4);
    let mut database = Database::new();
    let pause = Arc::new(AtomicBool::new(false));
    organize_in(&mailbox, &mut database, false, &pause, &Shared::default()).await;
    // Arrives after the organization: the read of triar sorts it.
    mailbox.deliver("novo", "inbox", 0);

    let (done, text) = run_triage(&mailbox, &mut database, None).await;

    assert!(done, "{text}");
    let promotions = FolderNames::default().promotions;
    assert_eq!(in_mailbox_folder(&mailbox, &promotions), 5, "{text}");
    assert_eq!(in_mailbox_folder(&mailbox, "inbox"), 0, "{text}");
    assert!(text.contains("5 pela IA"), "{text}");
    assert!(text.contains("5 movimento(s) feito(s)"), "{text}");
    assert!(text.contains("0 na Caixa de Entrada"), "{text}");
    assert!(text.contains("teto de US$ 2.0000"), "{text}");
    assert_no_email_text(&text);
    assert!(!text.contains(AI_REASON), "{text}");
}

#[tokio::test]
async fn the_report_shows_the_triage_and_never_an_email_or_a_reason() {
    let mailbox = Mailbox::new(3);
    let mut database = Database::new();
    let pause = Arc::new(AtomicBool::new(false));
    organize_in(&mailbox, &mut database, false, &pause, &Shared::default()).await;
    run_triage(&mailbox, &mut database, None).await;

    let text = run_report(&mailbox, &mut database).await;

    assert!(
        text.contains("Triagem: 3 e-mail(s) classificado(s)"),
        "{text}"
    );
    assert!(
        text.contains(&format!(
            "- {}: 3 (IA 3)",
            FolderNames::default().promotions
        )),
        "{text}"
    );
    assert!(text.contains("- por camada: IA 3"), "{text}");
    assert!(
        text.contains("chegaram à IA: 3 (100%), 0 resposta(s) sem uso"),
        "{text}"
    );
    assert!(text.contains("3000 de entrada, 150 de saída"), "{text}");
    assert!(
        text.contains("esperando a triagem: 0 na Caixa de Entrada"),
        "{text}"
    );
    assert_no_email_text(&text);
    assert!(!text.contains(AI_REASON), "{text}");
}

#[tokio::test]
async fn triar_waits_for_enter_before_the_moves() {
    let mailbox = Mailbox::new(2);
    let mut database = Database::new();
    let pause = Arc::new(AtomicBool::new(false));
    organize_in(&mailbox, &mut database, false, &pause, &Shared::default()).await;

    /// Says how many emails had left the inbox when Enter was read.
    struct Enter<'a> {
        mailbox: &'a Mailbox,
        moved_before: Option<usize>,
    }
    impl std::io::Read for Enter<'_> {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            unreachable!("read through read_line")
        }
    }
    impl BufRead for Enter<'_> {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            self.moved_before = Some(2 - in_mailbox_folder(self.mailbox, "inbox"));
            Ok(b"\n")
        }
        fn consume(&mut self, _amount: usize) {}
        fn read_line(&mut self, line: &mut String) -> std::io::Result<usize> {
            self.fill_buf()?;
            line.push('\n');
            Ok(1)
        }
    }
    let mut enter = Enter {
        mailbox: &mailbox,
        moved_before: None,
    };

    let (done, text) = run_triage(&mailbox, &mut database, Some(&mut enter)).await;

    assert!(done, "{text}");
    assert_eq!(enter.moved_before, Some(0), "nothing moves before Enter");
    assert_eq!(in_mailbox_folder(&mailbox, "inbox"), 0, "{text}");
    assert!(
        text.contains("2 e-mail(s) vão sair da Caixa de Entrada"),
        "{text}"
    );
    assert!(
        text.contains(&format!("-> {}", FolderNames::default().promotions)),
        "{text}"
    );
    assert!(text.contains("mova à mão um desses e-mails"), "{text}");
    assert_no_email_text(&text);
}

#[tokio::test]
async fn triar_before_the_first_organization_says_what_to_do() {
    let mailbox = Mailbox::new(2);
    let mut database = Database::new();

    let (done, text) = run_triage(&mailbox, &mut database, None).await;

    assert!(!done);
    assert!(text.contains("prova-espelho organizar"), "{text}");
}

#[tokio::test]
async fn triar_without_a_token_says_how_to_get_one_and_touches_nothing() {
    let fake = Fake::start().await.with_ai().signed_in();

    let (code, text) = fake.run(&format!("triar --conta {TEST_ACCOUNT}"), "").await;

    assert_eq!(code, 1);
    assert!(text.contains("gcloud auth print-access-token"), "{text}");
    assert!(text.contains("TRIADOR_VERTEX_TOKEN"), "{text}");
    assert!(fake.server.received_requests().await.unwrap().is_empty());
    assert!(!fake.database().exists());
}

#[tokio::test]
async fn triar_without_the_ai_settings_says_what_to_add() {
    let fake = Fake::start().await.with_token().signed_in();

    let (code, text) = fake.run(&format!("triar --conta {TEST_ACCOUNT}"), "").await;

    assert_eq!(code, 1);
    assert!(text.contains(r#""project_id""#), "{text}");
    assert!(fake.server.received_requests().await.unwrap().is_empty());
    assert!(!fake.database().exists());
}

#[tokio::test]
async fn triar_refuses_another_account() {
    let fake = Fake::start().await.with_ai().with_token().signed_in();
    fake.account(OTHER_ACCOUNT).await;

    let (code, text) = fake.run(&format!("triar --conta {TEST_ACCOUNT}"), "").await;

    assert_eq!(code, 1);
    assert!(text.contains("não é a conta de teste"), "{text}");
    assert!(!fake.database().exists());
}

#[test]
fn the_token_comes_trimmed_and_an_empty_one_is_none() {
    assert_eq!(
        vertex_token(Some("  abc \n".into())).map(|token| token.expose().clone()),
        Some("abc".to_owned())
    );
    assert!(vertex_token(Some("   ".into())).is_none());
    assert!(vertex_token(None).is_none());
}

#[test]
fn the_triage_settings_are_read_as_the_app_reads_them() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(CONFIG_FILE);
    std::fs::write(
        &file,
        r#"{ "outlook": { "client_id": "abc" },
             "ai": { "project_id": "projeto-inventado", "region": "us", "model": "gemini-2.5-flash-lite" },
             "triage": { "ai_calls_at_once": 2, "monthly_cap_usd": 1.5, "code_hours": 8 } }"#,
    )
    .unwrap();
    let settings = read_config(&file).unwrap().triage_settings();
    assert_eq!(settings.concurrency, 2);
    assert_eq!(settings.monthly_cap_usd, 1.5);
    assert_eq!(settings.code_life, Duration::from_secs(8 * 3600));
    assert_eq!(
        settings.price,
        triador_ai::price::Price::of(triador_ai::config::Model::Flash25Lite)
    );

    for bad in [
        r#""triage": { "monthly_cap_usd": -1 }"#,
        r#""triage": { "ai_calls_at_once": 0 }"#,
        r#""triage": { "price": { "input": -0.1, "output": 1 } }"#,
        r#""ai": { "project_id": "Projeto Inventado" }"#,
    ] {
        std::fs::write(
            &file,
            format!(r#"{{ "outlook": {{ "client_id": "abc" }}, {bad} }}"#),
        )
        .unwrap();
        assert!(read_config(&file).is_err(), "{bad}");
    }
}
