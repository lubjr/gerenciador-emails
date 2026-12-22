//! Sign-in to a personal Microsoft account with the authorization code flow
//! and PKCE (RF01, Arq 5.1, 15 T1).
//!
//! The default browser opens Microsoft's page, the answer comes back to
//! `127.0.0.1`, and the refresh token goes to the credential store. No token
//! is ever written to a file or a log.

mod http;
mod loopback;
mod vault;

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

use keyring_core::CredentialStore;

use oauth2::basic::{BasicClient, BasicRequestTokenError, BasicTokenResponse};
use oauth2::{
    AccessToken, AuthType, AuthUrl, ClientId, CsrfToken, EndpointNotSet, EndpointSet,
    PkceCodeChallenge, RedirectUrl, RefreshToken, RequestTokenError, Scope, TokenResponse,
    TokenUrl,
};
use serde::Deserialize;
use url::Url;

use loopback::Loopback;
pub use vault::RefreshTokenVault;

/// Exactly what the app asks for, and nothing else (RNF05).
pub const SCOPES: [&str; 3] = ["Mail.ReadWrite", "offline_access", "User.Read"];

/// How long the sign-in page may stay open before giving up.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// An access token this close to expiring is refreshed before use.
const REFRESH_MARGIN: Duration = Duration::from_secs(60);

/// Sign-in settings, read from the app's configuration.
#[derive(Clone, Debug, Deserialize)]
pub struct AuthConfig {
    /// The app's client id in Microsoft Entra. Not a secret, but it lives in
    /// configuration, not in code.
    pub client_id: String,
    /// Personal accounts only (`/consumers`) unless a test points it at a
    /// fake server.
    #[serde(default = "default_authority")]
    pub authority: Url,
}

fn default_authority() -> Url {
    Url::parse("https://login.microsoftonline.com/consumers/").expect("constant URL is valid")
}

/// Why signing in or getting a token failed.
#[derive(Debug)]
#[non_exhaustive]
pub enum AuthError {
    /// The sign-in page answered with an error, such as `access_denied`.
    Denied(String),
    /// The answer carried another state: it is not from this sign-in.
    StateMismatch,
    /// The answer came back without a code.
    BadRedirect,
    /// Nobody finished the sign-in page in time.
    TimedOut,
    /// Nothing is saved: the user has to sign in.
    NotSignedIn,
    /// The token endpoint answered with this OAuth error code, such as
    /// `invalid_grant`. Only the code: the description may echo the request.
    TokenRefused(String),
    /// The token endpoint could not be reached.
    TokenUnreachable(String),
    /// The token endpoint answered something that is not a usable token.
    BadTokenAnswer(String),
    /// The sign-in authority in the configuration is not a valid URL.
    InvalidAuthority,
    /// The credential store failed.
    Vault(keyring_core::Error),
    /// The local address or the browser failed.
    Io(std::io::Error),
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Denied(code) => write!(f, "the sign-in was refused ({code})"),
            Self::StateMismatch => f.write_str("the sign-in answer is not from this sign-in"),
            Self::BadRedirect => f.write_str("the sign-in answer has no code"),
            Self::TimedOut => f.write_str("the sign-in was not finished in time"),
            Self::NotSignedIn => f.write_str("no account is signed in"),
            Self::TokenRefused(code) => write!(f, "the token request was refused ({code})"),
            Self::TokenUnreachable(reason) => {
                write!(f, "the token endpoint could not be reached: {reason}")
            }
            Self::BadTokenAnswer(reason) => write!(f, "the token answer is not usable: {reason}"),
            Self::InvalidAuthority => f.write_str("the sign-in authority is not a valid URL"),
            Self::Vault(error) => write!(f, "the credential store failed: {error}"),
            Self::Io(error) => write!(f, "the sign-in could not run: {error}"),
        }
    }
}

impl std::error::Error for AuthError {}

impl From<BasicRequestTokenError<reqwest::Error>> for AuthError {
    fn from(error: BasicRequestTokenError<reqwest::Error>) -> Self {
        match error {
            // Only the error code: the description may echo the request.
            RequestTokenError::ServerResponse(response) => {
                Self::TokenRefused(response.error().to_string())
            }
            RequestTokenError::Request(error) => {
                Self::TokenUnreachable(error.without_url().to_string())
            }
            // Not the body: it may hold a token.
            RequestTokenError::Parse(..) => Self::BadTokenAnswer("not a token answer".into()),
            RequestTokenError::Other(reason) => Self::BadTokenAnswer(reason),
        }
    }
}

type Client = BasicClient<EndpointSet, EndpointNotSet, EndpointNotSet, EndpointNotSet, EndpointSet>;

fn oauth_client(config: &AuthConfig) -> Result<Client, AuthError> {
    let endpoint = |path: &str| {
        config
            .authority
            .join(path)
            .map(|url| url.to_string())
            .map_err(|_| AuthError::InvalidAuthority)
    };
    Ok(BasicClient::new(ClientId::new(config.client_id.clone()))
        .set_auth_type(AuthType::RequestBody)
        .set_auth_uri(AuthUrl::new(endpoint("oauth2/v2.0/authorize")?).expect("joined URL"))
        .set_token_uri(TokenUrl::new(endpoint("oauth2/v2.0/token")?).expect("joined URL")))
}

/// Opens `url` in the default browser.
pub fn open_in_browser(url: &Url) -> std::io::Result<()> {
    webbrowser::open(url.as_str())
}

/// Signs in through the browser and keeps the refresh token in `vault`.
///
/// `open` shows the sign-in page; pass [`open_in_browser`] in the app.
pub async fn sign_in(
    config: &AuthConfig,
    vault: RefreshTokenVault,
    open: impl FnOnce(&Url) -> std::io::Result<()>,
) -> Result<Session, AuthError> {
    let loopback = Loopback::bind().await?;
    let redirect = RedirectUrl::new(loopback.redirect_uri()?).expect("loopback URL is valid");
    let client = oauth_client(config)?.set_redirect_uri(redirect);
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state) = client
        .authorize_url(CsrfToken::new_random)
        .add_scopes(SCOPES.map(|scope| Scope::new(scope.into())))
        .set_pkce_challenge(challenge)
        .url();

    tracing::info!("sign-in started");
    open(&url).map_err(AuthError::Io)?;
    let code = tokio::time::timeout(SIGN_IN_TIMEOUT, loopback.wait_for_code(&state))
        .await
        .map_err(|_| AuthError::TimedOut)??;

    let http = http::client();
    let response = client
        .exchange_code(code)
        .set_pkce_verifier(verifier)
        .request_async(&http::send(&http))
        .await?;
    let session = Session::start(client, http, vault, &response, None)?;
    tracing::info!("signed in");
    Ok(session)
}

/// A signed-in account: hands out a valid access token, refreshing it when
/// it is about to expire.
pub struct Session {
    client: Client,
    http: reqwest::Client,
    vault: RefreshTokenVault,
    access: AccessToken,
    refresh: RefreshToken,
    expires_at: Instant,
}

impl Session {
    /// Picks up the account saved by an earlier sign-in, without the browser.
    pub async fn resume(config: &AuthConfig, vault: RefreshTokenVault) -> Result<Self, AuthError> {
        let refresh = vault.load()?.ok_or(AuthError::NotSignedIn)?;
        let client = oauth_client(config)?;
        let http = http::client();
        let response = client
            .exchange_refresh_token(&refresh)
            .request_async(&http::send(&http))
            .await?;
        Self::start(client, http, vault, &response, Some(refresh))
    }

    /// `previous` is the refresh token just used, kept when Microsoft does
    /// not send a new one. Only a new one is written to the vault.
    fn start(
        client: Client,
        http: reqwest::Client,
        vault: RefreshTokenVault,
        response: &BasicTokenResponse,
        previous: Option<RefreshToken>,
    ) -> Result<Self, AuthError> {
        let refresh = match response.refresh_token() {
            Some(refresh) => {
                vault.save(refresh)?;
                refresh.clone()
            }
            None => previous
                .ok_or_else(|| AuthError::BadTokenAnswer("no refresh token was returned".into()))?,
        };
        Ok(Self {
            client,
            http,
            vault,
            access: response.access_token().clone(),
            refresh,
            expires_at: expiry(response),
        })
    }

    /// A valid access token, refreshed first when it is about to expire.
    pub async fn access_token(&mut self) -> Result<&AccessToken, AuthError> {
        if Instant::now() + REFRESH_MARGIN >= self.expires_at {
            let response = self
                .client
                .exchange_refresh_token(&self.refresh)
                .request_async(&http::send(&self.http))
                .await?;
            // Microsoft may rotate the refresh token: keep the newest.
            if let Some(refresh) = response.refresh_token() {
                self.vault.save(refresh)?;
                self.refresh = refresh.clone();
            }
            self.access = response.access_token().clone();
            self.expires_at = expiry(&response);
            tracing::info!("access token refreshed");
        }
        Ok(&self.access)
    }
}

fn expiry(response: &BasicTokenResponse) -> Instant {
    Instant::now() + response.expires_in().unwrap_or_default()
}

/// The account saved by an earlier sign-in, picked up on first use.
///
/// While the token endpoint cannot be reached, each use tries again, so an
/// app started without a connection signs in once it is back. A refused
/// token is not tried again until the next use either, and the caller
/// decides when that is.
pub struct SavedSession {
    config: AuthConfig,
    store: Arc<CredentialStore>,
    session: tokio::sync::Mutex<Option<Session>>,
}

impl SavedSession {
    /// The account saved in `store`, not resumed yet.
    pub fn new(config: AuthConfig, store: &Arc<CredentialStore>) -> Self {
        Self {
            config,
            store: Arc::clone(store),
            session: tokio::sync::Mutex::new(None),
        }
    }

    /// The account saved in the Windows Credential Manager.
    #[cfg(windows)]
    pub fn windows(config: AuthConfig) -> Result<Self, AuthError> {
        let store: Arc<CredentialStore> =
            windows_native_keyring_store::Store::new().map_err(AuthError::Vault)?;
        Ok(Self::new(config, &store))
    }

    /// Whether a sign-in is saved at all. Without one, nothing should run.
    pub fn is_saved(&self) -> Result<bool, AuthError> {
        RefreshTokenVault::new(&self.store)?.is_saved()
    }

    /// A valid access token, resuming the saved account first if needed.
    pub async fn access_token(&self) -> Result<AccessToken, AuthError> {
        let mut session = self.session.lock().await;
        if session.is_none() {
            let vault = RefreshTokenVault::new(&self.store)?;
            *session = Some(Session::resume(&self.config, vault).await?);
        }
        let Some(session) = session.as_mut() else {
            return Err(AuthError::NotSignedIn);
        };
        session.access_token().await.cloned()
    }
}

impl fmt::Debug for SavedSession {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedSession").finish_non_exhaustive()
    }
}

impl fmt::Debug for Session {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Session").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
