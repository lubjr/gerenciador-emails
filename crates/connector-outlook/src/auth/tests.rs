//! Sign-in against a fake Microsoft server. No real account, no real token.

use std::sync::{Arc, Mutex};

use keyring_core::CredentialStore;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;

const TOKEN_PATH: &str = "/consumers/oauth2/v2.0/token";

fn config(server: &MockServer) -> AuthConfig {
    AuthConfig {
        client_id: "test-client".into(),
        authority: Url::parse(&format!("{}/consumers/", server.uri())).unwrap(),
    }
}

fn store() -> Arc<CredentialStore> {
    keyring_core::mock::Store::new().unwrap()
}

/// A token answer without a new refresh token, as when Microsoft does not
/// rotate it.
fn access_only(access: &str, expires_in: u64) -> ResponseTemplate {
    ResponseTemplate::new(200).set_body_json(serde_json::json!({
        "token_type": "Bearer",
        "access_token": access,
        "expires_in": expires_in,
        "scope": SCOPES.join(" "),
    }))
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

/// Plays the browser: reads the sign-in URL and comes back to the loopback
/// address with `code`, echoing the state or sending `state` instead.
fn browser(
    code: &'static str,
    state: Option<&'static str>,
) -> impl FnOnce(&Url) -> std::io::Result<()> {
    move |url: &Url| {
        let value = |name: &str| {
            url.query_pairs()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.into_owned())
                .unwrap()
        };
        let redirect = value("redirect_uri");
        let state = state.map_or_else(|| value("state"), str::to_owned);
        tokio::spawn(async move {
            let _ = reqwest::get(format!("{redirect}/?code={code}&state={state}")).await;
        });
        Ok(())
    }
}

async fn signed_in(server: &MockServer, vault: RefreshTokenVault, expires_in: u64) -> Session {
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .and(body_string_contains("grant_type=authorization_code"))
        .respond_with(tokens("access-one", "refresh-one", expires_in))
        .mount(server)
        .await;
    sign_in(&config(server), vault, browser("code-one", None))
        .await
        .unwrap()
}

#[test]
fn default_authority_is_personal_accounts_only() {
    let config: AuthConfig = serde_json::from_str(r#"{ "client_id": "abc" }"#).unwrap();

    assert_eq!(
        config.authority.as_str(),
        "https://login.microsoftonline.com/consumers/"
    );
}

#[tokio::test]
async fn sign_in_page_asks_for_the_exact_scopes_with_pkce() {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(None));
    let record = Arc::clone(&seen);
    let open = move |url: &Url| {
        *record.lock().unwrap() = Some(url.clone());
        browser("code-one", None)(url)
    };
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(tokens("access-one", "refresh-one", 3600))
        .mount(&server)
        .await;

    sign_in(
        &config(&server),
        RefreshTokenVault::new(&store()).unwrap(),
        open,
    )
    .await
    .unwrap();

    let url = seen.lock().unwrap().clone().unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(url.path(), "/consumers/oauth2/v2.0/authorize");
    assert_eq!(query["scope"], "Mail.ReadWrite offline_access User.Read");
    assert_eq!(query["code_challenge_method"], "S256");
    assert!(query["redirect_uri"].starts_with("http://127.0.0.1:"));
}

#[tokio::test]
async fn the_verifier_sent_with_the_code_matches_the_challenge_of_the_sign_in_page() {
    let server = MockServer::start().await;
    let seen = Arc::new(Mutex::new(None));
    let record = Arc::clone(&seen);
    let open = move |url: &Url| {
        *record.lock().unwrap() = Some(url.clone());
        browser("code-one", None)(url)
    };
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(tokens("access-one", "refresh-one", 3600))
        .mount(&server)
        .await;

    sign_in(
        &config(&server),
        RefreshTokenVault::new(&store()).unwrap(),
        open,
    )
    .await
    .unwrap();

    let url = seen.lock().unwrap().clone().unwrap();
    let page: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    let requests = server.received_requests().await.unwrap();
    let form: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(&requests[0].body)
            .into_owned()
            .collect();
    let verifier = tokens::Secret::new(form["code_verifier"].clone());
    assert_eq!(page["code_challenge"], tokens::challenge(&verifier));
    assert_eq!(page["response_type"], "code");
    assert_eq!(page["client_id"], "test-client");
    assert_eq!(form["redirect_uri"], page["redirect_uri"]);
    assert_eq!(form["code"], "code-one");
    assert!(page["state"].len() >= 22);
}

#[tokio::test]
async fn an_answer_that_is_not_a_token_never_shows_its_body() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(200).set_body_string("access_token=segredo-inventado"))
        .mount(&server)
        .await;

    let result = Session::resume(&config(&server), vault_with_saved_token()).await;

    let Err(error) = result else {
        panic!("a body that is not JSON was taken as a token");
    };
    assert!(matches!(error, AuthError::BadTokenAnswer(_)));
    assert!(!error.to_string().contains("segredo"), "{error}");
}

#[tokio::test]
async fn sign_in_exchanges_the_code_and_keeps_the_refresh_token() {
    let server = MockServer::start().await;
    let store = store();
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .and(body_string_contains("code=code-one"))
        .and(body_string_contains("code_verifier="))
        .and(body_string_contains("client_id=test-client"))
        .respond_with(tokens("access-one", "refresh-one", 3600))
        .expect(1)
        .mount(&server)
        .await;

    let mut session = sign_in(
        &config(&server),
        RefreshTokenVault::new(&store).unwrap(),
        browser("code-one", None),
    )
    .await
    .unwrap();

    assert_eq!(session.access_token().await.unwrap().secret(), "access-one");
    let saved = RefreshTokenVault::new(&store).unwrap().load().unwrap();
    assert_eq!(saved.unwrap().secret(), "refresh-one");
}

#[tokio::test]
async fn answer_with_another_state_is_refused() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(tokens("access-one", "refresh-one", 3600))
        .expect(0)
        .mount(&server)
        .await;

    let result = sign_in(
        &config(&server),
        RefreshTokenVault::new(&store()).unwrap(),
        browser("code-one", Some("forged-state")),
    )
    .await;

    assert!(matches!(result, Err(AuthError::StateMismatch)));
}

#[tokio::test]
async fn refusing_on_the_sign_in_page_is_reported() {
    let server = MockServer::start().await;
    let refuse = |url: &Url| {
        let state = url
            .query_pairs()
            .find(|(key, _)| key == "state")
            .map(|(_, value)| value.into_owned())
            .unwrap();
        let redirect = url
            .query_pairs()
            .find(|(key, _)| key == "redirect_uri")
            .map(|(_, value)| value.into_owned())
            .unwrap();
        tokio::spawn(async move {
            let _ = reqwest::get(format!("{redirect}/?error=access_denied&state={state}")).await;
        });
        Ok(())
    };

    let result = sign_in(
        &config(&server),
        RefreshTokenVault::new(&store()).unwrap(),
        refuse,
    )
    .await;

    assert!(matches!(result, Err(AuthError::Denied(code)) if code == "access_denied"));
}

#[tokio::test]
async fn expiring_access_token_is_refreshed_and_the_new_refresh_token_kept() {
    let server = MockServer::start().await;
    let store = store();
    let mut session = signed_in(&server, RefreshTokenVault::new(&store).unwrap(), 0).await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .and(body_string_contains("grant_type=refresh_token"))
        .and(body_string_contains("refresh_token=refresh-one"))
        .respond_with(tokens("access-two", "refresh-two", 3600))
        .expect(1)
        .mount(&server)
        .await;

    assert_eq!(session.access_token().await.unwrap().secret(), "access-two");
    // Still valid now, so no second refresh.
    assert_eq!(session.access_token().await.unwrap().secret(), "access-two");
    let saved = RefreshTokenVault::new(&store).unwrap().load().unwrap();
    assert_eq!(saved.unwrap().secret(), "refresh-two");
}

#[tokio::test]
async fn resume_uses_the_saved_refresh_token() {
    let server = MockServer::start().await;
    let store = store();
    let vault = RefreshTokenVault::new(&store).unwrap();
    vault
        .save(&RefreshToken::new("refresh-saved".into()))
        .unwrap();
    Mock::given(method("POST"))
        .and(body_string_contains("refresh_token=refresh-saved"))
        .respond_with(tokens("access-two", "refresh-two", 3600))
        .mount(&server)
        .await;

    let mut session = Session::resume(&config(&server), vault).await.unwrap();

    assert_eq!(session.access_token().await.unwrap().secret(), "access-two");
}

#[tokio::test]
async fn resume_keeps_the_saved_refresh_token_when_no_new_one_comes() {
    let server = MockServer::start().await;
    let store = store();
    let vault = RefreshTokenVault::new(&store).unwrap();
    vault
        .save(&RefreshToken::new("refresh-saved".into()))
        .unwrap();
    Mock::given(method("POST"))
        .and(body_string_contains("refresh_token=refresh-saved"))
        .respond_with(access_only("access-two", 0))
        .expect(2)
        .mount(&server)
        .await;

    let mut session = Session::resume(&config(&server), vault).await.unwrap();
    // Expired at once, so this refreshes again with the same saved token.
    session.access_token().await.unwrap();

    let saved = RefreshTokenVault::new(&store).unwrap().load().unwrap();
    assert_eq!(saved.unwrap().secret(), "refresh-saved");
}

#[tokio::test]
async fn refresh_without_a_new_refresh_token_keeps_the_old_one() {
    let server = MockServer::start().await;
    let store = store();
    let mut session = signed_in(&server, RefreshTokenVault::new(&store).unwrap(), 0).await;
    Mock::given(method("POST"))
        .and(body_string_contains("grant_type=refresh_token"))
        .and(body_string_contains("refresh_token=refresh-one"))
        .respond_with(access_only("access-two", 0))
        .expect(2)
        .mount(&server)
        .await;

    assert_eq!(session.access_token().await.unwrap().secret(), "access-two");
    // Still expiring, so the old refresh token is used once more.
    session.access_token().await.unwrap();

    let saved = RefreshTokenVault::new(&store).unwrap().load().unwrap();
    assert_eq!(saved.unwrap().secret(), "refresh-one");
}

#[tokio::test]
async fn sign_in_without_a_refresh_token_is_an_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(access_only("access-one", 3600))
        .mount(&server)
        .await;

    let result = sign_in(
        &config(&server),
        RefreshTokenVault::new(&store()).unwrap(),
        browser("code-one", None),
    )
    .await;

    assert!(matches!(result, Err(AuthError::BadTokenAnswer(_))));
}

#[tokio::test]
async fn resume_without_a_saved_token_asks_to_sign_in() {
    let server = MockServer::start().await;
    let vault = RefreshTokenVault::new(&store()).unwrap();

    let result = Session::resume(&config(&server), vault).await;

    assert!(matches!(result, Err(AuthError::NotSignedIn)));
}

#[test]
fn sign_in_future_can_move_between_threads() {
    fn assert_send<T: Send>(_: &T) {}
    let config = AuthConfig {
        client_id: "x".into(),
        authority: default_authority(),
    };
    let future = sign_in(
        &config,
        RefreshTokenVault::new(&store()).unwrap(),
        open_in_browser,
    );
    assert_send(&future);
}

fn vault_with_saved_token() -> RefreshTokenVault {
    let vault = RefreshTokenVault::new(&store()).unwrap();
    vault
        .save(&RefreshToken::new("refresh-saved".into()))
        .unwrap();
    vault
}

#[tokio::test]
async fn refused_token_keeps_the_server_code() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(TOKEN_PATH))
        .respond_with(ResponseTemplate::new(400).set_body_json(serde_json::json!({
            "error": "invalid_client",
            "error_description": "invented description",
        })))
        .mount(&server)
        .await;

    let result = Session::resume(&config(&server), vault_with_saved_token()).await;

    assert!(matches!(result, Err(AuthError::TokenRefused(code)) if code == "invalid_client"));
}

#[tokio::test]
async fn token_endpoint_out_of_reach_is_told_apart() {
    // A port that was free a moment ago and has nobody listening now.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let config = AuthConfig {
        client_id: "test-client".into(),
        authority: Url::parse(&format!("http://127.0.0.1:{port}/consumers/")).unwrap(),
    };

    let result = Session::resume(&config, vault_with_saved_token()).await;

    assert!(matches!(result, Err(AuthError::TokenUnreachable(_))));
}

#[tokio::test]
async fn a_saved_session_resumes_once_on_first_use() {
    let server = MockServer::start().await;
    let store = store();
    RefreshTokenVault::new(&store)
        .unwrap()
        .save(&RefreshToken::new("refresh-saved".into()))
        .unwrap();
    Mock::given(method("POST"))
        .and(body_string_contains("refresh_token=refresh-saved"))
        .respond_with(tokens("access-two", "refresh-two", 3600))
        .expect(1)
        .mount(&server)
        .await;
    let saved = SavedSession::new(config(&server), &store);

    assert!(saved.is_saved().unwrap());
    assert_eq!(saved.access_token().await.unwrap().secret(), "access-two");
    assert_eq!(saved.access_token().await.unwrap().secret(), "access-two");
}

#[tokio::test]
async fn a_saved_session_tries_again_after_the_endpoint_was_unreachable() {
    let server = MockServer::start().await;
    let store = store();
    RefreshTokenVault::new(&store)
        .unwrap()
        .save(&RefreshToken::new("refresh-saved".into()))
        .unwrap();
    let mut unreachable = config(&server);
    // Nothing listens on port 9 of this machine.
    unreachable.authority = Url::parse("http://127.0.0.1:9/consumers/").unwrap();
    let saved = SavedSession::new(unreachable, &store);

    let offline = saved.access_token().await;
    assert!(matches!(offline, Err(AuthError::TokenUnreachable(_))));

    let back = SavedSession {
        config: config(&server),
        ..saved
    };
    Mock::given(method("POST"))
        .respond_with(tokens("access-two", "refresh-two", 3600))
        .mount(&server)
        .await;
    assert_eq!(back.access_token().await.unwrap().secret(), "access-two");
}

#[tokio::test]
async fn a_saved_session_without_a_sign_in_asks_for_one() {
    let server = MockServer::start().await;
    let saved = SavedSession::new(config(&server), &store());

    assert!(!saved.is_saved().unwrap());
    assert!(matches!(
        saved.access_token().await,
        Err(AuthError::NotSignedIn)
    ));
}
