//! The mirror, on an encrypted test database with invented emails.

use rusqlite::Connection;
use time::Duration;
use triador_connector_api::{Body, Sender};

use super::*;
use crate::cipher::{DatabaseKey, open};
use crate::migrations::migrate;

struct Mailbox {
    _dir: tempfile::TempDir,
    connection: Connection,
    account: AccountId,
}

const FOLDERS: [(FolderRole, &str); 5] = [
    (FolderRole::Inbox, "f-inbox"),
    (FolderRole::DeletedItems, "f-deleted"),
    (FolderRole::Look, "f-look"),
    (FolderRole::Promotions, "f-promotions"),
    (FolderRole::Dangerous, "f-dangerous"),
];

fn mailbox() -> Mailbox {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(
        &dir.path().join("db"),
        Some(&DatabaseKey::from_bytes([5; 32])),
    )
    .unwrap();
    migrate(&mut connection).unwrap();
    let account = ensure_account(&connection, "outlook", "conta-inventada").unwrap();
    for (role, id) in FOLDERS {
        save_folder(&connection, account, role, &FolderId::new(id)).unwrap();
    }
    Mailbox {
        _dir: dir,
        connection,
        account,
    }
}

fn provider(role: FolderRole) -> FolderId {
    let (_, id) = FOLDERS.iter().find(|(r, _)| *r == role).unwrap();
    FolderId::new(*id)
}

/// An invented email in `role`, arriving `minutes` after a fixed time.
fn email(id: &str, role: FolderRole, minutes: i64) -> MessageDetails {
    let start = OffsetDateTime::parse("2026-12-01T12:00:00Z", &Rfc3339).unwrap();
    MessageDetails {
        id: MessageId::new(id),
        folder: provider(role),
        subject: Sensitive::new(format!("Assunto inventado {id}")),
        from: Sensitive::new(Some(Sender {
            name: "Loja Inventada".into(),
            address: "loja@exemplo.com.br".into(),
        })),
        received_at: start + Duration::minutes(minutes),
        preview: Sensitive::new("Começo inventado".into()),
        has_attachments: false,
        body: Sensitive::new(Body {
            is_html: false,
            content: "Corpo inventado".into(),
        }),
        web_link: Sensitive::new("https://exemplo.invalid/".into()),
        size: Some(1200),
        list_unsubscribe: Sensitive::new(None),
        precedence: Sensitive::new(None),
        authentication_results: Sensitive::new(vec!["spf=pass".into()]),
    }
}

fn present(id: &str, role: FolderRole) -> MessageChange {
    MessageChange::Present {
        id: MessageId::new(id),
        folder: provider(role),
    }
}

fn removed(id: &str) -> MessageChange {
    MessageChange::Removed {
        id: MessageId::new(id),
    }
}

fn page(
    role: FolderRole,
    new: Vec<MessageDetails>,
    changes: Vec<MessageChange>,
    cursor: &str,
) -> Page {
    Page {
        folder: role,
        new_messages: new,
        changes,
        cursor: DeltaCursor::new(cursor),
    }
}

/// Every email row, to compare two states of the database.
fn emails(connection: &Connection) -> Vec<(String, i64, i64, i64)> {
    let mut statement = connection
        .prepare(
            "SELECT provider_id, outlook_folder_id, shown_folder_id, outside_tracked
             FROM emails ORDER BY provider_id",
        )
        .unwrap();
    statement
        .query_map([], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn shown(mailbox: &Mailbox, id: &str) -> (FolderRole, bool) {
    mailbox
        .connection
        .query_row(
            "SELECT f.role, e.outside_tracked FROM emails e
             JOIN folders f ON f.id = e.shown_folder_id WHERE e.provider_id = ?1",
            [id],
            |row| {
                let role: String = row.get(0)?;
                Ok((FolderRole::from_code(&role).unwrap(), row.get(1)?))
            },
        )
        .unwrap()
}

fn count(mailbox: &Mailbox, role: FolderRole) -> u64 {
    count_by_folder(&mailbox.connection, mailbox.account)
        .unwrap()
        .into_iter()
        .find(|(r, _)| *r == role)
        .unwrap()
        .1
}

#[test]
fn a_page_adds_its_emails_with_their_bodies_and_the_cursor() {
    let mut mailbox = mailbox();
    let first = page(
        FolderRole::Inbox,
        vec![
            email("m1", FolderRole::Inbox, 0),
            email("m2", FolderRole::Inbox, 1),
        ],
        vec![
            present("m1", FolderRole::Inbox),
            present("m2", FolderRole::Inbox),
        ],
        "cursor-1",
    );

    let summary = apply_page(&mut mailbox.connection, mailbox.account, &first).unwrap();

    assert_eq!(summary.added, 2);
    assert_eq!(summary.unknown, 0);
    assert!(is_known(&mailbox.connection, mailbox.account, &MessageId::new("m1")).unwrap());
    assert_eq!(
        cursor(&mailbox.connection, mailbox.account, FolderRole::Inbox).unwrap(),
        Some(DeltaCursor::new("cursor-1"))
    );
    let bodies: i64 = mailbox
        .connection
        .query_row("SELECT count(*) FROM bodies", [], |row| row.get(0))
        .unwrap();
    assert_eq!(bodies, 2);
    assert_eq!(count(&mailbox, FolderRole::Inbox), 2);
}

#[test]
fn the_bulk_headers_are_kept() {
    let mut mailbox = mailbox();
    let mut bulk = email("m1", FolderRole::Inbox, 0);
    bulk.list_unsubscribe = Sensitive::new(Some("<mailto:sair@exemplo.com.br>".into()));
    bulk.precedence = Sensitive::new(Some("bulk".into()));
    let plain = email("m2", FolderRole::Inbox, 1);
    let first = page(
        FolderRole::Inbox,
        vec![bulk, plain],
        vec![
            present("m1", FolderRole::Inbox),
            present("m2", FolderRole::Inbox),
        ],
        "cursor-1",
    );

    apply_page(&mut mailbox.connection, mailbox.account, &first).unwrap();

    let headers: Vec<(String, Option<String>, Option<String>)> = mailbox
        .connection
        .prepare(
            "SELECT provider_id, list_unsubscribe, precedence FROM emails ORDER BY provider_id",
        )
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(
        headers,
        vec![
            (
                "m1".into(),
                Some("<mailto:sair@exemplo.com.br>".into()),
                Some("bulk".into())
            ),
            ("m2".into(), None, None),
        ]
    );
}

#[test]
fn a_failure_in_the_middle_keeps_neither_an_email_nor_the_cursor() {
    let mut mailbox = mailbox();
    let mut broken = email("m2", FolderRole::Inbox, 1);
    broken.size = Some(u64::MAX);
    let bad = page(
        FolderRole::Inbox,
        vec![email("m1", FolderRole::Inbox, 0), broken],
        vec![present("m1", FolderRole::Inbox)],
        "cursor-1",
    );

    let result = apply_page(&mut mailbox.connection, mailbox.account, &bad);

    assert!(matches!(result, Err(StoreError::BadSize)));
    assert!(!is_known(&mailbox.connection, mailbox.account, &MessageId::new("m1")).unwrap());
    assert_eq!(
        cursor(&mailbox.connection, mailbox.account, FolderRole::Inbox).unwrap(),
        None
    );
    assert!(emails(&mailbox.connection).is_empty());
}

#[test]
fn a_new_email_moved_before_its_details_are_read_is_kept_outside() {
    let mut mailbox = mailbox();
    // The delta saw m2 in the inbox; by the time its details were read the
    // person had moved it to a folder the app doesn't follow.
    let mut moved = email("m2", FolderRole::Inbox, 1);
    moved.folder = FolderId::new("a-folder-nobody-follows");
    let arrival = page(
        FolderRole::Inbox,
        vec![email("m1", FolderRole::Inbox, 0), moved],
        vec![
            present("m1", FolderRole::Inbox),
            present("m2", FolderRole::Inbox),
        ],
        "cursor-1",
    );

    let summary = apply_page(&mut mailbox.connection, mailbox.account, &arrival).unwrap();

    assert_eq!(summary.added, 2);
    assert_eq!(
        cursor(&mailbox.connection, mailbox.account, FolderRole::Inbox).unwrap(),
        Some(DeltaCursor::new("cursor-1"))
    );
    assert_eq!(shown(&mailbox, "m1"), (FolderRole::Inbox, false));
    assert_eq!(shown(&mailbox, "m2"), (FolderRole::Inbox, true));
    assert_eq!(count(&mailbox, FolderRole::Inbox), 1);
}

#[test]
fn a_change_into_a_folder_nobody_follows_marks_the_email_outside() {
    let mut mailbox = mailbox();
    let arrival = page(
        FolderRole::Inbox,
        vec![email("m1", FolderRole::Inbox, 0)],
        vec![present("m1", FolderRole::Inbox)],
        "inbox-1",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &arrival).unwrap();
    let elsewhere = page(
        FolderRole::Inbox,
        vec![],
        vec![MessageChange::Present {
            id: MessageId::new("m1"),
            folder: FolderId::new("a-folder-nobody-follows"),
        }],
        "inbox-2",
    );

    let summary = apply_page(&mut mailbox.connection, mailbox.account, &elsewhere).unwrap();

    assert_eq!(summary.left, 1);
    assert_eq!(shown(&mailbox, "m1"), (FolderRole::Inbox, true));
    assert_eq!(
        cursor(&mailbox.connection, mailbox.account, FolderRole::Inbox).unwrap(),
        Some(DeltaCursor::new("inbox-2"))
    );
}

#[test]
fn only_the_page_folder_must_be_followed() {
    let mut mailbox = mailbox();
    mailbox
        .connection
        .execute("DELETE FROM folders WHERE role = 'look'", [])
        .unwrap();
    let orphan = page(FolderRole::Look, vec![], vec![], "look-1");

    let result = apply_page(&mut mailbox.connection, mailbox.account, &orphan);

    assert!(matches!(result, Err(StoreError::UnknownFolder)));
}

#[test]
fn the_same_page_twice_leaves_the_database_as_once() {
    let mut mailbox = mailbox();
    let one = page(
        FolderRole::Inbox,
        vec![email("m1", FolderRole::Inbox, 0)],
        vec![present("m1", FolderRole::Inbox), removed("m0")],
        "cursor-1",
    );

    apply_page(&mut mailbox.connection, mailbox.account, &one).unwrap();
    let after_once = emails(&mailbox.connection);
    let again = apply_page(&mut mailbox.connection, mailbox.account, &one).unwrap();

    assert_eq!(emails(&mailbox.connection), after_once);
    assert_eq!(again.added, 0);
    assert_eq!(count(&mailbox, FolderRole::Inbox), 1);
}

#[test]
fn an_email_that_moves_to_dangerous_ends_there_whichever_page_comes_first() {
    for inbox_first in [true, false] {
        let mut mailbox = mailbox();
        let arrival = page(
            FolderRole::Inbox,
            vec![email("m1", FolderRole::Inbox, 0)],
            vec![present("m1", FolderRole::Inbox)],
            "inbox-1",
        );
        apply_page(&mut mailbox.connection, mailbox.account, &arrival).unwrap();
        let out_of_inbox = page(FolderRole::Inbox, vec![], vec![removed("m1")], "inbox-2");
        let into_dangerous = page(
            FolderRole::Dangerous,
            vec![],
            vec![present("m1", FolderRole::Dangerous)],
            "dangerous-1",
        );

        let order = if inbox_first {
            [&out_of_inbox, &into_dangerous]
        } else {
            [&into_dangerous, &out_of_inbox]
        };
        for page in order {
            apply_page(&mut mailbox.connection, mailbox.account, page).unwrap();
        }

        assert_eq!(
            shown(&mailbox, "m1"),
            (FolderRole::Dangerous, false),
            "inbox first: {inbox_first}"
        );
        assert_eq!(count(&mailbox, FolderRole::Inbox), 0);
        assert_eq!(count(&mailbox, FolderRole::Dangerous), 1);
    }
}

#[test]
fn an_email_that_leaves_every_followed_folder_is_kept_and_marked() {
    let mut mailbox = mailbox();
    let arrival = page(
        FolderRole::Inbox,
        vec![email("m1", FolderRole::Inbox, 0)],
        vec![present("m1", FolderRole::Inbox)],
        "inbox-1",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &arrival).unwrap();

    let gone = page(FolderRole::Inbox, vec![], vec![removed("m1")], "inbox-2");
    let summary = apply_page(&mut mailbox.connection, mailbox.account, &gone).unwrap();

    assert_eq!(summary.left, 1);
    assert!(is_known(&mailbox.connection, mailbox.account, &MessageId::new("m1")).unwrap());
    assert_eq!(shown(&mailbox, "m1"), (FolderRole::Inbox, true));
    assert_eq!(count(&mailbox, FolderRole::Inbox), 0);
}

#[test]
fn a_pending_operation_keeps_the_folder_the_app_shows() {
    let mut mailbox = mailbox();
    let arrival = page(
        FolderRole::Inbox,
        vec![email("m1", FolderRole::Inbox, 0)],
        vec![present("m1", FolderRole::Inbox)],
        "inbox-1",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &arrival).unwrap();
    // As the queue of M2-08 will: the app shows it in Promotions at once.
    mailbox
        .connection
        .execute_batch(
            "UPDATE emails SET shown_folder_id = (SELECT id FROM folders WHERE role = 'promotions');
             INSERT INTO operations (email_id, kind, from_folder_id, to_folder_id, created_at)
             SELECT e.id, 'move', e.outlook_folder_id, e.shown_folder_id, '2026-12-01T12:05:00Z'
             FROM emails e;",
        )
        .unwrap();

    let changed = page(
        FolderRole::Inbox,
        vec![],
        vec![present("m1", FolderRole::Inbox)],
        "inbox-2",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &changed).unwrap();

    assert_eq!(shown(&mailbox, "m1"), (FolderRole::Promotions, false));
}

#[test]
fn a_change_about_an_email_without_details_is_skipped_and_counted() {
    let mut mailbox = mailbox();
    let only_changes = page(
        FolderRole::Inbox,
        vec![],
        vec![present("m9", FolderRole::Inbox)],
        "inbox-1",
    );

    let summary = apply_page(&mut mailbox.connection, mailbox.account, &only_changes).unwrap();

    assert_eq!(summary.unknown, 1);
    assert!(emails(&mailbox.connection).is_empty());
}

#[test]
fn a_folder_is_listed_newest_first_in_pages() {
    let mut mailbox = mailbox();
    let new: Vec<_> = (0..5)
        .map(|i| email(&format!("m{i}"), FolderRole::Inbox, i))
        .collect();
    let changes = (0..5)
        .map(|i| present(&format!("m{i}"), FolderRole::Inbox))
        .collect();
    apply_page(
        &mut mailbox.connection,
        mailbox.account,
        &page(FolderRole::Inbox, new, changes, "c"),
    )
    .unwrap();

    let first = list_folder(
        &mailbox.connection,
        mailbox.account,
        FolderRole::Inbox,
        None,
        2,
    )
    .unwrap();
    let next = first.last().unwrap().next_page().unwrap();
    let second = list_folder(
        &mailbox.connection,
        mailbox.account,
        FolderRole::Inbox,
        Some(&next),
        2,
    )
    .unwrap();
    let next = second.last().unwrap().next_page().unwrap();
    let third = list_folder(
        &mailbox.connection,
        mailbox.account,
        FolderRole::Inbox,
        Some(&next),
        2,
    )
    .unwrap();

    let ids: Vec<_> = [first, second, third]
        .concat()
        .into_iter()
        .map(|listed| listed.id.as_str().to_owned())
        .collect();
    assert_eq!(ids, ["m4", "m3", "m2", "m1", "m0"]);
}

#[test]
fn emails_arriving_in_the_same_second_are_each_listed_once() {
    let mut mailbox = mailbox();
    let new: Vec<_> = (0..3)
        .map(|i| email(&format!("m{i}"), FolderRole::Inbox, 0))
        .collect();
    let changes = (0..3)
        .map(|i| present(&format!("m{i}"), FolderRole::Inbox))
        .collect();
    apply_page(
        &mut mailbox.connection,
        mailbox.account,
        &page(FolderRole::Inbox, new, changes, "c"),
    )
    .unwrap();

    let first = list_folder(
        &mailbox.connection,
        mailbox.account,
        FolderRole::Inbox,
        None,
        2,
    )
    .unwrap();
    let next = first.last().unwrap().next_page().unwrap();
    let second = list_folder(
        &mailbox.connection,
        mailbox.account,
        FolderRole::Inbox,
        Some(&next),
        2,
    )
    .unwrap();

    assert_eq!(first.len() + second.len(), 3);
}

#[test]
fn counts_list_every_folder_even_when_empty() {
    let mailbox = mailbox();
    let counts = count_by_folder(&mailbox.connection, mailbox.account).unwrap();
    assert_eq!(counts.len(), FolderRole::ALL.len());
    assert!(counts.iter().all(|(_, count)| *count == 0));
}

#[test]
fn the_provider_count_goes_by_date_and_by_the_folder_the_delta_saw() {
    let mut mailbox = mailbox();
    let inbox = page(
        FolderRole::Inbox,
        vec![
            email("antigo", FolderRole::Inbox, 0),
            email("novo", FolderRole::Inbox, 60),
            email("na-fila", FolderRole::Inbox, 90),
        ],
        vec![
            present("antigo", FolderRole::Inbox),
            present("novo", FolderRole::Inbox),
            present("na-fila", FolderRole::Inbox),
        ],
        "c-inbox",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &inbox).unwrap();
    let look = page(
        FolderRole::Look,
        vec![email("olhar", FolderRole::Look, 60)],
        vec![present("olhar", FolderRole::Look)],
        "c-look",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &look).unwrap();
    // A move the queue has not done yet changes only the folder shown.
    let start = OffsetDateTime::parse("2026-12-01T12:00:00Z", &Rfc3339).unwrap();
    crate::queue::enqueue_move(
        &mut mailbox.connection,
        mailbox.account,
        &MessageId::new("na-fila"),
        FolderRole::Promotions,
        start,
    )
    .unwrap();

    let since = start + Duration::minutes(30);
    let counts =
        count_by_provider_folder_since(&mailbox.connection, mailbox.account, since).unwrap();

    assert_eq!(counts.len(), FolderRole::ALL.len());
    let of = |role| counts.iter().find(|(r, _)| *r == role).unwrap().1;
    assert_eq!(of(FolderRole::Inbox), 2);
    assert_eq!(of(FolderRole::Look), 1);
    assert_eq!(of(FolderRole::Promotions), 0);
    // The app already shows the queued email in its new folder.
    assert_eq!(count(&mailbox, FolderRole::Promotions), 1);
}

#[test]
fn listed_emails_and_errors_never_show_the_email_text() {
    let mut mailbox = mailbox();
    let one = page(
        FolderRole::Inbox,
        vec![email("m1", FolderRole::Inbox, 0)],
        vec![present("m1", FolderRole::Inbox)],
        "c",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &one).unwrap();
    let listed = list_folder(
        &mailbox.connection,
        mailbox.account,
        FolderRole::Inbox,
        None,
        10,
    )
    .unwrap();
    let printed = format!("{listed:?} {}", StoreError::UnknownFolder);
    for text in ["Assunto inventado", "Loja Inventada", "loja@exemplo"] {
        assert!(!printed.contains(text), "{text}");
    }
    assert_eq!(listed[0].subject.expose(), "Assunto inventado m1");
}

#[test]
fn a_read_again_marks_only_what_did_not_come_back_since_its_date() {
    let mut mailbox = mailbox();
    let arrival = page(
        FolderRole::Inbox,
        vec![
            email("old", FolderRole::Inbox, 0),
            email("gone", FolderRole::Inbox, 60),
            email("back", FolderRole::Inbox, 61),
        ],
        vec![],
        "inbox-1",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &arrival).unwrap();
    let since = OffsetDateTime::parse("2026-12-01T12:30:00Z", &Rfc3339).unwrap();
    let came_back = HashSet::from([MessageId::new("back")]);

    let marked = mark_missing_outside(
        &mut mailbox.connection,
        mailbox.account,
        FolderRole::Inbox,
        &came_back,
        Some(since),
    )
    .unwrap();

    assert_eq!(marked, 1);
    assert_eq!(shown(&mailbox, "gone"), (FolderRole::Inbox, true));
    assert_eq!(shown(&mailbox, "old"), (FolderRole::Inbox, false));
    assert_eq!(shown(&mailbox, "back"), (FolderRole::Inbox, false));
    assert_eq!(
        folder(&mailbox.connection, mailbox.account, FolderRole::Inbox).unwrap(),
        Some(provider(FolderRole::Inbox))
    );
}

#[test]
fn a_new_folder_for_a_role_starts_that_folder_over() {
    let mut mailbox = mailbox();
    let arrival = page(
        FolderRole::Dangerous,
        vec![email("m1", FolderRole::Dangerous, 0)],
        vec![],
        "dangerous-1",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &arrival).unwrap();

    save_folder(
        &mailbox.connection,
        mailbox.account,
        FolderRole::Dangerous,
        &FolderId::new("f-dangerous-again"),
    )
    .unwrap();

    assert_eq!(
        folder(&mailbox.connection, mailbox.account, FolderRole::Dangerous).unwrap(),
        Some(FolderId::new("f-dangerous-again"))
    );
    assert_eq!(
        cursor(&mailbox.connection, mailbox.account, FolderRole::Dangerous).unwrap(),
        None
    );
    assert_eq!(shown(&mailbox, "m1"), (FolderRole::Dangerous, true));
    assert_eq!(count(&mailbox, FolderRole::Dangerous), 0);
}

#[test]
fn saving_the_same_folder_again_changes_nothing() {
    let mut mailbox = mailbox();
    let arrival = page(
        FolderRole::Inbox,
        vec![email("m1", FolderRole::Inbox, 0)],
        vec![],
        "inbox-1",
    );
    apply_page(&mut mailbox.connection, mailbox.account, &arrival).unwrap();

    save_folder(
        &mailbox.connection,
        mailbox.account,
        FolderRole::Inbox,
        &provider(FolderRole::Inbox),
    )
    .unwrap();

    assert_eq!(
        cursor(&mailbox.connection, mailbox.account, FolderRole::Inbox).unwrap(),
        Some(DeltaCursor::new("inbox-1"))
    );
    assert_eq!(shown(&mailbox, "m1"), (FolderRole::Inbox, false));
}
