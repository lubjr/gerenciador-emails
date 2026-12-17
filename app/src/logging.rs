//! Log files: one file per day in the app's log folder, keeping the last few days.
//!
//! Logs never carry email content, subjects, addresses, tokens or text sent
//! to the AI (RNF13). Wrap those values in `triador_core::sensitive::Sensitive`.

use std::error::Error;
use std::path::Path;

use tracing::level_filters::LevelFilter;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{InitError, RollingFileAppender, Rotation};

/// Start of every log file name, as in `triador.2026-12-17.log`.
pub const FILE_PREFIX: &str = "triador";
/// End of every log file name.
pub const FILE_SUFFIX: &str = "log";
/// How many daily files stay on disk, today's included. Older ones are deleted.
pub const MAX_FILES: usize = 7;

/// Opens today's log file in `dir`, creating the folder if needed, and deletes
/// the oldest files so that at most [`MAX_FILES`] remain.
pub fn file_appender(dir: &Path) -> Result<RollingFileAppender, InitError> {
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(FILE_PREFIX)
        .filename_suffix(FILE_SUFFIX)
        .max_log_files(MAX_FILES)
        .build(dir)
}

/// Sends every `tracing` event of the process to the log files in `dir`.
///
/// Keep the returned guard alive until the app exits: dropping it flushes
/// and stops the background writer.
pub fn init(dir: &Path) -> Result<WorkerGuard, Box<dyn Error + Send + Sync>> {
    let (writer, guard) = tracing_appender::non_blocking(file_appender(dir)?);
    let level = if cfg!(debug_assertions) {
        LevelFilter::DEBUG
    } else {
        LevelFilter::INFO
    };
    tracing_subscriber::fmt()
        .with_writer(writer)
        .with_ansi(false)
        .with_max_level(level)
        .try_init()?;
    Ok(guard)
}

/// Logs where a panic happened: file, line, column and thread, never the
/// panic message, which can carry any value from the code that panicked.
///
/// Development builds also keep the default hook, which prints the message
/// to the terminal; production builds have no terminal.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let current = std::thread::current();
        let thread = current.name().unwrap_or("unnamed");
        match info.location() {
            Some(location) => tracing::error!(
                file = location.file(),
                line = location.line(),
                column = location.column(),
                thread,
                "panic"
            ),
            None => tracing::error!(thread, "panic at an unknown location"),
        }
        if cfg!(debug_assertions) {
            previous(info);
        }
    }));
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;
    use std::thread::sleep;
    use std::time::Duration;

    use triador_core::sensitive::Sensitive;

    use super::{MAX_FILES, file_appender, install_panic_hook};

    fn file_names(dir: &Path) -> BTreeSet<String> {
        fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect()
    }

    fn old_file(day: usize) -> String {
        format!("triador.2026-01-{day:02}.log")
    }

    #[test]
    fn logs_rotate_to_a_new_daily_file_and_old_files_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        // Files from earlier days, oldest first. The pause keeps their
        // creation times apart, which is how the oldest are found.
        let old: Vec<String> = (1..=MAX_FILES + 2).map(old_file).collect();
        for name in &old {
            fs::write(dir.path().join(name), "earlier day\n").unwrap();
            sleep(Duration::from_millis(20));
        }

        let _appender = file_appender(dir.path()).unwrap();

        let names = file_names(dir.path());
        assert_eq!(names.len(), MAX_FILES, "files: {names:?}");
        let new: Vec<&String> = names.iter().filter(|name| !old.contains(name)).collect();
        assert_eq!(new.len(), 1, "files: {names:?}");
        assert!(new[0].starts_with("triador.") && new[0].ends_with(".log"));
        // The three oldest went away; the newest six stayed next to today's.
        for name in &old[..3] {
            assert!(!names.contains(name), "{name} should be deleted");
        }
        for name in &old[3..] {
            assert!(names.contains(name), "{name} should stay");
        }
    }

    #[test]
    fn events_reach_the_file_without_sensitive_values() {
        let dir = tempfile::tempdir().unwrap();
        let appender = file_appender(dir.path()).unwrap();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(std::sync::Mutex::new(appender))
            .with_ansi(false)
            .finish();

        tracing::subscriber::with_default(subscriber, || {
            let subject = Sensitive::new("Fatura vencida de dezembro");
            tracing::info!(message_id = 7, subject = ?subject, sender = %Sensitive::new("ana@example.com"), "classified");
        });

        let names = file_names(dir.path());
        assert_eq!(names.len(), 1, "files: {names:?}");
        let name = names.first().unwrap();
        let text = fs::read_to_string(dir.path().join(name)).unwrap();
        assert!(text.contains("classified"), "log: {text}");
        assert!(text.contains("message_id=7"), "log: {text}");
        assert!(text.contains("[redacted]"), "log: {text}");
        assert!(!text.contains("Fatura"), "leaked: {text}");
        assert!(!text.contains("example.com"), "leaked: {text}");
    }

    #[test]
    fn panics_are_logged_with_their_location_but_not_their_message() {
        use std::io::Write;
        use std::sync::{Arc, Mutex};

        #[derive(Clone, Default)]
        struct Buffer(Arc<Mutex<Vec<u8>>>);

        impl Write for Buffer {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }

        let buffer = Buffer::default();
        let writer = buffer.clone();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(move || writer.clone())
            .with_ansi(false)
            .finish();

        let default_hook = std::panic::take_hook();
        install_panic_hook();
        let line = line!() + 3;
        let result = tracing::subscriber::with_default(subscriber, || {
            std::panic::catch_unwind(|| {
                panic!("subject: Fatura vencida de dezembro");
            })
        });
        std::panic::set_hook(default_hook);

        assert!(result.is_err());
        let text = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
        assert!(text.contains("panic"), "log: {text}");
        assert!(text.contains("logging.rs"), "log: {text}");
        assert!(text.contains(&format!("line={line}")), "log: {text}");
        assert!(!text.contains("Fatura"), "leaked: {text}");
    }
}
