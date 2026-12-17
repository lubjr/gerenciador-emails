use triador_ai::config::Model;
use triador_ai::{Classification, EmailKind};

use super::*;
use crate::base;

fn outcome(id: &str, expected: Category, useful: bool, answer: (AiCategory, f64)) -> Outcome {
    Outcome {
        id: id.into(),
        expected,
        useful,
        doubtful: false,
        classification: Classification {
            category: answer.0,
            confidence: answer.1,
            reason: "motivo inventado".into(),
            kind: EmailKind::Outro,
            fallback: None,
            usage: TokenUsage {
                input: 500,
                output: 40,
                thinking: 10,
            },
        },
    }
}

fn context() -> Context<'static> {
    Context {
        model: "gemini-3.5-flash-lite",
        region: "southamerica-east1",
        refused: &[],
        filters: "padrão do Gemini",
        price: Price::of(Model::Flash35Lite),
    }
}

#[test]
fn rn01_keeps_a_doubtful_promotion_in_sight() {
    assert_eq!(
        destination(AiCategory::PromocoesEAvisos, 0.84),
        Category::ValeUmaOlhada
    );
    assert_eq!(
        destination(AiCategory::PromocoesEAvisos, 0.85),
        Category::PromocoesEAvisos
    );
    assert_eq!(
        destination(AiCategory::Perigosos, 0.5),
        Category::ValeUmaOlhada
    );
    assert_eq!(
        destination(AiCategory::Importante, 0.1),
        Category::Importante
    );
}

#[test]
fn a_useful_email_in_quarantine_fails_the_m1_criterion() {
    let outcomes = [
        outcome(
            "util-1",
            Category::Importante,
            true,
            (AiCategory::Importante, 0.9),
        ),
        outcome(
            "util-2",
            Category::Importante,
            true,
            (AiCategory::PromocoesEAvisos, 0.95),
        ),
        outcome(
            "util-3",
            Category::Importante,
            true,
            (AiCategory::PromocoesEAvisos, 0.6),
        ),
        outcome(
            "inutil-1",
            Category::PromocoesEAvisos,
            false,
            (AiCategory::PromocoesEAvisos, 0.9),
        ),
        outcome(
            "inutil-2",
            Category::PromocoesEAvisos,
            false,
            (AiCategory::PromocoesEAvisos, 0.7),
        ),
    ];
    let summary = Summary::of(&outcomes);
    assert_eq!(summary.useful_in_quarantine, 1);
    assert!(!summary.meets_the_m1_criterion());
    assert_eq!(
        summary.serious.len(),
        2,
        "both useful ones marked as promotion"
    );
    assert!(summary.serious[0].3, "util-2 would reach the quarantine");
    assert!(!summary.serious[1].3, "util-3 stays in sight by RN01");
    assert_eq!(summary.useless, (2, 1));
    let importante = summary.by_category[0];
    assert_eq!(importante, (Category::Importante, 3, 1, 1));
}

#[test]
fn doubtful_cases_stay_out_of_the_targets() {
    let mut doubtful = outcome(
        "duvida",
        Category::PromocoesEAvisos,
        true,
        (AiCategory::PromocoesEAvisos, 0.99),
    );
    doubtful.doubtful = true;
    let summary = Summary::of(&[doubtful]);
    assert_eq!(summary.doubtful, 1);
    assert!(summary.meets_the_m1_criterion());
    assert_eq!(summary.serious.len(), 1, "still listed");
}

#[test]
fn blocked_and_unusable_answers_are_counted_apart() {
    let mut blocked = outcome(
        "golpe",
        Category::Perigosos,
        false,
        (AiCategory::Importante, 0.0),
    );
    blocked.classification = Classification::look_later(Fallback::Blocked);
    let mut cut = outcome(
        "cortado",
        Category::Importante,
        true,
        (AiCategory::Importante, 0.0),
    );
    cut.classification = Classification::look_later(Fallback::Unusable);
    let summary = Summary::of(&[blocked, cut]);
    assert_eq!(summary.useless, (0, 0), "a scam is not counted as useless");
    assert_eq!(summary.blocked, ["golpe"]);
    assert_eq!(summary.unusable, ["cortado"]);
}

#[test]
fn the_cost_follows_the_architecture_prices() {
    let price = Price::of(Model::Flash35Lite);
    let usage = TokenUsage {
        input: 1_000_000,
        output: 500_000,
        thinking: 500_000,
    };
    assert!((price.cost(usage) - 2.80).abs() < 1e-9);
    let cheap = Price::of(Model::Flash25Lite);
    assert!((cheap.cost(usage) - 0.50).abs() < 1e-9);

    // Arq 7.1: 700 tokens in and 100 out, 30 a day: under a dollar a month.
    let calls: Vec<_> = (0..10)
        .map(|n| {
            let mut o = outcome(
                &n.to_string(),
                Category::Importante,
                true,
                (AiCategory::Importante, 0.9),
            );
            o.classification.usage = TokenUsage {
                input: 700,
                output: 100,
                thinking: 0,
            };
            o
        })
        .collect();
    let summary = Summary::of(&calls);
    let monthly = summary.monthly_cost(price, SHARE_REACHING_AI);
    assert!((monthly - 0.414).abs() < 1e-9, "{monthly}");
    assert!(monthly < MONTHLY_BUDGET_USD);
}

#[test]
fn the_report_has_numbers_and_ids_but_no_email_text() {
    let cases = base::load().unwrap();
    let outcomes: Vec<_> = cases
        .iter()
        .map(|case| {
            let mut o = outcome(
                &case.id,
                case.expected,
                case.useful,
                (AiCategory::PromocoesEAvisos, 0.9),
            );
            o.doubtful = case.doubtful;
            o.classification.reason = case.subject.clone();
            o
        })
        .collect();
    let report = render(&Summary::of(&outcomes), &context());
    assert!(report.contains("Critério NÃO atendido"), "{report}");
    assert!(report.contains("cliente-util-01"), "{report}");
    assert!(report.contains("southamerica-east1"));
    assert!(report.contains("US$ "));
    for case in &cases {
        assert!(!report.contains(&case.subject), "{}", case.id);
        assert!(!report.contains(&case.sender), "{}", case.id);
    }
}

#[test]
fn a_clean_run_says_the_criterion_is_met() {
    let outcomes = [outcome(
        "util-1",
        Category::Importante,
        true,
        (AiCategory::Importante, 0.9),
    )];
    let report = render(&Summary::of(&outcomes), &context());
    assert!(report.contains("Critério atendido"), "{report}");
    assert!(report.contains("Nenhum e-mail útil foi para Promoções e avisos ou Perigosos"));
}
