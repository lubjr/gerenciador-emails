//! The first organization's progress on an encrypted test database with
//! invented emails.

use triador_connector_api::{Body, DeltaCursor, FolderId, MessageDetails, MessageId, Sender};
use triador_core::category::{Category, EmailKind};
use triador_core::sensitive::Sensitive;
use triador_core::triage::{Decision, Layer};

use super::*;
use crate::cipher::{DatabaseKey, open};
use crate::classifications::Classified;
use crate::migrations::migrate;
use crate::mirror::{FolderRole, count_by_folder, ensure_account, save_folder};
use crate::queue::pending_count;

struct Mailbox {
    _dir: tempfile::TempDir,
    connection: Connection,
    account: AccountId,
}

fn mailbox() -> Mailbox {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(
        &dir.path().join("db"),
        Some(&DatabaseKey::from_bytes([4; 32])),
    )
    .unwrap();
    migrate(&mut connection).unwrap();
    let account = ensure_account(&connection, "outlook", "conta-inventada").unwrap();
    for role in FolderRole::ALL {
        save_folder(&connection, account, role, &provider(role)).unwrap();
    }
    Mailbox {
        _dir: dir,
        connection,
        account,
    }
}

fn provider(role: FolderRole) -> FolderId {
    FolderId::new(format!("f-{role:?}"))
}

fn at(day: u8) -> OffsetDateTime {
    OffsetDateTime::parse(&format!("2026-12-{day:02}T12:00:00Z"), &Rfc3339).unwrap()
}

fn email(id: &str) -> MessageDetails {
    MessageDetails {
        id: MessageId::new(id),
        folder: provider(FolderRole::Inbox),
        subject: Sensitive::new("Assunto inventado".into()),
        from: Sensitive::new(Some(Sender {
            name: "Loja Inventada".into(),
            address: "loja@exemplo.com.br".into(),
        })),
        received_at: at(10),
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

/// A decision of a layer before the AI about `id`.
fn sorted(id: &str, category: Category) -> Classified {
    Classified {
        email: MessageId::new(id),
        decision: Decision {
            category,
            layer: Layer::Lists,
            confidence: None,
            reason: "Lista".to_owned(),
            kind: EmailKind::Outro,
            code: false,
        },
        ai: None,
        leaves_at: None,
    }
}

fn page(ids: &[&str], cursor: &str) -> Page {
    Page {
        folder: FolderRole::Inbox,
        new_messages: ids.iter().map(|id| email(id)).collect(),
        changes: vec![],
        cursor: DeltaCursor::new(cursor),
    }
}

#[test]
fn starting_twice_keeps_the_first_start() {
    let mailbox = mailbox();

    let first = start(&mailbox.connection, mailbox.account, at(1), at(20), 40).unwrap();
    let again = start(&mailbox.connection, mailbox.account, at(5), at(20), 99).unwrap();

    assert_eq!(first, again);
    assert_eq!(first.state, OrganizationState::Running);
    assert_eq!((first.done, first.total), (0, 40));
    assert!(holds_the_inbox(&mailbox.connection, mailbox.account).unwrap());
}

#[test]
fn a_page_goes_in_with_its_moves_and_the_progress() {
    let mut mailbox = mailbox();
    start(&mailbox.connection, mailbox.account, at(1), at(20), 3).unwrap();

    let (summary, recorded) = save_page(
        &mut mailbox.connection,
        mailbox.account,
        &page(&["m1", "m2", "m3"], "inbox-1"),
        &[sorted("m2", Category::PromocoesEAvisos)],
        at(20),
    )
    .unwrap();

    assert_eq!(summary.added, 3);
    assert_eq!((recorded.kept, recorded.moves), (1, 1));
    let progress = progress(&mailbox.connection, mailbox.account)
        .unwrap()
        .unwrap();
    assert_eq!((progress.done, progress.total), (3, 3));
    assert_eq!(
        pending_count(&mailbox.connection, mailbox.account).unwrap(),
        1
    );
    let counts = count_by_folder(&mailbox.connection, mailbox.account).unwrap();
    assert!(counts.contains(&(FolderRole::Inbox, 2)));
    assert!(counts.contains(&(FolderRole::Promotions, 1)));
}

#[test]
fn a_failed_page_keeps_neither_its_moves_nor_its_progress() {
    let mut mailbox = mailbox();
    start(&mailbox.connection, mailbox.account, at(1), at(20), 3).unwrap();

    let result = save_page(
        &mut mailbox.connection,
        mailbox.account,
        &page(&["m1"], "inbox-1"),
        &[sorted("not-on-the-page", Category::ValeUmaOlhada)],
        at(20),
    );

    assert!(matches!(result, Err(StoreError::UnknownEmail)));
    let progress = progress(&mailbox.connection, mailbox.account)
        .unwrap()
        .unwrap();
    assert_eq!(progress.done, 0);
    assert_eq!(
        pending_count(&mailbox.connection, mailbox.account).unwrap(),
        0
    );
}

#[test]
fn the_total_grows_when_more_arrive_than_were_counted() {
    let mut mailbox = mailbox();
    start(&mailbox.connection, mailbox.account, at(1), at(20), 1).unwrap();

    save_page(
        &mut mailbox.connection,
        mailbox.account,
        &page(&["m1", "m2"], "inbox-1"),
        &[],
        at(20),
    )
    .unwrap();

    let progress = progress(&mailbox.connection, mailbox.account)
        .unwrap()
        .unwrap();
    assert_eq!((progress.done, progress.total), (2, 2));
}

#[test]
fn pausing_resuming_and_finishing() {
    let mailbox = mailbox();
    start(&mailbox.connection, mailbox.account, at(1), at(20), 5).unwrap();
    let state = |mailbox: &Mailbox| {
        progress(&mailbox.connection, mailbox.account)
            .unwrap()
            .unwrap()
    };

    pause(&mailbox.connection, mailbox.account).unwrap();
    assert_eq!(state(&mailbox).state, OrganizationState::Paused);
    // Paused, it lets the normal sync read the inbox from its start (D29).
    assert!(!holds_the_inbox(&mailbox.connection, mailbox.account).unwrap());
    assert_eq!(
        new_emails_since(&mailbox.connection, mailbox.account).unwrap(),
        Some(at(20))
    );
    resume(&mailbox.connection, mailbox.account).unwrap();
    assert!(holds_the_inbox(&mailbox.connection, mailbox.account).unwrap());
    assert_eq!(state(&mailbox).state, OrganizationState::Running);
    finish(&mailbox.connection, mailbox.account).unwrap();

    let finished = state(&mailbox);
    assert_eq!(finished.state, OrganizationState::Finished);
    assert_eq!((finished.done, finished.total), (5, 5));
    assert!(!holds_the_inbox(&mailbox.connection, mailbox.account).unwrap());
    assert_eq!(
        new_emails_since(&mailbox.connection, mailbox.account).unwrap(),
        None
    );
    // A finished organization is not paused again.
    pause(&mailbox.connection, mailbox.account).unwrap();
    assert_eq!(state(&mailbox).state, OrganizationState::Finished);
}

#[test]
fn without_a_start_the_inbox_is_not_held() {
    let mailbox = mailbox();

    assert!(!holds_the_inbox(&mailbox.connection, mailbox.account).unwrap());
    assert_eq!(
        progress(&mailbox.connection, mailbox.account).unwrap(),
        None
    );
    assert_eq!(
        new_emails_since(&mailbox.connection, mailbox.account).unwrap(),
        None
    );
}

#[test]
fn the_organization_keeps_its_own_cursor_until_it_finishes() {
    let mut mailbox = mailbox();
    start(&mailbox.connection, mailbox.account, at(1), at(20), 2).unwrap();
    // The normal sync's read of the new emails during a pause.
    crate::mirror::apply_page(
        &mut mailbox.connection,
        mailbox.account,
        &Page {
            folder: FolderRole::Inbox,
            new_messages: Vec::new(),
            changes: Vec::new(),
            cursor: DeltaCursor::new("inbox-new"),
        },
    )
    .unwrap();

    save_page(
        &mut mailbox.connection,
        mailbox.account,
        &page(&["m1", "m2"], "organization-1"),
        &[],
        at(20),
    )
    .unwrap();

    let inbox = |mailbox: &Mailbox| {
        crate::mirror::cursor(&mailbox.connection, mailbox.account, FolderRole::Inbox).unwrap()
    };
    assert_eq!(
        cursor(&mailbox.connection, mailbox.account).unwrap(),
        Some(DeltaCursor::new("organization-1"))
    );
    assert_eq!(inbox(&mailbox), Some(DeltaCursor::new("inbox-new")));

    finish(&mailbox.connection, mailbox.account).unwrap();

    // Finished, its cursor is the inbox's.
    assert_eq!(inbox(&mailbox), Some(DeltaCursor::new("organization-1")));
    assert_eq!(cursor(&mailbox.connection, mailbox.account).unwrap(), None);
    // Finishing again leaves the inbox's cursor alone.
    crate::mirror::apply_page(
        &mut mailbox.connection,
        mailbox.account,
        &Page {
            folder: FolderRole::Inbox,
            new_messages: Vec::new(),
            changes: Vec::new(),
            cursor: DeltaCursor::new("inbox-later"),
        },
    )
    .unwrap();
    finish(&mailbox.connection, mailbox.account).unwrap();
    assert_eq!(inbox(&mailbox), Some(DeltaCursor::new("inbox-later")));
}
