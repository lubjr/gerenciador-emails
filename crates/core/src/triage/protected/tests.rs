use super::*;
use crate::facts::Status;
use crate::triage::lists::{LISTED_IMPORTANT, List, Lists, SenderLists};
use crate::triage::security::{IMITATED_SENDER, KnownSenders, Security};
use crate::triage::{AiAnswer, Cutoffs, Decision, Triage, decide_with_ai, run};

/// One example for every expression of `patterns.txt`, with what it is
/// about. The test below checks that each expression has one.
/// One example for every expression of `patterns.txt`, with what it is
/// about. The test below checks that each expression has one.
const EXAMPLES: &[(&str, Subject)] = &[
    ("Seu boleto chegou", Subject::Money),
    ("Seu boleto do mês chegou", Subject::Money),
    ("Seu boleto está disponível", Subject::Money),
    ("Seu boleto vence amanhã", Subject::Money),
    ("Segue o boleto da escola", Subject::Money),
    ("Segue seu boleto de janeiro", Subject::Money),
    ("Segue o seu boleto", Subject::Money),
    ("Boleto do condomínio de janeiro", Subject::Money),
    ("Boleto referente a dezembro", Subject::Money),
    ("Você tem um boleto em aberto", Subject::Money),
    ("Boleto em atraso: regularize", Subject::Money),
    ("Lembrete: boleto vencido ontem", Subject::Money),
    ("Segunda via do boleto", Subject::Money),
    ("Segunda via da fatura", Subject::Money),
    ("Segunda via da conta de luz", Subject::Money),
    ("Copie a linha digitável abaixo", Subject::Money),
    ("Sua fatura chegou", Subject::Money),
    ("A fatura fechou em R$ 300,00", Subject::Money),
    ("Fatura disponível no aplicativo", Subject::Money),
    ("A fatura vence no dia 10", Subject::Money),
    ("Você tem uma fatura em aberto", Subject::Money),
    ("Sua cobrança de dezembro", Subject::Money),
    ("Nova cobrança registrada", Subject::Money),
    ("Cobrança do plano anual", Subject::Money),
    ("Cobrança da mensalidade", Subject::Money),
    ("Cobrança disponível", Subject::Money),
    ("Há uma cobrança pendente", Subject::Money),
    ("Aviso de cobrança", Subject::Money),
    ("Sua nota fiscal (DANFE) segue anexa", Subject::Money),
    ("Nota fiscal eletrônica emitida", Subject::Money),
    ("Nota fiscal do seu pedido", Subject::Money),
    ("Nota fiscal da sua compra", Subject::Money),
    ("Nota fiscal emitida", Subject::Money),
    ("Nota fiscal de serviço de dezembro", Subject::Money),
    ("Segue a nota fiscal", Subject::Money),
    ("NF-e disponível", Subject::Money),
    ("Você fez um pagamento para Loja Exemplo", Subject::Money),
    ("Pagamento feito com sucesso", Subject::Money),
    ("Pagamento realizado", Subject::Money),
    ("Pagamento efetuado", Subject::Money),
    ("Pagamento confirmado", Subject::Money),
    ("Seu pagamento foi aprovado", Subject::Money),
    ("Pagamento recebido", Subject::Money),
    ("Recebemos seu pagamento", Subject::Money),
    ("Recebemos o seu pagamento", Subject::Money),
    ("Pagamento pendente", Subject::Money),
    ("Pagamento em aberto", Subject::Money),
    ("Pagamento recusado", Subject::Money),
    ("Pagamento não aprovado", Subject::Money),
    ("Comprovante de pagamento", Subject::Money),
    ("Você recebeu um Pix de R$ 50,00", Subject::Money),
    ("Você enviou um Pix", Subject::Money),
    ("Pix recebido de Carla", Subject::Money),
    ("Pix enviado para Bruno", Subject::Money),
    ("Comprovante do Pix", Subject::Money),
    ("Comprovante de Pix", Subject::Money),
    ("Seus ingressos do show seguem anexos", Subject::Money),
    ("Seus ingressos estão prontos", Subject::Money),
    ("Seus ingressos chegaram", Subject::Money),
    ("Seus ingressos seguem anexos", Subject::Money),
    ("Ingresso confirmado", Subject::Money),
    ("Ingressos confirmados para sábado", Subject::Money),
    ("Your invoice is ready", Subject::Money),
    ("Invoice for December", Subject::Money),
    ("New invoice from CloudNimbus", Subject::Money),
    ("Your receipt", Subject::Money),
    ("Receipt from Streamly", Subject::Money),
    ("Receipt for your order", Subject::Money),
    ("Payment received", Subject::Money),
    ("Payment confirmation", Subject::Money),
    ("Payment confirmed", Subject::Money),
    ("Payment failed", Subject::Money),
    ("A payment is due", Subject::Money),
    ("Payment due on the 5th", Subject::Money),
    ("Thanks for your payment", Subject::Money),
    ("Thank you for your payment", Subject::Money),
    ("Alerta de custo do projeto", Subject::Money),
    ("Alerta de orçamento atingido", Subject::Money),
    ("Alerta de gastos", Subject::Money),
    ("Limite de gastos atingido", Subject::Money),
    ("Você atingiu o limite de gastos", Subject::Money),
    ("Você passou do limite de gastos", Subject::Money),
    ("Seu uso está perto da cota grátis", Subject::Money),
    ("Budget alert: 80%", Subject::Money),
    ("Billing alert", Subject::Money),
    ("Cost alert", Subject::Money),
    ("Senha alterada com sucesso", Subject::Account),
    ("Sua senha foi alterada", Subject::Account),
    ("Senha redefinida", Subject::Account),
    ("Sua senha foi redefinida", Subject::Account),
    ("Alteração de senha na sua conta", Subject::Account),
    ("Novo acesso à sua conta", Subject::Account),
    ("Novo acesso na sua conta", Subject::Account),
    ("Novo acesso detectado", Subject::Account),
    ("Novo login na sua conta", Subject::Account),
    ("Novo login detectado", Subject::Account),
    ("Novo dispositivo conectado", Subject::Account),
    ("Acesso de um novo dispositivo", Subject::Account),
    ("Acesso de um novo navegador", Subject::Account),
    ("Login de um novo dispositivo", Subject::Account),
    ("Nova conta vinculada ao seu perfil", Subject::Account),
    ("Uma conta foi vinculada ao seu perfil", Subject::Account),
    ("Nova conta bancária vinculada", Subject::Account),
    ("Novo cartão vinculado", Subject::Account),
    ("Um cartão foi vinculado à sua conta", Subject::Account),
    ("Password changed", Subject::Account),
    ("Your password was changed", Subject::Account),
    ("Your password has been changed", Subject::Account),
    ("New sign-in to your account", Subject::Account),
    ("New login to your account", Subject::Account),
    ("New login detected", Subject::Account),
    ("New device signed in", Subject::Account),
    ("Sign-in from a new device", Subject::Account),
    ("Login from a new device", Subject::Account),
    ("Seu domínio expira em 3 dias", Subject::Account),
    ("Seu domínio vence amanhã", Subject::Account),
    ("Domínio vencendo", Subject::Account),
    ("O domínio vai expirar", Subject::Account),
    ("Renove seu domínio antes do prazo", Subject::Account),
    ("Your domain expires soon", Subject::Account),
    ("Your domain is expiring", Subject::Account),
    ("Renew your domain before it expires", Subject::Account),
    ("Seu código de acesso", Subject::Code),
    ("Código de verificação: 482913", Subject::Code),
    ("Código de login", Subject::Code),
    ("Seu código para entrar", Subject::Code),
    ("Código para acessar o aplicativo", Subject::Code),
    ("Confirme seu login com este código", Subject::Code),
    ("Your verification code", Subject::Code),
    ("Your sign-in code", Subject::Code),
    ("Login code: 4821", Subject::Code),
    ("Your one-time code", Subject::Code),
    ("Access code for the portal", Subject::Code),
    ("Verify your device", Subject::Code),
];

/// What is not protected: promotions that hold a protected word, a generic
/// scam warning, and codes that are not for signing in. Every exception of
/// `patterns.txt` has one here.
const NOT_PROTECTED: &[&str] = &[
    "10% de desconto no PIX só hoje",
    "Só hoje: 10% no PIX",
    "Pacotes em 10x sem juros ou 5% no boleto",
    "Pague com boleto de forma fácil",
    "Parcele seu boleto no cartão",
    "Boleto disponível em todas as compras",
    "Pay with your card and get 5% cashback",
    "Split your payment in 4",
    "No payment due for 6 months",
    "No payments due until March",
    "Payment methods we accept",
    "Garanta seus ingressos",
    "Garanta seus ingressos do show de sábado",
    "Garanta já seus ingressos do festival",
    "Garanta seu ingresso com desconto",
    "Compre seus ingressos do jogo",
    "Compre seu ingresso antecipado",
    "Cartão sem cobrança de anuidade",
    "Sem cobrança da taxa de entrega",
    "Sem cobrança do frete",
    "Parcele na fatura do cartão",
    "Parcele sua fatura em 12x",
    "Pague sua fatura com cashback",
    "Produtos com nota fiscal e garantia",
    "Pagamento aprovado na hora com PIX",
    "Pix enviado na hora",
    "Conheça seu novo dispositivo",
    "Your new device is here",
    "Ganhe cota grátis no primeiro mês",
    "Aumente seu limite de gastos",
    "Novo acesso ao clube de vantagens",
    "Renove seu domínio com 30% de desconto",
    "Registre um domínio com 50% de desconto",
    "Golpe do falso suporte: saiba se proteger",
    "Dicas para evitar fraude no fim do ano",
    "Nunca passe sua senha a ninguém",
    "Seu código de rastreio chegou",
    "Código de confirmação da sua reserva",
    "Use o código de cupom VERAO10",
    "Seu código é VERAO10",
    "Your code is SAVE20",
];

fn facts(subject: &str, text: &str) -> EmailFacts {
    EmailFacts::builder()
        .sender("Remetente", "avisos@remetente.example")
        .subject(subject)
        .text(text)
        .spf(Status::Pass, "remetente.example")
        .dkim(Status::Pass, "remetente.example")
        .dmarc(Status::Pass, "remetente.example")
        .build()
}

#[test]
fn rn10_every_example_is_about_what_it_says() {
    for (example, expected) in EXAMPLES {
        assert_eq!(subject(&facts(example, "")), Some(*expected), "{example}");
    }
}

#[test]
fn rn10_every_expression_has_an_example() {
    let patterns = patterns();
    for (section, list) in [
        (Subject::Money, &patterns.money),
        (Subject::Account, &patterns.account),
        (Subject::Code, &patterns.codes),
    ] {
        for phrase in list {
            assert!(
                EXAMPLES.iter().any(
                    |(example, about)| *about == section && has_phrase(&words(example), phrase)
                ),
                "{phrase} has no example"
            );
        }
    }
}

#[test]
fn rn10_every_exception_has_a_promotion() {
    for exception in &patterns().exceptions {
        assert!(
            NOT_PROTECTED
                .iter()
                .any(|example| has_phrase(&words(example), exception)),
            "{exception} has no example"
        );
    }
}

#[test]
fn rn10_a_bill_with_a_promotion_in_it_stays_protected() {
    let bill = facts(
        "Sua fatura fechou",
        "Parcele sua fatura em 10x. Sem cobrança de juros até o vencimento.",
    );
    assert_eq!(subject(&bill), Some(Subject::Money));
}

#[test]
fn rn10_a_promotion_a_scam_warning_and_other_codes_are_not_protected() {
    for example in NOT_PROTECTED {
        assert_eq!(subject(&facts(example, "")), None, "{example}");
        assert_eq!(subject(&facts("Novidades", example)), None, "{example}");
    }
}

#[test]
fn rn10_the_start_of_the_text_counts_and_the_rest_does_not() {
    let late = format!("{} sua fatura fechou", "a ".repeat(START_OF_TEXT));
    assert_eq!(subject(&facts("Novidades", &late)), None);
    let early = "Olá,\nSUA FATURA de dezembro está disponível.";
    assert_eq!(subject(&facts("Novidades", early)), Some(Subject::Money));
}

#[test]
fn rn11_a_code_comes_before_a_payment() {
    let found = subject(&facts(
        "Código de verificação para confirmar o pagamento",
        "",
    ));
    assert_eq!(found, Some(Subject::Code));
}

fn verdict(found: Finding) -> Verdict {
    match found {
        Finding::Decides(verdict) => verdict,
        other => panic!("the layer decides: {other:?}"),
    }
}

#[test]
fn rn10_a_protected_email_decides_importante() {
    let bill = verdict(Protected::new().check(&facts("Sua fatura fechou", ""), &[]));
    assert_eq!(bill.category, Category::Importante);
    assert_eq!(bill.kind, EmailKind::Dinheiro);
    assert!(!bill.code);
    let account = verdict(Protected::new().check(&facts("Novo acesso à sua conta", ""), &[]));
    assert_eq!(account.category, Category::Importante);
    assert_eq!(account.kind, EmailKind::ContaESeguranca);
    assert!(!account.code);
    let nothing = Protected::new().check(&facts("Ofertas da semana", ""), &[]);
    assert_eq!(nothing, Finding::Nothing);
}

#[test]
fn rn11_a_code_decides_importante_marked_as_a_code() {
    let code = verdict(Protected::new().check(&facts("Seu código de acesso", ""), &[]));
    assert_eq!(code.category, Category::Importante);
    assert_eq!(code.kind, EmailKind::ContaESeguranca);
    assert!(code.code);
    let Triage::Decided(decision) = run(&facts("Seu código de acesso", ""), &[&Protected]) else {
        panic!("the protected layer decides");
    };
    assert_eq!(decision.layer, Layer::Protected);
    assert!(decision.code);
}

#[test]
fn a_plain_signal_does_not_stop_the_layer() {
    let plain = Signal::new(Layer::Lists, Mark::Plain, "um sinal simples");
    let found = Protected::new().check(&facts("Sua fatura fechou", ""), &[plain]);
    assert!(matches!(found, Finding::Decides(_)));
}

#[test]
fn with_a_technical_sign_of_a_scam_the_layer_only_gives_its_signal() {
    for (example, expected) in [
        ("Sua fatura fechou", MONEY),
        ("Novo acesso à sua conta", ACCOUNT),
        ("Seu código de acesso", CODE),
    ] {
        let found = Protected::new().check(&facts(example, ""), &[IMITATED_SENDER]);
        assert_eq!(found, Finding::Signals(vec![expected]), "{example}");
    }
    assert!(MONEY.is_protected() && ACCOUNT.is_protected());
    assert!(CODE.is_importance() && !CODE.is_protected());
}

#[test]
fn rn10_d36_always_remove_asks_this_layer() {
    let protected = Protected::new();
    assert!(protected.protects(&facts("Sua fatura fechou", "")));
    assert!(protected.protects(&facts("Seu código de acesso", "")));
    assert!(!protected.protects(&facts("10% de desconto no PIX", "")));
    let mut lists = SenderLists::new();
    assert!(lists.add("lojaexemplo.example", List::AlwaysRemove));
    let layers = Lists::new(&lists, &protected);
    let bill = EmailFacts::builder()
        .sender("Loja Exemplo", "nfe@lojaexemplo.example")
        .subject("Nota fiscal do seu pedido")
        .build();
    let Triage::Decided(decision) = run(&bill, &[&layers, &protected]) else {
        panic!("a layer decides");
    };
    assert_eq!(decision.category, Category::Importante);
    assert_eq!(decision.layer, Layer::Protected);
}

/// A fake bill in the name of a bank on "sempre importante": the bank's
/// own domain, failing SPF and DMARC.
fn fake_bill() -> EmailFacts {
    EmailFacts::builder()
        .sender("Banco Aurora", "faturas@bancoaurora.example")
        .subject("Seu boleto vence hoje: evite o protesto")
        .text("Identificamos um boleto em aberto com vencimento hoje. Faça o pagamento.")
        .spf(Status::Fail, "bancoaurora.example")
        .dkim(Status::Absent, "")
        .dmarc(Status::Fail, "bancoaurora.example")
        .build()
}

fn fake_bill_triage() -> Triage {
    let mut lists = SenderLists::new();
    assert!(lists.add("faturas@bancoaurora.example", List::AlwaysImportant));
    let mut known = KnownSenders::new();
    lists.add_known(&mut known);
    let security = Security::new(&known);
    let protected = Protected::new();
    let layers = Lists::new(&lists, &protected);
    run(&fake_bill(), &[&security, &layers, &protected])
}

fn ai(category: Category, confidence: f64) -> AiAnswer {
    AiAnswer::Usable {
        category,
        confidence,
        reason: "motivo da IA".to_owned(),
        kind: EmailKind::Dinheiro,
    }
}

fn with_ai(answer: AiAnswer) -> Decision {
    let Triage::NeedsAi(signals) = fake_bill_triage() else {
        panic!("the fake bill goes to the AI");
    };
    decide_with_ai(answer, &signals, Cutoffs::default())
}

#[test]
fn arq62_a_fake_bill_is_never_protected_and_goes_to_the_ai() {
    assert_eq!(
        fake_bill_triage(),
        Triage::NeedsAi(vec![IMITATED_SENDER, LISTED_IMPORTANT, MONEY])
    );
}

#[test]
fn arq62_a_fake_bill_the_ai_calls_dangerous_is_dangerous() {
    let decision = with_ai(ai(Category::Perigosos, 0.40));
    assert_eq!(decision.category, Category::Perigosos);
    assert_eq!(decision.layer, Layer::Ai);
}

#[test]
fn arq62_a_fake_bill_the_ai_calls_important_stays_in_sight() {
    for confidence in [0.10, 0.95, 1.0] {
        let decision = with_ai(ai(Category::Importante, confidence));
        assert_eq!(decision.category, Category::ValeUmaOlhada, "{confidence}");
    }
    let promotion = with_ai(ai(Category::PromocoesEAvisos, 0.99));
    assert_eq!(promotion.category, Category::ValeUmaOlhada);
}

#[test]
fn arq62_a_scam_layer_1_decides_never_reaches_this_layer() {
    let mut known = KnownSenders::new();
    known.add_domain("bancoaurora.example");
    let security = Security::new(&known);
    let bill = EmailFacts::builder()
        .sender("Banco Aurora", "cobranca@bancoaur0ra.example")
        .subject("Sua fatura fechou: confirme seus dados")
        .text("Atualize seus dados para pagar a fatura do cartão.")
        .build();
    let Triage::Decided(decision) = run(&bill, &[&security, &Protected]) else {
        panic!("layer 1 decides");
    };
    assert_eq!(decision.category, Category::Perigosos);
    assert_eq!(decision.layer, Layer::Security);
}

#[test]
fn the_reasons_are_the_apps_own_words() {
    for subject in [Subject::Code, Subject::Money, Subject::Account] {
        let reason = subject.verdict().reason;
        assert!(!reason.is_empty());
        assert!(!reason.to_lowercase().contains("golpe"));
    }
}

#[test]
fn the_expression_that_protected_is_known() {
    assert_eq!(
        matching(&facts("Sua fatura fechou", "")),
        Some((Subject::Money, "sua fatura"))
    );
    assert_eq!(
        matching(&facts("Novidades", "Seu código de acesso é 1234")),
        Some((Subject::Code, "codigo de acesso"))
    );
    assert_eq!(matching(&facts("Ofertas", "")), None);
}
