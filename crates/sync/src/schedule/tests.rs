//! The scheduler with the runtime's clock paused, so minutes pass at once.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use tokio::time::Instant;

use super::*;

/// A round that notes when it starts, takes `lasts`, and answers from a
/// script, then `Ok` once the script runs out.
struct ScriptedRound {
    started: Instant,
    starts: Arc<Mutex<Vec<u64>>>,
    script: VecDeque<Result<RoundReport, SyncError>>,
    lasts: Duration,
}

impl Round for ScriptedRound {
    async fn run(&mut self) -> Result<RoundReport, SyncError> {
        self.starts
            .lock()
            .unwrap()
            .push(self.started.elapsed().as_secs());
        tokio::time::sleep(self.lasts).await;
        self.script
            .pop_front()
            .unwrap_or(Ok(RoundReport::default()))
    }
}

struct Run {
    handle: SchedulerHandle,
    starts: Arc<Mutex<Vec<u64>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Run {
    /// Seconds after the start at which each round began.
    fn starts(&self) -> Vec<u64> {
        self.starts.lock().unwrap().clone()
    }

    async fn stop(self) -> Vec<u64> {
        self.handle.send(Command::Shutdown);
        self.task.await.unwrap();
        self.starts.lock().unwrap().clone()
    }
}

fn start(window_open: bool, script: Vec<Result<RoundReport, SyncError>>, lasts: Duration) -> Run {
    let starts = Arc::new(Mutex::new(Vec::new()));
    let round = ScriptedRound {
        started: Instant::now(),
        starts: Arc::clone(&starts),
        script: script.into(),
        lasts,
    };
    let (scheduler, handle) = scheduler(round, PausedClock::new(), Rhythm::default(), window_open);
    let task = tokio::spawn(scheduler.run());
    Run {
        handle,
        starts,
        task,
    }
}

async fn wait(seconds: u64) {
    tokio::time::sleep(Duration::from_secs(seconds)).await;
}

#[tokio::test(start_paused = true)]
async fn with_the_window_open_a_round_runs_every_minute() {
    let run = start(true, vec![], Duration::ZERO);

    wait(185).await;

    assert_eq!(run.stop().await, vec![0, 60, 120, 180]);
}

#[tokio::test(start_paused = true)]
async fn without_the_window_a_round_runs_every_five_minutes() {
    let run = start(false, vec![], Duration::ZERO);

    wait(650).await;

    assert_eq!(run.stop().await, vec![0, 300, 600]);
}

#[tokio::test(start_paused = true)]
async fn opening_the_window_runs_a_round_at_once_and_then_every_minute() {
    let run = start(false, vec![], Duration::ZERO);
    wait(100).await;

    run.handle.send(Command::WindowOpened);
    wait(130).await;

    assert_eq!(run.stop().await, vec![0, 100, 160, 220]);
}

#[tokio::test(start_paused = true)]
async fn closing_the_window_goes_back_to_five_minutes() {
    let run = start(true, vec![], Duration::ZERO);
    wait(10).await;

    run.handle.send(Command::WindowClosed);
    wait(400).await;

    // The wait already started keeps its minute; the next ones are five.
    assert_eq!(run.stop().await, vec![0, 60, 360]);
}

#[tokio::test(start_paused = true)]
async fn asks_during_a_round_make_one_more_round_only() {
    let run = start(false, vec![], Duration::from_secs(10));
    wait(2).await;

    run.handle.send(Command::SyncNow);
    run.handle.send(Command::SyncNow);
    run.handle.send(Command::WindowOpened);
    wait(30).await;

    // The first round ends at 10 and one more starts at once; the next
    // comes a minute after that one ends, since the window is open now.
    assert_eq!(run.stop().await, vec![0, 10]);
}

#[tokio::test(start_paused = true)]
async fn never_two_rounds_at_the_same_time() {
    let run = start(true, vec![], Duration::from_secs(90));

    wait(400).await;

    let starts = run.stop().await;
    assert!(
        starts.windows(2).all(|pair| pair[1] - pair[0] >= 90),
        "{starts:?}"
    );
}

#[tokio::test(start_paused = true)]
async fn after_a_dropped_connection_the_wait_grows_to_the_interval() {
    let script = vec![
        Err(SyncError::Offline),
        Err(SyncError::Offline),
        Err(SyncError::Offline),
        Err(SyncError::Offline),
        Err(SyncError::Offline),
    ];
    let run = start(true, script, Duration::ZERO);

    wait(300).await;

    // Waits of 5, 10, 20, 40, then the minute: back to the normal rhythm.
    let starts = run.stop().await;
    assert_eq!(&starts[..7], &[0, 5, 15, 35, 75, 135, 195]);
}

#[tokio::test(start_paused = true)]
async fn a_wait_asked_by_the_provider_is_kept() {
    let script = vec![Err(SyncError::RateLimited {
        retry_after: Some(Duration::from_secs(150)),
    })];
    let run = start(true, script, Duration::ZERO);

    wait(160).await;

    assert_eq!(run.stop().await, vec![0, 150]);
}

#[tokio::test(start_paused = true)]
async fn a_sign_in_request_stops_rounds_until_the_person_signs_in() {
    let run = start(true, vec![Err(SyncError::SignInNeeded)], Duration::ZERO);
    wait(600).await;
    run.handle.send(Command::WindowOpened);
    run.handle.send(Command::SyncNow);
    wait(600).await;

    assert_eq!(run.starts(), vec![0]);
    assert!(run.handle.state().waiting_for_sign_in);
    assert_eq!(run.handle.state().last_stop, Some(LastStop::SignInNeeded));

    run.handle.send(Command::SignedIn);
    wait(1).await;
    assert_eq!(run.starts(), vec![0, 1200]);
    assert!(!run.handle.state().waiting_for_sign_in);
    run.stop().await;
}

#[tokio::test(start_paused = true)]
async fn the_state_counts_rounds_done_and_stopped() {
    let run = start(true, vec![Err(SyncError::Offline)], Duration::ZERO);

    wait(70).await;

    let state = run.handle.state();
    assert_eq!((state.rounds_done, state.rounds_stopped), (2, 1));
    assert_eq!(state.last_stop, None);
    run.stop().await;
}

#[tokio::test(start_paused = true)]
async fn the_state_adds_up_the_details_that_failed() {
    let script = vec![
        Ok(RoundReport {
            failed_details: 2,
            ..RoundReport::default()
        }),
        Ok(RoundReport {
            failed_details: 1,
            ..RoundReport::default()
        }),
    ];
    let run = start(true, script, Duration::ZERO);

    wait(70).await;

    assert_eq!(run.handle.state().failed_details, 3);
    run.stop().await;
}

#[tokio::test(start_paused = true)]
async fn dropping_every_handle_ends_the_scheduler() {
    let run = start(true, vec![], Duration::ZERO);
    let Run { handle, task, .. } = run;

    drop(handle);

    tokio::time::timeout(Duration::from_secs(120), task)
        .await
        .expect("the scheduler ends")
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn the_app_clock_reads_the_system_time_even_when_the_runtime_is_paused() {
    let clock = RuntimeClock::new();

    // The runtime's time jumps an hour; the system time does not.
    tokio::time::advance(Duration::from_secs(3600)).await;

    let gap = (clock.now() - OffsetDateTime::now_utc()).whole_milliseconds();
    assert!(gap.abs() < 1000, "{gap} ms");
}

mod mail_round {
    use triador_ai::{Category, Classification, ClassifyError, EmailKind, Input, TokenUsage};
    use triador_store::mirror::{self, FolderRole};
    use triador_store::{DatabaseKey, migrate, open};

    use super::*;
    use crate::fake_mailbox::{FakeMailbox, invented_email};
    use crate::triage::TriageSettings;

    /// An AI that sends every email whose ID ends in an even digit to Vale
    /// uma olhada, and the others to Importante.
    struct EvenToLook;

    impl Classifier for EvenToLook {
        fn model(&self) -> &str {
            "par-para-olhar"
        }

        async fn classify(&self, input: &Input) -> Result<Classification, ClassifyError> {
            let even = input
                .subject()
                .expose()
                .chars()
                .last()
                .and_then(|last| last.to_digit(10))
                .is_some_and(|last| last % 2 == 0);
            Ok(Classification {
                category: if even {
                    Category::ValeUmaOlhada
                } else {
                    Category::Importante
                },
                confidence: 0.9,
                reason: "Motivo inventado".into(),
                kind: EmailKind::Outro,
                fallback: None,
                usage: TokenUsage::default(),
            })
        }
    }

    #[tokio::test(start_paused = true)]
    async fn one_round_prepares_organizes_syncs_and_moves() {
        let dir = tempfile::tempdir().unwrap();
        let mut connection = open(
            &dir.path().join("db"),
            Some(&DatabaseKey::from_bytes([17; 32])),
        )
        .unwrap();
        migrate(&mut connection).unwrap();
        let account = mirror::ensure_account(&connection, "outlook", "conta-inventada").unwrap();
        let clock = PausedClock::new();
        let mailbox = FakeMailbox::default();
        for day in 0..40_u64 {
            let at = clock.now() - Duration::from_secs(day * 24 * 3600 + 3600);
            mailbox.deliver(invented_email(&format!("m{day:02}"), &mailbox.inbox(), at));
        }
        let mut round = MailRound {
            connector: mailbox,
            triage: Triage::new(EvenToLook, clock, TriageSettings::default()),
            clock,
            connection,
            account,
            names: FolderNames::default(),
            first_organization_days: 30,
        };

        round.run().await.unwrap();

        let look = mirror::folder(&round.connection, account, FolderRole::Look)
            .unwrap()
            .unwrap();
        assert_eq!(round.connector.emails_in(&look).len(), 15);
        assert_eq!(
            round.connector.emails_in(&round.connector.inbox()).len(),
            25
        );
        let progress = first_organization::progress(&round.connection, account)
            .unwrap()
            .unwrap();
        assert_eq!(
            progress.state,
            first_organization::OrganizationState::Finished
        );
        let counts = mirror::count_by_folder(&round.connection, account).unwrap();
        assert!(counts.contains(&(FolderRole::Inbox, 15)));
        assert!(counts.contains(&(FolderRole::Look, 15)));
    }
}
