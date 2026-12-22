use time::Duration;

use super::*;
use crate::{DatabaseKey, migrate, mirror::ensure_account, open};

struct Db {
    _dir: tempfile::TempDir,
    connection: Connection,
    account: AccountId,
}

fn db() -> Db {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(
        &dir.path().join("db"),
        Some(&DatabaseKey::from_bytes([7; 32])),
    )
    .unwrap();
    migrate(&mut connection).unwrap();
    let account = ensure_account(&connection, "outlook", "conta-inventada").unwrap();
    Db {
        _dir: dir,
        connection,
        account,
    }
}

fn at(minutes: i64) -> OffsetDateTime {
    OffsetDateTime::parse("2026-12-22T12:00:00Z", &Rfc3339).unwrap() + Duration::minutes(minutes)
}

#[test]
fn rf08_lists_are_read_put_on_and_taken_off() {
    let db = db();
    add_to_list(
        &db.connection,
        db.account,
        "Faturas@BancoAurora.example",
        List::AlwaysImportant,
        Origin::Setup,
        at(0),
    )
    .unwrap();
    add_to_list(
        &db.connection,
        db.account,
        "lojaexemplo.example",
        List::AlwaysRemove,
        Origin::User,
        at(1),
    )
    .unwrap();

    let entries = list_entries(&db.connection, db.account).unwrap();
    assert_eq!(
        entries,
        vec![
            ListEntry {
                value: "faturas@bancoaurora.example".into(),
                list: List::AlwaysImportant,
                origin: Origin::Setup,
                added_at: at(0),
            },
            ListEntry {
                value: "lojaexemplo.example".into(),
                list: List::AlwaysRemove,
                origin: Origin::User,
                added_at: at(1),
            },
        ]
    );

    assert!(remove_from_list(&db.connection, db.account, "FATURAS@bancoaurora.example").unwrap());
    assert!(!remove_from_list(&db.connection, db.account, "faturas@bancoaurora.example").unwrap());
    assert_eq!(list_entries(&db.connection, db.account).unwrap().len(), 1);
}

#[test]
fn rf08_a_value_put_on_the_other_list_moves() {
    let db = db();
    add_to_list(
        &db.connection,
        db.account,
        "codehub.example",
        List::AlwaysImportant,
        Origin::Setup,
        at(0),
    )
    .unwrap();
    add_to_list(
        &db.connection,
        db.account,
        "CodeHub.example",
        List::AlwaysRemove,
        Origin::User,
        at(5),
    )
    .unwrap();
    let entries = list_entries(&db.connection, db.account).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(
        (entries[0].list, entries[0].origin, entries[0].added_at),
        (List::AlwaysRemove, Origin::User, at(5))
    );
}

#[test]
fn rf08_the_triage_reads_the_lists_with_the_address_over_the_domain() {
    let db = db();
    add_to_list(
        &db.connection,
        db.account,
        "lojaexemplo.example",
        List::AlwaysRemove,
        Origin::User,
        at(0),
    )
    .unwrap();
    add_to_list(
        &db.connection,
        db.account,
        "nfe@lojaexemplo.example",
        List::AlwaysImportant,
        Origin::User,
        at(1),
    )
    .unwrap();
    let lists = sender_lists(&db.connection, db.account).unwrap();
    assert_eq!(
        lists.list_of("nfe@lojaexemplo.example"),
        Some(List::AlwaysImportant)
    );
    assert_eq!(
        lists.list_of("ofertas@lojaexemplo.example"),
        Some(List::AlwaysRemove)
    );
    assert_eq!(lists.list_of("alguem@outro.example"), None);
}

#[test]
fn a_value_that_is_neither_an_address_nor_a_domain_is_refused() {
    let db = db();
    for bad in ["", "sem ponto", "@banco.example"] {
        let error = add_to_list(
            &db.connection,
            db.account,
            bad,
            List::AlwaysImportant,
            Origin::User,
            at(0),
        );
        assert!(matches!(error, Err(StoreError::BadListValue)), "{bad}");
    }
    assert!(list_entries(&db.connection, db.account).unwrap().is_empty());
}

#[test]
fn each_account_has_its_own_lists() {
    let db = db();
    let other = ensure_account(&db.connection, "outlook", "outra-conta").unwrap();
    add_to_list(
        &db.connection,
        db.account,
        "codehub.example",
        List::AlwaysImportant,
        Origin::User,
        at(0),
    )
    .unwrap();
    assert!(list_entries(&db.connection, other).unwrap().is_empty());
}

#[test]
fn rf08_a_public_email_domain_is_refused_but_its_addresses_are_not() {
    let db = db();
    for public in ["gmail.com", "Hotmail.com", "uol.com.br"] {
        let error = add_to_list(
            &db.connection,
            db.account,
            public,
            List::AlwaysImportant,
            Origin::User,
            at(0),
        );
        assert!(
            matches!(error, Err(StoreError::PublicDomainOnList)),
            "{public}"
        );
    }
    add_to_list(
        &db.connection,
        db.account,
        "amiga@gmail.com",
        List::AlwaysImportant,
        Origin::User,
        at(0),
    )
    .unwrap();
    let entries = list_entries(&db.connection, db.account).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].value, "amiga@gmail.com");
    let lists = sender_lists(&db.connection, db.account).unwrap();
    assert_eq!(lists.list_of("outra.pessoa@gmail.com"), None);
}
