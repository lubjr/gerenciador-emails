//! The connector against a fake Graph. Folders and messages are invented.

use std::sync::Mutex as StdMutex;
use std::time::Duration;

use serde_json::{Value, json};
use url::Url;
use wiremock::matchers::{method, path, path_regex, query_param};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::graph::RetryPolicy;

type MakeError = Box<dyn Fn() -> AuthError + Send + Sync>;

/// Always the same token, or always the same failure.
struct FixedToken(Option<MakeError>);

impl TokenSource for FixedToken {
    async fn access_token(&self) -> Result<AccessToken, AuthError> {
        match &self.0 {
            None => Ok(AccessToken::new("test-token".into())),
            Some(error) => Err(error()),
        }
    }
}

fn connector(server: &MockServer) -> OutlookConnector<FixedToken> {
    with_tokens(server, FixedToken(None))
}

fn with_tokens(server: &MockServer, tokens: FixedToken) -> OutlookConnector<FixedToken> {
    let base = Url::parse(&format!("{}/v1.0/", server.uri())).unwrap();
    let graph = GraphClient::with_base(base).with_retry(RetryPolicy {
        max_attempts: 2,
        first_delay: Duration::from_millis(10),
        max_delay: Duration::from_secs(1),
    });
    OutlookConnector::new(graph, tokens)
}

fn folders(list: &[(&str, &str)]) -> ResponseTemplate {
    let value: Vec<Value> = list
        .iter()
        .map(|(id, name)| json!({ "id": id, "displayName": name }))
        .collect();
    ResponseTemplate::new(200).set_body_json(json!({ "value": value }))
}

fn graph_error(status: u16, code: &str) -> ResponseTemplate {
    ResponseTemplate::new(status)
        .set_body_json(json!({ "error": { "code": code, "message": "invented" } }))
}

#[tokio::test]
async fn existing_folder_is_found_and_not_created() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders"))
        .and(query_param("$filter", "displayName eq 'Triador'"))
        .respond_with(folders(&[("folder-1", "Triador")]))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(201))
        .expect(0)
        .mount(&server)
        .await;

    let folder = connector(&server).ensure_folder("Triador").await.unwrap();
    assert_eq!(folder.as_str(), "folder-1");
}

#[tokio::test]
async fn missing_folder_is_created_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders"))
        .respond_with(folders(&[]))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1.0/me/mailFolders"))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({ "id": "folder-2", "displayName": "Triador" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let folder = connector(&server).ensure_folder("Triador").await.unwrap();
    assert_eq!(folder.as_str(), "folder-2");
    let created: Value = serde_json::from_slice(
        &server
            .received_requests()
            .await
            .unwrap()
            .into_iter()
            .find(|request| request.method.as_str() == "POST")
            .unwrap()
            .body,
    )
    .unwrap();
    assert_eq!(created, json!({ "displayName": "Triador" }));
}

#[tokio::test]
async fn quote_in_a_folder_name_is_escaped() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders"))
        .and(query_param("$filter", "displayName eq 'Ana''s mail'"))
        .respond_with(folders(&[("folder-3", "Ana's mail")]))
        .expect(1)
        .mount(&server)
        .await;

    let folder = connector(&server)
        .ensure_folder("Ana's mail")
        .await
        .unwrap();
    assert_eq!(folder.as_str(), "folder-3");
}

/// The folder list is empty on the first look and has the folder after.
struct AppearsLater(StdMutex<u32>);

impl Respond for &'static AppearsLater {
    fn respond(&self, _: &Request) -> ResponseTemplate {
        let mut looks = self.0.lock().unwrap();
        *looks += 1;
        if *looks == 1 {
            folders(&[])
        } else {
            folders(&[("folder-4", "Triador")])
        }
    }
}

#[tokio::test]
async fn folder_made_meanwhile_is_used() {
    let server = MockServer::start().await;
    let lookups: &'static AppearsLater = Box::leak(Box::new(AppearsLater(StdMutex::new(0))));
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders"))
        .respond_with(lookups)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1.0/me/mailFolders"))
        .respond_with(graph_error(409, "ErrorFolderExists"))
        .expect(1)
        .mount(&server)
        .await;

    let folder = connector(&server).ensure_folder("Triador").await.unwrap();
    assert_eq!(folder.as_str(), "folder-4");
}

/// One message whose folder changes when it is moved.
struct FakeMailbox(StdMutex<String>);

impl Respond for &'static FakeMailbox {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let mut folder = self.0.lock().unwrap();
        if request.method.as_str() == "POST" {
            let body: Value = serde_json::from_slice(&request.body).unwrap();
            *folder = body["destinationId"].as_str().unwrap().to_owned();
        }
        ResponseTemplate::new(if request.method.as_str() == "POST" {
            201
        } else {
            200
        })
        .set_body_json(json!({ "id": "message-1", "parentFolderId": *folder }))
    }
}

#[tokio::test]
async fn moving_the_same_message_twice_moves_it_once() {
    let server = MockServer::start().await;
    let mailbox: &'static FakeMailbox =
        Box::leak(Box::new(FakeMailbox(StdMutex::new("inbox-id".into()))));
    Mock::given(method("GET"))
        .and(path("/v1.0/me/messages/message-1"))
        .and(query_param("$select", "parentFolderId"))
        .respond_with(mailbox)
        .expect(2)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/v1.0/me/messages/message-1/move"))
        .respond_with(mailbox)
        .expect(1)
        .mount(&server)
        .await;

    let connector = connector(&server);
    let message = MessageId::new("message-1");
    let folder = FolderId::new("folder-1");
    assert_eq!(
        connector.move_message(&message, &folder).await.unwrap(),
        MoveOutcome::Moved
    );
    assert_eq!(
        connector.move_message(&message, &folder).await.unwrap(),
        MoveOutcome::AlreadyThere
    );
}

#[tokio::test]
async fn moving_a_deleted_message_is_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(graph_error(404, "ErrorItemNotFound"))
        .mount(&server)
        .await;

    let outcome = connector(&server)
        .move_message(&MessageId::new("message-1"), &FolderId::new("folder-1"))
        .await;
    assert!(matches!(outcome, Err(ConnectorError::NotFound)));
}

#[tokio::test]
async fn expired_cursor_asks_for_a_new_read() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders/inbox/messages/delta"))
        .respond_with(graph_error(410, "SyncStateNotFound"))
        .mount(&server)
        .await;

    let base = format!("{}/v1.0/", server.uri());
    let cursor = DeltaCursor::new(format!(
        "{base}me/mailFolders/inbox/messages/delta?$deltatoken=old"
    ));
    let outcome = connector(&server)
        .read_changes(&FolderId::new("inbox"), Some(&cursor), None)
        .await;
    assert!(matches!(outcome, Err(ConnectorError::CursorExpired)));
}

#[tokio::test]
async fn graph_errors_are_told_in_connector_terms() {
    let cases = [
        (401, "InvalidAuthenticationToken"),
        (429, "TooManyRequests"),
        (503, "ServiceNotAvailable"),
        (400, "ErrorInvalidRequest"),
    ];
    for (status, code) in cases {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(graph_error(status, code))
            .mount(&server)
            .await;
        let outcome = connector(&server).ensure_folder("Triador").await;
        match (status, outcome) {
            (401, Err(ConnectorError::SignInNeeded))
            | (429, Err(ConnectorError::RateLimited { .. }))
            | (503, Err(ConnectorError::Offline))
            | (400, Err(ConnectorError::Unexpected(_))) => {}
            (status, outcome) => panic!("{status} gave {outcome:?}"),
        }
    }
}

/// What a failed token turns into.
async fn after_token_error(
    server: &MockServer,
    error: impl Fn() -> AuthError + Send + Sync + 'static,
) -> ConnectorError {
    with_tokens(server, FixedToken(Some(Box::new(error))))
        .ensure_folder("Triador")
        .await
        .unwrap_err()
}

fn refused(code: &'static str) -> impl Fn() -> AuthError + Send + Sync {
    move || AuthError::TokenRefused(code.into())
}

#[tokio::test]
async fn sign_in_problems_are_told_apart() {
    let server = MockServer::start().await;
    let not_signed_in = after_token_error(&server, || AuthError::NotSignedIn).await;
    assert_eq!(not_signed_in, ConnectorError::SignInNeeded);
    for code in ["invalid_grant", "interaction_required"] {
        let outcome = after_token_error(&server, refused(code)).await;
        assert_eq!(outcome, ConnectorError::SignInNeeded, "{code}");
    }
    let offline =
        after_token_error(&server, || AuthError::TokenUnreachable("timed out".into())).await;
    assert_eq!(offline, ConnectorError::Offline);
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn setup_problem_is_not_retried_as_offline() {
    let server = MockServer::start().await;
    for code in ["invalid_client", "unauthorized_client", "invalid_scope"] {
        let outcome = after_token_error(&server, refused(code)).await;
        assert!(
            matches!(&outcome, ConnectorError::Unexpected(what) if what.contains(code)),
            "{code} gave {outcome:?}"
        );
    }
}

async fn signed_in_as(upn: &str, mail: Option<&str>, asked: &str) -> bool {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me"))
        .and(query_param("$select", "userPrincipalName,mail"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "userPrincipalName": upn, "mail": mail })),
        )
        .expect(1)
        .mount(&server)
        .await;
    connector(&server).is_signed_in_as(asked).await.unwrap()
}

#[tokio::test]
async fn account_is_matched_by_sign_in_name_or_mail_ignoring_case() {
    assert!(signed_in_as("pessoa@example.test", None, "Pessoa@Example.test").await);
    assert!(
        signed_in_as(
            "id-123",
            Some("pessoa@example.test"),
            " pessoa@example.test "
        )
        .await
    );
    assert!(
        !signed_in_as(
            "outra@example.test",
            Some("outra@example.test"),
            "pessoa@example.test"
        )
        .await
    );
}

#[tokio::test]
async fn test_draft_that_is_not_a_draft_is_refused() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/me/messages"))
        .respond_with(
            ResponseTemplate::new(201)
                .set_body_json(json!({ "id": "message-9", "isDraft": false })),
        )
        .mount(&server)
        .await;

    let outcome = connector(&server).create_test_draft().await;
    assert!(matches!(outcome, Err(ConnectorError::Unexpected(_))));
}

/// Calls every method of the port, as the app will.
async fn use_the_port(connector: &impl MailConnector) {
    let inbox = FolderId::new("inbox");
    connector.read_changes(&inbox, None, None).await.unwrap();
    let folder = connector.ensure_folder("Triador").await.unwrap();
    connector
        .move_message(&MessageId::new("message-1"), &folder)
        .await
        .unwrap();
}

/// Answers every call the port makes, and fails any `permanentDelete`.
async fn mailbox_that_must_not_be_deleted_from(server: &MockServer) {
    Mock::given(path_regex("permanentDelete"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .named("permanentDelete")
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders/inbox/messages/delta"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "value": [],
            "@odata.deltaLink": format!(
                "{}/v1.0/me/mailFolders/inbox/messages/delta?$deltatoken=next",
                server.uri()
            ),
        })))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders"))
        .respond_with(folders(&[("folder-1", "Triador")]))
        .mount(server)
        .await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/messages/message-1"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "id": "message-1", "parentFolderId": "folder-1" })),
        )
        .mount(server)
        .await;
}

#[cfg(not(feature = "permanent-delete"))]
#[tokio::test]
async fn without_the_feature_nothing_deletes_for_good() {
    let server = MockServer::start().await;
    mailbox_that_must_not_be_deleted_from(&server).await;
    let connector = connector(&server);

    use_the_port(&connector).await;
    let outcome = connector
        .delete_permanently(&MessageId::new("message-1"))
        .await;

    assert_eq!(outcome, Err(ConnectorError::DeleteDisabled));
    let paths: Vec<String> = server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .map(|request| request.url.path().to_owned())
        .collect();
    assert_eq!(paths.len(), 3, "{paths:?}");
    assert!(paths.iter().all(|path| !path.contains("permanentDelete")));
}

#[cfg(feature = "permanent-delete")]
mod with_the_feature {
    use super::*;

    /// Pauses short enough that the tests do not wait for real.
    const SHORT_WAITS: [Duration; 2] = [Duration::from_millis(5), Duration::from_millis(10)];

    const DRAFTS: &str = "/v1.0/me/mailFolders/drafts/messages";

    /// A page of the Drafts listing, with only IDs, as the check asks.
    fn drafts(ids: &[&str], next: Option<&str>) -> ResponseTemplate {
        let value: Vec<Value> = ids.iter().map(|id| json!({ "id": id })).collect();
        let mut body = json!({ "value": value });
        if let Some(next) = next {
            body["@odata.nextLink"] = json!(next);
        }
        ResponseTemplate::new(200).set_body_json(body)
    }

    /// Graph makes the test draft and accepts deleting it.
    async fn made_and_deleted(server: &MockServer) {
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(json!({ "id": "draft-1", "isDraft": true })),
            )
            .mount(server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages/draft-1/permanentDelete"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn the_port_alone_never_deletes() {
        let server = MockServer::start().await;
        mailbox_that_must_not_be_deleted_from(&server).await;

        use_the_port(&connector(&server)).await;
    }

    #[tokio::test]
    async fn delete_asks_graph_once_for_that_message() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages/message-1/permanentDelete"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;

        let connector = connector(&server);
        MailConnector::delete_permanently(&connector, &MessageId::new("message-1"))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn deleting_a_message_already_gone_is_not_found() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(graph_error(404, "ErrorItemNotFound"))
            .mount(&server)
            .await;

        let outcome = connector(&server)
            .delete_permanently(&MessageId::new("message-1"))
            .await;
        assert_eq!(outcome, Err(ConnectorError::NotFound));
    }

    #[tokio::test]
    async fn proof_deletes_only_the_draft_it_made() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(json!({ "id": "draft-1", "isDraft": true })),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages/draft-1/permanentDelete"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(path_regex("permanentDelete"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(DRAFTS))
            .and(query_param("$select", "id"))
            .respond_with(drafts(&["other-draft"], None))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/v1.0/me/messages/draft-1"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        connector(&server).prove_permanent_delete().await.unwrap();
    }

    #[tokio::test]
    async fn proof_stops_when_the_new_message_is_not_a_draft() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(json!({ "id": "message-9", "isDraft": false })),
            )
            .mount(&server)
            .await;
        Mock::given(path_regex("permanentDelete"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        let failure = connector(&server)
            .prove_permanent_delete()
            .await
            .unwrap_err();
        assert_eq!(failure.stage, DeleteProofStage::Create);
        assert!(matches!(failure.error, ConnectorError::Unexpected(_)));
    }

    #[tokio::test]
    async fn proof_reports_a_draft_that_is_still_there() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(json!({ "id": "draft-1", "isDraft": true })),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages/draft-1/permanentDelete"))
            .respond_with(ResponseTemplate::new(204))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(DRAFTS))
            .respond_with(drafts(&["other-draft", "draft-1"], None))
            .mount(&server)
            .await;

        let failure = connector(&server)
            .prove_permanent_delete_waiting(&SHORT_WAITS)
            .await
            .unwrap_err();
        assert_eq!(failure.stage, DeleteProofStage::Check);
        assert!(matches!(failure.error, ConnectorError::Unexpected(_)));
        assert!(failure.to_string().contains("still in Drafts"), "{failure}");
        assert!(!failure.to_string().contains("other-draft"), "{failure}");
        let looks = server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .filter(|request| request.method.as_str() == "GET")
            .count();
        assert_eq!(looks, SHORT_WAITS.len() + 1);
    }

    #[tokio::test]
    async fn proof_waits_for_a_draft_that_goes_late() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(json!({ "id": "draft-1", "isDraft": true })),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages/draft-1/permanentDelete"))
            .respond_with(ResponseTemplate::new(204))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(DRAFTS))
            .respond_with(drafts(&["draft-1"], None))
            .up_to_n_times(1)
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path(DRAFTS))
            .respond_with(drafts(&[], None))
            .expect(1)
            .mount(&server)
            .await;

        let took = connector(&server)
            .prove_permanent_delete_waiting(&SHORT_WAITS)
            .await
            .unwrap();
        assert!(took >= SHORT_WAITS[0], "{took:?}");
    }

    #[tokio::test]
    async fn proof_counts_a_missing_drafts_folder_as_gone() {
        let server = MockServer::start().await;
        made_and_deleted(&server).await;
        Mock::given(method("GET"))
            .and(path(DRAFTS))
            .respond_with(graph_error(404, "ErrorItemNotFound"))
            .expect(1)
            .mount(&server)
            .await;

        connector(&server)
            .prove_permanent_delete_waiting(&SHORT_WAITS)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn proof_looks_for_the_draft_on_every_page() {
        let server = MockServer::start().await;
        made_and_deleted(&server).await;
        Mock::given(method("GET"))
            .and(path(DRAFTS))
            .and(query_param("$skiptoken", "page-2"))
            .respond_with(drafts(&["draft-1"], None))
            .mount(&server)
            .await;
        let next = format!("{}{DRAFTS}?$select=id&$skiptoken=page-2", server.uri());
        Mock::given(method("GET"))
            .and(path(DRAFTS))
            .respond_with(drafts(&["other-draft"], Some(&next)))
            .mount(&server)
            .await;

        let failure = connector(&server)
            .prove_permanent_delete_waiting(&SHORT_WAITS)
            .await
            .unwrap_err();
        assert_eq!(failure.stage, DeleteProofStage::Check);
        assert!(failure.to_string().contains("still in Drafts"), "{failure}");
    }

    #[tokio::test]
    async fn proof_never_follows_a_page_link_to_another_host() {
        let server = MockServer::start().await;
        made_and_deleted(&server).await;
        Mock::given(method("GET"))
            .and(path(DRAFTS))
            .respond_with(drafts(
                &["other-draft"],
                Some("https://elsewhere.invalid/v1.0/me/mailFolders/drafts/messages?$skiptoken=x"),
            ))
            .expect(1)
            .mount(&server)
            .await;

        let failure = connector(&server)
            .prove_permanent_delete_waiting(&SHORT_WAITS)
            .await
            .unwrap_err();
        assert_eq!(failure.stage, DeleteProofStage::Check);
    }

    #[test]
    fn the_check_waits_thirty_seconds_at_most() {
        let total: Duration = DELETE_CHECK_WAITS.iter().sum();
        assert_eq!(total, Duration::from_secs(30));
        assert!(DELETE_CHECK_WAITS.is_sorted());
    }

    #[tokio::test]
    async fn proof_says_when_the_delete_itself_failed() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages"))
            .respond_with(
                ResponseTemplate::new(201)
                    .set_body_json(json!({ "id": "draft-1", "isDraft": true })),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1.0/me/messages/draft-1/permanentDelete"))
            .respond_with(ResponseTemplate::new(411).set_body_raw("<html></html>", "text/html"))
            .mount(&server)
            .await;

        let failure = connector(&server)
            .prove_permanent_delete()
            .await
            .unwrap_err();
        assert_eq!(failure.stage, DeleteProofStage::Delete);
        assert!(
            failure
                .to_string()
                .starts_with("stopped while deleting the test draft")
        );
    }
}

fn date(text: &str) -> OffsetDateTime {
    use time::format_description::well_known::Rfc3339;
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

#[tokio::test]
async fn the_inbox_and_deleted_items_are_found_by_their_well_known_names() {
    let server = MockServer::start().await;
    for (name, id) in [
        ("inbox", "folder-inbox"),
        ("deleteditems", "folder-deleted"),
    ] {
        Mock::given(method("GET"))
            .and(path(format!("/v1.0/me/mailFolders/{name}")))
            .and(query_param("$select", "id"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": id })))
            .expect(1)
            .mount(&server)
            .await;
    }
    let connector = connector(&server);

    let inbox = connector.system_folder(SystemFolder::Inbox).await.unwrap();
    let deleted = connector
        .system_folder(SystemFolder::DeletedItems)
        .await
        .unwrap();

    assert_eq!(inbox.as_str(), "folder-inbox");
    assert_eq!(deleted.as_str(), "folder-deleted");
}

#[tokio::test]
async fn the_count_since_a_date_uses_the_same_filter_as_the_first_read() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders/folder-inbox/messages"))
        .and(query_param(
            "$filter",
            "receivedDateTime ge 2026-11-21T03:00:00Z",
        ))
        .and(query_param("$count", "true"))
        .and(query_param("$top", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "@odata.count": 42,
            "value": [{ "id": "msg-001" }],
        })))
        .expect(1)
        .mount(&server)
        .await;

    let count = connector(&server)
        .count_since(
            &FolderId::new("folder-inbox"),
            date("2026-11-21T00:00:00-03:00"),
        )
        .await
        .unwrap();

    assert_eq!(count, 42);
}

#[tokio::test]
async fn a_list_without_its_count_is_an_unexpected_answer() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders/folder-inbox/messages"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "value": [] })))
        .mount(&server)
        .await;

    let result = connector(&server)
        .count_since(&FolderId::new("folder-inbox"), date("2026-11-21T00:00:00Z"))
        .await;

    assert!(matches!(result, Err(ConnectorError::Unexpected(_))));
}

/// Plays `$batch`: one invented message for every ID but `gone`, which is
/// not found.
struct OneGone;

impl Respond for OneGone {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let responses: Vec<Value> = body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|call| {
                let url = call["url"].as_str().unwrap();
                let id = url
                    .strip_prefix("/me/messages/")
                    .and_then(|rest| rest.split('?').next())
                    .unwrap();
                if id == "gone" {
                    json!({ "id": call["id"], "status": 404,
                            "body": { "error": { "code": "ErrorItemNotFound", "message": "invented" } } })
                } else {
                    json!({ "id": call["id"], "status": 200, "body": {
                        "id": id,
                        "parentFolderId": "folder-inbox",
                        "subject": "Assunto inventado",
                        "receivedDateTime": "2026-12-01T13:45:00Z",
                        "body": { "contentType": "text", "content": "Corpo inventado" },
                        "webLink": "https://outlook.invalid/",
                    } })
                }
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "responses": responses }))
    }
}

#[tokio::test]
async fn details_come_one_per_message_with_a_gone_one_in_its_place() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(OneGone)
        .expect(1)
        .mount(&server)
        .await;
    let asked = [MessageId::new("msg-001"), MessageId::new("gone")];

    let details = connector(&server).read_details(&asked).await.unwrap();

    assert_eq!(details.len(), 2);
    let first = details[0].as_ref().unwrap();
    assert_eq!(first.id, asked[0]);
    assert_eq!(first.received_at, date("2026-12-01T13:45:00Z"));
    assert_eq!(details[1], Err(ConnectorError::NotFound));
}

#[tokio::test]
async fn no_message_asked_means_no_call() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let details = connector(&server).read_details(&[]).await.unwrap();

    assert!(details.is_empty());
}

#[tokio::test]
async fn a_folder_answers_where_it_is() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders/folder-1"))
        .and(query_param("$select", "parentFolderId"))
        .respond_with(
            ResponseTemplate::new(200).set_body_json(json!({ "parentFolderId": "folder-root" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let parent = connector(&server)
        .folder_parent(&FolderId::new("folder-1"))
        .await
        .unwrap();

    assert_eq!(parent.as_str(), "folder-root");
}

#[tokio::test]
async fn a_folder_that_no_longer_exists_is_not_found() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders/folder-gone"))
        .respond_with(graph_error(404, "ErrorItemNotFound"))
        .mount(&server)
        .await;

    let result = connector(&server)
        .folder_parent(&FolderId::new("folder-gone"))
        .await;

    assert_eq!(result, Err(ConnectorError::NotFound));
}

#[tokio::test]
async fn the_account_id_is_read_without_the_address() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me"))
        .and(query_param("$select", "id"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "account-1" })))
        .expect(1)
        .mount(&server)
        .await;

    let id = connector(&server).account_id().await.unwrap();

    assert_eq!(id, "account-1");
}

#[tokio::test]
async fn an_account_without_an_id_is_an_unexpected_answer() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({})))
        .mount(&server)
        .await;

    let result = connector(&server).account_id().await;

    assert!(matches!(result, Err(ConnectorError::Unexpected(_))));
}

/// Plays `$batch` for moves: every move is made but the one of `gone`,
/// which is not found, and the one of `busy`, throttled the first time it
/// is sent. It records how many moves each `$batch` call carried.
#[derive(Default)]
struct Moves {
    busy_seen: StdMutex<bool>,
    sizes: StdMutex<Vec<usize>>,
}

impl Respond for &'static Moves {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let calls = body["requests"].as_array().unwrap();
        self.sizes.lock().unwrap().push(calls.len());
        let responses: Vec<Value> = calls
            .iter()
            .map(|call| {
                assert_eq!(call["method"], "POST");
                assert_eq!(call["body"]["destinationId"], "folder-promotions");
                let url = call["url"].as_str().unwrap();
                let id = url
                    .strip_prefix("/me/messages/")
                    .and_then(|rest| rest.strip_suffix("/move"))
                    .unwrap();
                match id {
                    "gone" => json!({ "id": call["id"], "status": 404,
                        "body": { "error": { "code": "ErrorItemNotFound", "message": "invented" } } }),
                    "busy" if !std::mem::replace(&mut *self.busy_seen.lock().unwrap(), true) => {
                        json!({ "id": call["id"], "status": 429,
                            "headers": { "Retry-After": "0" },
                            "body": { "error": { "code": "TooManyRequests", "message": "invented" } } })
                    }
                    _ => json!({ "id": call["id"], "status": 201,
                        "body": { "id": id, "parentFolderId": "folder-promotions" } }),
                }
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "responses": responses }))
    }
}

async fn moves_server(moves: &'static Moves) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(moves)
        .mount(&server)
        .await;
    server
}

fn to_promotions(ids: &[String]) -> Vec<(MessageId, FolderId)> {
    ids.iter()
        .map(|id| (MessageId::new(id), FolderId::new("folder-promotions")))
        .collect()
}

#[tokio::test]
async fn forty_five_moves_go_in_three_calls() {
    let moves: &'static Moves = Box::leak(Box::default());
    let server = moves_server(moves).await;
    let ids: Vec<String> = (0..45).map(|n| format!("msg-{n:03}")).collect();

    let results = connector(&server)
        .move_messages(&to_promotions(&ids))
        .await
        .unwrap();

    assert_eq!(results.len(), 45);
    assert!(
        results
            .iter()
            .all(|result| *result == Ok(MoveOutcome::Moved))
    );
    assert_eq!(*moves.sizes.lock().unwrap(), vec![20, 20, 5]);
}

#[tokio::test]
async fn a_gone_message_in_the_middle_is_not_found_alone() {
    let moves: &'static Moves = Box::leak(Box::default());
    let server = moves_server(moves).await;
    let ids = ["msg-001", "gone", "msg-003"].map(String::from);

    let results = connector(&server)
        .move_messages(&to_promotions(&ids))
        .await
        .unwrap();

    assert_eq!(
        results,
        vec![
            Ok(MoveOutcome::Moved),
            Err(ConnectorError::NotFound),
            Ok(MoveOutcome::Moved),
        ]
    );
}

#[tokio::test]
async fn a_throttled_move_waits_and_only_it_goes_again() {
    let moves: &'static Moves = Box::leak(Box::default());
    let server = moves_server(moves).await;
    let ids = ["msg-001", "busy", "msg-003"].map(String::from);

    let results = connector(&server)
        .move_messages(&to_promotions(&ids))
        .await
        .unwrap();

    assert!(
        results
            .iter()
            .all(|result| *result == Ok(MoveOutcome::Moved))
    );
    assert_eq!(*moves.sizes.lock().unwrap(), vec![3, 1]);
}

#[tokio::test]
async fn no_move_asked_means_no_call() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let results = connector(&server).move_messages(&[]).await.unwrap();

    assert!(results.is_empty());
}

/// Plays `$batch` for reading where messages are: each one in the folder
/// named after it, but `gone`, which is not found.
struct Places;

impl Respond for Places {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let responses: Vec<Value> = body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|call| {
                assert_eq!(call["method"], "GET");
                let url = call["url"].as_str().unwrap();
                let id = url
                    .strip_prefix("/me/messages/")
                    .and_then(|rest| rest.strip_suffix("?$select=parentFolderId"))
                    .unwrap();
                match id {
                    "gone" => json!({ "id": call["id"], "status": 404,
                        "body": { "error": { "code": "ErrorItemNotFound", "message": "invented" } } }),
                    _ => json!({ "id": call["id"], "status": 200,
                        "body": { "id": id, "parentFolderId": format!("folder-of-{id}") } }),
                }
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "responses": responses }))
    }
}

#[tokio::test]
async fn messages_are_located_in_one_call_reading_only_their_folder() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(Places)
        .expect(1)
        .mount(&server)
        .await;
    let ids = ["msg-001", "gone", "msg-003"].map(MessageId::new);

    let places = connector(&server).locate_messages(&ids).await.unwrap();

    assert_eq!(
        places,
        vec![
            Ok(FolderId::new("folder-of-msg-001")),
            Err(ConnectorError::NotFound),
            Ok(FolderId::new("folder-of-msg-003")),
        ]
    );
}

#[tokio::test]
async fn no_message_to_locate_means_no_call() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let places = connector(&server).locate_messages(&[]).await.unwrap();

    assert!(places.is_empty());
}
