//! How the Gemini provider proves who it is (Arq 7.3, 15 T2).
//!
//! In the app, a Vertex AI API key put in the Windows Credential Manager at
//! install time. In the manual eval run in CI, a short-lived access token
//! from GitHub's identity federation, with no key kept anywhere. Neither is
//! ever in the binary, the repository or a log.

use std::sync::Arc;

use keyring_core::{CredentialStore, Entry};
use triador_core::sensitive::Sensitive;

const SERVICE: &str = "io.github.lubjr.triador";
const ACCOUNT: &str = "vertex-api-key";

/// A credential for Vertex AI.
#[derive(Debug, Clone)]
pub enum Credential {
    /// A Vertex AI API key, sent in the `x-goog-api-key` header.
    ApiKey(Sensitive<String>),
    /// An OAuth access token, such as the one GitHub's identity federation
    /// gives the CI, sent as a bearer token.
    AccessToken(Sensitive<String>),
}

/// Where the app keeps the Vertex AI API key.
pub struct ApiKeyVault {
    entry: Entry,
}

impl ApiKeyVault {
    /// A vault in the given credential store.
    pub fn new(store: &Arc<CredentialStore>) -> Result<Self, VaultError> {
        let entry = Entry::new_in_store(store, SERVICE, ACCOUNT).map_err(VaultError)?;
        Ok(Self { entry })
    }

    /// A vault in the Windows Credential Manager.
    #[cfg(windows)]
    pub fn windows() -> Result<Self, VaultError> {
        let store: Arc<CredentialStore> =
            windows_native_keyring_store::Store::new().map_err(VaultError)?;
        Self::new(&store)
    }

    /// The API key put there at install time, if any.
    pub fn load(&self) -> Result<Option<Credential>, VaultError> {
        match self.entry.get_password() {
            Ok(key) if key.trim().is_empty() => Ok(None),
            Ok(key) => Ok(Some(Credential::ApiKey(Sensitive::new(
                key.trim().to_owned(),
            )))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(VaultError(error)),
        }
    }
}

impl std::fmt::Debug for ApiKeyVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ApiKeyVault").finish_non_exhaustive()
    }
}

/// The credential store could not be read.
#[derive(Debug)]
pub struct VaultError(keyring_core::Error);

impl std::fmt::Display for VaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the credential store could not be read")
    }
}

impl std::error::Error for VaultError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> Arc<CredentialStore> {
        keyring_core::mock::Store::new().unwrap()
    }

    #[test]
    fn no_key_means_none() {
        let vault = ApiKeyVault::new(&store()).unwrap();
        assert!(vault.load().unwrap().is_none());
    }

    #[test]
    fn the_saved_key_is_loaded_and_hidden() {
        let store = store();
        Entry::new_in_store(&store, SERVICE, ACCOUNT)
            .unwrap()
            .set_password("chave-inventada-para-teste\n")
            .unwrap();
        let vault = ApiKeyVault::new(&store).unwrap();
        let Some(Credential::ApiKey(key)) = vault.load().unwrap() else {
            panic!("expected an API key");
        };
        assert_eq!(key.expose(), "chave-inventada-para-teste");
        assert!(!format!("{:?}", Credential::ApiKey(key)).contains("inventada"));
    }
}
