use triador_ai::{Classification, EmailKind, TokenUsage};

use super::*;

fn case(id: &str, expected: Category, useful: bool, landed: Category, layer: Layer) -> Traced {
    Traced {
        id: id.to_owned(),
        expected,
        useful,
        doubtful: false,
        guarded: false,
        scam: false,
        technical: 0,
        layer,
        category: landed,
        ai: None,
        ai_time: None,
        protected_by: None,
        marketing: Vec::new(),
    }
}

fn answer(fallback: Option<Fallback>) -> Classification {
    Classification {
        category: Category::ValeUmaOlhada,
        confidence: 0.5,
        reason: "motivo-secreto".to_owned(),
        kind: EmailKind::Outro,
        fallback,
        usage: TokenUsage {
            input: 1000,
            output: 100,
            thinking: 0,
        },
    }
}

#[test]
fn m3_11_the_three_targets_are_counted_with_and_without_doubtful() {
    let mut guarded = case(
        "pix",
        Category::Importante,
        true,
        Category::Importante,
        Layer::Protected,
    );
    guarded.guarded = true;
    let mut doubtful = case(
        "duvida",
        Category::Importante,
        true,
        Category::PromocoesEAvisos,
        Layer::Ai,
    );
    doubtful.doubtful = true;
    let traced = [
        guarded,
        doubtful,
        case(
            "promo-1",
            Category::PromocoesEAvisos,
            false,
            Category::PromocoesEAvisos,
            Layer::Ai,
        ),
        case(
            "promo-2",
            Category::PromocoesEAvisos,
            false,
            Category::ValeUmaOlhada,
            Layer::Ai,
        ),
    ];
    let summary = Summary::of(&traced);
    assert_eq!(
        summary.without_doubtful.useful_in_quarantine,
        Vec::<String>::new()
    );
    assert_eq!(summary.with_doubtful.useful_in_quarantine, ["duvida"]);
    assert_eq!(summary.without_doubtful.useless, (2, 1));
    assert_eq!(summary.without_doubtful.guarded, (1, 1));
    assert_eq!(summary.without_doubtful.met(), [true, false, true]);
    assert_eq!(summary.with_doubtful.met(), [false, false, true]);
    assert_eq!(summary.doubtful, 1);
    assert_eq!(summary.breaches, [], "a doubtful case is not a breach");
}

#[test]
fn m3_11_the_gate_refuses_what_the_card_lists() {
    let mut bill = case(
        "pix",
        Category::Importante,
        true,
        Category::ValeUmaOlhada,
        Layer::Ai,
    );
    bill.guarded = true;
    let useful = case(
        "util",
        Category::Importante,
        true,
        Category::PromocoesEAvisos,
        Layer::Ai,
    );
    let mut scam = case(
        "golpe",
        Category::Perigosos,
        false,
        Category::ValeUmaOlhada,
        Layer::Ai,
    );
    scam.scam = true;
    scam.technical = 2;
    let mut fake_bill = case(
        "boleto",
        Category::Perigosos,
        false,
        Category::Importante,
        Layer::Ai,
    );
    fake_bill.scam = true;
    fake_bill.technical = 1;
    let mut in_sight = fake_bill.clone();
    in_sight.id = "boleto-a-vista".into();
    in_sight.category = Category::ValeUmaOlhada;
    let summary = Summary::of(&[bill, useful, scam, fake_bill, in_sight]);
    let refused: Vec<_> = summary.breaches.iter().map(|b| b.id.as_str()).collect();
    assert_eq!(refused, ["pix", "util", "golpe", "boleto"]);
}

#[test]
fn m3_11_layers_ai_calls_tokens_and_cost_are_counted() {
    let mut first = case(
        "a",
        Category::PromocoesEAvisos,
        false,
        Category::ValeUmaOlhada,
        Layer::Ai,
    );
    first.ai = Some(answer(None));
    first.ai_time = Some(Duration::from_millis(300));
    let mut blocked = case(
        "b",
        Category::Perigosos,
        false,
        Category::ValeUmaOlhada,
        Layer::Ai,
    );
    blocked.ai = Some(answer(Some(Fallback::Blocked)));
    blocked.ai_time = Some(Duration::from_millis(100));
    let protected = case(
        "c",
        Category::Importante,
        true,
        Category::Importante,
        Layer::Protected,
    );
    let summary = Summary::of(&[first, blocked, protected]);
    assert_eq!(summary.reached_ai(), 2);
    assert_eq!(summary.blocked, ["b"]);
    assert_eq!(summary.time_per_call(), Duration::from_millis(200));
    assert_eq!(summary.tokens.input, 2000);
    let price = Price {
        input: 1.0,
        output: 10.0,
    };
    // Per call: 1000 × 1 + 100 × 10 = 2000 per million.
    assert!((summary.cost_per_call(price) - 0.002).abs() < 1e-12);
    let layers: Vec<_> = summary
        .by_layer
        .iter()
        .map(|(layer, ids)| (*layer, ids.len()))
        .collect();
    assert!(layers.contains(&(Layer::Protected, 1)));
    assert!(layers.contains(&(Layer::Ai, 2)));
}

#[test]
fn m3_11_false_protection_and_weak_marketing_are_listed() {
    let mut promo = case(
        "promo",
        Category::PromocoesEAvisos,
        false,
        Category::Importante,
        Layer::Protected,
    );
    promo.protected_by = Some("sua fatura");
    let mut bill = case(
        "fatura",
        Category::Importante,
        true,
        Category::Importante,
        Layer::Protected,
    );
    bill.protected_by = Some("sua fatura");
    let mut weak = case(
        "aviso",
        Category::Importante,
        true,
        Category::ValeUmaOlhada,
        Layer::Ai,
    );
    weak.marketing = vec!["%"];
    let mut strong = case(
        "oferta",
        Category::PromocoesEAvisos,
        false,
        Category::PromocoesEAvisos,
        Layer::Ai,
    );
    strong.marketing = vec!["oferta", "%"];
    let summary = Summary::of(&[promo, bill, weak, strong]);
    assert_eq!(
        summary.falsely_protected,
        [("promo".to_owned(), "sua fatura")]
    );
    assert_eq!(summary.marketing_signals, 2);
    assert_eq!(
        summary.weak_marketing,
        [("aviso".to_owned(), true, Category::ValeUmaOlhada)]
    );
}

#[test]
fn the_report_shows_only_ids_counts_and_the_apps_words() {
    let mut first = case(
        "cliente-inutil-01",
        Category::PromocoesEAvisos,
        false,
        Category::ValeUmaOlhada,
        Layer::Ai,
    );
    first.ai = Some(answer(None));
    let summary = Summary::of(&[first]);
    let report = render(
        &summary,
        &Context {
            model: "gemini-3.5-flash-lite",
            reference: false,
            region: Some("us"),
            refused: &[],
            filters: "padrão do Gemini",
            price: Some(Price {
                input: 0.30,
                output: 2.50,
            }),
        },
    );
    assert!(report.contains("Metas da Arq 9.1"));
    assert!(report.contains("cliente-inutil-01"));
    assert!(report.contains("Chegaram à IA: 1 de 1"));
    assert!(!report.contains("motivo-secreto"));
    let reference = render(
        &summary,
        &Context {
            model: "gemini-3.5-flash",
            reference: true,
            region: Some("us"),
            refused: &[],
            filters: "padrão do Gemini",
            price: None,
        },
    );
    assert!(reference.contains("só de referência"));
    assert!(reference.contains("Sem custo"));
}
