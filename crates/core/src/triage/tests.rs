use std::cell::RefCell;

use super::*;

/// The email as the test checks see it: just a name.
type Email = str;

/// A check that records the signals it saw and answers what it was given.
struct Fake {
    layer: Layer,
    finding: Finding,
    seen: RefCell<Vec<Vec<Signal>>>,
}

impl Fake {
    fn new(layer: Layer, finding: Finding) -> Self {
        Self {
            layer,
            finding,
            seen: RefCell::new(Vec::new()),
        }
    }

    fn runs(&self) -> usize {
        self.seen.borrow().len()
    }
}

impl Check<Email> for Fake {
    fn layer(&self) -> Layer {
        self.layer
    }

    fn check(&self, _email: &Email, signals: &[Signal]) -> Finding {
        self.seen.borrow_mut().push(signals.to_vec());
        self.finding.clone()
    }
}

const BULK: Signal = Signal::new(Layer::Headers, Mark::Plain, "tem link de descadastro");
const BILL: Signal = Signal::new(Layer::Protected, Mark::Protected, "fala de cobrança");
const LISTED: Signal = Signal::new(
    Layer::Lists,
    Mark::Importance,
    "remetente sempre importante",
);
const SPF: Signal = Signal::new(Layer::Security, Mark::TechnicalScam, "SPF reprovado");

const fn verdict(category: Category) -> Verdict {
    Verdict {
        category,
        kind: EmailKind::Outro,
        reason: "motivo do app",
        code: false,
    }
}

fn ai(category: Category, confidence: f64) -> AiAnswer {
    AiAnswer::Usable {
        category,
        confidence,
        reason: "motivo da IA".to_owned(),
        kind: EmailKind::Promocao,
    }
}

fn lands(category: Category, confidence: f64, signals: &[Signal]) -> Category {
    decide_with_ai(ai(category, confidence), signals, Cutoffs::default()).category
}

#[test]
fn with_no_layers_every_email_needs_the_ai() {
    assert_eq!(run::<Email>("e-mail", &[]), Triage::NeedsAi(Vec::new()));
}

#[test]
fn the_layers_run_in_order_whatever_the_order_given() {
    let local = Fake::new(Layer::LocalRules, Finding::Signals(Vec::new()));
    let headers = Fake::new(Layer::Headers, Finding::Signals(vec![BULK]));
    let protected = Fake::new(Layer::Protected, Finding::Signals(vec![BILL]));
    let security = Fake::new(Layer::Security, Finding::Signals(vec![SPF]));
    let triage = run::<Email>("e-mail", &[&local, &headers, &protected, &security]);
    assert_eq!(triage, Triage::NeedsAi(vec![SPF, BILL, BULK]));
    assert_eq!(*security.seen.borrow(), [Vec::new()]);
    assert_eq!(*protected.seen.borrow(), [vec![SPF]]);
    assert_eq!(*headers.seen.borrow(), [vec![SPF, BILL]]);
    assert_eq!(*local.seen.borrow(), [vec![SPF, BILL, BULK]]);
}

#[test]
fn the_first_layer_that_decides_ends_the_triage() {
    let headers = Fake::new(Layer::Headers, Finding::Signals(vec![BULK]));
    let protected = Fake::new(
        Layer::Protected,
        Finding::Decides(verdict(Category::Importante)),
    );
    let local = Fake::new(
        Layer::LocalRules,
        Finding::Decides(verdict(Category::PromocoesEAvisos)),
    );
    let Triage::Decided(decision) = run::<Email>("e-mail", &[&local, &headers, &protected]) else {
        panic!("the protected layer decides");
    };
    assert_eq!(decision.category, Category::Importante);
    assert_eq!(decision.layer, Layer::Protected);
    assert_eq!(decision.confidence, None);
    assert_eq!(decision.reason, "motivo do app");
    assert_eq!(headers.runs(), 0);
    assert_eq!(local.runs(), 0);
}

#[test]
fn checks_of_the_same_layer_run_in_the_order_given() {
    let first = Fake::new(Layer::Security, Finding::Signals(vec![SPF]));
    let second = Fake::new(Layer::Security, Finding::Nothing);
    run::<Email>("e-mail", &[&first, &second]);
    assert_eq!(*second.seen.borrow(), [vec![SPF]]);
}

#[test]
fn an_ai_check_is_never_run() {
    let check = Fake::new(Layer::Ai, Finding::Decides(verdict(Category::Perigosos)));
    assert_eq!(
        run::<Email>("e-mail", &[&check]),
        Triage::NeedsAi(Vec::new())
    );
    assert_eq!(check.runs(), 0);
}

#[test]
fn rn01_a_promotion_needs_the_cutoff() {
    assert_eq!(
        lands(Category::PromocoesEAvisos, 0.84, &[]),
        Category::ValeUmaOlhada
    );
    assert_eq!(
        lands(Category::PromocoesEAvisos, 0.85, &[]),
        Category::PromocoesEAvisos
    );
    assert_eq!(
        lands(Category::PromocoesEAvisos, 1.0, &[BULK]),
        Category::PromocoesEAvisos
    );
}

#[test]
fn rn01_a_sign_of_importance_keeps_the_email_out_of_promotions() {
    assert_eq!(
        lands(Category::PromocoesEAvisos, 0.99, &[LISTED]),
        Category::ValeUmaOlhada
    );
}

#[test]
fn rn01_an_unusable_answer_stays_in_sight() {
    let decision = decide_with_ai(AiAnswer::Unusable, &[SPF], Cutoffs::default());
    assert_eq!(decision.category, Category::ValeUmaOlhada);
    assert_eq!(decision.layer, Layer::Ai);
    assert_eq!(decision.confidence, None);
    assert_eq!(decision.kind, EmailKind::Outro);
    assert!(!decision.reason.to_lowercase().contains("incerteza"));
}

#[test]
fn rn01_a_confidence_out_of_range_stays_in_sight() {
    for confidence in [f64::NAN, -0.1, 1.5, f64::INFINITY] {
        let decision = decide_with_ai(
            ai(Category::Perigosos, confidence),
            &[SPF],
            Cutoffs::default(),
        );
        assert_eq!(decision.category, Category::ValeUmaOlhada, "{confidence}");
        assert_eq!(decision.confidence, None);
    }
}

#[test]
fn rn01_danger_at_point_eighty_stays_in_sight() {
    assert_eq!(
        lands(Category::Perigosos, 0.80, &[]),
        Category::ValeUmaOlhada
    );
    assert_eq!(lands(Category::Perigosos, 0.85, &[]), Category::Perigosos);
}

#[test]
fn a_technical_sign_lets_danger_through_below_the_cutoff() {
    assert_eq!(
        lands(Category::Perigosos, 0.30, &[SPF]),
        Category::Perigosos
    );
}

#[test]
fn rn03_danger_wins_over_always_important() {
    assert_eq!(
        lands(Category::Perigosos, 0.30, &[LISTED, SPF]),
        Category::Perigosos
    );
    assert_eq!(
        lands(Category::Perigosos, 0.90, &[LISTED]),
        Category::Perigosos
    );
}

#[test]
fn rn03_the_security_layer_decides_before_the_lists() {
    let lists = Fake::new(
        Layer::Lists,
        Finding::Decides(verdict(Category::Importante)),
    );
    let security = Fake::new(
        Layer::Security,
        Finding::Decides(verdict(Category::Perigosos)),
    );
    let Triage::Decided(decision) = run::<Email>("e-mail", &[&lists, &security]) else {
        panic!("the security layer decides");
    };
    assert_eq!(decision.category, Category::Perigosos);
    assert_eq!(decision.layer, Layer::Security);
    assert_eq!(lists.runs(), 0);
}

#[test]
fn rn10_a_protected_subject_never_goes_to_promotions() {
    assert_eq!(
        lands(Category::PromocoesEAvisos, 1.0, &[BILL]),
        Category::ValeUmaOlhada
    );
}

#[test]
fn rn10_a_protected_subject_never_goes_to_danger_on_confidence_alone() {
    assert_eq!(
        lands(Category::Perigosos, 0.99, &[BILL]),
        Category::ValeUmaOlhada
    );
}

#[test]
fn rn10_a_fake_bill_with_a_technical_sign_is_dangerous() {
    assert_eq!(
        lands(Category::Perigosos, 0.40, &[BILL, SPF]),
        Category::Perigosos
    );
}

#[test]
fn important_and_look_later_stay_as_the_ai_said() {
    let decision = decide_with_ai(ai(Category::Importante, 0.10), &[BULK], Cutoffs::default());
    assert_eq!(decision.category, Category::Importante);
    assert_eq!(decision.layer, Layer::Ai);
    assert_eq!(decision.confidence, Some(0.10));
    assert_eq!(decision.reason, "motivo da IA");
    assert_eq!(decision.kind, EmailKind::Promocao);
    assert_eq!(
        lands(Category::ValeUmaOlhada, 0.99, &[]),
        Category::ValeUmaOlhada
    );
}

#[test]
fn the_cutoffs_come_from_the_configuration() {
    let cutoffs = Cutoffs::new(0.95, 0.70).expect("valid cutoffs");
    let promotion = decide_with_ai(ai(Category::PromocoesEAvisos, 0.90), &[], cutoffs);
    assert_eq!(promotion.category, Category::ValeUmaOlhada);
    let danger = decide_with_ai(ai(Category::Perigosos, 0.75), &[], cutoffs);
    assert_eq!(danger.category, Category::Perigosos);
}

#[test]
fn the_default_cutoff_is_point_eighty_five() {
    let cutoffs = Cutoffs::default();
    assert_eq!(cutoffs.promotions(), 0.85);
    assert_eq!(cutoffs.danger(), 0.85);
    let read: Cutoffs = serde_json::from_str("{}").expect("empty settings are read");
    assert_eq!(read, cutoffs);
}

#[test]
fn a_cutoff_outside_half_to_one_is_refused() {
    for (promotions, danger) in [(0.49, 0.85), (0.85, 1.01), (f64::NAN, 0.85)] {
        assert_eq!(Cutoffs::new(promotions, danger), Err(CutoffError));
    }
    assert!(serde_json::from_str::<Cutoffs>(r#"{"danger": 0.2}"#).is_err());
    assert!(serde_json::from_str::<Cutoffs>(r#"{"limite": 0.9}"#).is_err());
    assert!(Cutoffs::new(0.5, 1.0).is_ok());
}

#[test]
fn debug_never_shows_the_reason() {
    let decision = decide_with_ai(ai(Category::Importante, 0.9), &[], Cutoffs::default());
    let mut answer = ai(Category::Importante, 0.9);
    if let AiAnswer::Usable { reason, .. } = &mut answer {
        "motivo-inventado".clone_into(reason);
    }
    for shown in [format!("{decision:?}"), format!("{answer:?}")] {
        assert!(!shown.contains("motivo"), "{shown}");
    }
}

#[test]
fn layer_codes_are_unique() {
    let mut codes: Vec<_> = Layer::BEFORE_AI
        .iter()
        .chain([&Layer::Ai])
        .map(|layer| layer.code())
        .collect();
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), 6);
}

#[test]
fn signals_say_what_they_mark() {
    assert!(BILL.is_importance() && BILL.is_protected() && !BILL.is_technical_scam());
    assert!(LISTED.is_importance() && !LISTED.is_protected());
    assert!(SPF.is_technical_scam() && !SPF.is_importance());
    assert!(!BULK.is_importance() && !BULK.is_technical_scam());
    assert_eq!(BULK.layer(), Layer::Headers);
    assert_eq!(BULK.mark(), Mark::Plain);
    assert_eq!(BULK.text(), "tem link de descadastro");
}

#[test]
fn arq62_with_a_technical_sign_the_ais_importante_stays_in_sight() {
    for signals in [&[SPF][..], &[LISTED, SPF], &[BILL, SPF]] {
        assert_eq!(
            lands(Category::Importante, 0.99, signals),
            Category::ValeUmaOlhada
        );
        assert_eq!(
            lands(Category::PromocoesEAvisos, 0.99, signals),
            Category::ValeUmaOlhada
        );
    }
    assert_eq!(
        lands(Category::Importante, 0.99, &[BILL]),
        Category::Importante
    );
}

#[test]
fn only_the_protected_layer_marks_a_code() {
    let decision = decide_with_ai(ai(Category::Importante, 0.9), &[], Cutoffs::default());
    assert!(!decision.code);
    let unclear = decide_with_ai(AiAnswer::Unusable, &[], Cutoffs::default());
    assert!(!unclear.code);
}

#[test]
fn a_layer_reads_back_from_its_code() {
    for layer in Layer::BEFORE_AI
        .into_iter()
        .chain([Layer::Ai, Layer::CostCap])
    {
        assert_eq!(Layer::from_code(layer.code()), Some(layer));
    }
    assert_eq!(Layer::from_code("filtro"), None);
}
