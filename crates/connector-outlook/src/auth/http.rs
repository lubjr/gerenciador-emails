//! Token requests to Microsoft's token endpoint, through reqwest with
//! rustls (RFC 6749 4.1.3 and 6).
//!
//! A refused request keeps only the OAuth error code, because the
//! description may echo the request, and no answer body ever goes into an
//! error, because it may hold a token.

use std::time::Duration;

use serde::Deserialize;
use url::Url;
use url::form_urlencoded::Serializer;

use super::AuthError;
use super::tokens::{AccessToken, RefreshToken};

/// A client that never follows redirects, so a token request never goes
/// anywhere but the token endpoint.
pub(super) fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("a client with no custom TLS settings always builds")
}

/// What a token endpoint gives back.
pub(super) struct TokenAnswer {
    pub(super) access: AccessToken,
    pub(super) refresh: Option<RefreshToken>,
    pub(super) expires_in: Option<Duration>,
}

#[derive(Deserialize)]
struct Granted {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
}

#[derive(Deserialize)]
struct Refused {
    error: String,
}

/// Posts `fields` as a form to `endpoint` and reads the answer.
pub(super) async fn request_token(
    client: &reqwest::Client,
    endpoint: &Url,
    fields: &[(&str, &str)],
) -> Result<TokenAnswer, AuthError> {
    let body = {
        let mut form = Serializer::new(String::new());
        for (name, value) in fields {
            form.append_pair(name, value);
        }
        form.finish()
    };
    let response = client
        .post(endpoint.clone())
        .header(
            reqwest::header::CONTENT_TYPE,
            "application/x-www-form-urlencoded",
        )
        .header(reqwest::header::ACCEPT, "application/json")
        .body(body)
        .send()
        .await
        .map_err(|error| AuthError::TokenUnreachable(error.without_url().to_string()))?;
    let status = response.status();
    let body = response
        .bytes()
        .await
        .map_err(|error| AuthError::TokenUnreachable(error.without_url().to_string()))?;
    if !status.is_success() {
        return Err(match serde_json::from_slice::<Refused>(&body) {
            Ok(refused) => AuthError::TokenRefused(refused.error),
            Err(_) => AuthError::BadTokenAnswer("not a token answer".into()),
        });
    }
    let granted: Granted = serde_json::from_slice(&body)
        .map_err(|_| AuthError::BadTokenAnswer("not a token answer".into()))?;
    if granted.access_token.is_empty() {
        return Err(AuthError::BadTokenAnswer("not a token answer".into()));
    }
    Ok(TokenAnswer {
        access: AccessToken::new(granted.access_token),
        refresh: granted
            .refresh_token
            .filter(|token| !token.is_empty())
            .map(RefreshToken::new),
        expires_in: granted.expires_in.map(Duration::from_secs),
    })
}
