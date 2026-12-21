//! Sync engine, operation queue and scheduler.

pub mod folders;
pub mod queue;
pub mod round;

#[cfg(test)]
mod fake_mailbox;
