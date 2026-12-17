//! Command-line tool that measures triage quality.
//!
//! It holds the evaluation base, the anonymized examples from the
//! requirements (section 20) and a few cases of our own, and runs the AI
//! layer over it with the report of M1-11. The real run is a manual CI
//! workflow on the test project; tests use the fake classifier.

pub mod args;
pub mod base;
pub mod report;
pub mod run;
