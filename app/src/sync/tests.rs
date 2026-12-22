//! Closing the window steers the scheduler without stopping it, with the
//! runtime's clock paused.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use triador_connector_api::OffsetDateTime;
use triador_sync::queue::Sleep;
use triador_sync::schedule::{Rhythm, scheduler};

use super::*;

/// Follows the paused runtime's time.
struct TestClock;

impl Sleep for TestClock {
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

impl Clock for TestClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH
    }
}

struct Counting(Arc<AtomicU32>);

impl Round for Counting {
    async fn run(&mut self) -> Result<RoundReport, SyncError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(RoundReport::default())
    }
}

#[tokio::test(start_paused = true)]
async fn closing_the_window_does_not_stop_the_scheduler() {
    let rounds = Arc::new(AtomicU32::new(0));
    let (scheduler, handle) = scheduler(
        Counting(Arc::clone(&rounds)),
        TestClock,
        Rhythm::default(),
        true,
    );
    let task = tokio::spawn(scheduler.run());
    tokio::time::sleep(Duration::from_secs(1)).await;

    // What the app does when the window and its webview are destroyed.
    handle.send(Command::WindowClosed);
    tokio::time::sleep(Duration::from_secs(20 * 60)).await;

    // At 0 and 60 s (the wait under way keeps its minute), then every five
    // minutes: 360, 660 and 960 s.
    assert_eq!(rounds.load(Ordering::SeqCst), 5);
    assert_eq!(handle.state().rounds_done, 5);
    handle.send(Command::Shutdown);
    task.await.unwrap();
}
