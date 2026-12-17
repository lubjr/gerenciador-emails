//! Runs in its own process so the log subscriber sees every line: with other
//! tests on other threads, tracing may switch a log line off before this test
//! starts listening.

use std::io::Write;
use std::sync::{Arc, Mutex};

use triador_connector_outlook::auth::{AuthConfig, RefreshTokenVault, SCOPES, sign_in};
use url::Url;
use wiremock::matchers::{body_string_contains, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[derive(Clone, Default)]
struct Logs(Arc<Mutex<Vec<u8>>>);

impl Write for Logs {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn tokens(access: &str, refresh: &str, expires_in: u64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "token_type": "Bearer",
        "access_token": access,
        "refresh_token": refresh,
        "expires_in": expires_in,
        "scope": SCOPES.join(" "),
    }))
}

#[tokio::test]
async fn tokens_never_reach_the_logs() {
    let logs = Logs::default();
    let writer = logs.clone();
    tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .init();
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("grant_type=authorization_code"))
        .respond_with(tokens("access-one", "refresh-one", 0))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(body_string_contains("grant_type=refresh_token"))
        .respond_with(tokens("access-two", "refresh-two", 3600))
        .mount(&server)
        .await;
    let config = AuthConfig {
        client_id: "test-client".into(),
        authority: Url::parse(&format!("{}/consumers/", server.uri())).unwrap(),
    };
    let store: Arc<keyring_core::CredentialStore> = keyring_core::mock::Store::new().unwrap();
    let vault = RefreshTokenVault::new(&store).unwrap();
    let browser = |url: &Url| {
        let value = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
                .unwrap()
        };
        let back = format!(
            "{}/?code=code-one&state={}",
            value("redirect_uri"),
            value("state")
        );
        tokio::spawn(async move {
            let _ = reqwest::get(back).await;
        });
        Ok(())
    };

    let mut session = sign_in(&config, vault, browser).await.unwrap();
    session.access_token().await.unwrap();

    let written = String::from_utf8(logs.0.lock().unwrap().clone()).unwrap();
    let shown = format!("{written}{session:?}");
    assert!(written.contains("signed in"));
    assert!(written.contains("access token refreshed"));
    for secret in [
        "code-one",
        "access-one",
        "refresh-one",
        "access-two",
        "refresh-two",
    ] {
        assert!(!shown.contains(secret), "{secret} leaked");
    }
}
