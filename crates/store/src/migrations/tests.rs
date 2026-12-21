//! Migrations, on databases with invented rows.

use std::path::Path;

use rusqlite::{Connection, params};

use super::*;
use crate::cipher::{DatabaseKey, open};

fn key() -> DatabaseKey {
    DatabaseKey::from_bytes([3; 32])
}

fn version(connection: &Connection) -> u32 {
    connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

/// The schema as SQLite keeps it, to compare two opens.
fn schema(connection: &Connection) -> Vec<String> {
    let mut statement = connection
        .prepare("SELECT coalesce(sql, name) FROM sqlite_master ORDER BY type, name")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn migrated(path: &Path) -> Connection {
    let mut connection = open(path, Some(&key())).unwrap();
    migrate(&mut connection).unwrap();
    connection
}

/// An account, the inbox and one email, all invented.
fn an_email(connection: &Connection, sender: &str, subject: &str) -> i64 {
    connection
        .execute(
            "INSERT OR IGNORE INTO accounts (id, provider, provider_account_id)
             VALUES (1, 'outlook', 'conta-inventada')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT OR IGNORE INTO folders (id, account_id, role, provider_id)
             VALUES (1, 1, 'inbox', 'pasta-inventada')",
            [],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO emails (account_id, provider_id, outlook_folder_id, shown_folder_id,
                 received_at, sender_name, sender_address, subject, has_attachments, web_link)
             VALUES (1, ?1, 1, 1, '2026-12-21T12:00:00Z', ?2, ?3, ?4, 0, 'https://exemplo.invalid/')",
            params![
                format!("id-{subject}"),
                sender,
                format!("{}@exemplo.com.br", sender.to_lowercase()),
                subject
            ],
        )
        .unwrap();
    connection.last_insert_rowid()
}

fn found(connection: &Connection, query: &str) -> Vec<i64> {
    let mut statement = connection
        .prepare("SELECT rowid FROM email_search WHERE email_search MATCH ?1 ORDER BY rowid")
        .unwrap();
    statement
        .query_map([query], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn an_empty_database_reaches_the_latest_version() {
    let dir = tempfile::tempdir().unwrap();
    let connection = migrated(&dir.path().join("db"));
    assert_eq!(version(&connection), SCHEMA_VERSION);
    for table in [
        "accounts",
        "folders",
        "emails",
        "bodies",
        "delta_state",
        "operations",
        "first_organization",
        "email_search",
    ] {
        let count: i64 = connection
            .query_row(
                "SELECT count(*) FROM sqlite_master WHERE name = ?1",
                [table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "{table}");
    }
}

#[test]
fn migrating_again_changes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    let connection = migrated(&path);
    an_email(&connection, "Loja", "Promoção de teste");
    let before = schema(&connection);
    drop(connection);

    let connection = migrated(&path);
    assert_eq!(version(&connection), SCHEMA_VERSION);
    assert_eq!(schema(&connection), before);
    let rows: i64 = connection
        .query_row("SELECT count(*) FROM emails", [], |row| row.get(0))
        .unwrap();
    assert_eq!(rows, 1);
}

#[test]
fn a_database_at_the_previous_version_migrates_without_losing_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(&dir.path().join("db"), Some(&key())).unwrap();
    let next = "ALTER TABLE emails ADD COLUMN read INTEGER NOT NULL DEFAULT 0;";
    let with_next = [MIGRATIONS, &[next]].concat();

    apply(&mut connection, MIGRATIONS).unwrap();
    let id = an_email(&connection, "Banco", "Fatura de teste");
    apply(&mut connection, &with_next).unwrap();

    assert_eq!(version(&connection) as usize, with_next.len());
    let (subject, read): (String, i64) = connection
        .query_row(
            "SELECT subject, read FROM emails WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((subject.as_str(), read), ("Fatura de teste", 0));
    assert_eq!(found(&connection, "fatura"), [id]);
}

#[test]
fn a_failing_migration_leaves_the_database_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(&dir.path().join("db"), Some(&key())).unwrap();
    apply(&mut connection, MIGRATIONS).unwrap();
    let before = schema(&connection);
    let broken = [
        MIGRATIONS,
        &["CREATE TABLE extra (id INTEGER); THIS IS NOT SQL;"],
    ]
    .concat();

    assert!(apply(&mut connection, &broken).is_err());
    assert_eq!(version(&connection), SCHEMA_VERSION);
    assert_eq!(schema(&connection), before);
}

#[test]
fn a_database_from_a_newer_app_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(&dir.path().join("db"), Some(&key())).unwrap();
    connection
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    assert!(matches!(
        migrate(&mut connection),
        Err(StoreError::NewerSchema)
    ));
}

#[test]
fn search_finds_by_sender_and_by_subject() {
    let dir = tempfile::tempdir().unwrap();
    let connection = migrated(&dir.path().join("db"));
    let shop = an_email(&connection, "Loja", "Promoção de Natal");
    let bank = an_email(&connection, "Banco", "Fatura de dezembro");

    assert_eq!(found(&connection, "sender_name:loja"), [shop]);
    assert_eq!(found(&connection, "sender_address:banco"), [bank]);
    assert_eq!(found(&connection, "subject:fatura"), [bank]);
    // Accents do not matter.
    assert_eq!(found(&connection, "promocao"), [shop]);
}

#[test]
fn search_follows_changes_and_deletes() {
    let dir = tempfile::tempdir().unwrap();
    let connection = migrated(&dir.path().join("db"));
    let id = an_email(&connection, "Loja", "Promoção de teste");

    connection
        .execute(
            "UPDATE emails SET subject = 'Aviso de entrega' WHERE id = ?1",
            [id],
        )
        .unwrap();
    assert!(found(&connection, "promoção").is_empty());
    assert_eq!(found(&connection, "entrega"), [id]);

    connection
        .execute("DELETE FROM emails WHERE id = ?1", [id])
        .unwrap();
    assert!(found(&connection, "entrega").is_empty());
}

#[test]
fn foreign_keys_are_enforced() {
    let dir = tempfile::tempdir().unwrap();
    let connection = migrated(&dir.path().join("db"));
    let orphan = connection.execute(
        "INSERT INTO folders (account_id, role, provider_id) VALUES (99, 'inbox', 'x')",
        [],
    );
    assert!(orphan.is_err());
}

/// A migration on `main` is never edited. If this fails, put the change in
/// a new migration and restore the old file.
#[test]
fn released_migrations_are_never_edited() {
    // FNV-1a, 64 bits: enough to notice an edit. Carriage returns are left
    // out, so a Windows checkout with CRLF line ends gives the same value.
    fn fingerprint(text: &str) -> u64 {
        text.bytes()
            .filter(|&byte| byte != b'\r')
            .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            })
    }
    let released: [u64; 1] = [RELEASED_0001];
    for (index, expected) in released.iter().enumerate() {
        assert_eq!(
            fingerprint(MIGRATIONS[index]),
            *expected,
            "migration {} was edited",
            index + 1
        );
    }
}

const RELEASED_0001: u64 = 14970753380922793024;
