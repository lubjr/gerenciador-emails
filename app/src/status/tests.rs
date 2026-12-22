//! The status read from an encrypted test database with invented emails.

use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use triador_connector_api::{Body, DeltaCursor, FolderId, MessageDetails, MessageId, Sender};
use triador_core::category::{Category, EmailKind};
use triador_core::sensitive::Sensitive;
use triador_core::triage::{Decision, Layer};
use triador_store::classifications::Classified;
use triador_store::mirror::Page;
use triador_store::{DatabaseKey, migrate, open};

use super::*;

fn email(id: &str) -> MessageDetails {
    MessageDetails {
        id: MessageId::new(id),
        folder: FolderId::new("f-inbox"),
        subject: Sensitive::new("Assunto inventado".into()),
        from: Sensitive::new(Some(Sender {
            name: "Loja Inventada".into(),
            address: "loja@exemplo.com.br".into(),
        })),
        received_at: at(),
        preview: Sensitive::new("Começo inventado".into()),
        has_attachments: false,
        body: Sensitive::new(Body {
            is_html: false,
            content: "Corpo inventado".into(),
        }),
        web_link: Sensitive::new("https://exemplo.invalid/".into()),
        size: Some(10),
        list_unsubscribe: Sensitive::new(None),
        precedence: Sensitive::new(None),
        authentication_results: Sensitive::new(vec![]),
    }
}

fn at() -> OffsetDateTime {
    OffsetDateTime::parse("2026-12-20T12:00:00Z", &Rfc3339).unwrap()
}

/// A test database with three inbox emails, one of them moved by the app
/// to Promoções e avisos, and a running first organization.
fn database(dir: &tempfile::TempDir) -> (Connection, AccountId) {
    let mut connection = open(
        &dir.path().join("db"),
        Some(&DatabaseKey::from_bytes([19; 32])),
    )
    .unwrap();
    migrate(&mut connection).unwrap();
    let account = mirror::ensure_account(&connection, "outlook", "conta-inventada").unwrap();
    for (role, id) in [
        (FolderRole::Inbox, "f-inbox"),
        (FolderRole::DeletedItems, "f-deleted"),
        (FolderRole::Look, "f-look"),
        (FolderRole::Promotions, "f-promotions"),
        (FolderRole::Dangerous, "f-dangerous"),
    ] {
        mirror::save_folder(&connection, account, role, &FolderId::new(id)).unwrap();
    }
    first_organization::start(&connection, account, at(), at(), 5).unwrap();
    let page = Page {
        folder: FolderRole::Inbox,
        new_messages: ["m1", "m2", "m3"].map(email).to_vec(),
        changes: vec![],
        cursor: DeltaCursor::new("inbox-1"),
    };
    first_organization::save_page(
        &mut connection,
        account,
        &page,
        &[Classified {
            email: MessageId::new("m2"),
            decision: Decision {
                category: Category::PromocoesEAvisos,
                layer: Layer::Lists,
                confidence: None,
                reason: "Lista inventada".to_owned(),
                kind: EmailKind::Promocao,
                code: false,
            },
            ai: None,
            leaves_at: None,
        }],
        at(),
    )
    .unwrap();
    (connection, account)
}

#[test]
fn the_status_has_the_counts_the_progress_and_the_scheduler_state() {
    let dir = tempfile::tempdir().unwrap();
    let (connection, account) = database(&dir);
    let scheduler = SchedulerState {
        rounds_done: 4,
        rounds_stopped: 1,
        last_stop: Some(LastStop::Offline),
        waiting_for_sign_in: false,
        failed_details: 2,
        capped_until: Some(time::Date::from_calendar_date(2027, time::Month::January, 1).unwrap()),
        ..SchedulerState::default()
    };

    let status = read(&connection, Some(account), scheduler).unwrap();

    assert!(status.running);
    assert!(status.folders.contains(&FolderCount {
        folder: "inbox",
        emails: 2
    }));
    assert!(status.folders.contains(&FolderCount {
        folder: "promotions",
        emails: 1
    }));
    assert_eq!(status.folders.len(), 5);
    assert_eq!(
        status.first_organization,
        Some(OrganizationStatus {
            state: "running",
            done: 3,
            total: 5
        })
    );
    assert_eq!(status.pending_moves, 1);
    // m1 and m3 wait for the triage; m2 was sorted.
    assert_eq!((status.pending_triage, status.stopped_triage), (2, 0));
    assert_eq!((status.rounds_done, status.rounds_stopped), (4, 1));
    assert_eq!(status.last_stop, Some("offline"));
    assert_eq!(status.failed_details, 2);
    assert_eq!(status.ai_capped_until.as_deref(), Some("2027-01-01"));
}

#[test]
fn before_the_account_is_known_only_the_scheduler_counts_come() {
    let dir = tempfile::tempdir().unwrap();
    let (connection, _) = database(&dir);

    let status = read(&connection, None, SchedulerState::default()).unwrap();

    assert!(status.running);
    assert!(status.folders.is_empty());
    assert_eq!(status.first_organization, None);
}

#[test]
fn the_status_is_only_numbers_and_fixed_words() {
    let dir = tempfile::tempdir().unwrap();
    let (connection, account) = database(&dir);

    let status = read(&connection, Some(account), SchedulerState::default()).unwrap();
    let json = serde_json::to_string(&status).unwrap();

    assert!(!json.contains("inventad"), "{json}");
    assert!(!json.contains("exemplo"), "{json}");
    assert!(json.contains("\"pendingMoves\":1"), "{json}");
}

#[test]
fn a_paused_organization_shows_where_it_stopped_while_the_inbox_grows() {
    let dir = tempfile::tempdir().unwrap();
    let (mut connection, account) = database(&dir);
    first_organization::pause(&connection, account).unwrap();
    // An email the round read while the organization was paused.
    let arrived = Page {
        folder: FolderRole::Inbox,
        new_messages: vec![email("na-pausa")],
        changes: vec![],
        cursor: DeltaCursor::new("inbox-new"),
    };
    mirror::apply_page(&mut connection, account, &arrived).unwrap();

    let status = read(&connection, Some(account), SchedulerState::default()).unwrap();

    assert_eq!(
        status.first_organization,
        Some(OrganizationStatus {
            state: "paused",
            done: 3,
            total: 5
        })
    );
    assert!(status.folders.contains(&FolderCount {
        folder: "inbox",
        emails: 3
    }));
}
