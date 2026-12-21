//! The fake mailbox behaves as the sync tests will count on.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use super::*;

/// Runs a future that never waits, which is all the fake mailbox needs.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the fake mailbox never waits"),
    }
}

fn assert_send<T: Send>(value: T) -> T {
    value
}

/// A fixed time in December 2025, plus `minutes`.
fn at(minutes: u64) -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000 + minutes * 60)
}

fn id(value: &str) -> MessageId {
    MessageId::new(value)
}

/// Reads `folder` until it is up to date, and gives every change and the
/// cursor to read from next time.
fn read_all(
    mailbox: &FakeMailbox,
    folder: &FolderId,
    mut cursor: Option<DeltaCursor>,
) -> (Vec<MessageChange>, DeltaCursor) {
    let mut changes = Vec::new();
    loop {
        let page = block_on(mailbox.read_changes(folder, cursor.as_ref(), None)).unwrap();
        changes.extend(page.changes);
        if !page.has_more {
            return (changes, page.cursor);
        }
        cursor = Some(page.cursor);
    }
}

fn present(value: &str, folder: &FolderId) -> MessageChange {
    MessageChange::Present {
        id: id(value),
        folder: folder.clone(),
    }
}

fn removed(value: &str) -> MessageChange {
    MessageChange::Removed { id: id(value) }
}

#[test]
fn a_move_shows_in_the_delta_of_both_folders() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    let archive = mailbox.add_folder("Arquivo");
    mailbox.deliver(invented_email("m1", &inbox, at(0)));
    let (_, inbox_cursor) = read_all(&mailbox, &inbox, None);
    let (_, archive_cursor) = read_all(&mailbox, &archive, None);

    let outcome = block_on(mailbox.move_message(&id("m1"), &archive)).unwrap();

    assert_eq!(outcome, MoveOutcome::Moved);
    let (from_inbox, _) = read_all(&mailbox, &inbox, Some(inbox_cursor));
    let (into_archive, _) = read_all(&mailbox, &archive, Some(archive_cursor));
    assert_eq!(from_inbox, vec![removed("m1")]);
    assert_eq!(into_archive, vec![present("m1", &archive)]);
}

#[test]
fn a_move_by_the_person_shows_in_the_delta_too() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    let archive = mailbox.add_folder("Arquivo");
    mailbox.deliver(invented_email("m1", &inbox, at(0)));
    let (_, cursor) = read_all(&mailbox, &inbox, None);

    mailbox.move_by_person(&id("m1"), &archive);

    assert_eq!(
        read_all(&mailbox, &inbox, Some(cursor)).0,
        vec![removed("m1")]
    );
    assert_eq!(mailbox.folder_of(&id("m1")), Some(archive));
    assert_eq!(mailbox.calls().total(), 2);
}

#[test]
fn the_first_read_comes_in_pages_of_the_size_set() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    mailbox.set_page_size(2);
    for (n, name) in ["m1", "m2", "m3", "m4", "m5"].into_iter().enumerate() {
        mailbox.deliver(invented_email(name, &inbox, at(n.try_into().unwrap())));
    }

    let mut sizes = Vec::new();
    let mut cursor = None;
    loop {
        let page = block_on(mailbox.read_changes(&inbox, cursor.as_ref(), None)).unwrap();
        sizes.push((page.changes.len(), page.has_more));
        if !page.has_more {
            break;
        }
        cursor = Some(page.cursor);
    }

    assert_eq!(sizes, vec![(2, true), (2, true), (1, false)]);
    assert_eq!(mailbox.calls().read_changes, 3);
}

#[test]
fn reading_again_from_a_cursor_gives_the_same_changes_and_the_new_ones() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    mailbox.deliver(invented_email("m1", &inbox, at(0)));
    let (_, cursor) = read_all(&mailbox, &inbox, None);
    mailbox.deliver(invented_email("m2", &inbox, at(1)));
    let (first, _) = read_all(&mailbox, &inbox, Some(cursor.clone()));
    mailbox.deliver(invented_email("m3", &inbox, at(2)));

    let (again, _) = read_all(&mailbox, &inbox, Some(cursor));

    assert_eq!(first, vec![present("m2", &inbox)]);
    assert_eq!(again, vec![present("m2", &inbox), present("m3", &inbox)]);
}

#[test]
fn the_first_read_since_a_date_leaves_older_emails_out() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    mailbox.deliver(invented_email("old", &inbox, at(0)));
    mailbox.deliver(invented_email("new", &inbox, at(60)));

    let page = block_on(mailbox.read_changes(&inbox, None, Some(at(30)))).unwrap();
    let counted = block_on(mailbox.count_since(&inbox, at(30))).unwrap();

    assert_eq!(page.changes, vec![present("new", &inbox)]);
    assert_eq!(counted, 1);
}

#[test]
fn a_programmed_failure_happens_on_its_call_only() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    let wait = ConnectorError::RateLimited {
        retry_after: Some(Duration::from_secs(2)),
    };
    mailbox.fail_at(3, wait.clone());

    let first = block_on(mailbox.read_changes(&inbox, None, None));
    let second = block_on(mailbox.system_folder(SystemFolder::Inbox));
    let third = block_on(mailbox.read_changes(&inbox, None, None));
    let fourth = block_on(mailbox.read_changes(&inbox, None, None));

    assert!(first.is_ok());
    assert!(second.is_ok());
    assert_eq!(third, Err(wait));
    assert!(fourth.is_ok());
    assert_eq!(mailbox.calls().total(), 4);
}

#[test]
fn offline_lasts_from_its_call_until_the_connection_is_back() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    mailbox.offline_from(2);

    let first = block_on(mailbox.count_since(&inbox, at(0)));
    let second = block_on(mailbox.count_since(&inbox, at(0)));
    let third = block_on(mailbox.ensure_folder("Perigosos"));
    mailbox.reconnect();
    let fourth = block_on(mailbox.count_since(&inbox, at(0)));

    assert!(first.is_ok());
    assert_eq!(second, Err(ConnectorError::Offline));
    assert_eq!(third, Err(ConnectorError::Offline));
    assert!(fourth.is_ok());
    let calls = mailbox.calls();
    assert_eq!((calls.count_since, calls.ensure_folder), (3, 1));
}

#[test]
fn an_expired_cursor_asks_for_a_new_first_read() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    mailbox.deliver(invented_email("m1", &inbox, at(0)));
    let (_, cursor) = read_all(&mailbox, &inbox, None);

    mailbox.expire_cursors();

    let expired = block_on(mailbox.read_changes(&inbox, Some(&cursor), None));
    assert_eq!(expired, Err(ConnectorError::CursorExpired));
    assert_eq!(
        read_all(&mailbox, &inbox, None).0,
        vec![present("m1", &inbox)]
    );
}

#[test]
fn an_email_gone_before_its_details_are_read_is_not_found_in_its_place() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    mailbox.deliver(invented_email("m1", &inbox, at(0)));
    mailbox.deliver(invented_email("m2", &inbox, at(1)));
    let (_, cursor) = read_all(&mailbox, &inbox, None);

    mailbox.remove(&id("m1"));

    let details = block_on(mailbox.read_details(&[id("m1"), id("m2")])).unwrap();
    assert_eq!(details[0], Err(ConnectorError::NotFound));
    assert_eq!(details[1].as_ref().unwrap().id, id("m2"));
    assert_eq!(
        read_all(&mailbox, &inbox, Some(cursor)).0,
        vec![removed("m1")]
    );
}

#[test]
fn details_name_the_folder_the_email_is_in_now() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    let archive = mailbox.add_folder("Arquivo");
    mailbox.deliver(invented_email("m1", &inbox, at(0)));
    let (changes, _) = read_all(&mailbox, &inbox, None);

    mailbox.move_by_person(&id("m1"), &archive);

    assert_eq!(changes, vec![present("m1", &inbox)]);
    let details = block_on(mailbox.read_details(&[id("m1")])).unwrap();
    assert_eq!(details[0].as_ref().unwrap().folder, archive);
}

#[test]
fn moving_twice_logs_one_move() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    let dangerous = block_on(mailbox.ensure_folder("Perigosos")).unwrap();
    mailbox.deliver(invented_email("m1", &inbox, at(0)));
    let (_, cursor) = read_all(&mailbox, &dangerous, None);

    let first = block_on(mailbox.move_message(&id("m1"), &dangerous)).unwrap();
    let again = block_on(mailbox.move_message(&id("m1"), &dangerous)).unwrap();

    assert_eq!(
        (first, again),
        (MoveOutcome::Moved, MoveOutcome::AlreadyThere)
    );
    assert_eq!(
        read_all(&mailbox, &dangerous, Some(cursor)).0,
        vec![present("m1", &dangerous)]
    );
    assert_eq!(mailbox.calls().move_message, 2);
}

#[test]
fn ensuring_a_folder_twice_gives_the_same_folder() {
    let mailbox = FakeMailbox::default();

    let first = block_on(mailbox.ensure_folder("Vale uma olhada")).unwrap();
    let second = block_on(mailbox.ensure_folder("Vale uma olhada")).unwrap();
    let inbox = block_on(mailbox.system_folder(SystemFolder::Inbox)).unwrap();

    assert_eq!(first, second);
    assert_eq!(inbox, mailbox.inbox());
}

#[test]
fn moving_to_a_folder_that_does_not_exist_is_not_found() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    mailbox.deliver(invented_email("m1", &inbox, at(0)));

    let moved = block_on(mailbox.move_message(&id("m1"), &FolderId::new("nowhere")));

    assert_eq!(moved, Err(ConnectorError::NotFound));
    assert_eq!(mailbox.folder_of(&id("m1")), Some(inbox));
}

#[test]
fn its_futures_can_cross_threads() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();

    let page = block_on(assert_send(mailbox.read_changes(&inbox, None, None)));

    assert!(page.unwrap().changes.is_empty());
}

#[cfg(feature = "permanent-delete")]
#[test]
fn deleting_for_good_twice_finds_nothing_the_second_time() {
    let mailbox = FakeMailbox::default();
    let inbox = mailbox.inbox();
    mailbox.deliver(invented_email("m1", &inbox, at(0)));

    let first = block_on(mailbox.delete_permanently(&id("m1")));
    let again = block_on(mailbox.delete_permanently(&id("m1")));

    assert_eq!((first, again), (Ok(()), Err(ConnectorError::NotFound)));
    assert_eq!(mailbox.calls().delete_permanently, 2);
}
