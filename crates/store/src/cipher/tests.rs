//! Opening the database. Keys and rows are invented.

use std::fs;

use super::*;

fn key(byte: u8) -> DatabaseKey {
    DatabaseKey::from_bytes([byte; 32])
}

fn write_a_row(path: &Path, key: Option<&DatabaseKey>) {
    let connection = open(path, key).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE emails (id INTEGER PRIMARY KEY, subject TEXT);
             INSERT INTO emails (subject) VALUES ('Fatura de teste');",
        )
        .unwrap();
}

/// The file as stored, after the last connection closed and SQLite folded
/// the write-ahead log back in.
fn stored(path: &Path) -> Vec<u8> {
    fs::read(path).unwrap()
}

#[test]
fn the_build_has_sqlcipher() {
    let dir = tempfile::tempdir().unwrap();
    let connection = open(&dir.path().join("db"), None).unwrap();
    let version: String = connection
        .query_row("PRAGMA cipher_version", [], |row| row.get(0))
        .unwrap();
    assert!(!version.is_empty());
}

#[test]
fn the_cipher_is_openssl() {
    let dir = tempfile::tempdir().unwrap();
    let connection = open(&dir.path().join("db"), Some(&key(7))).unwrap();
    let provider: String = connection
        .query_row("PRAGMA cipher_provider", [], |row| row.get(0))
        .unwrap();
    assert_eq!(provider, "openssl");
}

#[test]
fn an_encrypted_file_shows_neither_the_header_nor_the_text() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    write_a_row(&path, Some(&key(7)));

    let bytes = stored(&path);
    assert!(!bytes.starts_with(b"SQLite format 3"));
    assert!(!bytes.windows(15).any(|window| window == b"Fatura de teste"));
}

#[test]
fn a_plain_file_is_ordinary_sqlite() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    write_a_row(&path, None);

    assert!(stored(&path).starts_with(b"SQLite format 3"));
}

#[test]
fn the_same_key_reads_the_file_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    write_a_row(&path, Some(&key(7)));

    let connection = open(&path, Some(&key(7))).unwrap();
    let subject: String = connection
        .query_row("SELECT subject FROM emails", [], |row| row.get(0))
        .unwrap();
    assert_eq!(subject, "Fatura de teste");
}

#[test]
fn another_key_is_refused_when_opening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    write_a_row(&path, Some(&key(7)));

    assert!(matches!(
        open(&path, Some(&key(8))),
        Err(StoreError::WrongKey)
    ));
    assert!(matches!(open(&path, None), Err(StoreError::WrongKey)));
}

#[test]
fn full_text_search_works_in_an_encrypted_file() {
    let dir = tempfile::tempdir().unwrap();
    let connection = open(&dir.path().join("db"), Some(&key(7))).unwrap();
    connection
        .execute_batch(
            "CREATE VIRTUAL TABLE search USING fts5(sender, subject);
             INSERT INTO search VALUES ('loja@exemplo.com.br', 'Promoção de teste');",
        )
        .unwrap();

    let found: i64 = connection
        .query_row(
            "SELECT count(*) FROM search WHERE search MATCH 'promoção'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(found, 1);
}

#[test]
fn the_key_never_shows_in_debug_output() {
    assert_eq!(format!("{:?}", key(0xab)), "DatabaseKey(..)");
}

#[test]
fn the_key_literal_is_hex_only() {
    let literal = key(0xab).literal();
    assert_eq!(literal.len(), 67);
    assert!(literal.starts_with("x'") && literal.ends_with('\''));
    assert!(literal[2..66].chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn every_connection_has_the_eight_megabyte_cache() {
    let dir = tempfile::tempdir().unwrap();
    for key in [None, Some(key(7))] {
        let connection = open(&dir.path().join("db"), key.as_ref()).unwrap();
        let size: i64 = connection
            .query_row("PRAGMA cache_size", [], |row| row.get(0))
            .unwrap();
        assert_eq!(size, -8192);
        drop(connection);
        fs::remove_file(dir.path().join("db")).unwrap();
    }
}

#[test]
fn sqlcipher_logging_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let connection = open(&dir.path().join("db"), Some(&key(7))).unwrap();
    let level: String = connection
        .query_row("PRAGMA cipher_log_level", [], |row| row.get(0))
        .unwrap();
    assert_eq!(level, "NONE");
}

#[test]
fn the_key_is_zeroed_when_dropped() {
    fn zeroes_on_drop<T: zeroize::ZeroizeOnDrop>() {}
    zeroes_on_drop::<DatabaseKey>();
}
