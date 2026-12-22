//! The app's database: where the file lives and where its key is kept.
//!
//! The key is made on the first start with the system's secure random source
//! and kept in the operating system's credential store (Windows Credential
//! Manager), never in a file (Arq 8, RNF04). The app and the owner's proof
//! tool use the same file and the same entry, so the app keeps syncing after
//! the proof.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use keyring_core::{CredentialStore, Entry};
use rusqlite::Connection;
use zeroize::Zeroizing;

use crate::cipher::{DatabaseKey, StoreError, open};
use crate::migrations::migrate;

const SERVICE: &str = "io.github.lubjr.triador";
const ACCOUNT: &str = "database-key";

/// The app's folder name, the same identifier Tauri uses for its own data.
const APP_FOLDER: &str = "io.github.lubjr.triador";
const FILE_NAME: &str = "triador.db";

/// Where the database key is kept between runs.
pub struct KeyVault {
    entry: Entry,
}

impl KeyVault {
    /// A vault in the given credential store.
    pub fn new(store: &Arc<CredentialStore>) -> Result<Self, StoreError> {
        let entry = Entry::new_in_store(store, SERVICE, ACCOUNT).map_err(StoreError::Vault)?;
        Ok(Self { entry })
    }

    /// A vault in the Windows Credential Manager.
    #[cfg(windows)]
    pub fn windows() -> Result<Self, StoreError> {
        let store: Arc<CredentialStore> =
            windows_native_keyring_store::Store::new().map_err(StoreError::Vault)?;
        Self::new(&store)
    }

    /// The saved key, if there is one.
    fn load(&self) -> Result<Option<DatabaseKey>, StoreError> {
        match self.entry.get_secret() {
            Ok(secret) => {
                let secret = Zeroizing::new(secret);
                let mut key = DatabaseKey::from_bytes([0; 32]);
                if secret.len() != key.0.len() {
                    return Err(StoreError::BadKey);
                }
                key.0.copy_from_slice(&secret);
                Ok(Some(key))
            }
            Err(keyring_core::Error::NoEntry) => Ok(None),
            Err(error) => Err(StoreError::Vault(error)),
        }
    }

    fn save(&self, key: &DatabaseKey) -> Result<(), StoreError> {
        self.entry.set_secret(&key.0).map_err(StoreError::Vault)
    }

    /// Removes the saved key. Nothing can read the old database after this.
    fn forget(&self) -> Result<(), StoreError> {
        match self.entry.delete_credential() {
            Ok(()) | Err(keyring_core::Error::NoEntry) => Ok(()),
            Err(error) => Err(StoreError::Vault(error)),
        }
    }
}

impl std::fmt::Debug for KeyVault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyVault").finish_non_exhaustive()
    }
}

/// A new key from the system's secure random source.
fn new_key() -> Result<DatabaseKey, StoreError> {
    let mut key = DatabaseKey::from_bytes([0; 32]);
    getrandom::fill(&mut key.0).map_err(StoreError::Random)?;
    Ok(key)
}

/// The app's database file, in its local data folder: on Windows,
/// `%LOCALAPPDATA%\io.github.lubjr.triador\triador.db`.
pub fn database_path() -> Result<PathBuf, StoreError> {
    let base = dirs::data_local_dir().ok_or(StoreError::NoDataDir)?;
    Ok(base.join(APP_FOLDER).join(FILE_NAME))
}

/// Opens the encrypted database at `path` with the key from the vault and
/// brings it to the latest schema.
///
/// On the first start there is neither file nor key: a new key is made,
/// saved in the vault, and only then is the file created, so a file never
/// exists without its key. If the file exists and the key does not, this
/// fails with [`StoreError::KeyMissing`] and leaves the file untouched: a
/// new key could never read it, and deleting it is the user's choice.
pub fn open_with_vault(path: &Path, vault: &KeyVault) -> Result<Connection, StoreError> {
    let key = match vault.load()? {
        Some(key) => key,
        None if path.exists() => return Err(StoreError::KeyMissing),
        None => {
            let key = new_key()?;
            vault.save(&key)?;
            key
        }
    };
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(StoreError::Io)?;
    }
    let mut connection = open(path, Some(&key))?;
    migrate(&mut connection)?;
    Ok(connection)
}

/// Deletes the database at `path` and then its key, as disconnecting the
/// account will (RF29). Missing pieces are skipped, so it can run twice.
///
/// The file goes first: a key without its file is harmless, and the next
/// start makes a new database with it.
pub fn delete_database(path: &Path, vault: &KeyVault) -> Result<(), StoreError> {
    let mut files = vec![path.to_path_buf()];
    for suffix in ["-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        files.push(PathBuf::from(name));
    }
    for file in files {
        match std::fs::remove_file(&file) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(StoreError::Io(error)),
        }
    }
    vault.forget()
}

#[cfg(test)]
mod tests;
