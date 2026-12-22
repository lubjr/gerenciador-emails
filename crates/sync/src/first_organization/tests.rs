//! The first organization against a fake mailbox of 45 days of invented
//! emails, on an encrypted test database.

use std::pin::pin;
use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use triador_connector_api::{FolderId, MessageId};
use triador_store::{DatabaseKey, migrate, open};

use triador_ai::{Category, Classification, ClassifyError, EmailKind, Input, TokenUsage};

use super::*;
use crate::fake_mailbox::{FakeMailbox, invented_email};
use crate::queue::{QueueSummary, Sleep, run_queue};
use crate::round::sync_folders;
use crate::triage::{NoAi, TriageSettings};

fn block_on<F: Future>(future: F) -> F::Output {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    match future.as_mut().poll(&mut context) {
        Poll::Ready(output) => output,
        Poll::Pending => panic!("the fake mailbox never waits here"),
    }
}

struct NoWait;

impl Sleep for NoWait {
    async fn sleep(&self, _duration: Duration) {}
}

/// 22 December 2025, noon UTC: "now" in every test.
fn now() -> OffsetDateTime {
    OffsetDateTime::UNIX_EPOCH + Duration::from_secs(1_766_404_800)
}

fn days_ago(days: u64, hours: u64) -> OffsetDateTime {
    now() - Duration::from_secs(days * 24 * 3600 + hours * 3600)
}

const DAY_OF: fn(&str) -> u64 = |id| id.trim_start_matches("day-").parse().unwrap();

/// The AI of the tests: it records each email it is asked about and the
/// progress at that moment, and sends every third one to Promoções e
/// avisos, the others to Importante. It can pause the organization after a
/// number of emails, through a connection of its own.
struct Recorder {
    seen: Mutex<Vec<MessageId>>,
    every_third_to_promotions: bool,
    pause_after: Option<usize>,
    side: Mutex<Connection>,
    account: AccountId,
    progress: Mutex<Vec<u64>>,
}

impl Classifier for Recorder {
    fn model(&self) -> &str {
        "gravador"
    }

    async fn classify(&self, input: &Input) -> Result<Classification, ClassifyError> {
        let id = input
            .subject()
            .expose()
            .trim_start_matches("Assunto inventado ")
            .to_owned();
        let count = {
            let mut seen = self.seen.lock().unwrap();
            seen.push(MessageId::new(id));
            seen.len()
        };
        let side = self.side.lock().unwrap();
        let done = first_organization::progress(&side, self.account)
            .unwrap()
            .unwrap()
            .done;
        self.progress.lock().unwrap().push(done);
        if self.pause_after == Some(count) {
            first_organization::pause(&side, self.account).unwrap();
        }
        let to_promotions = self.every_third_to_promotions && count % 3 == 0;
        Ok(Classification {
            category: if to_promotions {
                Category::PromocoesEAvisos
            } else {
                Category::Importante
            },
            confidence: 0.95,
            reason: "Motivo inventado".into(),
            kind: EmailKind::Outro,
            fallback: None,
            usage: TokenUsage {
                input: 100,
                output: 10,
                thinking: 0,
            },
        })
    }
}

/// One call at a time, so the order of the calls is the order of the
/// emails.
fn one_at_a_time() -> TriageSettings {
    TriageSettings {
        concurrency: 1,
        ..TriageSettings::default()
    }
}

struct Setup {
    dir: tempfile::TempDir,
    connection: Connection,
    account: AccountId,
    mailbox: FakeMailbox,
}

const KEY: [u8; 32] = [13; 32];

impl Setup {
    /// The five folders saved, and one email a day in the inbox for the
    /// last 45 days, each an hour before that day's "now".
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut connection =
            open(&dir.path().join("db"), Some(&DatabaseKey::from_bytes(KEY))).unwrap();
        migrate(&mut connection).unwrap();
        let account = mirror::ensure_account(&connection, "outlook", "conta-inventada").unwrap();
        let mailbox = FakeMailbox::default();
        mailbox.set_page_size(7);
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
        for day in 0..45 {
            let id = format!("day-{day:02}");
            mailbox.deliver(invented_email(&id, &mailbox.inbox(), days_ago(day, 1)));
        }
        Self {
            dir,
            connection,
            account,
            mailbox,
        }
    }

    fn recorder(&self, every_third_to_promotions: bool, pause_after: Option<usize>) -> Recorder {
        let side = open(
            &self.dir.path().join("db"),
            Some(&DatabaseKey::from_bytes(KEY)),
        )
        .unwrap();
        Recorder {
            seen: Mutex::new(Vec::new()),
            every_third_to_promotions,
            pause_after,
            side: Mutex::new(side),
            account: self.account,
            progress: Mutex::new(Vec::new()),
        }
    }

    fn organize(&mut self, ai: &Recorder) -> Result<OrganizationRun, SyncError> {
        let triage = Triage::new(ai, NoWait, one_at_a_time());
        block_on(organize(
            &self.mailbox,
            &triage,
            &mut self.connection,
            self.account,
            now(),
            DEFAULT_DAYS,
        ))
    }

    fn run_queue(&mut self) -> QueueSummary {
        block_on(run_queue(
            &self.mailbox,
            &NoWait,
            &mut self.connection,
            self.account,
            now(),
        ))
        .unwrap()
    }

    fn rows(&self) -> (i64, i64) {
        self.connection
            .query_row(
                "SELECT count(*), count(DISTINCT provider_id) FROM emails",
                [],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap()
    }

    fn folder(&self, role: FolderRole) -> FolderId {
        mirror::folder(&self.connection, self.account, role)
            .unwrap()
            .unwrap()
    }
}

fn sorted(seen: &Mutex<Vec<MessageId>>) -> Vec<u64> {
    let mut days: Vec<u64> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|id| DAY_OF(id.as_str()))
        .collect();
    days.sort_unstable();
    days
}

#[test]
fn only_the_last_thirty_days_go_in_and_through_the_sorting() {
    let mut setup = Setup::new();
    let triage = setup.recorder(false, None);

    let run = setup.organize(&triage).unwrap();

    assert_eq!(sorted(&triage.seen), (0..30).collect::<Vec<_>>());
    assert_eq!(run.progress.state, OrganizationState::Finished);
    assert_eq!((run.progress.done, run.progress.total), (30, 30));
    assert_eq!(setup.rows(), (30, 30));
    // The older emails stay in the inbox, untouched.
    assert_eq!(setup.mailbox.emails_in(&setup.mailbox.inbox()).len(), 45);
}

#[test]
fn every_third_email_sent_to_promotions_ends_there() {
    let mut setup = Setup::new();
    let triage = setup.recorder(true, None);

    let run = setup.organize(&triage).unwrap();
    let queue = setup.run_queue();

    assert_eq!(run.queued_moves, 10);
    assert_eq!(queue.done, 10);
    assert_eq!(
        setup
            .mailbox
            .emails_in(&setup.folder(FolderRole::Promotions))
            .len(),
        10
    );
    assert_eq!(setup.mailbox.emails_in(&setup.mailbox.inbox()).len(), 35);
}

#[test]
fn pausing_and_resuming_sorts_each_email_once() {
    let mut setup = Setup::new();
    let pausing = setup.recorder(false, Some(10));

    let paused = setup.organize(&pausing).unwrap();

    // The page in progress (the 8th to 14th emails) is finished first.
    assert_eq!(paused.progress.state, OrganizationState::Paused);
    assert_eq!(paused.progress.done, 14);
    assert_eq!(
        setup.organize(&pausing).unwrap().pages,
        0,
        "a paused run reads nothing"
    );
    first_organization::resume(&setup.connection, setup.account).unwrap();
    let resumed = setup.organize(&pausing).unwrap();

    assert_eq!(resumed.progress.state, OrganizationState::Finished);
    assert_eq!(sorted(&pausing.seen), (0..30).collect::<Vec<_>>());
    assert_eq!(setup.rows(), (30, 30));
}

#[test]
fn a_dropped_connection_goes_on_from_the_last_saved_page() {
    let mut setup = Setup::new();
    let triage = setup.recorder(false, None);
    // Call 1 counts, 2 reads the first page, 3 its details, 4 the second.
    setup.mailbox.offline_from(4);

    let stopped = setup.organize(&triage);

    assert!(matches!(stopped, Err(SyncError::Offline)));
    let saved = first_organization::progress(&setup.connection, setup.account)
        .unwrap()
        .unwrap();
    assert_eq!((saved.state, saved.done), (OrganizationState::Running, 7));
    setup.mailbox.reconnect();
    let run = setup.organize(&triage).unwrap();
    assert_eq!(run.progress.state, OrganizationState::Finished);
    assert_eq!(sorted(&triage.seen), (0..30).collect::<Vec<_>>());
    assert_eq!(setup.rows(), (30, 30));
}

#[test]
fn the_progress_only_grows_and_reaches_the_total() {
    let mut setup = Setup::new();
    let triage = setup.recorder(false, None);

    let run = setup.organize(&triage).unwrap();

    let seen = triage.progress.lock().unwrap().clone();
    assert!(seen.windows(2).all(|pair| pair[0] <= pair[1]), "{seen:?}");
    assert_eq!(run.progress.done, run.progress.total);
}

#[test]
fn an_email_arriving_during_the_organization_comes_in_by_the_delta() {
    let mut setup = Setup::new();
    let pausing = setup.recorder(false, Some(1));
    setup.organize(&pausing).unwrap();

    setup
        .mailbox
        .deliver(invented_email("arrived", &setup.mailbox.inbox(), now()));
    first_organization::resume(&setup.connection, setup.account).unwrap();
    let run = setup.organize(&pausing).unwrap();
    let round = round(&mut setup);

    // The first read was a snapshot of the 30 days; the arrival is the
    // next change of the same delta, read by the round that follows.
    assert_eq!((run.progress.done, run.progress.total), (30, 30));
    let inbox = round
        .folders
        .iter()
        .find(|(role, _)| *role == FolderRole::Inbox)
        .unwrap()
        .1;
    assert_eq!(inbox.added, 1);
    assert_eq!(setup.rows(), (31, 31));
}

/// A round whose triage sorts nothing, so only the organization's
/// recorder sees the emails it sorts.
fn round(setup: &mut Setup) -> crate::round::RoundSummary {
    let triage = Triage::<NoAi, _>::keep_pending(NoWait);
    block_on(sync_folders(
        &setup.mailbox,
        &triage,
        &mut setup.connection,
        setup.account,
        None,
        now(),
    ))
    .unwrap()
}

fn inbox_of(round: &crate::round::RoundSummary) -> crate::round::FolderSummary {
    round
        .folders
        .iter()
        .find(|(role, _)| *role == FolderRole::Inbox)
        .unwrap()
        .1
}

#[test]
fn the_round_leaves_the_inbox_to_a_running_organization() {
    let mut setup = Setup::new();
    let triage = setup.recorder(false, None);
    // Stopped by a dropped connection after the first page, still running.
    setup.mailbox.offline_from(4);
    assert!(setup.organize(&triage).is_err());
    setup.mailbox.reconnect();
    setup
        .mailbox
        .deliver(invented_email("arrived", &setup.mailbox.inbox(), now()));

    let during = round(&mut setup);

    assert!(during.inbox_left_to_first_organization);
    assert_eq!(setup.rows().0, 7);
}

#[test]
fn a_paused_organization_leaves_the_new_emails_to_the_round() {
    let mut setup = Setup::new();
    let pausing = setup.recorder(false, Some(1));
    let paused = setup.organize(&pausing).unwrap();
    assert_eq!(
        (paused.progress.state, paused.progress.done),
        (OrganizationState::Paused, 7)
    );
    setup
        .mailbox
        .deliver(invented_email("na-pausa", &setup.mailbox.inbox(), now()));

    let during = round(&mut setup);

    // Only the email that arrived goes in: the older ones wait for the
    // organization, which is still paused where it stopped.
    assert!(!during.inbox_left_to_first_organization);
    assert_eq!(inbox_of(&during).added, 1);
    assert_eq!(setup.rows(), (8, 8));
    let progress = first_organization::progress(&setup.connection, setup.account)
        .unwrap()
        .unwrap();
    assert_eq!(
        (progress.state, progress.done),
        (OrganizationState::Paused, 7)
    );
    assert_eq!(inbox_of(&round(&mut setup)).added, 0, "nothing comes twice");

    first_organization::resume(&setup.connection, setup.account).unwrap();
    let resumed = setup.organize(&pausing).unwrap();

    // It goes on from its own cursor: each older email sorted once, and the
    // one from the pause kept, not added again.
    assert_eq!(resumed.progress.state, OrganizationState::Finished);
    assert_eq!(sorted(&pausing.seen), (0..30).collect::<Vec<_>>());
    assert_eq!(setup.rows(), (31, 31));

    setup
        .mailbox
        .deliver(invented_email("depois", &setup.mailbox.inbox(), now()));
    let after = round(&mut setup);

    // The organization's cursor is now the inbox's: the email from the
    // pause comes back as a known one, and only the new one goes in.
    assert!(!after.inbox_left_to_first_organization);
    assert_eq!(inbox_of(&after).added, 1);
    assert!(!inbox_of(&after).read_again);
    assert_eq!(setup.rows(), (32, 32));
}

#[test]
fn an_expired_cursor_reads_again_without_sorting_twice() {
    let mut setup = Setup::new();
    let pausing = setup.recorder(false, Some(1));
    setup.organize(&pausing).unwrap();

    setup.mailbox.expire_cursors();
    first_organization::resume(&setup.connection, setup.account).unwrap();
    let run = setup.organize(&pausing).unwrap();

    assert_eq!(run.progress.state, OrganizationState::Finished);
    assert_eq!(sorted(&pausing.seen), (0..30).collect::<Vec<_>>());
    assert_eq!(setup.rows(), (30, 30));
}

#[test]
fn without_the_inbox_saved_nothing_starts() {
    let mut setup = Setup::new();
    setup
        .connection
        .execute_batch("DELETE FROM folders WHERE role = 'inbox'")
        .unwrap();

    let ai = setup.recorder(false, None);
    let result = setup.organize(&ai);

    assert!(matches!(
        result,
        Err(SyncError::Store(StoreError::UnknownFolder))
    ));
    assert_eq!(
        first_organization::progress(&setup.connection, setup.account).unwrap(),
        None
    );
}
