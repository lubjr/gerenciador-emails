//! Command-line tool that measures triage quality.
//!
//! It holds the evaluation base, the anonymized examples from the
//! requirements (section 20) and a few cases of our own, and runs the whole
//! engine, layers 1 to 6, over it (M3-11). The real run is a CI workflow on
//! the test project; every PR runs it with the fake classifier.

pub mod args;
pub mod base;
pub mod engine;
pub mod engine_report;
pub mod report;
pub mod run;
