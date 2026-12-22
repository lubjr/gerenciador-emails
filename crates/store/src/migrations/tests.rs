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
        "sender_lists",
        "local_rules",
        "classifications",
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

#[test]
fn an_unfinished_organization_takes_its_cursor_from_the_inbox() {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(&dir.path().join("db"), Some(&key())).unwrap();
    apply(&mut connection, &MIGRATIONS[..1]).unwrap();
    // Two invented accounts at version 1: one organizing, one finished.
    connection
        .execute_batch(
            "INSERT INTO accounts (id, provider, provider_account_id)
                 VALUES (1, 'outlook', 'organizando'), (2, 'outlook', 'terminada');
             INSERT INTO folders (id, account_id, role, provider_id)
                 VALUES (1, 1, 'inbox', 'caixa-1'), (2, 1, 'look', 'olhar-1'),
                        (3, 2, 'inbox', 'caixa-2');
             INSERT INTO delta_state (folder_id, cursor)
                 VALUES (1, 'cursor-da-organizacao'), (2, 'cursor-olhar'), (3, 'cursor-normal');
             INSERT INTO first_organization (account_id, since, state, done, total)
                 VALUES (1, '2026-11-20T12:00:00Z', 'paused', 7, 60),
                        (2, '2026-11-20T12:00:00Z', 'finished', 60, 60);",
        )
        .unwrap();

    apply(&mut connection, MIGRATIONS).unwrap();

    let organization = |account: i64| -> (Option<String>, Option<String>) {
        connection
            .query_row(
                "SELECT cursor, started_at FROM first_organization WHERE account_id = ?1",
                [account],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    };
    let cursors: Vec<(i64, String)> = connection
        .prepare("SELECT folder_id, cursor FROM delta_state ORDER BY folder_id")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();

    let (cursor, started_at) = organization(1);
    assert_eq!(cursor.as_deref(), Some("cursor-da-organizacao"));
    assert!(started_at.is_some_and(|date| date.ends_with('Z')));
    assert_eq!(organization(2), (None, None));
    // The organizing account's inbox starts a read of its own; the other
    // folders and the finished account keep theirs.
    assert_eq!(
        cursors,
        vec![(2, "cursor-olhar".into()), (3, "cursor-normal".into())]
    );
}

#[test]
fn emails_mirrored_before_precedence_keep_their_rows() {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(&dir.path().join("db"), Some(&key())).unwrap();
    apply(&mut connection, &MIGRATIONS[..2]).unwrap();
    let id = an_email(&connection, "Loja", "Oferta de teste");

    apply(&mut connection, MIGRATIONS).unwrap();

    assert_eq!(version(&connection) as usize, MIGRATIONS.len());
    let (subject, precedence): (String, Option<String>) = connection
        .query_row(
            "SELECT subject, precedence FROM emails WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!((subject.as_str(), precedence), ("Oferta de teste", None));
    assert_eq!(found(&connection, "oferta"), [id]);
}

#[test]
fn emails_in_the_inbox_before_the_triage_wait_for_it() {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(&dir.path().join("db"), Some(&key())).unwrap();
    apply(&mut connection, &MIGRATIONS[..5]).unwrap();
    let in_inbox = an_email(&connection, "Banco", "Fatura de teste");
    let outside = an_email(&connection, "Loja", "Oferta de teste");
    connection
        .execute(
            "UPDATE emails SET outside_tracked = 1 WHERE id = ?1",
            [outside],
        )
        .unwrap();
    connection
        .execute(
            "INSERT INTO folders (id, account_id, role, provider_id)
             VALUES (2, 1, 'promotions', 'outra-pasta-inventada')",
            [],
        )
        .unwrap();
    let moved = an_email(&connection, "Clube", "Aviso de teste");
    connection
        .execute(
            "UPDATE emails SET shown_folder_id = 2 WHERE id = ?1",
            [moved],
        )
        .unwrap();

    apply(&mut connection, MIGRATIONS).unwrap();

    let triage = |id: i64| -> Option<String> {
        connection
            .query_row("SELECT triage FROM emails WHERE id = ?1", [id], |row| {
                row.get(0)
            })
            .unwrap()
    };
    assert_eq!(triage(in_inbox).as_deref(), Some("pending"));
    assert_eq!(triage(outside), None);
    assert_eq!(triage(moved), None);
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
    let released: [u64; 7] = [
        RELEASED_0001,
        RELEASED_0002,
        RELEASED_0003,
        RELEASED_0004,
        RELEASED_0005,
        RELEASED_0006,
        RELEASED_0007,
    ];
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
const RELEASED_0002: u64 = 2733855267720379748;
const RELEASED_0004: u64 = 15262463622335479924;
const RELEASED_0003: u64 = 15332023379633679519;
const RELEASED_0005: u64 = 13198990291472845768;
const RELEASED_0006: u64 = 3012944497090059932;
const RELEASED_0007: u64 = 12492797328080818989;
