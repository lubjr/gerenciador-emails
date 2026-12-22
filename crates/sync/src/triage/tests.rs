//! The triage in whole rounds, against a fake mailbox of invented emails,
//! a fake AI and an encrypted test database (M3-13).

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize};

use triador_ai::fake::{FAKE_MODEL, FakeClassifier};
use triador_ai::{Category, EmailKind, TokenUsage};
use triador_core::triage::Layer;
use triador_store::classifications::{TriageState, classification_of, state_of, waiting};
use triador_store::mirror::{self, FolderRole};
use triador_store::{DatabaseKey, migrate, open};

use super::*;
use crate::fake_mailbox::{FakeMailbox, invented_email};
use crate::folders::FolderNames;
use crate::round::SyncError;
use crate::schedule::{Clock, MailRound, PausedClock, Round};

/// What the fake AI answers.
const ANSWERS: u8 = 0;
const DOWN: u8 = 1;
const NOT_FOUND: u8 = 2;
const REFUSED: u8 = 3;
const QUOTA_ONCE: u8 = 4;
const QUOTA_ALWAYS: u8 = 5;

/// A fake AI whose behaviour the test switches, and that sends every email
/// to Promoções e avisos when it answers.
fn switchable() -> (FakeClassifier, Arc<AtomicU8>) {
    let mode = Arc::new(AtomicU8::new(ANSWERS));
    let seen = Arc::clone(&mode);
    let ai = FakeClassifier::new(move |_| match seen.load(Ordering::SeqCst) {
        DOWN => Err(ClassifyError::Unavailable),
        NOT_FOUND => Err(ClassifyError::Status(404)),
        REFUSED => Err(ClassifyError::CredentialRefused),
        QUOTA_ALWAYS => Err(ClassifyError::QuotaExceeded {
            retry_after: Some(Duration::from_secs(2)),
        }),
        QUOTA_ONCE => {
            seen.store(ANSWERS, Ordering::SeqCst);
            Err(ClassifyError::QuotaExceeded {
                retry_after: Some(Duration::from_secs(2)),
            })
        }
        _ => Ok(promotion()),
    });
    (ai, mode)
}

fn promotion() -> Classification {
    Classification {
        category: Category::PromocoesEAvisos,
        confidence: 0.95,
        reason: "Motivo inventado".into(),
        kind: EmailKind::Promocao,
        fallback: None,
        usage: TokenUsage {
            input: 800,
            output: 30,
            thinking: 0,
        },
    }
}

struct Setup<A> {
    _dir: tempfile::TempDir,
    round: MailRound<FakeMailbox, A, PausedClock>,
}

/// A mailbox with `count` invented emails in the inbox from the last days,
/// and a round with the AI `ai`.
fn setup<A: Classifier + Send + Sync>(count: u64, triage: Triage<A, PausedClock>) -> Setup<A> {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(
        &dir.path().join("db"),
        Some(&DatabaseKey::from_bytes([23; 32])),
    )
    .unwrap();
    migrate(&mut connection).unwrap();
    let account = mirror::ensure_account(&connection, "outlook", "conta-inventada").unwrap();
    let clock = PausedClock::new();
    let mailbox = FakeMailbox::default();
    for day in 0..count {
        let at = clock.now() - Duration::from_secs(day * 24 * 3600 + 3600);
        mailbox.deliver(invented_email(&format!("e{day:02}"), &mailbox.inbox(), at));
    }
    Setup {
        _dir: dir,
        round: MailRound {
            connector: mailbox,
            triage,
            clock,
            connection,
            account,
            names: FolderNames::default(),
            first_organization_days: 30,
        },
    }
}

fn with_ai<A: Classifier + Send + Sync>(ai: A) -> Triage<A, PausedClock> {
    Triage::new(ai, PausedClock::new(), TriageSettings::default())
}

impl<A: Classifier + Send + Sync> Setup<A> {
    async fn run(&mut self) -> Result<crate::schedule::RoundReport, SyncError> {
        self.round.run().await
    }

    fn deliver(&self, id: &str) {
        let mailbox = &self.round.connector;
        mailbox.deliver(invented_email(id, &mailbox.inbox(), self.round.clock.now()));
    }

    fn state(&self, id: &str) -> Option<TriageState> {
        state_of(
            &self.round.connection,
            self.round.account,
            &MessageId::new(id),
        )
        .unwrap()
    }

    fn in_folder(&self, role: FolderRole) -> usize {
        let folder = mirror::folder(&self.round.connection, self.round.account, role)
            .unwrap()
            .unwrap();
        self.round.connector.emails_in(&folder).len()
    }

    fn waiting(&self) -> classifications::Waiting {
        waiting(&self.round.connection, self.round.account).unwrap()
    }

    fn classifications(&self) -> i64 {
        self.round
            .connection
            .query_row("SELECT count(*) FROM classifications", [], |row| row.get(0))
            .unwrap()
    }
}

#[tokio::test(start_paused = true)]
async fn the_first_organization_and_a_normal_round_classify_and_move() {
    let (ai, _) = switchable();
    let mut setup = setup(5, with_ai(&ai));

    let first = setup.run().await.unwrap();

    assert_eq!(first.triage.by_ai, 5);
    assert_eq!(setup.in_folder(FolderRole::Promotions), 5);
    setup.deliver("nova");
    let second = setup.run().await.unwrap();

    assert_eq!(second.triage.by_ai, 1);
    assert_eq!(setup.state("nova"), Some(TriageState::Done));
    assert_eq!(setup.in_folder(FolderRole::Promotions), 6);
    let kept = classification_of(
        &setup.round.connection,
        setup.round.account,
        &MessageId::new("nova"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(kept.layer, Layer::Ai);
    assert_eq!(kept.ai.unwrap().model, FAKE_MODEL);
    assert_eq!(ai.calls(), 6);
}

#[tokio::test(start_paused = true)]
async fn with_the_ai_down_the_emails_wait_and_go_in_the_next_round() {
    let (ai, mode) = switchable();
    mode.store(DOWN, Ordering::SeqCst);
    let mut setup = setup(5, with_ai(&ai));

    let down = setup.run().await.unwrap();

    // One failed call is enough: the others are not tried this round.
    assert_eq!(ai.calls(), 1);
    assert_eq!(down.triage.left_pending, 5);
    assert_eq!(setup.waiting().pending, 5);
    assert_eq!(setup.in_folder(FolderRole::Inbox), 5);
    mode.store(ANSWERS, Ordering::SeqCst);
    let up = setup.run().await.unwrap();

    assert_eq!(up.triage.by_ai, 5);
    assert_eq!(setup.waiting().pending, 0);
    assert_eq!(setup.in_folder(FolderRole::Promotions), 5);
}

#[tokio::test(start_paused = true)]
async fn a_not_found_stops_the_triage_and_is_never_asked_again() {
    let (ai, mode) = switchable();
    mode.store(NOT_FOUND, Ordering::SeqCst);
    let mut setup = setup(3, with_ai(&ai));

    setup.run().await.unwrap();
    setup.deliver("nova");
    setup.run().await.unwrap();

    assert_eq!(ai.calls(), 1, "a wrong setting is not asked again");
    assert_eq!(setup.state("e00"), Some(TriageState::Stopped));
    assert_eq!(setup.state("nova"), Some(TriageState::Stopped));
    assert_eq!(setup.waiting().stopped, 4);
    assert_eq!(setup.in_folder(FolderRole::Inbox), 4);

    // The configuration changed: the stopped emails go back to the triage.
    mode.store(ANSWERS, Ordering::SeqCst);
    classifications::resume_stopped(&setup.round.connection, setup.round.account).unwrap();
    let fixed = setup.run().await.unwrap();

    assert_eq!(fixed.triage.by_ai, 4);
    assert_eq!(setup.waiting(), classifications::Waiting::default());
}

#[tokio::test(start_paused = true)]
async fn a_refused_credential_leaves_the_emails_pending_without_a_loop() {
    let (ai, mode) = switchable();
    mode.store(REFUSED, Ordering::SeqCst);
    let mut setup = setup(4, with_ai(&ai));

    setup.run().await.unwrap();
    setup.run().await.unwrap();

    // One call a round, not one an email.
    assert_eq!(ai.calls(), 2);
    assert_eq!(setup.waiting().pending, 4);
    assert_eq!(setup.waiting().stopped, 0);
}

#[tokio::test(start_paused = true)]
async fn a_quota_waits_as_asked_and_tries_again() {
    let (ai, mode) = switchable();
    mode.store(QUOTA_ONCE, Ordering::SeqCst);
    let mut setup = setup(1, with_ai(&ai));

    let report = setup.run().await.unwrap();

    assert_eq!(ai.calls(), 2);
    assert_eq!(report.triage.by_ai, 1);
    assert_eq!(setup.state("e00"), Some(TriageState::Done));
}

#[tokio::test(start_paused = true)]
async fn a_quota_that_does_not_pass_leaves_the_email_for_the_next_round() {
    let (ai, mode) = switchable();
    mode.store(QUOTA_ALWAYS, Ordering::SeqCst);
    let mut setup = setup(1, with_ai(&ai));

    let report = setup.run().await.unwrap();

    assert_eq!(ai.calls(), 3, "three tries, then pending");
    assert_eq!(report.triage.left_pending, 1);
    assert_eq!(setup.state("e00"), Some(TriageState::Pending));
}

#[tokio::test(start_paused = true)]
async fn the_same_email_is_never_classified_twice() {
    let (ai, _) = switchable();
    let mut setup = setup(6, with_ai(&ai));

    setup.run().await.unwrap();
    setup.run().await.unwrap();
    setup.run().await.unwrap();

    assert_eq!(ai.calls(), 6);
    assert_eq!(setup.classifications(), 6);
}

#[tokio::test(start_paused = true)]
async fn a_bill_never_leaves_the_inbox() {
    let (ai, _) = switchable();
    let mut setup = setup(0, with_ai(&ai));
    let mailbox = &setup.round.connector;
    let mut bill = invented_email("fatura", &mailbox.inbox(), setup.round.clock.now());
    bill.subject =
        triador_core::sensitive::Sensitive::new("Sua fatura do cartão vence amanhã".to_owned());
    mailbox.deliver(bill);

    setup.run().await.unwrap();

    // Layer 3 decides before the AI, which would have sent it away.
    assert_eq!(ai.calls(), 0);
    assert_eq!(setup.in_folder(FolderRole::Inbox), 1);
    let kept = classification_of(
        &setup.round.connection,
        setup.round.account,
        &MessageId::new("fatura"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(kept.category, Category::Importante);
    assert_eq!(kept.layer, Layer::Protected);
}

#[tokio::test(start_paused = true)]
async fn without_the_ai_only_the_layers_decide_and_the_rest_waits() {
    let mut setup = setup(
        3,
        Triage::<NoAi, _>::layers_only(PausedClock::new(), TriageSettings::default()),
    );

    let report = setup.run().await.unwrap();

    assert_eq!(report.triage.left_pending, 3);
    assert_eq!(setup.waiting().pending, 3);
    assert_eq!(setup.in_folder(FolderRole::Inbox), 3);
}

#[tokio::test(start_paused = true)]
async fn a_round_cut_short_goes_on_without_classifying_twice() {
    let (ai, _) = switchable();
    let mut setup = setup(20, with_ai(&ai));
    setup.round.connector.set_page_size(7);
    // The first organization's second page never comes.
    let calls = setup.round.connector.calls();
    setup.round.connector.offline_from(calls.total() + 10);

    assert!(setup.run().await.is_err());
    let kept = setup.classifications();
    assert!(kept > 0 && kept < 20, "{kept}");
    setup.round.connector.reconnect();
    setup.run().await.unwrap();

    assert_eq!(setup.classifications(), 20);
    assert_eq!(ai.calls(), 20);
    assert_eq!(setup.in_folder(FolderRole::Promotions), 20);
}

/// An AI that counts the calls under way at once.
#[derive(Default)]
struct Crowd {
    now: AtomicUsize,
    most: AtomicUsize,
}

impl Classifier for Crowd {
    fn model(&self) -> &str {
        "contador"
    }

    async fn classify(&self, _input: &Input) -> Result<Classification, ClassifyError> {
        let now = self.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.most.fetch_max(now, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(500)).await;
        self.now.fetch_sub(1, Ordering::SeqCst);
        Ok(promotion())
    }
}

#[tokio::test(start_paused = true)]
async fn at_most_four_calls_go_at_once() {
    let crowd = Crowd::default();
    let mut setup = setup(10, with_ai(&crowd));

    let report = setup.run().await.unwrap();

    assert_eq!(report.triage.by_ai, 10);
    assert_eq!(crowd.most.load(Ordering::SeqCst), 4);
}

#[tokio::test(start_paused = true)]
async fn an_email_that_arrives_while_the_organization_is_paused_is_sorted() {
    let (ai, _) = switchable();
    let mut setup = setup(3, with_ai(&ai));
    let now = setup.round.clock.now();
    let since = now - Duration::from_secs(30 * 24 * 3600);
    triador_store::first_organization::start(
        &setup.round.connection,
        setup.round.account,
        since,
        now,
        3,
    )
    .unwrap();
    triador_store::first_organization::pause(&setup.round.connection, setup.round.account).unwrap();
    setup.deliver("na-pausa");

    let report = setup.run().await.unwrap();

    // The older emails wait for the organization; the new one is sorted by
    // the round (D41).
    assert_eq!(report.triage.by_ai, 1);
    assert_eq!(setup.state("na-pausa"), Some(TriageState::Done));
    assert_eq!(setup.state("e00"), None);
    assert_eq!(setup.in_folder(FolderRole::Promotions), 1);
}

impl<A: Classifier + Send + Sync> Setup<A> {
    /// Delivers an access code that arrived `hours_ago`.
    fn deliver_code(&self, id: &str, hours_ago: u64) {
        let mailbox = &self.round.connector;
        let at = self.round.clock.now() - Duration::from_secs(hours_ago * 3600);
        let mut code = invented_email(id, &mailbox.inbox(), at);
        code.subject =
            triador_core::sensitive::Sensitive::new("Seu código de verificação chegou".to_owned());
        mailbox.deliver(code);
    }

    fn where_is(&self, id: &str) -> Option<FolderRole> {
        let folder = self.round.connector.folder_of(&MessageId::new(id))?;
        FolderRole::ALL.into_iter().find(|role| {
            mirror::folder(&self.round.connection, self.round.account, *role)
                .unwrap()
                .as_ref()
                == Some(&folder)
        })
    }
}

#[tokio::test(start_paused = true)]
async fn an_access_code_stays_five_hours_and_leaves_after_seven() {
    let (ai, _) = switchable();
    let mut setup = setup(0, with_ai(&ai));
    setup.run().await.unwrap();
    setup.deliver_code("codigo", 0);

    setup.run().await.unwrap();
    assert_eq!(setup.where_is("codigo"), Some(FolderRole::Inbox));
    let kept = classification_of(
        &setup.round.connection,
        setup.round.account,
        &MessageId::new("codigo"),
    )
    .unwrap()
    .unwrap();
    assert!(kept.code);
    assert_eq!(kept.layer, Layer::Protected);
    assert!(kept.leaves_at.is_some());

    tokio::time::advance(Duration::from_secs(5 * 3600)).await;
    let five = setup.run().await.unwrap();
    assert_eq!(five.expired_codes, 0);
    assert_eq!(setup.where_is("codigo"), Some(FolderRole::Inbox));

    tokio::time::advance(Duration::from_secs(2 * 3600)).await;
    let seven = setup.run().await.unwrap();
    assert_eq!(seven.expired_codes, 1);
    assert_eq!(setup.where_is("codigo"), Some(FolderRole::Promotions));
    assert_eq!(ai.calls(), 0);

    // It leaves once: brought back by the person, it stays.
    let inbox = setup.round.connector.inbox();
    setup
        .round
        .connector
        .move_by_person(&MessageId::new("codigo"), &inbox);
    let again = setup.run().await.unwrap();
    assert_eq!(again.expired_codes, 0);
    assert_eq!(setup.where_is("codigo"), Some(FolderRole::Inbox));
}

#[tokio::test(start_paused = true)]
async fn an_access_code_the_person_moved_stays_where_it_is() {
    let (ai, _) = switchable();
    let mut setup = setup(0, with_ai(&ai));
    setup.run().await.unwrap();
    setup.deliver_code("codigo", 0);
    setup.run().await.unwrap();
    let archive = setup.round.connector.add_folder("Arquivo");
    setup
        .round
        .connector
        .move_by_person(&MessageId::new("codigo"), &archive);

    tokio::time::advance(Duration::from_secs(7 * 3600)).await;
    let report = setup.run().await.unwrap();

    assert_eq!(report.expired_codes, 0);
    assert_eq!(
        setup.round.connector.folder_of(&MessageId::new("codigo")),
        Some(archive)
    );
    assert_eq!(setup.in_folder(FolderRole::Promotions), 0);
}

#[tokio::test(start_paused = true)]
async fn an_old_access_code_of_the_first_organization_goes_straight_out() {
    let (ai, _) = switchable();
    let mut setup = setup(0, with_ai(&ai));
    setup.deliver_code("codigo-antigo", 3 * 24);
    setup.deliver_code("codigo-novo", 1);

    setup.run().await.unwrap();

    assert_eq!(
        setup.where_is("codigo-antigo"),
        Some(FolderRole::Promotions)
    );
    assert_eq!(setup.where_is("codigo-novo"), Some(FolderRole::Inbox));
    let old = classification_of(
        &setup.round.connection,
        setup.round.account,
        &MessageId::new("codigo-antigo"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(old.category, Category::Importante);
    assert_eq!(old.leaves_at, None);
}

/// A cap of a tenth of a cent: four calls of the fake AI reach it.
fn capped_settings() -> TriageSettings {
    TriageSettings {
        concurrency: 1,
        monthly_cap_usd: 0.001,
        ..TriageSettings::default()
    }
}

fn first_of_next_month(now: OffsetDateTime) -> Date {
    month_of(now).1
}

#[tokio::test(start_paused = true)]
async fn past_the_cap_no_call_is_made_and_the_rest_waits_in_sight() {
    let (ai, _) = switchable();
    let mut setup = setup(6, Triage::new(&ai, PausedClock::new(), capped_settings()));
    let mailbox = &setup.round.connector;
    let mut bill = invented_email("fatura", &mailbox.inbox(), setup.round.clock.now());
    bill.subject =
        triador_core::sensitive::Sensitive::new("Sua fatura do cartão vence amanhã".to_owned());
    mailbox.deliver(bill);

    let report = setup.run().await.unwrap();

    assert_eq!(ai.calls(), 4);
    assert_eq!(report.triage.by_ai, 4);
    assert_eq!(report.triage.capped, 2);
    assert_eq!(
        report.capped_until,
        Some(first_of_next_month(setup.round.clock.now()))
    );
    assert!(report.month_spend_micro_usd >= 1000);
    assert_eq!(setup.in_folder(FolderRole::Look), 2);
    assert_eq!(setup.in_folder(FolderRole::Promotions), 4);
    // A bill is decided before the AI, so the cap never touches it.
    assert_eq!(setup.where_is("fatura"), Some(FolderRole::Inbox));
    let capped = classification_of(
        &setup.round.connection,
        setup.round.account,
        &MessageId::new("e00"),
    )
    .unwrap()
    .unwrap();
    assert_eq!(capped.layer, Layer::CostCap);
    assert_eq!(capped.category, Category::ValeUmaOlhada);
    assert_eq!(capped.reason.expose(), CAPPED_REASON);
    assert_eq!(capped.ai, None);
    assert!(!CAPPED_REASON.contains("custo") && !CAPPED_REASON.contains("US$"));
}

#[tokio::test(start_paused = true)]
async fn the_cap_comes_back_in_the_next_month() {
    let (ai, _) = switchable();
    let mut setup = setup(5, Triage::new(&ai, PausedClock::new(), capped_settings()));
    setup.run().await.unwrap();
    assert_eq!(ai.calls(), 4);

    tokio::time::advance(Duration::from_secs(32 * 24 * 3600)).await;
    setup.deliver("mes-seguinte");
    let report = setup.run().await.unwrap();

    assert_eq!(ai.calls(), 5);
    assert_eq!(report.capped_until, None);
    assert_eq!(setup.where_is("mes-seguinte"), Some(FolderRole::Promotions));
}

#[tokio::test(start_paused = true)]
async fn the_months_spend_survives_a_restart() {
    let (ai, _) = switchable();
    let mut setup = setup(5, Triage::new(&ai, PausedClock::new(), capped_settings()));
    setup.run().await.unwrap();
    assert_eq!(ai.calls(), 4);

    // The app starts again: a new triage, with nothing in memory.
    setup.round.triage = Triage::new(&ai, PausedClock::new(), capped_settings());
    setup.deliver("depois-de-reiniciar");
    let report = setup.run().await.unwrap();

    assert_eq!(ai.calls(), 4, "no call after the restart either");
    assert_eq!(report.triage.capped, 1);
    assert_eq!(
        setup.where_is("depois-de-reiniciar"),
        Some(FolderRole::Look)
    );
}

#[tokio::test(start_paused = true)]
async fn blocked_and_unreadable_answers_are_counted_apart() {
    let turn = AtomicUsize::new(0);
    let ai = FakeClassifier::new(move |_| {
        let why = if turn.fetch_add(1, Ordering::SeqCst).is_multiple_of(2) {
            Fallback::Blocked
        } else {
            Fallback::Unusable
        };
        Ok(Classification::look_later(why))
    });
    let mut setup = setup(4, with_ai(ai));

    let report = setup.run().await.unwrap();

    assert_eq!(report.triage.by_ai, 4);
    assert_eq!(report.triage.fallbacks, 4);
    assert_eq!(report.triage.blocked, 2);
    assert_eq!(setup.in_folder(FolderRole::Look), 4);
}
