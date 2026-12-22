//! Sync rounds against the fake mailbox, on an encrypted test database with
//! invented emails.

use std::future::Future;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

use triador_store::{DatabaseKey, migrate, open};

use super::*;
use crate::fake_mailbox::{FakeMailbox, invented_email};

/// Runs a future that never waits, which is all the fake mailbox needs.
fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the fake mailbox only waits where a test stalls it"),
    }
}

/// A fixed time in December 2025, plus `minutes`.
fn at(minutes: u64) -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::from_secs(1_765_000_000 + minutes * 60)
}

fn id(value: &str) -> MessageId {
    MessageId::new(value)
}

struct Setup {
    _dir: tempfile::TempDir,
    connection: Connection,
    account: AccountId,
    mailbox: FakeMailbox,
}

impl Setup {
    /// A mailbox with the five followed folders, each saved in the
    /// database, and no email yet.
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut connection = open(
            &dir.path().join("db"),
            Some(&DatabaseKey::from_bytes([7; 32])),
        )
        .unwrap();
        migrate(&mut connection).unwrap();
        let account = mirror::ensure_account(&connection, "outlook", "conta-inventada").unwrap();
        let mailbox = FakeMailbox::default();
        let folders = [
            (FolderRole::Inbox, mailbox.inbox()),
            (FolderRole::DeletedItems, mailbox.deleted_items()),
            (FolderRole::Look, mailbox.add_folder("Vale uma olhada")),
            (
                FolderRole::Promotions,
                mailbox.add_folder("Promoções e avisos"),
            ),
            (FolderRole::Dangerous, mailbox.add_folder("Perigosos")),
        ];
        for (role, folder) in &folders {
            mirror::save_folder(&connection, account, *role, folder).unwrap();
        }
        Self {
            _dir: dir,
            connection,
            account,
            mailbox,
        }
    }

    fn folder(&self, role: FolderRole) -> FolderId {
        mirror::folder(&self.connection, self.account, role)
            .unwrap()
            .unwrap()
    }

    fn deliver(&self, emails: &[&str], role: FolderRole) {
        let folder = self.folder(role);
        for (n, name) in emails.iter().enumerate() {
            let minutes = u64::try_from(n).unwrap();
            self.mailbox
                .deliver(invented_email(name, &folder, at(minutes)));
        }
    }

    fn round(&mut self) -> Result<RoundSummary, SyncError> {
        block_on(sync_folders(
            &self.mailbox,
            &crate::triage::untouched(),
            &mut self.connection,
            self.account,
            None,
            triador_connector_api::OffsetDateTime::UNIX_EPOCH,
        ))
    }

    /// The emails the app shows in `role`, sorted.
    fn shown(&self, role: FolderRole) -> Vec<MessageId> {
        let listed = mirror::list_folder(&self.connection, self.account, role, None, 1000).unwrap();
        let mut emails: Vec<MessageId> = listed.into_iter().map(|email| email.id).collect();
        emails.sort();
        emails
    }

    /// The database shows each followed folder as the mailbox has it, and
    /// keeps each email once.
    fn assert_mirrors_the_mailbox(&self) {
        for role in FolderRole::ALL {
            assert_eq!(
                self.shown(role),
                self.mailbox.emails_in(&self.folder(role)),
                "{role:?}"
            );
        }
        let (rows, distinct): (i64, i64) = self
            .connection
            .query_row(
                "SELECT count(*), count(DISTINCT provider_id) FROM emails",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(rows, distinct, "no email is kept twice");
    }

    fn inbox_summary(summary: &RoundSummary) -> FolderSummary {
        summary
            .folders
            .iter()
            .find(|(role, _)| *role == FolderRole::Inbox)
            .unwrap()
            .1
    }
}

#[test]
fn a_round_mirrors_every_followed_folder() {
    let mut setup = Setup::new();
    setup.deliver(&["m1", "m2"], FolderRole::Inbox);
    setup.deliver(&["p1"], FolderRole::Promotions);

    let summary = setup.round().unwrap();

    setup.assert_mirrors_the_mailbox();
    assert_eq!(summary.folders.len(), 5);
    assert!(summary.not_set_up.is_empty() && summary.gone.is_empty());
    assert_eq!(Setup::inbox_summary(&summary).added, 2);
}

#[test]
fn a_dropped_connection_on_the_second_of_three_pages_loses_nothing() {
    let mut setup = Setup::new();
    setup.mailbox.set_page_size(2);
    setup.deliver(&["m1", "m2", "m3", "m4", "m5", "m6"], FolderRole::Inbox);
    // Call 1 reads the first inbox page and 2 its details; 3 is the second.
    setup.mailbox.offline_from(3);

    let stopped = setup.round();

    assert!(matches!(stopped, Err(SyncError::Offline)));
    assert_eq!(setup.shown(FolderRole::Inbox), vec![id("m1"), id("m2")]);
    setup.mailbox.reconnect();
    setup.round().unwrap();
    setup.assert_mirrors_the_mailbox();
}

#[test]
fn a_round_dropped_in_the_middle_and_started_again_ends_the_same() {
    let mut setup = Setup::new();
    setup.mailbox.set_page_size(2);
    setup.deliver(&["m1", "m2", "m3", "m4", "m5"], FolderRole::Inbox);
    setup.mailbox.stall_at(4);

    {
        let triage = crate::triage::untouched();
        let round = sync_folders(
            &setup.mailbox,
            &triage,
            &mut setup.connection,
            setup.account,
            None,
            triador_connector_api::OffsetDateTime::UNIX_EPOCH,
        );
        let mut round = pin!(round);
        let poll = round.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        assert!(poll.is_pending(), "the round waits on the stalled call");
    }

    setup.round().unwrap();
    setup.assert_mirrors_the_mailbox();
}

#[test]
fn an_expired_cursor_reads_the_folder_again_without_duplicates() {
    let mut setup = Setup::new();
    setup.deliver(&["m1", "m2", "m3"], FolderRole::Inbox);
    setup.round().unwrap();
    let archive = setup.mailbox.add_folder("Arquivo");
    setup.mailbox.move_by_person(&id("m2"), &archive);
    setup.mailbox.deliver(invented_email(
        "m4",
        &setup.folder(FolderRole::Inbox),
        at(10),
    ));
    setup.mailbox.expire_cursors();

    let summary = setup.round().unwrap();

    let inbox = Setup::inbox_summary(&summary);
    assert!(inbox.read_again);
    assert_eq!((inbox.added, inbox.left), (1, 1));
    setup.assert_mirrors_the_mailbox();
    // The next round goes on from the new cursor.
    let next = setup.round().unwrap();
    assert!(!Setup::inbox_summary(&next).read_again);
}

#[test]
fn an_email_moved_from_the_inbox_to_dangerous_ends_there() {
    let mut setup = Setup::new();
    setup.deliver(&["m1", "m2"], FolderRole::Inbox);
    setup.round().unwrap();

    setup
        .mailbox
        .move_by_person(&id("m1"), &setup.folder(FolderRole::Dangerous));
    setup.round().unwrap();

    assert_eq!(setup.shown(FolderRole::Dangerous), vec![id("m1")]);
    assert_eq!(setup.shown(FolderRole::Inbox), vec![id("m2")]);
    setup.assert_mirrors_the_mailbox();
}

#[test]
fn thirty_new_emails_ask_for_details_once_and_a_move_asks_for_none() {
    let mut setup = Setup::new();
    setup.mailbox.set_page_size(50);
    let names: Vec<String> = (1..=30).map(|n| format!("m{n}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    setup.deliver(&names, FolderRole::Inbox);

    let summary = setup.round().unwrap();

    assert_eq!(setup.mailbox.calls().read_details, 1);
    assert_eq!(Setup::inbox_summary(&summary).detail_reads, 1);
    setup
        .mailbox
        .move_by_person(&id("m7"), &setup.folder(FolderRole::Promotions));
    setup.round().unwrap();
    assert_eq!(setup.mailbox.calls().read_details, 1);
    setup.assert_mirrors_the_mailbox();
}

#[test]
fn an_email_gone_before_its_details_are_read_is_skipped() {
    let mut setup = Setup::new();
    setup.deliver(&["m1"], FolderRole::Inbox);
    setup.round().unwrap();
    setup.mailbox.deliver(invented_email(
        "m2",
        &setup.folder(FolderRole::Inbox),
        at(5),
    ));
    setup.mailbox.remove(&id("m2"));

    let summary = setup.round().unwrap();

    assert_eq!(Setup::inbox_summary(&summary).unknown, 1);
    setup.assert_mirrors_the_mailbox();
}

#[test]
fn an_email_whose_details_fail_is_skipped_and_the_round_goes_on() {
    let mut setup = Setup::new();
    setup.deliver(&["m1", "m2", "m3"], FolderRole::Inbox);
    setup.deliver(&["p1"], FolderRole::Promotions);
    setup.mailbox.break_details(
        &id("m2"),
        ConnectorError::Unexpected("a date it can't read".into()),
    );

    let summary = setup.round().unwrap();

    let inbox = Setup::inbox_summary(&summary);
    assert_eq!((inbox.added, inbox.failed_details), (2, 1));
    assert_eq!(setup.shown(FolderRole::Inbox), vec![id("m1"), id("m3")]);
    assert!(
        mirror::cursor(&setup.connection, setup.account, FolderRole::Inbox)
            .unwrap()
            .is_some()
    );
    assert_eq!(setup.shown(FolderRole::Promotions), vec![id("p1")]);
    assert_eq!(summary.folders.len(), 5);
}

#[test]
fn a_dropped_connection_in_one_email_details_stops_the_round() {
    let mut setup = Setup::new();
    setup.deliver(&["m1", "m2"], FolderRole::Inbox);
    setup
        .mailbox
        .break_details(&id("m2"), ConnectorError::Offline);

    let stopped = setup.round();

    assert!(matches!(stopped, Err(SyncError::Offline)));
    assert!(setup.shown(FolderRole::Inbox).is_empty());
    assert_eq!(
        mirror::cursor(&setup.connection, setup.account, FolderRole::Inbox).unwrap(),
        None
    );
}

#[test]
fn a_sign_in_request_stops_the_round_at_once() {
    let mut setup = Setup::new();
    setup.deliver(&["m1"], FolderRole::Inbox);
    setup.mailbox.fail_at(1, ConnectorError::SignInNeeded);

    let stopped = setup.round();

    assert!(matches!(stopped, Err(SyncError::SignInNeeded)));
    assert_eq!(setup.mailbox.calls().total(), 1);
    assert!(setup.shown(FolderRole::Inbox).is_empty());
}

#[test]
fn a_long_wait_asked_by_the_provider_stops_the_round_with_it() {
    let mut setup = Setup::new();
    setup.deliver(&["m1"], FolderRole::Inbox);
    let wait = Some(Duration::from_secs(120));
    setup
        .mailbox
        .fail_at(2, ConnectorError::RateLimited { retry_after: wait });

    let stopped = setup.round();

    assert!(matches!(stopped, Err(SyncError::RateLimited { retry_after }) if retry_after == wait));
    assert_eq!(
        mirror::cursor(&setup.connection, setup.account, FolderRole::Inbox).unwrap(),
        None
    );
}

#[test]
fn a_folder_the_provider_lost_is_skipped_and_the_others_go_on() {
    let mut setup = Setup::new();
    setup.deliver(&["m1"], FolderRole::Inbox);
    mirror::save_folder(
        &setup.connection,
        setup.account,
        FolderRole::Look,
        &FolderId::new("deleted-by-the-person"),
    )
    .unwrap();

    let summary = setup.round().unwrap();

    assert_eq!(summary.gone, vec![FolderRole::Look]);
    assert_eq!(setup.shown(FolderRole::Inbox), vec![id("m1")]);
}

#[test]
fn errors_say_nothing_about_the_emails() {
    let shown = [
        SyncError::Offline,
        SyncError::RateLimited { retry_after: None },
        SyncError::SignInNeeded,
        SyncError::Provider(ConnectorError::CursorExpired),
    ]
    .map(|error| error.to_string());

    for text in shown {
        assert!(text.starts_with("the sync stopped"), "{text}");
        assert!(!text.contains("inventad"));
    }
}
