//! The sign-in's secrets and the PKCE pair, made here rather than by an
//! OAuth crate (M2-14).
//!
//! Every secret hides its value from `Debug`, so none can reach a log by
//! accident.

use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

/// A token Microsoft Graph accepts for a while.
#[derive(Clone, PartialEq, Eq)]
pub struct AccessToken(String);

impl AccessToken {
    /// Wraps a token.
    pub fn new(token: String) -> Self {
        Self(token)
    }

    /// The token itself, only for the `Authorization` header.
    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken([hidden])")
    }
}

/// The long-lived token that gets new access tokens without the browser.
#[derive(Clone, PartialEq, Eq)]
pub struct RefreshToken(String);

impl RefreshToken {
    /// Wraps a token.
    pub fn new(token: String) -> Self {
        Self(token)
    }

    /// The token itself, only for the token endpoint and the vault.
    pub fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for RefreshToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RefreshToken([hidden])")
    }
}

/// A one-sign-in value: the state, the PKCE verifier or the code.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Secret(String);

impl Secret {
    pub(super) fn new(value: String) -> Self {
        Self(value)
    }

    /// 32 bytes from the system's secure random source, in base64url: 43
    /// characters, inside the 43 to 128 that PKCE allows (RFC 7636 4.1).
    pub(super) fn random() -> std::io::Result<Self> {
        let mut bytes = [0; 32];
        getrandom::fill(&mut bytes).map_err(std::io::Error::other)?;
        Ok(Self(URL_SAFE_NO_PAD.encode(bytes)))
    }

    pub(super) fn secret(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([hidden])")
    }
}

/// The PKCE challenge of `verifier`: its SHA-256 in base64url, without
/// padding (RFC 7636 4.2, method `S256`).
pub(super) fn challenge(verifier: &Secret) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.secret().as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_challenge_is_the_one_in_the_pkce_rfc() {
        // RFC 7636, appendix B.
        let verifier = Secret::new("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk".into());
        assert_eq!(
            challenge(&verifier),
            "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
        );
    }

    #[test]
    fn a_random_verifier_is_long_enough_and_url_safe() {
        let one = Secret::random().unwrap();
        let two = Secret::random().unwrap();
        assert_eq!(one.secret().len(), 43);
        assert!(
            one.secret()
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        );
        assert_ne!(one, two);
    }

    #[test]
    fn secrets_never_show_in_debug() {
        let text = format!(
            "{:?} {:?} {:?}",
            AccessToken::new("acesso-inventado".into()),
            RefreshToken::new("renovacao-inventada".into()),
            Secret::new("codigo-inventado".into())
        );
        assert!(!text.contains("inventad"), "{text}");
    }
}
