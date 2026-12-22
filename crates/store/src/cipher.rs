//! Opening the database, encrypted or not.

use std::fmt;
use std::path::Path;
use std::sync::Once;

use rusqlite::Connection;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

/// The page cache of every connection: 8 MB, set as a negative size in KiB.
/// SQLite's default of 2 MB made encrypted searches four to seven times
/// slower (M1-12).
pub const CACHE_SIZE_KIB: i64 = 8192;

/// The raw 256-bit key of the database.
///
/// It is used as is, with no password derivation: the key is already random,
/// so SQLCipher's PBKDF2 would only slow down every start. It has no `Debug`
/// output beyond its name and no `Serialize`, and its bytes are zeroed when
/// it goes out of scope.
pub struct DatabaseKey(pub(crate) [u8; 32]);

impl DatabaseKey {
    /// Wraps a key that was made with a secure random source.
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// The key as SQLCipher's raw key literal, `x'…'`, zeroed when dropped.
    fn literal(&self) -> Zeroizing<String> {
        use fmt::Write;
        let mut literal = Zeroizing::new(String::with_capacity(67));
        literal.push_str("x'");
        for byte in self.0 {
            // Writing to a String never fails.
            let _ = write!(literal, "{byte:02x}");
        }
        literal.push('\'');
        literal
    }
}

impl Drop for DatabaseKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizeOnDrop for DatabaseKey {}

impl fmt::Debug for DatabaseKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DatabaseKey(..)")
    }
}

/// Why the database did not open.
#[derive(Debug)]
pub enum StoreError {
    /// The key does not open this file, or the file is not a database.
    WrongKey,
    /// The SQLite in the binary is not SQLCipher, so it cannot encrypt.
    NoCipher,
    /// The database file exists but its key is not in the credential store,
    /// so it cannot be opened. The file is left as it is.
    KeyMissing,
    /// The credential store holds something that is not a database key.
    BadKey,
    /// The credential store could not be read or written.
    Vault(keyring_core::Error),
    /// The system's secure random source failed.
    Random(getrandom::Error),
    /// The system has no local data folder for the app.
    NoDataDir,
    /// The folder of the database could not be made.
    Io(std::io::Error),
    /// The database was written by a newer version of the app.
    NewerSchema,
    /// A page names a folder the database does not follow.
    UnknownFolder,
    /// A date could not be written or read back.
    BadDate,
    /// A size too large to keep.
    BadSize,
    /// Headers that could not be kept.
    BadHeaders,
    /// The email is not in a followed folder the app shows.
    UnknownEmail,
    /// A value for a sender list that is neither an address nor a domain,
    /// or a stored list entry the app cannot read.
    BadListValue,
    /// A public email domain such as `gmail.com` put on a sender list: only
    /// its addresses can go there.
    PublicDomainOnList,
    /// A local rule whose sender is not an address or whose subject has no
    /// pattern, or a stored rule the app cannot read.
    BadLocalRule,
    /// A classification the database would not keep, such as the AI's
    /// without its model, or a stored one the app cannot read.
    BadClassification,
    /// Any other SQLite failure.
    Sqlite(rusqlite::Error),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongKey => f.write_str("the key does not open the database"),
            Self::NoCipher => f.write_str("this build has no SQLCipher"),
            Self::KeyMissing => {
                f.write_str("the database exists but its key is not in the credential store")
            }
            Self::BadKey => f.write_str("the credential store holds no valid database key"),
            Self::Vault(_) => f.write_str("the credential store could not be used"),
            Self::Random(_) => f.write_str("the secure random source failed"),
            Self::NoDataDir => f.write_str("there is no local data folder for the app"),
            Self::Io(error) => write!(f, "the database folder could not be made: {error}"),
            Self::NewerSchema => f.write_str("the database was made by a newer version of the app"),
            Self::UnknownFolder => f.write_str("the page names a folder the app does not follow"),
            Self::BadDate => f.write_str("a date could not be kept"),
            Self::BadSize => f.write_str("a message size is too large to keep"),
            Self::BadHeaders => f.write_str("a message's headers could not be kept"),
            Self::UnknownEmail => f.write_str("the email is not in a folder the app shows"),
            Self::BadListValue => f.write_str("a sender list value is not an address or a domain"),
            Self::PublicDomainOnList => {
                f.write_str("a public email domain goes on a sender list only as an address")
            }
            Self::BadLocalRule => {
                f.write_str("a local rule needs a sender address and a subject pattern")
            }
            Self::BadClassification => f.write_str("a classification could not be kept or read"),
            Self::Sqlite(error) => write!(f, "database error: {error}"),
        }
    }
}

impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(error) => Some(error),
            Self::Vault(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::WrongKey
            | Self::NoCipher
            | Self::KeyMissing
            | Self::BadKey
            | Self::NoDataDir
            | Self::NewerSchema
            | Self::UnknownFolder
            | Self::BadDate
            | Self::BadSize
            | Self::BadHeaders
            | Self::UnknownEmail
            | Self::BadListValue
            | Self::PublicDomainOnList
            | Self::BadLocalRule
            | Self::BadClassification => None,
            Self::Random(_) => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

/// SQLCipher's log settings are global to the process. On its first
/// connection it points the log at stderr with level WARN, and turning that
/// off from one connection while another thread is writing a log line
/// leaves that thread writing to a closed target, which aborts the process
/// on Windows. So the log is turned off once, before any other connection
/// of this crate exists: every caller of [`open`] waits here first.
///
/// Only the first call can fail. If it does, it returns the error and the
/// later calls return `Ok` with the log still on: SQLCipher then writes its
/// warnings to stderr again, which is noisy but harmless.
fn quiet_sqlcipher() -> Result<(), StoreError> {
    static QUIET: Once = Once::new();
    let mut result = Ok(());
    QUIET.call_once(|| {
        result = Connection::open_in_memory()
            .and_then(|connection| {
                connection.execute_batch("PRAGMA cipher_log = off; PRAGMA cipher_log_level = NONE;")
            })
            .map_err(StoreError::from);
    });
    result
}

/// Opens (or creates) the database at `path`.
///
/// With a key, the file is encrypted with SQLCipher. Without one, it is a
/// plain SQLite file, which only the benchmark and tests use. Either way the
/// key is checked at once, by reading the schema, so a wrong key fails here
/// and not on the first query.
///
/// Every connection gets the 8 MB page cache, and SQLCipher's own log is
/// off before the first one opens: by default it writes warnings to stderr,
/// a wrong key included.
pub fn open(path: &Path, key: Option<&DatabaseKey>) -> Result<Connection, StoreError> {
    quiet_sqlcipher()?;
    let connection = Connection::open(path)?;
    if let Some(key) = key {
        // The key has to come before anything reads the file. It is a hex
        // literal, so nothing in it can end the string early.
        // Built in a buffer of the final size, so no copy of the key is
        // left behind by a reallocation.
        let literal = key.literal();
        let mut pragma = Zeroizing::new(String::with_capacity(literal.len() + 16));
        pragma.push_str("PRAGMA key = \"");
        pragma.push_str(&literal);
        pragma.push_str("\";");
        connection.execute_batch(&pragma)?;
    }
    // A plain SQLite ignores `PRAGMA key` without a word, so make sure this
    // one is SQLCipher before trusting the file to be encrypted.
    let cipher: Option<String> = connection
        .query_row("PRAGMA cipher_version", [], |row| row.get(0))
        .ok();
    if cipher.is_none() {
        return Err(StoreError::NoCipher);
    }
    match connection.query_row("SELECT count(*) FROM sqlite_master", [], |_| Ok(())) {
        Ok(()) => {}
        Err(rusqlite::Error::SqliteFailure(error, _))
            if error.code == rusqlite::ErrorCode::NotADatabase =>
        {
            return Err(StoreError::WrongKey);
        }
        Err(error) => return Err(error.into()),
    }
    connection.execute_batch(&format!(
        "PRAGMA journal_mode = WAL; PRAGMA synchronous = NORMAL; PRAGMA cache_size = -{CACHE_SIZE_KIB}; PRAGMA foreign_keys = ON;"
    ))?;
    Ok(connection)
}

#[cfg(test)]
mod tests;
