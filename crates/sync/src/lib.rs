//! Sync engine, operation queue and scheduler.

pub mod first_organization;
pub mod folders;
pub mod queue;
pub mod round;

#[cfg(test)]
mod fake_mailbox;
