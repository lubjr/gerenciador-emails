//! The key vault, with an in-memory credential store and invented rows.

use std::fs;

use super::*;

fn store() -> Arc<CredentialStore> {
    keyring_core::mock::Store::new().unwrap()
}

/// What the credential store holds for the database key.
fn saved_secret(store: &Arc<CredentialStore>) -> Option<Vec<u8>> {
    match Entry::new_in_store(store, SERVICE, ACCOUNT)
        .unwrap()
        .get_secret()
    {
        Ok(secret) => Some(secret),
        Err(keyring_core::Error::NoEntry) => None,
        Err(error) => panic!("unexpected vault error: {error}"),
    }
}

#[test]
fn the_first_start_makes_a_key_and_the_next_ones_reuse_it() {
    let store = store();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("dados").join(FILE_NAME);

    let connection = open_with_vault(&path, &KeyVault::new(&store).unwrap()).unwrap();
    connection
        .execute_batch(
            "CREATE TABLE notes (text TEXT);
             INSERT INTO notes VALUES ('Aviso de teste');",
        )
        .unwrap();
    drop(connection);
    let first = saved_secret(&store).expect("the key was saved");
    assert_eq!(first.len(), 32);

    let connection = open_with_vault(&path, &KeyVault::new(&store).unwrap()).unwrap();
    let text: String = connection
        .query_row("SELECT text FROM notes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(text, "Aviso de teste");
    assert_eq!(saved_secret(&store), Some(first));
}

#[test]
fn two_first_starts_make_different_keys() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (store(), store());
    open_with_vault(&dir.path().join("um"), &KeyVault::new(&one).unwrap()).unwrap();
    open_with_vault(&dir.path().join("dois"), &KeyVault::new(&two).unwrap()).unwrap();
    assert_ne!(saved_secret(&one), saved_secret(&two));
}

#[test]
fn a_database_without_its_key_is_refused_and_left_intact() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let first = store();
    open_with_vault(&path, &KeyVault::new(&first).unwrap())
        .unwrap()
        .execute_batch("CREATE TABLE notes (text TEXT);")
        .unwrap();
    let before = fs::read(&path).unwrap();

    let empty = store();
    let result = open_with_vault(&path, &KeyVault::new(&empty).unwrap());

    assert!(matches!(result, Err(StoreError::KeyMissing)));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(saved_secret(&empty), None, "no new key was made");
}

#[test]
fn a_secret_of_the_wrong_size_is_not_a_key() {
    let store = store();
    Entry::new_in_store(&store, SERVICE, ACCOUNT)
        .unwrap()
        .set_secret(b"curta")
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let result = open_with_vault(&dir.path().join(FILE_NAME), &KeyVault::new(&store).unwrap());
    assert!(matches!(result, Err(StoreError::BadKey)));
}

#[test]
fn the_database_lives_in_the_app_folder() {
    let Ok(path) = database_path() else {
        // A system with no local data folder at all, which CI never is.
        return;
    };
    assert!(path.ends_with(Path::new(APP_FOLDER).join(FILE_NAME)));
}

#[test]
fn errors_never_show_the_key() {
    let messages = [
        StoreError::KeyMissing.to_string(),
        StoreError::BadKey.to_string(),
        StoreError::Vault(keyring_core::Error::NoEntry).to_string(),
    ];
    for message in messages {
        assert!(!message.contains("x'"));
    }
}

#[test]
fn the_app_database_opens_at_the_latest_schema() {
    let dir = tempfile::tempdir().unwrap();
    let connection = open_with_vault(
        &dir.path().join(FILE_NAME),
        &KeyVault::new(&store()).unwrap(),
    )
    .unwrap();
    let version: u32 = connection
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(version, crate::SCHEMA_VERSION);
}

#[test]
fn deleting_the_database_removes_its_files_and_its_key() {
    let store = store();
    let vault = KeyVault::new(&store).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE_NAME);
    let connection = open_with_vault(&path, &vault).unwrap();
    connection
        .execute_batch("CREATE TABLE notes (text TEXT); INSERT INTO notes VALUES ('x');")
        .unwrap();
    drop(connection);
    assert!(path.exists());

    delete_database(&path, &vault).unwrap();

    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    assert_eq!(saved_secret(&store), None);
    // A second run finds nothing to delete and still works.
    delete_database(&path, &vault).unwrap();
    // The next start makes a new, empty database.
    let connection = open_with_vault(&path, &vault).unwrap();
    let tables: i64 = connection
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name = 'notes'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 0);
}
