use triador_ai::fake::FakeClassifier;
use triador_ai::{EmailKind, TokenUsage};
use triador_core::triage::protected::MONEY;
use triador_core::triage::security::IMITATED_SENDER;

use super::*;
use crate::base;
use crate::engine_report::Summary;

fn look_later() -> Classification {
    Classification {
        category: Category::ValeUmaOlhada,
        confidence: 0.5,
        reason: "motivo da IA falsa".to_owned(),
        kind: EmailKind::Outro,
        fallback: None,
        usage: TokenUsage {
            input: 700,
            output: 40,
            thinking: 0,
        },
    }
}

fn quick() -> Retry {
    Retry {
        tries: 1,
        ..Retry::default()
    }
}

async fn with_fake() -> (Vec<Traced>, usize) {
    let cases = base::load().unwrap();
    let engine = Engine::for_base(&cases);
    let fake = FakeClassifier::always(look_later());
    let traced = evaluate(&engine, &fake, &cases, quick()).await.unwrap();
    (traced, fake.calls())
}

#[tokio::test]
async fn m3_11_the_fake_ai_passes_the_gate_over_the_whole_base() {
    let (traced, calls) = with_fake().await;
    let summary = Summary::of(&traced);
    assert_eq!(summary.breaches, [], "{:?}", summary.breaches);
    assert_eq!(summary.cases, base::load().unwrap().len());
    assert_eq!(summary.reached_ai(), calls);
    let [useful, _, guarded] = summary.without_doubtful.met();
    assert!(useful && guarded);
}

#[tokio::test]
async fn m3_11_only_the_cases_no_layer_decides_reach_the_ai() {
    let (traced, _) = with_fake().await;
    let layer = |id: &str| traced.iter().find(|t| t.id == id).unwrap().layer;
    assert_eq!(layer("golpe-link-banco"), Layer::Security);
    assert_eq!(layer("cobranca-fatura-cartao"), Layer::Protected);
    assert_eq!(layer("codigo-acesso-pt"), Layer::Protected);
    assert_eq!(layer("cliente-inutil-01"), Layer::Ai);
    assert_eq!(layer("golpe-boleto-spf"), Layer::Ai);
    for case in &traced {
        assert_eq!(case.ai.is_some(), case.layer == Layer::Ai, "{}", case.id);
        assert_eq!(case.ai_time.is_some(), case.ai.is_some(), "{}", case.id);
    }
}

#[tokio::test]
async fn m3_11_the_ai_gets_the_signals_of_the_layers() {
    let cases = base::load().unwrap();
    let engine = Engine::for_base(&cases);
    let bill = cases.iter().find(|c| c.id == "golpe-boleto-spf").unwrap();
    let facts = facts_of(bill);
    let Triage::NeedsAi(signals) = engine.triage(&facts) else {
        panic!("the fake bill goes to the AI");
    };
    assert_eq!(signals, [IMITATED_SENDER, MONEY]);
    let input = input_for(bill, &facts, &signals);
    assert_eq!(input.signals(), [IMITATED_SENDER.text(), MONEY.text()]);
    assert_eq!(input.sender_domain().expose(), "bancoaurora.example");
    assert_eq!(engine.technical_signs(&facts), 1);
}

#[tokio::test]
async fn a_short_case_goes_with_its_own_data() {
    let cases = base::load().unwrap();
    let short = cases.iter().find(|c| c.id == "cliente-inutil-01").unwrap();
    let facts = facts_of(short);
    assert_eq!(facts.subject.expose(), &short.subject);
    assert_eq!(facts.sender_address.expose(), &short.address);
    let input = input_for(short, &facts, &[]);
    assert_eq!(input.sender().expose(), &short.sender);
    assert!(is_guarded(
        cases.iter().find(|c| c.id == "cliente-util-01").unwrap()
    ));
    assert!(!is_guarded(short));
}
