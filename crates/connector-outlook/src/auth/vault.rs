//! The refresh token lives only in the operating system's credential store
//! (Windows Credential Manager), never in a file (RNF04, Arq 5.1).

use std::sync::Arc;

use super::tokens::RefreshToken;
use keyring_core::{CredentialStore, Entry};

use super::AuthError;

const SERVICE: &str = "io.github.lubjr.triador";
const ACCOUNT: &str = "outlook-refresh-token";

/// Where the refresh token is kept between runs.
pub struct RefreshTokenVault {
    entry: Entry,
}

impl RefreshTokenVault {
    /// A vault in the given credential store.
    pub fn new(store: &Arc<CredentialStore>) -> Result<Self, AuthError> {
        let entry = Entry::new_in_store(store, SERVICE, ACCOUNT).map_err(AuthError::Vault)?;
        Ok(Self { entry })
    }

    /// A vault in the Windows Credential Manager.
    #[cfg(windows)]
    pub fn windows() -> Result<Self, AuthError> {
        let store: Arc<CredentialStore> =
            windows_native_keyring_store::Store::new().map_err(AuthError::Vault)?;
        Self::new(&store)
    }

    /// Whether a sign-in is saved, without reading the token out.
    pub fn is_saved(&self) -> Result<bool, AuthError> {
        Ok(self.load()?.is_some())
    }

    /// The refresh token saved by the last sign-in, if any.
    pub(crate) fn load(&self) -> Result<Option<RefreshToken>, AuthError> {
        match self.entry.get_password() {
            Ok(token) => Ok(Some(RefreshToken::new(token))),
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(AuthError::Vault(error)),
        }
    }

    pub(crate) fn save(&self, token: &RefreshToken) -> Result<(), AuthError> {
        self.entry
            .set_password(token.secret())
            .map_err(AuthError::Vault)
    }

    /// Removes the saved refresh token, so the next start asks to sign in.
    pub fn forget(&self) -> Result<(), AuthError> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(AuthError::Vault(error)),
        }
    }
}

impl std::fmt::Debug for RefreshTokenVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RefreshTokenVault").finish_non_exhaustive()
    }
}
