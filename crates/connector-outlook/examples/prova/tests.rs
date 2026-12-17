//! The proof tool against a fake Microsoft. The accounts are invented.

use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use keyring_core::CredentialStore;
use serde_json::{Value, json};
use triador_connector_outlook::graph::RetryPolicy;
use url::Url;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::steps::gone_after;

const TEST_ACCOUNT: &str = "pessoa-de-teste@example.test";
const OTHER_ACCOUNT: &str = "outra-pessoa@example.test";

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
            config: "x.json".into(),
        }
    );
    let from_variable = parse_args(&words("delta"), Some("b@example.test".into())).unwrap();
    assert_eq!(from_variable.account.as_deref(), Some("b@example.test"));
    assert_eq!(from_variable.config, DEFAULT_CONFIG);
    assert!(parse_args(&words("apagar-tudo"), None).is_err());
    assert!(parse_args(&words("--conta a@example.test"), None).is_err());
    assert!(parse_args(&words("delta --conta"), None).is_err());
}

struct Fake {
    server: MockServer,
    store: Arc<CredentialStore>,
}

impl Fake {
    async fn start() -> Self {
        Self {
            server: MockServer::start().await,
            store: keyring_core::mock::Store::new().unwrap(),
        }
    }

    /// Saves a refresh token where the vault keeps it, as a past login did.
    fn signed_in(self) -> Self {
        keyring_core::Entry::new_in_store(
            &self.store,
            "io.github.lubjr.triador",
            "outlook-refresh-token",
        )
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
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "userPrincipalName": address, "mail": address })),
            )
            .mount(&self.server)
            .await;
    }

    async fn run(&self, line: &str) -> (u8, String) {
        let args = parse_args(&words(line), None).unwrap();
        let config = AuthConfig {
            client_id: "test-client".into(),
            authority: Url::parse(&format!("{}/consumers/", self.server.uri())).unwrap(),
        };
        let graph =
            GraphClient::with_base(Url::parse(&format!("{}/v1.0/", self.server.uri())).unwrap())
                .with_retry(RetryPolicy {
                    max_attempts: 2,
                    first_delay: Duration::from_millis(10),
                    max_delay: Duration::from_secs(1),
                });
        let store = Arc::clone(&self.store);
        let vault = move || RefreshTokenVault::new(&store);
        let mut out = Vec::new();
        let code = run(&args, &config, graph, &vault, &mut out).await;
        let text = String::from_utf8(out).unwrap();
        assert!(
            !text.contains(TEST_ACCOUNT) && !text.contains(OTHER_ACCOUNT),
            "{text}"
        );
        (code, text)
    }

    async fn graph_calls(&self) -> Vec<String> {
        self.server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .map(|request| request.url.path().to_owned())
            .filter(|path| path.starts_with("/v1.0/") && path != "/v1.0/me")
            .collect()
    }
}

#[tokio::test]
async fn report_without_login_says_what_to_do() {
    let fake = Fake::start().await;

    let (code, text) = fake.run(&format!("relatorio --conta {TEST_ACCOUNT}")).await;

    assert_eq!(code, 1);
    assert!(text.contains("Nenhuma conta conectada"), "{text}");
    assert!(text.contains("prova login --conta"), "{text}");
    assert!(fake.server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn another_account_is_refused_before_any_step() {
    let fake = Fake::start().await.signed_in();
    fake.account(OTHER_ACCOUNT).await;

    let (code, text) = fake.run(&format!("relatorio --conta {TEST_ACCOUNT}")).await;

    assert_eq!(code, 1);
    assert!(text.contains("não é a conta de teste"), "{text}");
    assert!(fake.graph_calls().await.is_empty());
}

#[tokio::test]
async fn missing_account_is_explained() {
    let fake = Fake::start().await.signed_in();
    fake.account(TEST_ACCOUNT).await;

    let (code, text) = fake.run("whoami").await;

    assert_eq!(code, 1);
    assert!(text.contains("Falta a conta de teste"), "{text}");
    assert!(fake.graph_calls().await.is_empty());
}

/// One draft whose folder changes when it is moved, and goes away when it
/// is deleted for good.
#[derive(Default)]
struct FakeDraft {
    folder: StdMutex<Option<String>>,
}

impl Respond for &'static FakeDraft {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut folder = self.folder.lock().unwrap();
        let url = request.url.path();
        let answer = |status: u16, body: Value| ResponseTemplate::new(status).set_body_json(body);
        match (request.method.as_str(), url) {
            ("POST", "/v1.0/me/messages") => {
                *folder = Some("drafts-id".into());
                answer(201, json!({ "id": "draft-1", "isDraft": true }))
            }
            ("POST", "/v1.0/me/messages/draft-1/move") => {
                let body: Value = serde_json::from_slice(&request.body).unwrap();
                *folder = Some(body["destinationId"].as_str().unwrap().into());
                answer(201, json!({ "id": "draft-1" }))
            }
            ("POST", "/v1.0/me/messages/draft-1/permanentDelete") => {
                *folder = None;
                ResponseTemplate::new(204)
            }
            ("GET", "/v1.0/me/messages/draft-1") => match folder.as_ref() {
                Some(folder) => answer(200, json!({ "id": "draft-1", "parentFolderId": folder })),
                None => answer(404, json!({ "error": { "code": "ErrorItemNotFound" } })),
            },
            ("GET", "/v1.0/me/mailFolders/drafts/messages") => match folder.as_deref() {
                Some("drafts-id") => answer(200, json!({ "value": [{ "id": "draft-1" }] })),
                _ => answer(200, json!({ "value": [] })),
            },
            other => panic!("unexpected call {other:?}"),
        }
    }
}

#[tokio::test]
async fn report_on_the_test_account_runs_every_step() {
    let fake = Fake::start().await.signed_in();
    fake.account(TEST_ACCOUNT).await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders/inbox/messages/delta"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [
                { "id": "m-1", "parentFolderId": "inbox-id" },
                { "id": "m-2", "@removed": { "reason": "deleted" } },
            ],
            "@odata.deltaLink": format!(
                "{}/v1.0/me/mailFolders/inbox/messages/delta?$deltatoken=next",
                fake.server.uri()
            ),
        })))
        .expect(1)
        .mount(&fake.server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders"))
        .and(query_param("$filter", "displayName eq 'Triador teste'"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [{ "id": "test-folder-id", "displayName": "Triador teste" }],
        })))
        .mount(&fake.server)
        .await;
    let draft: &'static FakeDraft = Box::leak(Box::default());
    Mock::given(path_regex("^/v1.0/me/messages"))
        .respond_with(draft)
        .mount(&fake.server)
        .await;

    let (code, text) = fake.run(&format!("relatorio --conta {TEST_ACCOUNT}")).await;

    assert_eq!(code, 0, "{text}");
    for step in ["delta", "pasta", "mover", "apagar-rascunho"] {
        assert!(text.contains(&format!("- {step}: ok")), "{text}");
    }
    assert!(
        text.contains("1 e-mail(s) presentes, 1 removido(s)"),
        "{text}"
    );
    assert!(text.contains("apagado de vez e sumiu na hora"), "{text}");
    let calls = fake.graph_calls().await;
    let moves = calls.iter().filter(|path| path.ends_with("/move")).count();
    let deletes = calls
        .iter()
        .filter(|path| path.ends_with("/permanentDelete"))
        .count();
    assert_eq!((moves, deletes), (1, 1), "{calls:?}");
}

#[tokio::test]
async fn failed_step_is_reported_as_an_error() {
    let fake = Fake::start().await.signed_in();
    fake.account(TEST_ACCOUNT).await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders/inbox/messages/delta"))
        .respond_with(ResponseTemplate::new(400).set_body_json(json!({
            "error": { "code": "ErrorInvalidRequest", "message": "invented" },
        })))
        .mount(&fake.server)
        .await;

    let (code, text) = fake.run(&format!("delta --conta {TEST_ACCOUNT}")).await;

    assert_eq!(code, 1);
    assert!(text.contains("- delta: erro"), "{text}");
}

#[tokio::test]
async fn a_failed_delete_says_the_draft_was_left() {
    let fake = Fake::start().await.signed_in();
    fake.account(TEST_ACCOUNT).await;
    Mock::given(method("POST"))
        .and(path("/v1.0/me/messages/draft-1/permanentDelete"))
        .respond_with(ResponseTemplate::new(411).set_body_raw("<html>invented</html>", "text/html"))
        .with_priority(1)
        .mount(&fake.server)
        .await;
    let draft: &'static FakeDraft = Box::leak(Box::default());
    Mock::given(path_regex("^/v1.0/me/messages"))
        .respond_with(draft)
        .mount(&fake.server)
        .await;

    let (code, text) = fake
        .run(&format!("apagar-rascunho --conta {TEST_ACCOUNT}"))
        .await;

    assert_ne!(code, 0, "{text}");
    assert!(text.contains("- apagar-rascunho: erro"), "{text}");
    assert!(text.contains("parou ao apagar"), "{text}");
    assert!(
        text.contains("\"Triador: test draft\" ficou em Rascunhos"),
        "{text}"
    );
    assert!(text.contains("411"), "{text}");
    assert!(!text.contains("invented"), "{text}");
}

#[test]
fn the_report_says_how_long_the_draft_took_to_go() {
    assert_eq!(gone_after(Duration::from_millis(400)), "sumiu na hora");
    assert_eq!(
        gone_after(Duration::from_millis(1300)),
        "sumiu depois de 1 segundo"
    );
    assert_eq!(
        gone_after(Duration::from_secs(7)),
        "sumiu depois de 7 segundos"
    );
}

#[tokio::test]
async fn a_failed_draft_says_nothing_was_left() {
    let fake = Fake::start().await.signed_in();
    fake.account(TEST_ACCOUNT).await;
    Mock::given(method("POST"))
        .and(path("/v1.0/me/messages"))
        .respond_with(ResponseTemplate::new(403).set_body_json(json!({
            "error": { "code": "ErrorAccessDenied" },
        })))
        .mount(&fake.server)
        .await;

    let (code, text) = fake
        .run(&format!("apagar-rascunho --conta {TEST_ACCOUNT}"))
        .await;

    assert_ne!(code, 0, "{text}");
    assert!(
        text.contains("parou ao criar o rascunho de teste, nenhum rascunho sobrou"),
        "{text}"
    );
}
