//! The queue on an encrypted test database with invented emails.

use time::format_description::well_known::Rfc3339;
use triador_connector_api::{Body, DeltaCursor, MessageChange, MessageDetails, Sender};
use triador_core::sensitive::Sensitive;

use super::*;
use crate::cipher::{DatabaseKey, open};
use crate::migrations::migrate;
use crate::mirror::{Page, apply_page, count_by_folder, ensure_account, save_folder};

struct Mailbox {
    _dir: tempfile::TempDir,
    connection: Connection,
    account: AccountId,
}

fn provider(role: FolderRole) -> FolderId {
    FolderId::new(format!("f-{role:?}"))
}

fn now() -> OffsetDateTime {
    OffsetDateTime::parse("2026-12-01T12:00:00Z", &Rfc3339).unwrap()
}

/// A database with the five folders and the inbox holding `emails`.
fn mailbox(emails: &[&str]) -> Mailbox {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(
        &dir.path().join("db"),
        Some(&DatabaseKey::from_bytes([3; 32])),
    )
    .unwrap();
    migrate(&mut connection).unwrap();
    let account = ensure_account(&connection, "outlook", "conta-inventada").unwrap();
    for role in FolderRole::ALL {
        save_folder(&connection, account, role, &provider(role)).unwrap();
    }
    let page = Page {
        folder: FolderRole::Inbox,
        new_messages: emails.iter().map(|id| email(id)).collect(),
        changes: vec![],
        cursor: DeltaCursor::new("inbox-1"),
    };
    apply_page(&mut connection, account, &page).unwrap();
    Mailbox {
        _dir: dir,
        connection,
        account,
    }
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
        received_at: now(),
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

fn count(mailbox: &Mailbox, role: FolderRole) -> u64 {
    count_by_folder(&mailbox.connection, mailbox.account)
        .unwrap()
        .into_iter()
        .find(|(r, _)| *r == role)
        .unwrap()
        .1
}

fn states(mailbox: &Mailbox) -> Vec<String> {
    let mut statement = mailbox
        .connection
        .prepare("SELECT state FROM operations ORDER BY id")
        .unwrap();
    statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

/// The delta saw `id` in `role`.
fn delta_sees(mailbox: &mut Mailbox, id: &str, role: FolderRole) {
    let page = Page {
        folder: role,
        new_messages: vec![],
        changes: vec![MessageChange::Present {
            id: MessageId::new(id),
            folder: provider(role),
        }],
        cursor: DeltaCursor::new(format!("{role:?}-next")),
    };
    apply_page(&mut mailbox.connection, mailbox.account, &page).unwrap();
}

#[test]
fn queuing_a_move_shows_the_email_in_its_new_folder_at_once() {
    let mut mailbox = mailbox(&["m1"]);

    let queued = enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &MessageId::new("m1"),
        FolderRole::Promotions,
        now(),
    )
    .unwrap();

    assert!(queued.is_some());
    assert_eq!(count(&mailbox, FolderRole::Promotions), 1);
    assert_eq!(count(&mailbox, FolderRole::Inbox), 0);
    let pending = next_pending(&mailbox.connection, mailbox.account)
        .unwrap()
        .unwrap();
    assert_eq!(pending.email, MessageId::new("m1"));
    assert_eq!(pending.destination, provider(FolderRole::Promotions));
    assert_eq!(pending.place, ProviderPlace::Origin);
    assert_eq!(
        pending_count(&mailbox.connection, mailbox.account).unwrap(),
        1
    );
}

#[test]
fn moving_to_the_folder_already_shown_queues_nothing() {
    let mut mailbox = mailbox(&["m1"]);

    let queued = enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &MessageId::new("m1"),
        FolderRole::Inbox,
        now(),
    )
    .unwrap();

    assert_eq!(queued, None);
    assert!(states(&mailbox).is_empty());
}

#[test]
fn an_email_the_database_does_not_show_cannot_be_moved() {
    let mut mailbox = mailbox(&[]);

    let result = enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &MessageId::new("nobody"),
        FolderRole::Look,
        now(),
    );

    assert!(matches!(result, Err(StoreError::UnknownEmail)));
}

#[test]
fn a_finished_move_is_done_and_the_next_one_starts_from_it() {
    let mut mailbox = mailbox(&["m1"]);
    let id = MessageId::new("m1");
    let first = enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &id,
        FolderRole::Look,
        now(),
    )
    .unwrap()
    .unwrap();
    enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &id,
        FolderRole::Dangerous,
        now(),
    )
    .unwrap();

    finish_move(&mut mailbox.connection, first, now()).unwrap();

    let next = next_pending(&mailbox.connection, mailbox.account)
        .unwrap()
        .unwrap();
    assert_eq!(next.destination, provider(FolderRole::Dangerous));
    assert_eq!(next.place, ProviderPlace::Origin);
    assert_eq!(states(&mailbox), vec!["done", "pending"]);
    assert_eq!(count(&mailbox, FolderRole::Dangerous), 1);
}

#[test]
fn a_move_the_provider_already_made_is_at_its_destination() {
    let mut mailbox = mailbox(&["m1"]);
    enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &MessageId::new("m1"),
        FolderRole::Look,
        now(),
    )
    .unwrap();

    delta_sees(&mut mailbox, "m1", FolderRole::Look);

    let pending = next_pending(&mailbox.connection, mailbox.account)
        .unwrap()
        .unwrap();
    assert_eq!(pending.place, ProviderPlace::Destination);
}

#[test]
fn a_discarded_move_shows_the_email_where_the_provider_has_it() {
    let mut mailbox = mailbox(&["m1"]);
    let queued = enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &MessageId::new("m1"),
        FolderRole::Look,
        now(),
    )
    .unwrap()
    .unwrap();
    delta_sees(&mut mailbox, "m1", FolderRole::Dangerous);
    let pending = next_pending(&mailbox.connection, mailbox.account)
        .unwrap()
        .unwrap();
    assert_eq!(pending.place, ProviderPlace::Elsewhere);

    discard_move(&mut mailbox.connection, queued, now()).unwrap();

    assert_eq!(states(&mailbox), vec!["discarded"]);
    assert_eq!(count(&mailbox, FolderRole::Dangerous), 1);
    assert_eq!(count(&mailbox, FolderRole::Look), 0);
    assert_eq!(
        next_pending(&mailbox.connection, mailbox.account).unwrap(),
        None
    );
}

#[test]
fn an_email_that_left_the_followed_folders_is_unknown() {
    let mut mailbox = mailbox(&["m1"]);
    enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &MessageId::new("m1"),
        FolderRole::Look,
        now(),
    )
    .unwrap();
    let gone = Page {
        folder: FolderRole::Inbox,
        new_messages: vec![],
        changes: vec![MessageChange::Removed {
            id: MessageId::new("m1"),
        }],
        cursor: DeltaCursor::new("inbox-2"),
    };
    apply_page(&mut mailbox.connection, mailbox.account, &gone).unwrap();

    let pending = next_pending(&mailbox.connection, mailbox.account)
        .unwrap()
        .unwrap();

    assert_eq!(pending.place, ProviderPlace::Unknown);
}
