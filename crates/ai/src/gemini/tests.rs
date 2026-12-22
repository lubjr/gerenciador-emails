use std::io::Write;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use triador_core::sensitive::Sensitive;
use wiremock::matchers::{header, header_exists, method, path};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::BODY_LIMIT;

const PATH: &str = "/v1/projects/triador-teste/locations/southamerica-east1/publishers/google/models/gemini-3.5-flash-lite:generateContent";
const KEY: &str = "chave-inventada-de-teste";
const SENDER: &str = "cobranca@provedora-inventada.example";
const SUBJECT: &str = "Fatura de teste com vencimento amanhã";
const BODY: &str = "Texto de exemplo da fatura inventada.";
const REASON: &str = "Cobrança da provedora, com vencimento próximo";

fn input() -> Input {
    Input::new(SENDER, SUBJECT, BODY).with_signals(["fala de cobrança"])
}

fn api_key() -> Credential {
    Credential::ApiKey(Sensitive::new(KEY.to_owned()))
}

async fn classifier(server: &MockServer, credential: Credential) -> GeminiClassifier {
    GeminiClassifier::with_endpoint(
        format!("{}{PATH}", server.uri()),
        Model::Flash35Lite,
        credential,
    )
    .unwrap()
}

/// A Vertex AI answer whose text is `text`.
fn vertex(text: &str, finish: &str) -> Value {
    json!({
        "candidates": [{
            "content": { "role": "model", "parts": [{ "text": text }] },
            "finishReason": finish,
        }],
        "usageMetadata": { "promptTokenCount": 700, "candidatesTokenCount": 40 },
    })
}

fn valid_answer() -> String {
    json!({
        "category": "importante",
        "confidence": 0.93,
        "reason": REASON,
        "kind": "dinheiro",
    })
    .to_string()
}

async fn answering(body: Value) -> MockServer {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(PATH))
        .respond_with(ResponseTemplate::new(200).set_body_json(body))
        .mount(&server)
        .await;
    server
}

async fn classify_with(body: Value) -> Classification {
    let server = answering(body).await;
    classifier(&server, api_key())
        .await
        .classify(&input())
        .await
        .unwrap()
}

/// The email data sent in the user turn of the request.
fn sent_email(request: &Request) -> Value {
    let body: Value = serde_json::from_slice(&request.body).unwrap();
    let text = body["contents"][0]["parts"][0]["text"].as_str().unwrap();
    let (_, data) = text.split_once('\n').unwrap();
    serde_json::from_str(data).unwrap()
}

#[tokio::test]
async fn a_valid_answer_is_read() {
    let classification = classify_with(vertex(&valid_answer(), "STOP")).await;
    assert_eq!(classification.category, Category::Importante);
    assert!((classification.confidence - 0.93).abs() < f64::EPSILON);
    assert_eq!(classification.reason, REASON);
    assert_eq!(classification.kind, EmailKind::Dinheiro);
    assert_eq!(classification.fallback, None);
    assert_eq!(
        classification.usage,
        TokenUsage {
            input: 700,
            output: 40,
            thinking: 0,
        }
    );
}

#[tokio::test]
async fn the_request_asks_for_the_schema_without_search_or_cache() {
    let server = answering(vertex(&valid_answer(), "STOP")).await;
    classifier(&server, api_key())
        .await
        .classify(&input())
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    let config = &body["generationConfig"];
    assert_eq!(config["responseMimeType"], "application/json");
    assert_eq!(
        config["responseSchema"]["required"],
        json!(["category", "confidence", "reason", "kind"])
    );
    assert_eq!(config["thinkingConfig"]["thinkingLevel"], "MINIMAL");
    assert!(body.get("tools").is_none(), "no web search");
    assert!(body.get("cachedContent").is_none(), "no cached content");
    let email = sent_email(&requests[0]);
    assert_eq!(email["remetente"], SENDER);
    assert_eq!(email["assunto"], SUBJECT);
    assert_eq!(email["inicio_do_texto"], BODY);
    assert_eq!(email["sinais"], json!(["fala de cobrança"]));
    assert_eq!(email["dominio_do_remetente"], "");
    assert_eq!(
        email["autenticacao"],
        json!({ "spf": "sem resultado", "dkim": "sem resultado" })
    );
}

/// A full email: a quoted reply, a signature and long numbers, from a
/// domain that failed SPF and passed DKIM.
fn full_facts() -> triador_core::facts::EmailFacts {
    use triador_core::facts::{EmailFacts, Status as Check};
    EmailFacts::builder()
        .sender(
            "Provedora Inventada",
            "cobranca@provedora-inventada.example",
        )
        .subject(SUBJECT)
        .text(
            "Sua fatura de R$ 89,90 vence amanhã.\n\
             Pague com o código de barras 23793.38128 60000.000003 00000.000400.\n\
             CPF do titular: 123.456.789-09\n\
             Atenciosamente,\n\
             Equipe Provedora\n\
             (11) 98765-4321\n\
             Em seg., 5 de jan. de 2027, Cliente escreveu:\n\
             > Quando vence a minha fatura?",
        )
        .spf(Check::Fail, "provedora-inventada.example")
        .dkim(Check::Pass, "provedora-inventada.example")
        .build()
}

#[tokio::test]
async fn m3_10_the_ai_gets_the_domain_and_authentication_and_only_the_snippet() {
    let server = answering(vertex(&valid_answer(), "STOP")).await;
    let input = Input::from_facts(&full_facts()).with_signals(["fala de cobrança"]);
    classifier(&server, api_key())
        .await
        .classify(&input)
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    let email = sent_email(&requests[0]);
    assert_eq!(
        email["remetente"],
        "Provedora Inventada <cobranca@provedora-inventada.example>"
    );
    assert_eq!(email["dominio_do_remetente"], "provedora-inventada.example");
    assert_eq!(
        email["autenticacao"],
        json!({ "spf": "reprovado", "dkim": "aprovado" })
    );
    assert_eq!(email["sinais"], json!(["fala de cobrança"]));
    let text = email["inicio_do_texto"].as_str().unwrap();
    assert!(text.chars().count() <= BODY_LIMIT);
    assert!(
        text.contains("Sua fatura de R$ 89,90 vence amanhã."),
        "{text}"
    );
    assert!(text.contains("[número]"), "{text}");
    for left_out in [
        "123.456.789-09",
        "23793",
        "98765",
        "Equipe Provedora",
        "Atenciosamente",
        "escreveu",
        "Quando vence",
    ] {
        assert!(!text.contains(left_out), "{left_out} was sent: {text}");
    }
    let body = String::from_utf8(requests[0].body.clone()).unwrap();
    assert!(body.contains("dominio_do_remetente"));
    assert!(!body.contains("123.456.789-09"));
}

#[tokio::test]
async fn m3_10_a_long_snippet_is_cut_after_masking() {
    use triador_core::facts::EmailFacts;
    let server = answering(vertex(&valid_answer(), "STOP")).await;
    let facts = EmailFacts::builder()
        .sender("", SENDER)
        .subject(SUBJECT)
        .text(&format!("{} conta 12345678", "a ".repeat(1000)))
        .build();
    let input = Input::from_facts(&facts);
    assert_eq!(input.sender().expose(), SENDER);
    classifier(&server, api_key())
        .await
        .classify(&input)
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    let text = sent_email(&requests[0])["inicio_do_texto"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(text.chars().count(), BODY_LIMIT);
    assert!(!text.contains("1234"));
}

#[tokio::test]
async fn the_api_key_goes_in_its_header() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(header("x-goog-api-key", KEY))
        .respond_with(ResponseTemplate::new(200).set_body_json(vertex(&valid_answer(), "STOP")))
        .expect(1)
        .mount(&server)
        .await;
    classifier(&server, api_key())
        .await
        .classify(&input())
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    assert!(
        !requests[0].url.as_str().contains(KEY),
        "never in the address"
    );
    assert!(requests[0].headers.get("authorization").is_none());
}

#[tokio::test]
async fn the_federated_token_goes_as_bearer() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(header("authorization", "Bearer token-federado-inventado"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vertex(&valid_answer(), "STOP")))
        .expect(1)
        .mount(&server)
        .await;
    let token = Credential::AccessToken(Sensitive::new("token-federado-inventado".to_owned()));
    classifier(&server, token)
        .await
        .classify(&input())
        .await
        .unwrap();
}

#[tokio::test]
async fn invalid_json_goes_to_take_a_look() {
    let classification = classify_with(vertex("{ categoria: importante", "STOP")).await;
    assert_eq!(classification.fallback, Some(Fallback::Unusable));
    assert_eq!(classification.category, Category::ValeUmaOlhada);
    assert_eq!(classification.usage.input, 700, "the tokens still count");
}

#[tokio::test]
async fn answers_that_break_the_schema_go_to_take_a_look() {
    let unknown_category = json!({
        "category": "urgente", "confidence": 0.9, "reason": "x", "kind": "dinheiro",
    });
    let out_of_range = json!({
        "category": "promocoes-e-avisos", "confidence": 1.7, "reason": "x", "kind": "promocao",
    });
    let empty_reason = json!({
        "category": "promocoes-e-avisos", "confidence": 0.9, "reason": " ", "kind": "promocao",
    });
    for answer in [unknown_category, out_of_range, empty_reason] {
        let classification = classify_with(vertex(&answer.to_string(), "STOP")).await;
        assert_eq!(
            classification.fallback,
            Some(Fallback::Unusable),
            "{answer}"
        );
        assert_eq!(classification.category, Category::ValeUmaOlhada);
    }
}

#[tokio::test]
async fn a_blocked_or_cut_answer_goes_to_take_a_look() {
    let blocked_email = json!({ "promptFeedback": { "blockReason": "SAFETY" } });
    let blocked_answer = json!({
        "candidates": [{ "finishReason": "SAFETY" }],
        "usageMetadata": { "promptTokenCount": 650 },
    });
    for (body, why) in [
        (blocked_email, Fallback::Blocked),
        (blocked_answer, Fallback::Blocked),
        (
            vertex(&valid_answer(), "PROHIBITED_CONTENT"),
            Fallback::Blocked,
        ),
        (vertex(&valid_answer(), "MAX_TOKENS"), Fallback::Unusable),
        (json!({ "unexpected": true }), Fallback::Unusable),
    ] {
        let classification = classify_with(body.clone()).await;
        assert_eq!(classification.fallback, Some(why), "{body}");
        assert_eq!(classification.category, Category::ValeUmaOlhada, "{body}");
    }
}

#[tokio::test]
async fn safety_filters_are_relaxed_only_when_asked() {
    let server = answering(vertex(&valid_answer(), "STOP")).await;
    let default = classifier(&server, api_key()).await;
    default.classify(&input()).await.unwrap();
    let relaxed = classifier(&server, api_key())
        .await
        .with_safety(SafetyFilters::OnlyHigh);
    relaxed.classify(&input()).await.unwrap();

    let requests = server.received_requests().await.unwrap();
    let first: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert!(first.get("safetySettings").is_none());
    let second: Value = serde_json::from_slice(&requests[1].body).unwrap();
    let settings = second["safetySettings"].as_array().unwrap();
    assert_eq!(settings.len(), 4);
    assert!(
        settings
            .iter()
            .all(|setting| setting["threshold"] == "BLOCK_ONLY_HIGH")
    );
}

#[tokio::test]
async fn thinking_parts_are_left_out() {
    let body = json!({
        "candidates": [{
            "content": { "parts": [
                { "text": "pensando...", "thought": true },
                { "text": valid_answer() },
            ]},
            "finishReason": "STOP",
        }],
    });
    assert_eq!(classify_with(body).await.fallback, None);
}

#[tokio::test]
async fn quota_errors_are_reported_with_the_wait() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "20")
                .set_body_json(json!({ "error": { "code": 429, "status": "RESOURCE_EXHAUSTED" } })),
        )
        .mount(&server)
        .await;
    let error = classifier(&server, api_key())
        .await
        .classify(&input())
        .await
        .unwrap_err();
    assert!(
        matches!(error, ClassifyError::QuotaExceeded { retry_after: Some(wait) } if wait == Duration::from_secs(20)),
        "{error:?}"
    );
}

#[tokio::test]
async fn other_errors_keep_only_the_status() {
    for (status, expected) in [
        (403, "CredentialRefused"),
        (401, "CredentialRefused"),
        (503, "Unavailable"),
        (400, "Status(400)"),
    ] {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(status).set_body_string(SUBJECT))
            .mount(&server)
            .await;
        let error = classifier(&server, api_key())
            .await
            .classify(&input())
            .await
            .unwrap_err();
        assert_eq!(format!("{error:?}"), expected);
        assert!(!error.to_string().contains(SUBJECT));
    }
}

#[tokio::test]
async fn an_unreachable_provider_is_unavailable() {
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let classifier = GeminiClassifier::with_endpoint(
        format!("http://127.0.0.1:{port}{PATH}"),
        Model::Flash35Lite,
        api_key(),
    )
    .unwrap();
    let error = classifier.classify(&input()).await.unwrap_err();
    assert!(matches!(error, ClassifyError::Unavailable), "{error:?}");
}

#[tokio::test]
async fn only_fifteen_hundred_characters_are_sent() {
    let server = answering(vertex(&valid_answer(), "STOP")).await;
    let long = "é".repeat(2000);
    let input = Input::new(SENDER, SUBJECT, &long);
    classifier(&server, api_key())
        .await
        .classify(&input)
        .await
        .unwrap();
    let requests = server.received_requests().await.unwrap();
    let sent = sent_email(&requests[0]);
    let text = sent["inicio_do_texto"].as_str().unwrap();
    assert_eq!(text.chars().count(), 1500);
}

#[tokio::test]
async fn the_older_model_turns_thinking_off() {
    let server = answering(vertex(&valid_answer(), "STOP")).await;
    GeminiClassifier::with_endpoint(
        format!("{}{PATH}", server.uri()),
        Model::Flash25Lite,
        api_key(),
    )
    .unwrap()
    .classify(&input())
    .await
    .unwrap();
    let requests = server.received_requests().await.unwrap();
    let body: Value = serde_json::from_slice(&requests[0].body).unwrap();
    assert_eq!(
        body["generationConfig"]["thinkingConfig"]["thinkingBudget"],
        0
    );
}

#[cfg(feature = "reference-model")]
#[tokio::test]
async fn the_reference_model_goes_to_its_own_address() {
    use crate::config::{GeminiConfig, Region};
    let config = GeminiConfig::new("triador-teste", Region::Us, Model::Flash25Lite).unwrap();
    let classifier =
        GeminiClassifier::reference(&config, ReferenceModel::Flash35, api_key()).unwrap();
    assert_eq!(
        classifier.endpoint,
        "https://aiplatform.us.rep.googleapis.com/v1/projects/triador-teste/locations/us/publishers/google/models/gemini-3.5-flash:generateContent"
    );
    assert_eq!(classifier.thinking, Thinking::MinimalLevel);
    assert!(format!("{classifier:?}").contains("gemini-3.5-flash"));
    assert_eq!(ReferenceModel::from_id("gemini-3.5-flash-lite"), None);
}

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Captured {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

/// Logs of every test in this crate, from the moment the first log test
/// starts. A global subscriber is used, because a per-thread one misses
/// lines that other threads already looked at.
fn captured_logs() -> &'static Captured {
    static CAPTURED: std::sync::OnceLock<Captured> = std::sync::OnceLock::new();
    CAPTURED.get_or_init(|| {
        let captured = Captured::default();
        let writer = captured.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();
        tracing::subscriber::set_global_default(subscriber).unwrap();
        tracing::callsite::rebuild_interest_cache();
        captured
    })
}

#[tokio::test]
async fn nothing_sent_or_received_reaches_the_log() {
    let captured = captured_logs();

    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(header_exists("x-goog-api-key"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vertex(&valid_answer(), "STOP")))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(200).set_body_json(vertex("não é JSON", "STOP")))
        .mount(&server)
        .await;
    let classifier = classifier(&server, api_key()).await;
    let first = classifier.classify(&input()).await.unwrap();
    let full = Input::from_facts(&full_facts());
    let second = classifier.classify(&full).await.unwrap();
    tracing::info!(?first, ?second, ?classifier, ?full, "end of test");

    let log = captured.text();
    assert!(log.contains("classified by the AI"), "{log}");
    assert!(log.contains("could not be used"), "{log}");
    for secret in [
        SENDER,
        SUBJECT,
        BODY,
        REASON,
        KEY,
        "não é JSON",
        "fala de cobrança",
        "provedora-inventada",
        "Provedora Inventada",
        "vence amanhã",
        "[número]",
    ] {
        assert!(!log.contains(secret), "{secret} reached the log:\n{log}");
    }
}
