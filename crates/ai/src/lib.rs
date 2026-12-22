//! Classifier port and the Gemini provider.
//!
//! The [`Classifier`] trait hides the provider (Arq 7.2). Only the sender,
//! the subject, the start of the text and the computed signals go to it,
//! and the text never reaches a log (RN08).

pub mod classifier;
pub mod config;
pub mod credential;
pub mod fake;
pub mod gemini;
pub mod price;

pub use classifier::{
    BODY_LIMIT, Category, Classification, Classifier, ClassifyError, EmailKind, Fallback, Input,
    Status, TokenUsage,
};
