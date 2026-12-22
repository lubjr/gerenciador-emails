//! The "sempre importante" and "sempre tirar da caixa" lists (RF08): read,
//! put on and take off. The screen for them is in M4 and M7; the triage
//! reads them with [`sender_lists`].

use rusqlite::{Connection, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
pub use triador_core::triage::lists::List;
use triador_core::triage::lists::{ListValueError, SenderLists, checked, normalize};

use crate::cipher::StoreError;
use crate::mirror::{AccountId, date_text};

/// Who put a sender on a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The first setup.
    Setup,
    /// The person, later.
    User,
}

impl Origin {
    const fn code(self) -> &'static str {
        match self {
            Self::Setup => "setup",
            Self::User => "user",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        [Self::Setup, Self::User]
            .into_iter()
            .find(|origin| origin.code() == code)
    }
}

/// One address or domain on a list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListEntry {
    /// The address or the domain, as the lists keep it.
    pub value: String,
    /// The list.
    pub list: List,
    /// Who put it there.
    pub origin: Origin,
    /// When.
    pub added_at: OffsetDateTime,
}

/// Puts an address or a domain on a list. A value already on the other
/// list moves to this one. A public email domain such as `gmail.com` is
/// refused: only its addresses go on a list.
pub fn add_to_list(
    connection: &Connection,
    account: AccountId,
    value: &str,
    list: List,
    origin: Origin,
    at: OffsetDateTime,
) -> Result<(), StoreError> {
    let value = checked(value).map_err(|error| match error {
        ListValueError::Invalid => StoreError::BadListValue,
        ListValueError::PublicDomain => StoreError::PublicDomainOnList,
    })?;
    connection.execute(
        "INSERT INTO sender_lists (account_id, value, list, origin, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (account_id, value) DO UPDATE SET
             list = excluded.list, origin = excluded.origin, added_at = excluded.added_at",
        params![account.0, value, list.code(), origin.code(), date_text(at)?],
    )?;
    Ok(())
}

/// Takes an address or a domain off its list. Returns whether it was on one.
pub fn remove_from_list(
    connection: &Connection,
    account: AccountId,
    value: &str,
) -> Result<bool, StoreError> {
    let Some(value) = normalize(value) else {
        return Ok(false);
    };
    let removed = connection.execute(
        "DELETE FROM sender_lists WHERE account_id = ?1 AND value = ?2",
        params![account.0, value],
    )?;
    Ok(removed > 0)
}

/// Every entry of the account's lists, in the order they were added.
pub fn list_entries(
    connection: &Connection,
    account: AccountId,
) -> Result<Vec<ListEntry>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT value, list, origin, added_at FROM sender_lists
         WHERE account_id = ?1 ORDER BY added_at, id",
    )?;
    let rows = statement.query_map([account.0], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut entries = Vec::new();
    for row in rows {
        let (value, list, origin, added_at) = row?;
        entries.push(ListEntry {
            value,
            list: List::from_code(&list).ok_or(StoreError::BadListValue)?,
            origin: Origin::from_code(&origin).ok_or(StoreError::BadListValue)?,
            added_at: OffsetDateTime::parse(&added_at, &Rfc3339)
                .map_err(|_| StoreError::BadDate)?,
        });
    }
    Ok(entries)
}

/// The account's lists as the triage reads them.
pub fn sender_lists(
    connection: &Connection,
    account: AccountId,
) -> Result<SenderLists, StoreError> {
    let mut lists = SenderLists::new();
    for entry in list_entries(connection, account)? {
        lists.add(&entry.value, entry.list);
    }
    Ok(lists)
}

#[cfg(test)]
mod tests;
