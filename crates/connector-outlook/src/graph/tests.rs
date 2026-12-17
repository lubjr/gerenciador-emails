//! Graph calls against a fake server. No real account, no real token.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

use super::batch::BATCH_LIMIT;
use super::*;

fn token() -> AccessToken {
    AccessToken::new("test-token".into())
}

fn client(server: &MockServer) -> GraphClient {
    GraphClient::with_base(Url::parse(&format!("{}/v1.0/", server.uri())).unwrap()).with_retry(
        RetryPolicy {
            max_attempts: 3,
            first_delay: Duration::from_millis(10),
            max_delay: Duration::from_secs(5),
        },
    )
}

/// Answers a call that lacks the header with 418, so a missing header can
/// never pass as success.
async fn refuse_without_immutable_id(server: &MockServer) {
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(418))
        .with_priority(10)
        .mount(server)
        .await;
}

/// Plays Graph's `$batch`: answers each call with `answer(call, round)`,
/// where `round` counts the `$batch` calls from 0.
struct FakeBatch<F> {
    rounds: AtomicUsize,
    answer: F,
}

impl<F: Fn(&Value, usize) -> Value + Send + Sync> Respond for FakeBatch<F> {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let round = self.rounds.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let calls = body["requests"].as_array().unwrap();
        assert!(calls.len() <= BATCH_LIMIT);
        let responses: Vec<Value> = calls
            .iter()
            .rev() // Graph does not promise the order.
            .map(|call| {
                if call["headers"]["Prefer"] != IMMUTABLE_ID {
                    return json!({ "id": call["id"], "status": 418 });
                }
                (self.answer)(call, round)
            })
            .collect();
        ResponseTemplate::new(200).set_body_json(json!({ "responses": responses }))
    }
}

fn fake_batch<F: Fn(&Value, usize) -> Value + Send + Sync>(answer: F) -> FakeBatch<F> {
    FakeBatch {
        rounds: AtomicUsize::new(0),
        answer,
    }
}

fn ok(call: &Value) -> Value {
    json!({ "id": call["id"], "status": 200, "body": { "url": call["url"] } })
}

#[tokio::test]
async fn every_call_asks_for_immutable_ids() {
    let server = MockServer::start().await;
    refuse_without_immutable_id(&server).await;
    Mock::given(method("GET"))
        .and(path("/v1.0/me/mailFolders"))
        .and(header("Prefer", IMMUTABLE_ID))
        .and(header("Authorization", "Bearer test-token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "value": [] })))
        .expect(1)
        .mount(&server)
        .await;

    let answer = client(&server)
        .send(&token(), &GraphRequest::get("me/mailFolders"))
        .await
        .unwrap();

    assert_eq!(answer, json!({ "value": [] }));
}

#[tokio::test]
async fn every_call_inside_a_batch_asks_for_immutable_ids() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .and(header("Prefer", IMMUTABLE_ID))
        .respond_with(fake_batch(|call, _| ok(call)))
        .expect(1)
        .mount(&server)
        .await;
    let requests = [
        GraphRequest::get("me/messages/a"),
        GraphRequest::with_body(
            Method::POST,
            "me/messages/b/move",
            json!({ "destinationId": "x" }),
        ),
    ];

    let results = client(&server)
        .send_batch(&token(), &requests)
        .await
        .unwrap();

    assert!(results.iter().all(Result::is_ok), "{results:?}");
}

#[tokio::test]
async fn throttled_call_waits_for_retry_after_and_tries_again() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "2"))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "a" })))
        .expect(1)
        .mount(&server)
        .await;

    let started = Instant::now();
    let answer = client(&server)
        .send(&token(), &GraphRequest::get("me/messages/a"))
        .await
        .unwrap();

    assert_eq!(answer, json!({ "id": "a" }));
    assert!(started.elapsed() >= Duration::from_secs(2));
}

#[tokio::test]
async fn unavailable_to_the_limit_gives_up_with_a_clear_error() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(503))
        .expect(3)
        .mount(&server)
        .await;

    let error = client(&server)
        .send(&token(), &GraphRequest::get("me/messages"))
        .await
        .unwrap_err();

    assert!(matches!(error, GraphError::Unavailable { attempts: 3 }));
    assert_eq!(
        error.to_string(),
        "Graph was still unavailable (503 or 504) after 3 tries"
    );
}

#[tokio::test]
async fn retry_after_beyond_the_longest_wait_gives_up_at_once() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(429).insert_header("Retry-After", "600"))
        .expect(1)
        .mount(&server)
        .await;

    let error = client(&server)
        .send(&token(), &GraphRequest::get("me/messages"))
        .await
        .unwrap_err();

    assert!(matches!(
        error,
        GraphError::Throttled { attempts: 1, retry_after: Some(wait) } if wait == Duration::from_secs(600)
    ));
}

#[test]
fn each_wait_is_longer_than_the_last_up_to_the_limit() {
    let policy = RetryPolicy {
        max_attempts: 6,
        first_delay: Duration::from_secs(1),
        max_delay: Duration::from_secs(10),
    };
    let waits: Vec<_> = (1..=6).map(|attempt| policy.wait(attempt, None)).collect();
    let secs = |s| Some(Duration::from_secs(s));

    assert_eq!(waits, [secs(1), secs(2), secs(4), secs(8), secs(10), None]);
    assert_eq!(policy.wait(1, secs(3)), secs(3));
    assert_eq!(policy.wait(3, secs(3)), secs(4));
}

#[tokio::test]
async fn error_statuses_are_typed() {
    let server = MockServer::start().await;
    Mock::given(path("/v1.0/missing"))
        .respond_with(ResponseTemplate::new(404))
        .mount(&server)
        .await;
    Mock::given(path("/v1.0/expired"))
        .respond_with(ResponseTemplate::new(401))
        .mount(&server)
        .await;
    Mock::given(path("/v1.0/denied"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({ "error": { "code": "ErrorAccessDenied", "message": "x" } })),
        )
        .mount(&server)
        .await;
    let graph = client(&server);
    let token = token();
    let send = async |path: &str| graph.send(&token, &GraphRequest::get(path)).await;

    assert!(matches!(send("missing").await, Err(GraphError::NotFound)));
    assert!(matches!(
        send("expired").await,
        Err(GraphError::Unauthorized)
    ));
    assert!(matches!(
        send("denied").await,
        Err(GraphError::Status { status: 403, code: Some(code) }) if code == "ErrorAccessDenied"
    ));
}

#[tokio::test]
async fn path_that_leaves_graph_is_refused_before_sending() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200))
        .expect(0)
        .mount(&server)
        .await;
    let graph = client(&server);

    for path in [
        "https://example.com/steal",
        "//example.com/steal",
        "../beta/me",
    ] {
        let request = GraphRequest::get(path);
        assert!(matches!(
            graph.send(&token(), &request).await,
            Err(GraphError::InvalidPath)
        ));
        let batch = graph.send_batch(&token(), &[request]).await;
        assert!(matches!(batch, Err(GraphError::InvalidPath)));
    }
}

#[tokio::test]
async fn forty_five_calls_go_in_three_batches_in_order() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(fake_batch(|call, _| ok(call)))
        .expect(3)
        .mount(&server)
        .await;
    let requests: Vec<_> = (0..45)
        .map(|i| GraphRequest::get(format!("me/messages/m{i}")))
        .collect();

    let results = client(&server)
        .send_batch(&token(), &requests)
        .await
        .unwrap();

    assert_eq!(results.len(), 45);
    for (i, result) in results.into_iter().enumerate() {
        assert_eq!(result.unwrap()["url"], format!("/me/messages/m{i}"));
    }
}

#[tokio::test]
async fn throttled_item_in_a_batch_is_sent_again_alone() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(fake_batch(|call, round| {
            match (call["url"].as_str(), round) {
                (Some("/me/messages/busy"), 0) => {
                    json!({ "id": call["id"], "status": 429, "headers": { "retry-after": "0" } })
                }
                (Some("/me/messages/gone"), _) => json!({ "id": call["id"], "status": 404 }),
                (_, 0) | (Some("/me/messages/busy"), 1) => ok(call),
                _ => panic!("sent again although it was answered: {call}"),
            }
        }))
        .expect(2)
        .mount(&server)
        .await;
    let requests =
        ["first", "busy", "gone"].map(|id| GraphRequest::get(format!("me/messages/{id}")));

    let results = client(&server)
        .send_batch(&token(), &requests)
        .await
        .unwrap();

    assert!(results[0].is_ok());
    assert_eq!(results[1].as_ref().unwrap()["url"], "/me/messages/busy");
    assert!(matches!(results[2], Err(GraphError::NotFound)));
}

#[tokio::test]
async fn batch_item_still_throttled_at_the_limit_gives_up_alone() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/$batch"))
        .respond_with(fake_batch(|call, _| {
            if call["url"] == "/me/messages/busy" {
                json!({ "id": call["id"], "status": 503 })
            } else {
                ok(call)
            }
        }))
        .expect(3)
        .mount(&server)
        .await;
    let requests = ["first", "busy"].map(|id| GraphRequest::get(format!("me/messages/{id}")));

    let results = client(&server)
        .send_batch(&token(), &requests)
        .await
        .unwrap();

    assert!(results[0].is_ok());
    assert!(matches!(
        results[1],
        Err(GraphError::Unavailable { attempts: 3 })
    ));
}

#[tokio::test]
async fn gateway_timeout_is_retried_like_unavailable() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(504))
        .up_to_n_times(1)
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "id": "a" })))
        .expect(1)
        .mount(&server)
        .await;

    let answer = client(&server)
        .send(&token(), &GraphRequest::get("me/messages/a"))
        .await
        .unwrap();

    assert_eq!(answer, json!({ "id": "a" }));
}

/// Answers too late for a client that gives each try 200 ms.
async fn too_slow(server: &MockServer, verb: &str, times: u64) {
    Mock::given(method(verb))
        .respond_with(ResponseTemplate::new(200).set_delay(Duration::from_secs(2)))
        .expect(times)
        .mount(server)
        .await;
}

fn impatient(server: &MockServer) -> GraphClient {
    client(server).with_timeout(Duration::from_millis(200))
}

#[tokio::test]
async fn dropped_read_is_tried_again_up_to_the_limit() {
    let server = MockServer::start().await;
    too_slow(&server, "GET", 3).await;

    let result = impatient(&server)
        .send(&token(), &GraphRequest::get("me/messages"))
        .await;

    assert!(matches!(result, Err(GraphError::Network(error)) if error.is_timeout()));
}

#[tokio::test]
async fn dropped_write_is_not_sent_again() {
    let server = MockServer::start().await;
    too_slow(&server, "POST", 1).await;
    let request = GraphRequest::with_body(
        Method::POST,
        "me/messages/a/move",
        json!({ "destinationId": "x" }),
    );

    let result = impatient(&server).send(&token(), &request).await;

    assert!(matches!(result, Err(GraphError::Network(_))));
}

#[tokio::test]
async fn dropped_batch_of_reads_is_tried_again() {
    let server = MockServer::start().await;
    too_slow(&server, "POST", 3).await;

    let result = impatient(&server)
        .send_batch(&token(), &[GraphRequest::get("me/messages/a")])
        .await;

    assert!(matches!(result, Err(GraphError::Network(_))));
}

#[test]
fn only_reads_count_as_read_only() {
    let read = GraphRequest::get("me/messages/a");
    let write = GraphRequest::with_body(Method::POST, "me/mailFolders", json!({}));
    let batch = |calls: Value| {
        GraphRequest::with_body(Method::POST, "$batch", json!({ "requests": calls }))
    };

    assert!(read.is_read_only());
    assert!(!write.is_read_only());
    assert!(batch(json!([{ "method": "GET" }, { "method": "GET" }])).is_read_only());
    assert!(!batch(json!([{ "method": "GET" }, { "method": "POST" }])).is_read_only());
}

/// What Graph's front end can send in place of JSON, such as an HTML page
/// for 411 Length Required. Invented text.
const NOT_JSON: &str = "<html><body>Pagina de erro inventada</body></html>";

fn not_json(status: u16, content_type: &str) -> ResponseTemplate {
    ResponseTemplate::new(status).set_body_raw(NOT_JSON, content_type)
}

#[tokio::test]
async fn error_status_without_json_keeps_the_status() {
    let server = MockServer::start().await;
    Mock::given(path("/v1.0/me/messages/gone"))
        .respond_with(not_json(404, "text/plain"))
        .mount(&server)
        .await;
    Mock::given(path("/v1.0/me/messages/x/permanentDelete"))
        .respond_with(not_json(411, "text/html; charset=us-ascii"))
        .mount(&server)
        .await;
    let client = client(&server);

    let gone = client
        .send(&token(), &GraphRequest::get("me/messages/gone"))
        .await;
    assert!(matches!(gone, Err(GraphError::NotFound)), "{gone:?}");

    let delete = GraphRequest {
        method: Method::POST,
        path: "me/messages/x/permanentDelete".into(),
        body: None,
    };
    let refused = client.send(&token(), &delete).await;
    assert!(
        matches!(
            refused,
            Err(GraphError::Status {
                status: 411,
                code: None
            })
        ),
        "{refused:?}"
    );
}

#[tokio::test]
async fn throttling_without_json_is_still_retried() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(not_json(503, "text/plain"))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "value": [] })))
        .mount(&server)
        .await;
    let answer = client(&server)
        .send(&token(), &GraphRequest::get("me/mailFolders"))
        .await
        .unwrap();
    assert_eq!(answer, json!({ "value": [] }));
}

#[tokio::test]
async fn success_without_json_says_status_and_content_type_only() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .respond_with(not_json(200, "text/html; charset=utf-8"))
        .mount(&server)
        .await;
    let error = client(&server)
        .send(&token(), &GraphRequest::get("me/mailFolders"))
        .await
        .unwrap_err();
    let shown = error.to_string();
    assert!(matches!(error, GraphError::BadAnswer(_)), "{error:?}");
    assert!(shown.contains("status 200"), "{shown}");
    assert!(shown.contains("content-type text/html"), "{shown}");
    assert!(!shown.contains("inventada"), "{shown}");
    assert!(!shown.contains("charset"), "{shown}");
}

#[test]
fn content_type_keeps_only_a_plain_media_type() {
    use reqwest::header::HeaderValue;
    let read = |value: &str| content_type(Some(&HeaderValue::from_str(value).unwrap()));
    assert_eq!(content_type(None), "none");
    assert_eq!(read("Text/HTML; charset=utf-8"), "text/html");
    assert_eq!(read("application/json"), "application/json");
    assert_eq!(read("texto com espaco"), "unknown");
    assert_eq!(read(&"a".repeat(100)), "unknown");
}

#[tokio::test]
async fn a_post_without_a_body_says_its_length() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1.0/me/messages/x/permanentDelete"))
        .and(header("content-length", "0"))
        .respond_with(ResponseTemplate::new(204))
        .expect(1)
        .mount(&server)
        .await;
    let delete = GraphRequest {
        method: Method::POST,
        path: "me/messages/x/permanentDelete".into(),
        body: None,
    };
    let answer = client(&server).send(&token(), &delete).await.unwrap();
    assert_eq!(answer, Value::Null);
}
