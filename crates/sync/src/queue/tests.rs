//! The queue against the fake mailbox, on an encrypted test database with
//! invented emails.

use std::pin::pin;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use triador_connector_api::{FolderId, MessageId};
use triador_store::mirror::{self, FolderRole};
use triador_store::{DatabaseKey, migrate, open};

use super::*;
use crate::fake_mailbox::{FakeMailbox, invented_email};
use crate::round::sync_folders;

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the fake mailbox only waits where a test stalls it"),
    }
}

/// Records each wait and returns at once.
#[derive(Default)]
struct Waits(Mutex<Vec<Duration>>);

impl Sleep for Waits {
    async fn sleep(&self, duration: Duration) {
        self.0.lock().unwrap().push(duration);
    }
}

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
    waits: Waits,
}

impl Setup {
    /// The five folders saved, `emails` in the inbox, and one round done.
    fn new(emails: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut connection = open(
            &dir.path().join("db"),
            Some(&DatabaseKey::from_bytes([11; 32])),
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
        for (n, name) in emails.iter().enumerate() {
            let minutes = u64::try_from(n).unwrap();
            mailbox.deliver(invented_email(name, &mailbox.inbox(), at(minutes)));
        }
        let mut setup = Self {
            _dir: dir,
            connection,
            account,
            mailbox,
            waits: Waits::default(),
        };
        setup.round();
        setup
    }

    fn folder(&self, role: FolderRole) -> FolderId {
        mirror::folder(&self.connection, self.account, role)
            .unwrap()
            .unwrap()
    }

    fn round(&mut self) {
        block_on(sync_folders(
            &self.mailbox,
            &crate::triage::untouched(),
            &mut self.connection,
            self.account,
            None,
            triador_connector_api::OffsetDateTime::UNIX_EPOCH,
        ))
        .unwrap();
    }

    fn enqueue(&mut self, email: &str, role: FolderRole) {
        queue::enqueue_move(
            &mut self.connection,
            self.account,
            &id(email),
            role,
            at(100),
        )
        .unwrap()
        .unwrap();
    }

    fn run(&mut self) -> Result<QueueSummary, SyncError> {
        block_on(run_queue(
            &self.mailbox,
            &self.waits,
            &mut self.connection,
            self.account,
            at(101),
        ))
    }

    /// The folder the app shows `email` in, if it shows it at all.
    fn shown(&self, email: &str) -> Option<FolderRole> {
        FolderRole::ALL.into_iter().find(|role| {
            mirror::list_folder(&self.connection, self.account, *role, None, 100)
                .unwrap()
                .iter()
                .any(|listed| listed.id == id(email))
        })
    }

    fn pending(&self) -> u64 {
        queue::pending_count(&self.connection, self.account).unwrap()
    }

    /// The number of the next call the mailbox will get.
    fn next_call(&self) -> usize {
        self.mailbox.calls().total() + 1
    }
}

#[test]
fn a_queued_move_reaches_the_provider() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Promotions);

    let summary = setup.run().unwrap();

    assert_eq!(summary.done, 1);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.folder(FolderRole::Promotions))
    );
    assert_eq!(setup.shown("m1"), Some(FolderRole::Promotions));
    assert_eq!(setup.pending(), 0);
}

#[test]
fn closing_after_the_provider_moved_and_before_the_mark_moves_once() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    // The first call reads where the email is; the second moves it.
    let move_call = setup.next_call() + 1;
    setup.mailbox.stall_after(move_call);
    {
        let run = run_queue(
            &setup.mailbox,
            &setup.waits,
            &mut setup.connection,
            setup.account,
            at(101),
        );
        let mut run = pin!(run);
        let poll = run.as_mut().poll(&mut Context::from_waker(Waker::noop()));
        assert!(poll.is_pending(), "the app closes while the move answers");
    }
    assert_eq!(setup.pending(), 1);

    // The app opens again: a round, then the queue.
    setup.round();
    let summary = setup.run().unwrap();

    assert_eq!(summary.done, 1);
    assert_eq!(setup.mailbox.calls().move_messages, 1);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.folder(FolderRole::Look))
    );
    assert_eq!(setup.shown("m1"), Some(FolderRole::Look));
    assert_eq!(setup.pending(), 0);
}

#[test]
fn without_a_connection_the_move_waits_for_the_next_round() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    setup.mailbox.offline_from(setup.next_call());

    let stopped = setup.run();

    assert!(matches!(stopped, Err(SyncError::Offline)));
    assert_eq!(setup.pending(), 1);
    assert_eq!(setup.shown("m1"), Some(FolderRole::Look));
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.mailbox.inbox())
    );
    setup.mailbox.reconnect();
    setup.round();
    let summary = setup.run().unwrap();
    assert_eq!(summary.done, 1);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.folder(FolderRole::Look))
    );
}

#[test]
fn a_move_by_hand_in_outlook_first_wins() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    setup
        .mailbox
        .move_by_person(&id("m1"), &setup.folder(FolderRole::Dangerous));
    setup.round();

    let summary = setup.run().unwrap();

    assert_eq!(summary.discarded, 1);
    assert_eq!(setup.mailbox.calls().move_messages, 0);
    assert_eq!(setup.shown("m1"), Some(FolderRole::Dangerous));
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.folder(FolderRole::Dangerous))
    );
}

#[test]
fn a_short_wait_asked_by_the_provider_is_waited_and_the_move_goes_on() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    // The move, after the read of where the email is.
    setup.mailbox.fail_at(
        setup.next_call() + 1,
        ConnectorError::RateLimited {
            retry_after: Some(Duration::from_secs(2)),
        },
    );

    let summary = setup.run().unwrap();

    assert_eq!((summary.done, summary.waits), (1, 1));
    // Where the email is was read again before the second try.
    assert_eq!(setup.mailbox.calls().locate_messages, 2);
    assert_eq!(*setup.waits.0.lock().unwrap(), vec![Duration::from_secs(2)]);
    assert_eq!(setup.mailbox.calls().move_messages, 2);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.folder(FolderRole::Look))
    );
}

#[test]
fn a_long_wait_asked_by_the_provider_stops_the_queue() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    let wait = Some(Duration::from_secs(300));
    setup.mailbox.fail_at(
        setup.next_call(),
        ConnectorError::RateLimited { retry_after: wait },
    );

    let stopped = setup.run();

    assert!(matches!(stopped, Err(SyncError::RateLimited { retry_after }) if retry_after == wait));
    assert!(setup.waits.0.lock().unwrap().is_empty());
    assert_eq!(setup.pending(), 1);
}

#[test]
fn a_sign_in_request_stops_the_queue_with_the_move_pending() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    setup
        .mailbox
        .fail_at(setup.next_call(), ConnectorError::SignInNeeded);

    let stopped = setup.run();

    assert!(matches!(stopped, Err(SyncError::SignInNeeded)));
    assert_eq!(setup.pending(), 1);
}

#[test]
fn a_move_of_an_email_that_is_gone_is_dropped() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    setup.mailbox.remove(&id("m1"));

    let summary = setup.run().unwrap();

    assert_eq!(summary.discarded, 1);
    assert_eq!(setup.pending(), 0);
    assert_eq!(setup.shown("m1"), Some(FolderRole::Inbox));
}

#[test]
fn moves_of_one_email_run_in_order() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    setup.enqueue("m1", FolderRole::Dangerous);

    let summary = setup.run().unwrap();

    assert_eq!(summary.done, 2);
    assert_eq!(setup.mailbox.calls().move_messages, 2);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.folder(FolderRole::Dangerous))
    );
    assert_eq!(setup.shown("m1"), Some(FolderRole::Dangerous));
}

#[test]
fn the_delta_after_a_finished_move_leaves_the_email_where_the_app_put_it() {
    let mut setup = Setup::new(&["m1", "m2"]);
    setup.enqueue("m1", FolderRole::Look);
    setup.run().unwrap();

    setup.round();

    assert_eq!(setup.shown("m1"), Some(FolderRole::Look));
    assert_eq!(setup.shown("m2"), Some(FolderRole::Inbox));
    assert_eq!(setup.pending(), 0);
}

#[test]
fn a_move_the_provider_refuses_is_dropped_and_the_queue_goes_on() {
    let mut setup = Setup::new(&["m1", "m2"]);
    setup.enqueue("m1", FolderRole::Look);
    setup.enqueue("m2", FolderRole::Promotions);
    setup
        .mailbox
        .fail_move(&id("m1"), ConnectorError::Unexpected("status 400".into()));

    let summary = setup.run().unwrap();

    assert_eq!((summary.failed, summary.done), (1, 1));
    assert_eq!(setup.shown("m1"), Some(FolderRole::Inbox));
    assert_eq!(setup.shown("m2"), Some(FolderRole::Promotions));
}

#[test]
fn a_move_seen_leaving_but_not_yet_arriving_is_asked_about() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    // The provider moved it, but only the inbox's delta has been read.
    setup
        .mailbox
        .move_by_person(&id("m1"), &setup.folder(FolderRole::Look));
    let inbox_only = page_of_inbox(&setup);
    mirror::apply_page(&mut setup.connection, setup.account, &inbox_only).unwrap();

    let summary = setup.run().unwrap();

    assert_eq!(summary.done, 1);
    assert_eq!(setup.mailbox.calls().move_messages, 0);
    setup.round();
    assert_eq!(setup.shown("m1"), Some(FolderRole::Look));
}

#[test]
fn a_move_by_hand_to_a_folder_the_app_does_not_follow_wins() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    let archive = setup.mailbox.add_folder("Arquivo");
    setup.mailbox.move_by_person(&id("m1"), &archive);
    setup.round();

    let summary = setup.run().unwrap();

    assert_eq!(summary.discarded, 1);
    assert_eq!(setup.mailbox.calls().move_messages, 0);
    assert_eq!(setup.mailbox.folder_of(&id("m1")), Some(archive));
    assert_eq!(setup.shown("m1"), None);
}

/// The inbox's next delta page, as the round would save it.
fn page_of_inbox(setup: &Setup) -> mirror::Page {
    let cursor = mirror::cursor(&setup.connection, setup.account, FolderRole::Inbox)
        .unwrap()
        .unwrap();
    let page = block_on(
        setup
            .mailbox
            .read_changes(&setup.mailbox.inbox(), Some(&cursor), None),
    )
    .unwrap();
    mirror::Page {
        folder: FolderRole::Inbox,
        new_messages: vec![],
        changes: page.changes,
        cursor: page.cursor,
    }
}

#[test]
fn when_a_move_is_dropped_the_next_move_of_the_same_email_is_dropped_too() {
    // A: inbox to Promoções e avisos. B: from there to Vale uma olhada.
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Promotions);
    setup.enqueue("m1", FolderRole::Look);
    setup
        .mailbox
        .move_by_person(&id("m1"), &setup.folder(FolderRole::Dangerous));
    setup.round();

    let summary = setup.run().unwrap();

    assert_eq!(summary.discarded, 2);
    assert_eq!(setup.mailbox.calls().move_messages, 0);
    assert_eq!(setup.shown("m1"), Some(FolderRole::Dangerous));
    assert_eq!(setup.pending(), 0);
}

#[test]
fn when_a_move_fails_the_next_move_of_the_same_email_is_dropped() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Promotions);
    setup.enqueue("m1", FolderRole::Look);
    setup
        .mailbox
        .fail_move(&id("m1"), ConnectorError::Unexpected("status 400".into()));

    let summary = setup.run().unwrap();

    assert_eq!((summary.failed, summary.discarded), (1, 1));
    assert_eq!(setup.mailbox.calls().move_messages, 1);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.mailbox.inbox())
    );
    assert_eq!(setup.shown("m1"), Some(FolderRole::Inbox));
    assert_eq!(setup.pending(), 0);
}

#[test]
fn forty_five_moves_go_in_three_calls() {
    let names: Vec<String> = (0..45).map(|n| format!("m{n:02}")).collect();
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut setup = Setup::new(&refs);
    for name in &refs {
        setup.enqueue(name, FolderRole::Promotions);
    }

    let summary = setup.run().unwrap();

    assert_eq!(summary.done, 45);
    assert_eq!(setup.mailbox.calls().move_messages, 3);
    assert_eq!(setup.mailbox.batch_sizes(), vec![20, 20, 5]);
    assert_eq!(
        setup
            .mailbox
            .emails_in(&setup.folder(FolderRole::Promotions))
            .len(),
        45
    );
    assert_eq!(setup.pending(), 0);
}

#[test]
fn a_gone_email_in_the_middle_of_a_batch_drops_only_its_move() {
    let mut setup = Setup::new(&["m1", "m2", "m3"]);
    for name in ["m1", "m2", "m3"] {
        setup.enqueue(name, FolderRole::Look);
    }
    setup.mailbox.fail_move(&id("m2"), ConnectorError::NotFound);

    let summary = setup.run().unwrap();

    assert_eq!((summary.done, summary.discarded), (2, 1));
    assert_eq!(setup.mailbox.calls().move_messages, 1);
    assert_eq!(setup.shown("m1"), Some(FolderRole::Look));
    assert_eq!(setup.shown("m2"), Some(FolderRole::Inbox));
    assert_eq!(setup.shown("m3"), Some(FolderRole::Look));
}

#[test]
fn a_throttled_move_waits_and_only_it_goes_again() {
    let mut setup = Setup::new(&["m1", "m2", "m3"]);
    for name in ["m1", "m2", "m3"] {
        setup.enqueue(name, FolderRole::Promotions);
    }
    setup.mailbox.fail_move(
        &id("m2"),
        ConnectorError::RateLimited {
            retry_after: Some(Duration::from_secs(2)),
        },
    );

    let summary = setup.run().unwrap();

    assert_eq!((summary.done, summary.waits), (3, 1));
    assert_eq!(*setup.waits.0.lock().unwrap(), vec![Duration::from_secs(2)]);
    assert_eq!(setup.mailbox.batch_sizes(), vec![3, 1]);
    assert_eq!(setup.pending(), 0);
}

#[test]
fn a_move_held_for_long_stops_the_queue_with_only_it_pending() {
    let mut setup = Setup::new(&["m1", "m2", "m3"]);
    for name in ["m1", "m2", "m3"] {
        setup.enqueue(name, FolderRole::Promotions);
    }
    let wait = Some(Duration::from_secs(300));
    setup
        .mailbox
        .fail_move(&id("m2"), ConnectorError::RateLimited { retry_after: wait });

    let stopped = setup.run();

    assert!(matches!(stopped, Err(SyncError::RateLimited { retry_after }) if retry_after == wait));
    assert!(setup.waits.0.lock().unwrap().is_empty());
    assert_eq!(setup.pending(), 1);
    assert_eq!(setup.shown("m1"), Some(FolderRole::Promotions));
    assert_eq!(setup.shown("m3"), Some(FolderRole::Promotions));
}

#[test]
fn an_email_moved_by_hand_between_the_delta_and_the_batch_is_left_alone() {
    let mut setup = Setup::new(&["m1", "m2", "m3"]);
    for email in ["m1", "m2", "m3"] {
        setup.enqueue(email, FolderRole::Promotions);
    }
    // The person moves m2 after the delta read and before the batch: the
    // app has not seen it.
    let archive = setup.mailbox.add_folder("Arquivo morto");
    setup.mailbox.move_by_person(&id("m2"), &archive);

    let summary = setup.run().unwrap();

    assert_eq!((summary.done, summary.discarded), (2, 1));
    assert_eq!(setup.mailbox.folder_of(&id("m2")), Some(archive));
    assert_eq!(setup.mailbox.batch_sizes(), vec![2]);
    assert_eq!(setup.mailbox.calls().locate_messages, 1);
    for email in ["m1", "m3"] {
        assert_eq!(
            setup.mailbox.folder_of(&id(email)),
            Some(setup.folder(FolderRole::Promotions))
        );
    }
    assert_eq!(setup.pending(), 0);
    // The next delta shows m2 where the person put it, out of the
    // followed folders.
    setup.round();
    assert_eq!(setup.shown("m2"), None);
}

#[test]
fn an_email_moved_by_hand_to_another_followed_folder_before_the_batch_stays_there() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Promotions);
    setup
        .mailbox
        .move_by_person(&id("m1"), &setup.folder(FolderRole::Look));

    let summary = setup.run().unwrap();

    assert_eq!(summary.discarded, 1);
    assert_eq!(setup.mailbox.calls().move_messages, 0);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.folder(FolderRole::Look))
    );
    setup.round();
    assert_eq!(setup.shown("m1"), Some(FolderRole::Look));
}

#[test]
fn a_gone_email_in_the_read_before_the_batch_drops_only_its_move() {
    let mut setup = Setup::new(&["m1", "m2"]);
    setup.enqueue("m1", FolderRole::Look);
    setup.enqueue("m2", FolderRole::Look);
    setup
        .mailbox
        .fail_locate(&id("m1"), ConnectorError::NotFound);

    let summary = setup.run().unwrap();

    assert_eq!((summary.done, summary.discarded), (1, 1));
    assert_eq!(setup.mailbox.batch_sizes(), vec![1]);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.mailbox.inbox())
    );
    assert_eq!(
        setup.mailbox.folder_of(&id("m2")),
        Some(setup.folder(FolderRole::Look))
    );
}

#[test]
fn an_email_already_where_the_move_goes_is_marked_done_without_a_move() {
    let mut setup = Setup::new(&["m1"]);
    setup.enqueue("m1", FolderRole::Look);
    // The provider moved it, and the app closed before hearing back and
    // before any delta.
    setup
        .mailbox
        .move_by_person(&id("m1"), &setup.folder(FolderRole::Look));

    let summary = setup.run().unwrap();

    assert_eq!(summary.done, 1);
    assert_eq!(setup.mailbox.calls().move_messages, 0);
    assert_eq!(setup.shown("m1"), Some(FolderRole::Look));
}

#[test]
fn an_error_in_the_read_before_the_batch_moves_nothing() {
    let mut setup = Setup::new(&["m1", "m2"]);
    setup.enqueue("m1", FolderRole::Look);
    setup.enqueue("m2", FolderRole::Look);
    setup.mailbox.fail_locate(
        &id("m1"),
        ConnectorError::Unexpected("erro inventado".into()),
    );
    setup
        .mailbox
        .fail_locate(&id("m2"), ConnectorError::SignInNeeded);

    let stopped = setup.run();

    assert!(matches!(stopped, Err(SyncError::SignInNeeded)));
    assert_eq!(setup.mailbox.calls().move_messages, 0);
    // m1 is dropped as failed; m2 waits for the next round.
    assert_eq!(setup.pending(), 1);
    assert_eq!(
        setup.mailbox.folder_of(&id("m1")),
        Some(setup.mailbox.inbox())
    );
}
