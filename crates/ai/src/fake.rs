//! A classifier that never calls the network, for tests and CI (T2).

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::classifier::{Classification, Classifier, ClassifyError, Input};

type Answer = Box<dyn Fn(&Input) -> Result<Classification, ClassifyError> + Send + Sync>;

/// Answers with a function of the input and counts the calls.
pub struct FakeClassifier {
    answer: Answer,
    calls: AtomicUsize,
    last_body_len: Mutex<Option<usize>>,
}

impl FakeClassifier {
    /// A fake that answers with `answer`.
    pub fn new(
        answer: impl Fn(&Input) -> Result<Classification, ClassifyError> + Send + Sync + 'static,
    ) -> Self {
        Self {
            answer: Box::new(answer),
            calls: AtomicUsize::new(0),
            last_body_len: Mutex::new(None),
        }
    }

    /// A fake that always gives the same classification.
    pub fn always(classification: Classification) -> Self {
        Self::new(move |_| Ok(classification.clone()))
    }

    /// How many emails it was asked to classify.
    pub fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }

    /// How many characters of text the last call received.
    pub fn last_body_len(&self) -> Option<usize> {
        *self
            .last_body_len
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl std::fmt::Debug for FakeClassifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeClassifier")
            .field("calls", &self.calls())
            .finish_non_exhaustive()
    }
}

/// The model the fake says it is.
pub const FAKE_MODEL: &str = "ia-falsa";

impl Classifier for FakeClassifier {
    fn model(&self) -> &str {
        FAKE_MODEL
    }

    async fn classify(&self, input: &Input) -> Result<Classification, ClassifyError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        *self
            .last_body_len
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(input.body().expose().chars().count());
        (self.answer)(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classifier::{Category, EmailKind};

    fn promotion() -> Classification {
        Classification {
            category: Category::PromocoesEAvisos,
            confidence: 0.95,
            reason: "Promoção de loja".into(),
            kind: EmailKind::Promocao,
            fallback: None,
            usage: crate::classifier::TokenUsage::default(),
        }
    }

    #[tokio::test]
    async fn answers_and_counts() {
        let fake = FakeClassifier::always(promotion());
        let input = Input::new("loja", "oferta", "texto");
        assert_eq!(fake.classify(&input).await.unwrap(), promotion());
        assert_eq!(fake.classify(&input).await.unwrap(), promotion());
        assert_eq!(fake.calls(), 2);
    }

    #[tokio::test]
    async fn receives_only_the_cut_text() {
        let fake = FakeClassifier::always(promotion());
        let input = Input::new("loja", "oferta", &"x".repeat(5000));
        fake.classify(&input).await.unwrap();
        assert_eq!(fake.last_body_len(), Some(crate::BODY_LIMIT));
    }

    #[tokio::test]
    async fn can_fail_like_the_provider() {
        let fake = FakeClassifier::new(|_| Err(ClassifyError::QuotaExceeded { retry_after: None }));
        let error = fake.classify(&Input::new("a", "b", "c")).await.unwrap_err();
        assert!(matches!(error, ClassifyError::QuotaExceeded { .. }));
    }
}
