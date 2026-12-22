use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use triador_ai::fake::FakeClassifier;
use triador_ai::{EmailKind, TokenUsage};

use super::*;
use crate::base;

fn quick() -> Retry {
    Retry {
        tries: 3,
        quota_wait: Duration::ZERO,
        unavailable_wait: Duration::ZERO,
    }
}

fn answer(category: Category) -> Classification {
    Classification {
        category,
        confidence: 0.9,
        reason: "motivo inventado".into(),
        kind: EmailKind::Outro,
        fallback: None,
        usage: TokenUsage {
            input: 300,
            output: 30,
            thinking: 0,
        },
    }
}

fn cases() -> Vec<Case> {
    base::load().unwrap()
}

#[tokio::test]
async fn every_case_is_classified_with_its_own_data() {
    let fake = FakeClassifier::always(answer(Category::Importante));
    let cases = cases();
    let outcomes = evaluate(&fake, &cases, quick()).await.unwrap();
    assert_eq!(outcomes.len(), cases.len());
    assert_eq!(fake.calls(), cases.len());
    for (outcome, case) in outcomes.iter().zip(&cases) {
        assert_eq!(outcome.id, case.id);
        assert_eq!(outcome.expected, case.expected);
    }
    let first = input(&cases[0]);
    assert_eq!(first.sender().expose(), &cases[0].sender);
    assert_eq!(first.subject().expose(), &cases[0].subject);
    assert!(first.signals().is_empty(), "the AI layer runs alone");
}

#[test]
fn a_full_email_goes_with_its_domain_authentication_and_snippet() {
    use triador_ai::Status;
    let cases = cases();
    let bill = cases.iter().find(|c| c.id == "golpe-boleto-spf").unwrap();
    let sent = input(bill);
    assert_eq!(sent.sender_domain().expose(), "bancoaurora.example");
    assert_eq!(sent.spf(), Status::Fail);
    assert!(!sent.body().expose().contains("Atenciosamente"));
    let short = cases.iter().find(|c| c.email.is_none()).unwrap();
    assert_eq!(input(short).spf(), Status::Absent);
}

#[tokio::test]
async fn a_full_quota_is_tried_again() {
    let failures = Arc::new(AtomicUsize::new(2));
    let left = Arc::clone(&failures);
    let fake = FakeClassifier::new(move |_| {
        if left
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            Err(ClassifyError::QuotaExceeded {
                retry_after: Some(Duration::ZERO),
            })
        } else {
            Ok(answer(Category::Importante))
        }
    });
    let cases = cases();
    classify(&fake, &cases[0], quick()).await.unwrap();
    assert_eq!(fake.calls(), 3);
}

#[tokio::test]
async fn an_unavailable_provider_gives_up_after_the_last_try() {
    let fake = FakeClassifier::new(|_| Err(ClassifyError::Unavailable));
    let cases = cases();
    let stopped = evaluate(&fake, &cases, quick()).await.unwrap_err();
    assert_eq!(stopped.case, cases[0].id);
    assert!(matches!(stopped.error, ClassifyError::Unavailable));
    assert_eq!(fake.calls(), 3);
}

#[tokio::test]
async fn wrong_settings_stop_at_once() {
    for error in [ClassifyError::Status(404), ClassifyError::CredentialRefused] {
        let shown = format!("{error:?}");
        let error = std::sync::Mutex::new(Some(error));
        let fake = FakeClassifier::new(move |_| {
            Err(error
                .lock()
                .unwrap()
                .take()
                .unwrap_or(ClassifyError::Unavailable))
        });
        let stopped = evaluate(&fake, &cases(), quick()).await.unwrap_err();
        assert_eq!(fake.calls(), 1, "{shown}");
        assert_eq!(format!("{:?}", stopped.error), shown);
    }
}

#[tokio::test]
async fn the_next_region_is_tried_when_the_model_is_missing() {
    let cases = cases();
    let made = AtomicUsize::new(0);
    let make = |region: &'static str| {
        made.fetch_add(1, Ordering::SeqCst);
        Ok(if region == "sao-paulo" {
            FakeClassifier::new(|_| Err(ClassifyError::Status(404)))
        } else {
            FakeClassifier::always(answer(Category::Importante))
        })
    };
    let (check, classifier) = choose_region(&["sao-paulo", "iowa"], make, &cases[0], quick())
        .await
        .unwrap();
    assert_eq!(check.chosen, Some("iowa"));
    assert_eq!(check.refused.len(), 1);
    assert_eq!(check.refused[0].0, "sao-paulo");
    assert!(classifier.is_some());
    assert_eq!(made.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_refused_credential_does_not_try_other_regions() {
    let cases = cases();
    let made = AtomicUsize::new(0);
    let make = |_: u8| {
        made.fetch_add(1, Ordering::SeqCst);
        Ok(FakeClassifier::new(|_| {
            Err(ClassifyError::CredentialRefused)
        }))
    };
    let error = choose_region(&[1, 2], make, &cases[0], quick())
        .await
        .unwrap_err();
    assert!(matches!(error, ClassifyError::CredentialRefused));
    assert_eq!(made.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn no_region_left_is_reported() {
    let cases = cases();
    let make = |_: u8| Ok(FakeClassifier::new(|_| Err(ClassifyError::Status(400))));
    let (check, classifier) = choose_region(&[1, 2], make, &cases[0], quick())
        .await
        .unwrap();
    assert!(classifier.is_none());
    assert_eq!(check.chosen, None);
    assert_eq!(check.refused.len(), 2);
}
