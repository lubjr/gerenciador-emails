//! Mirror proof for the owner: signs in to the Outlook test account, runs
//! the first organization and the sync rounds into the app's own database,
//! and reports, by folder, the database against the mailbox (Arq 9.3, 10).
//!
//! Built on Windows by CI as `prova-espelho.exe`. How to run it:
//! `docs/prova-espelho.md`.
//!
//! The proof never has deleting for good: built with the
//! `permanent-delete` feature, it only says so and stops.

// The test build runs `run` directly, so `main` and its helpers go unused.
#![cfg_attr(test, allow(dead_code))]

#[cfg(not(feature = "permanent-delete"))]
mod proof;

#[cfg(not(feature = "permanent-delete"))]
fn main() -> std::process::ExitCode {
    proof::main()
}

#[cfg(feature = "permanent-delete")]
fn main() -> std::process::ExitCode {
    println!("A prova do espelho nunca é gerada com a exclusão definitiva ligada.");
    std::process::ExitCode::FAILURE
}
