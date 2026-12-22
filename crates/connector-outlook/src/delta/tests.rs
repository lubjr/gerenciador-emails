//! Delta reads against recorded Graph answers. The answers are invented: no
//! real mailbox, no real email.

use std::collections::HashSet;
use std::sync::Mutex;
use std::time::Duration;

use serde_json::{Value, json};
use time::format_description::well_known::Rfc3339;
use url::Url;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::*;
use crate::graph::RetryPolicy;

const DELTA_PATH: &str = "/v1.0/me/mailFolders/inbox/messages/delta";

fn token() -> AccessToken {
    AccessToken::new("test-token".into())
}

fn base(server: &MockServer) -> String {
    format!("{}/v1.0/", server.uri())
}

fn client(server: &MockServer) -> GraphClient {
    GraphClient::with_base(Url::parse(&base(server)).unwrap()).with_retry(RetryPolicy {
        max_attempts: 2,
        first_delay: Duration::from_millis(10),
        max_delay: Duration::from_secs(1),
    })
}

fn inbox() -> FolderId {
    FolderId::new("inbox")
}

/// A recorded answer, with links pointing at the fake server.
fn recorded(server: &MockServer, name: &str) -> Value {
    let text = match name {
        "first-page" => include_str!("fixtures/first-page.json"),
        "second-page" => include_str!("fixtures/second-page.json"),
        "changes" => include_str!("fixtures/changes.json"),
        _ => unreachable!("no recording called {name}"),
    };
    serde_json::from_str(&text.replace("{base}", &base(server))).unwrap()
}

fn message(id: &str) -> Value {
    serde_json::from_str(&include_str!("fixtures/message.json").replace("{id}", id)).unwrap()
}

/// Plays `$batch` for message reads, keeping every URL it was asked for.
#[derive(Default)]
struct FakeReads {
    urls: Mutex<Vec<String>>,
}

impl Respond for &'static FakeReads {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let responses: Vec<Value> = body["requests"]
            .as_array()
            .unwrap()
            .iter()
            .map(|call| {
                let url = call["url"].as_str().unwrap();
                self.urls.lock().unwrap().push(url.to_owned());
                let id = url
                    .strip_prefix("/me/messages/")
                    .and_then(|rest| rest.split('?').next())
                    .unwrap();
                json!({ "id": call["id"], "status": 200, "body": message(id) })
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "responses": responses }))
    }
}

/// A `$batch` fake that lives for the whole test.
fn fake_reads() -> &'static FakeReads {
    Box::leak(Box::default())
}

fn read_ids(reads: &FakeReads) -> Vec<String> {
    reads
        .urls
        .lock()
        .unwrap()
        .iter()
        .map(|url| url.split('?').next().unwrap().replace("/me/messages/", ""))
        .collect()
}

fn present(id: &str) -> MessageChange {
    MessageChange::Present {
        id: MessageId::new(id),
        folder: FolderId::new("folder-inbox"),
    }
}

fn removed(id: &str) -> MessageChange {
    MessageChange::Removed {
        id: MessageId::new(id),
    }
}

#[tokio::test]
async fn first_read_follows_every_page_to_the_delta_link() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(DELTA_PATH))
        .and(query_param("$select", "id,parentFolderId"))
        .respond_with(ResponseTemplate::new(200).set_body_json(recorded(&server, "first-page")))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path(DELTA_PATH))
        .and(query_param("$skiptoken", "page-two"))
        .respond_with(ResponseTemplate::new(200).set_body_json(recorded(&server, "second-page")))
        .expect(1)
        .mount(&server)
        .await;
    let graph = client(&server);

    let first = read_changes(&graph, &token(), &inbox(), None, None)
        .await
        .unwrap();
    assert!(first.has_more);
    let second = read_changes(&graph, &token(), &inbox(), Some(&first.cursor), None)
        .await
        .unwrap();

    assert_eq!(first.changes, [present("msg-001"), present("msg-002")]);
    assert_eq!(second.changes, [present("msg-003")]);
    assert!(!second.has_more);
    assert_eq!(
        second.cursor.as_str(),
        format!(
            "{}me/mailFolders/inbox/messages/delta?$deltatoken=round-one",
            base(&server)
        )
    );
}

#[tokio::test]
async fn next_read_brings_only_what_changed_and_reads_only_the_new_message() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(DELTA_PATH))
        .and(query_param("$deltatoken", "round-one"))
        .respond_with(ResponseTemplate::new(200).set_body_json(recorded(&server, "changes")))
        .expect(1)
        .mount(&server)
        .await;
    let reads = fake_reads();
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(reads)
        .expect(1)
        .mount(&server)
        .await;
    let cursor = DeltaCursor::new(format!(
        "{}me/mailFolders/inbox/messages/delta?$deltatoken=round-one",
        base(&server)
    ));
    // Already in the app: the first three, and one that was in another folder.
    let known: HashSet<_> = ["msg-001", "msg-002", "msg-003", "msg-moved-in"]
        .map(MessageId::new)
        .into();

    let read = read_changes_and_new_messages(
        &client(&server),
        &token(),
        &inbox(),
        Some(&cursor),
        None,
        |id| known.contains(id),
    )
    .await
    .unwrap();

    assert_eq!(
        read.page.changes,
        [
            present("msg-004"),
            present("msg-moved-in"),
            removed("msg-002"),
            removed("msg-003"),
        ]
    );
    assert_eq!(read_ids(reads), ["msg-004"]);
    let [(id, details)] = read.new_messages.try_into().unwrap();
    assert_eq!(id, MessageId::new("msg-004"));
    let details = details.unwrap();
    assert_eq!(details.subject.expose(), "Oferta inventada para teste");
    assert_eq!(
        details.from.expose().as_ref().unwrap().address,
        "ofertas@example.com"
    );
    assert!(details.body.expose().is_html);
    assert_eq!(details.size, Some(48_213));
    assert!(details.web_link.expose().contains("ItemID=msg-004"));
    assert_eq!(
        details.list_unsubscribe.expose().as_deref(),
        Some("<https://example.com/sair>, <mailto:sair@example.com>")
    );
    assert_eq!(details.precedence.expose().as_deref(), Some("bulk"));
    assert_eq!(details.authentication_results.expose().len(), 2);
    assert_eq!(
        details.received_at,
        OffsetDateTime::parse("2026-12-01T13:45:00Z", &Rfc3339).unwrap()
    );
}

#[tokio::test]
async fn message_read_asks_for_body_headers_link_and_size() {
    let server = MockServer::start().await;
    let reads = fake_reads();
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(reads)
        .mount(&server)
        .await;

    read_messages(&client(&server), &token(), &[MessageId::new("msg-004")])
        .await
        .unwrap();

    let url = reads.urls.lock().unwrap()[0].clone();
    for field in [
        "body",
        "internetMessageHeaders",
        "webLink",
        "subject",
        "from",
    ] {
        assert!(url.contains(field), "{field} missing from {url}");
    }
    assert!(url.contains("singleValueExtendedProperties($filter=id%20eq%20'Integer%200x0E08')"));
}

#[tokio::test]
async fn thirty_new_messages_take_two_reads_and_a_moved_one_none() {
    let server = MockServer::start().await;
    let mut value: Vec<Value> = (1..=30)
        .map(|i| json!({ "id": format!("new-{i:02}"), "parentFolderId": "folder-inbox" }))
        .collect();
    value.push(json!({ "id": "moved", "parentFolderId": "folder-inbox" }));
    let delta_link = format!(
        "{}me/mailFolders/inbox/messages/delta?$deltatoken=next",
        base(&server)
    );
    Mock::given(method("GET"))
        .and(path(DELTA_PATH))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({ "value": value, "@odata.deltaLink": delta_link })),
        )
        .mount(&server)
        .await;
    let reads = fake_reads();
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(reads)
        .expect(2)
        .mount(&server)
        .await;
    let moved = MessageId::new("moved");

    let read =
        read_changes_and_new_messages(&client(&server), &token(), &inbox(), None, None, |id| {
            *id == moved
        })
        .await
        .unwrap();

    assert_eq!(read.new_messages.len(), 30);
    assert!(read.new_messages.iter().all(|(_, details)| details.is_ok()));
    let asked = read_ids(reads);
    assert_eq!(asked.len(), 30);
    assert!(!asked.contains(&"moved".to_owned()));
}

#[tokio::test]
async fn page_with_nothing_new_reads_no_message() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(DELTA_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(recorded(&server, "changes")))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;

    let read =
        read_changes_and_new_messages(&client(&server), &token(), &inbox(), None, None, |_| true)
            .await
            .unwrap();

    assert!(read.new_messages.is_empty());
}

#[tokio::test]
async fn cursor_that_points_outside_graph_is_refused() {
    let server = MockServer::start().await;
    let cursor = DeltaCursor::new("https://example.com/v1.0/me/messages/delta");

    let result = read_changes(&client(&server), &token(), &inbox(), Some(&cursor), None).await;

    assert!(matches!(result, Err(GraphError::InvalidPath)));
}

#[tokio::test]
async fn page_without_a_next_or_delta_link_is_a_bad_answer() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "value": [] })))
        .mount(&server)
        .await;

    let result = read_changes(&client(&server), &token(), &inbox(), None, None).await;

    assert!(matches!(result, Err(GraphError::BadAnswer(_))));
}

#[test]
fn message_ids_are_escaped_in_paths() {
    assert_eq!(segment("AAMk/AB+c=="), "AAMk%2FAB%2Bc%3D%3D");
    assert_eq!(segment("plain-id_1.2~3"), "plain-id_1.2~3");
}

fn date(text: &str) -> OffsetDateTime {
    OffsetDateTime::parse(text, &Rfc3339).unwrap()
}

#[tokio::test]
async fn the_first_read_from_a_date_filters_by_arrival_in_utc() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(DELTA_PATH))
        .and(query_param("$select", "id,parentFolderId"))
        .and(query_param(
            "$filter",
            "receivedDateTime ge 2026-11-21T03:00:00Z",
        ))
        .respond_with(ResponseTemplate::new(200).set_body_json(recorded(&server, "changes")))
        .expect(1)
        .mount(&server)
        .await;

    // Midnight in São Paulo, with a fraction of a second Graph doesn't want.
    let since = date("2026-11-21T00:00:00.250-03:00");
    read_changes(&client(&server), &token(), &inbox(), None, Some(since))
        .await
        .unwrap();
}

#[tokio::test]
async fn a_cursor_already_carries_the_filter_so_the_date_is_not_sent_again() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(DELTA_PATH))
        .and(query_param("$deltatoken", "round-one"))
        .and(query_param_is_missing("$filter"))
        .respond_with(ResponseTemplate::new(200).set_body_json(recorded(&server, "changes")))
        .expect(1)
        .mount(&server)
        .await;
    let cursor = DeltaCursor::new(format!(
        "{}me/mailFolders/inbox/messages/delta?$deltatoken=round-one",
        base(&server)
    ));

    let since = Some(date("2026-11-21T00:00:00Z"));
    read_changes(&client(&server), &token(), &inbox(), Some(&cursor), since)
        .await
        .unwrap();
}

#[tokio::test]
async fn the_first_read_without_a_date_has_no_filter() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(DELTA_PATH))
        .and(query_param_is_missing("$filter"))
        .respond_with(ResponseTemplate::new(200).set_body_json(recorded(&server, "changes")))
        .expect(1)
        .mount(&server)
        .await;

    read_changes(&client(&server), &token(), &inbox(), None, None)
        .await
        .unwrap();
}
