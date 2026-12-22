//! The local rules (RN04): a sender's address, a subject pattern and the
//! category the person chose. M6 writes them from the person's
//! corrections; the triage reads them with [`local_rules`]. In M3 the
//! table stays empty.

use rusqlite::{Connection, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use triador_core::category::Category;
use triador_core::triage::local::{LocalRules, sender_of, subject_pattern};

use crate::cipher::StoreError;
use crate::mirror::{AccountId, date_text};

/// Where a correction came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The person corrected the category in the app.
    App,
    /// The person moved the email in Outlook.
    Outlook,
}

impl Origin {
    const fn code(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Outlook => "outlook",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        [Self::App, Self::Outlook]
            .into_iter()
            .find(|origin| origin.code() == code)
    }
}

/// One local rule as it is kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalRule {
    /// The sender's address, in lower case.
    pub sender: String,
    /// The subject pattern.
    pub subject_pattern: String,
    /// The category the person chose.
    pub category: Category,
    /// Where the correction came from.
    pub origin: Origin,
    /// When.
    pub added_at: OffsetDateTime,
}

/// Keeps a rule for a sender and a subject, or the pattern of one. A rule
/// for the same sender and pattern is replaced: the newest correction wins.
pub fn add_local_rule(
    connection: &Connection,
    account: AccountId,
    sender: &str,
    subject: &str,
    category: Category,
    origin: Origin,
    at: OffsetDateTime,
) -> Result<(), StoreError> {
    let sender = sender_of(sender).ok_or(StoreError::BadLocalRule)?;
    let pattern = subject_pattern(subject);
    if pattern.is_empty() {
        return Err(StoreError::BadLocalRule);
    }
    connection.execute(
        "INSERT INTO local_rules (account_id, sender, subject_pattern, category, origin, added_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT (account_id, sender, subject_pattern) DO UPDATE SET
             category = excluded.category, origin = excluded.origin,
             added_at = excluded.added_at",
        params![
            account.0,
            sender,
            pattern,
            category.code(),
            origin.code(),
            date_text(at)?
        ],
    )?;
    Ok(())
}

/// Takes off the rule for a sender and a subject, or the pattern of one.
/// Returns whether there was one.
pub fn remove_local_rule(
    connection: &Connection,
    account: AccountId,
    sender: &str,
    subject: &str,
) -> Result<bool, StoreError> {
    let Some(sender) = sender_of(sender) else {
        return Ok(false);
    };
    let removed = connection.execute(
        "DELETE FROM local_rules
         WHERE account_id = ?1 AND sender = ?2 AND subject_pattern = ?3",
        params![account.0, sender, subject_pattern(subject)],
    )?;
    Ok(removed > 0)
}

/// Every rule of the account, in the order they were added.
pub fn local_rule_entries(
    connection: &Connection,
    account: AccountId,
) -> Result<Vec<LocalRule>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT sender, subject_pattern, category, origin, added_at FROM local_rules
         WHERE account_id = ?1 ORDER BY added_at, id",
    )?;
    let rows = statement.query_map([account.0], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, String>(4)?,
        ))
    })?;
    let mut rules = Vec::new();
    for row in rows {
        let (sender, subject_pattern, category, origin, added_at) = row?;
        rules.push(LocalRule {
            sender,
            subject_pattern,
            category: Category::from_code(&category).ok_or(StoreError::BadLocalRule)?,
            origin: Origin::from_code(&origin).ok_or(StoreError::BadLocalRule)?,
            added_at: OffsetDateTime::parse(&added_at, &Rfc3339)
                .map_err(|_| StoreError::BadDate)?,
        });
    }
    Ok(rules)
}

/// The account's rules as the triage reads them.
pub fn local_rules(connection: &Connection, account: AccountId) -> Result<LocalRules, StoreError> {
    let mut rules = LocalRules::new();
    for rule in local_rule_entries(connection, account)? {
        rules.add(&rule.sender, &rule.subject_pattern, rule.category);
    }
    Ok(rules)
}

#[cfg(test)]
mod tests;
