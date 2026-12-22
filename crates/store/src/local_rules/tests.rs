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
fn rn04_the_table_starts_empty() {
    let db = db();
    assert_eq!(local_rule_entries(&db.connection, db.account).unwrap(), []);
    let rules = local_rules(&db.connection, db.account).unwrap();
    assert_eq!(rules.category_of("a@loja.example", "Ofertas"), None);
}

#[test]
fn rn04_rules_are_kept_read_and_taken_off() {
    let db = db();
    add_local_rule(
        &db.connection,
        db.account,
        "Vagas@RedeProfissional.example",
        "Vagas de programador em 12 de dezembro",
        Category::PromocoesEAvisos,
        Origin::App,
        at(0),
    )
    .unwrap();
    add_local_rule(
        &db.connection,
        db.account,
        "notifications@codehub.example",
        "[meu-projeto] Run failed: CI - main",
        Category::Importante,
        Origin::Outlook,
        at(1),
    )
    .unwrap();
    assert_eq!(
        local_rule_entries(&db.connection, db.account).unwrap(),
        vec![
            LocalRule {
                sender: "vagas@redeprofissional.example".into(),
                subject_pattern: "vagas de programador em de".into(),
                category: Category::PromocoesEAvisos,
                origin: Origin::App,
                added_at: at(0),
            },
            LocalRule {
                sender: "notifications@codehub.example".into(),
                subject_pattern: "meu projeto run failed ci main".into(),
                category: Category::Importante,
                origin: Origin::Outlook,
                added_at: at(1),
            },
        ]
    );
    let rules = local_rules(&db.connection, db.account).unwrap();
    assert_eq!(
        rules.category_of(
            "vagas@redeprofissional.example",
            "Vagas de programador em 3 de janeiro"
        ),
        Some(Category::PromocoesEAvisos)
    );
    assert_eq!(
        rules.category_of(
            "notifications@codehub.example",
            "[meu-projeto] Run failed: CI - dev"
        ),
        None
    );

    assert!(
        remove_local_rule(
            &db.connection,
            db.account,
            "VAGAS@redeprofissional.example",
            "Vagas de programador em 5 de março"
        )
        .unwrap()
    );
    assert!(
        !remove_local_rule(
            &db.connection,
            db.account,
            "vagas@redeprofissional.example",
            "Vagas"
        )
        .unwrap()
    );
    assert_eq!(
        local_rule_entries(&db.connection, db.account)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn rn04_the_newest_correction_for_the_same_situation_wins() {
    let db = db();
    for (minutes, category) in [(0, Category::PromocoesEAvisos), (5, Category::Importante)] {
        add_local_rule(
            &db.connection,
            db.account,
            "a@loja.example",
            "Ofertas da semana 51",
            category,
            Origin::App,
            at(minutes),
        )
        .unwrap();
    }
    let entries = local_rule_entries(&db.connection, db.account).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].category, Category::Importante);
    assert_eq!(entries[0].added_at, at(5));
}

#[test]
fn a_rule_without_an_address_or_a_pattern_is_refused() {
    let db = db();
    for (sender, subject) in [
        ("loja.example", "Ofertas"),
        ("a@loja.example", "12/12 - 13:45"),
    ] {
        let error = add_local_rule(
            &db.connection,
            db.account,
            sender,
            subject,
            Category::PromocoesEAvisos,
            Origin::App,
            at(0),
        )
        .unwrap_err();
        assert!(
            matches!(error, StoreError::BadLocalRule),
            "{sender} {subject}"
        );
    }
    assert_eq!(local_rule_entries(&db.connection, db.account).unwrap(), []);
}

#[test]
fn the_database_refuses_an_unknown_category_or_an_empty_pattern() {
    let db = db();
    for (pattern, category) in [("ofertas", "urgente"), ("", "importante")] {
        let result = db.connection.execute(
            "INSERT INTO local_rules (account_id, sender, subject_pattern, category, origin, added_at)
             VALUES (?1, 'a@loja.example', ?2, ?3, 'app', '2026-12-22T12:00:00Z')",
            params![db.account.0, pattern, category],
        );
        assert!(result.is_err(), "{pattern:?} {category}");
    }
}
