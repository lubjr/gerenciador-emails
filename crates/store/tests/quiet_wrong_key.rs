//! SQLCipher writes its warnings straight to the process's stderr by default,
//! where the test harness cannot capture them. So this test runs itself again
//! as a child process and reads the child's stderr. Keys are invented.

use std::process::Command;

use triador_store::{DatabaseKey, StoreError, open};

const CHILD: &str = "TRIADOR_STORE_STDERR_CHILD";
const NAME: &str = "a_wrong_key_writes_nothing_to_stderr";

#[test]
fn a_wrong_key_writes_nothing_to_stderr() {
    if std::env::var_os(CHILD).is_some() {
        open_with_the_wrong_key();
        return;
    }
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", NAME, "--nocapture", "--test-threads=1"])
        .env(CHILD, "1")
        .output()
        .unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "the child failed: {stderr}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "the child did not run the test"
    );
    assert!(stderr.trim().is_empty(), "stderr was not empty: {stderr}");
}

fn open_with_the_wrong_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("db");
    open(&path, Some(&DatabaseKey::from_bytes([7; 32])))
        .unwrap()
        .execute_batch("CREATE TABLE emails (subject TEXT);")
        .unwrap();
    let result = open(&path, Some(&DatabaseKey::from_bytes([8; 32])));
    assert!(matches!(result, Err(StoreError::WrongKey)));
}
