use super::*;
use crate::facts::Status;
use crate::triage::headers::Headers;
use crate::triage::lists::{LISTED_IMPORTANT, Lists, SenderLists};
use crate::triage::protected::Protected;
use crate::triage::security::{IMITATED_SENDER, KnownSenders, Security};
use crate::triage::{Triage, run};

fn email(address: &str, subject: &str) -> EmailFacts {
    EmailFacts::builder()
        .sender("Remetente", address)
        .subject(subject)
        .spf(Status::Pass, "x")
        .dkim(Status::Pass, "x")
        .dmarc(Status::Pass, "x")
        .build()
}

fn decided(triage: &Triage) -> Option<(Category, Layer)> {
    match triage {
        Triage::Decided(decision) => Some((decision.category, decision.layer)),
        Triage::NeedsAi(_) => None,
    }
}

#[test]
fn rn04_the_pattern_leaves_out_numbers_dates_accents_and_replies() {
    assert_eq!(
        subject_pattern("Sua fatura de dezembro: R$ 210,00"),
        "sua fatura de r"
    );
    assert_eq!(
        subject_pattern("Re: RES: Sua Fatura de Janeiro: R$ 198,40"),
        "sua fatura de r"
    );
    assert_eq!(
        subject_pattern("Relatório 12 de 05/01/2027 — VENCIDO"),
        "relatorio de vencido"
    );
    assert_eq!(
        subject_pattern("[meu-projeto] Run failed: CI - main"),
        "meu projeto run failed ci main"
    );
    assert_eq!(subject_pattern("Fwd: Ação concluída"), "acao concluida");
    assert_eq!(subject_pattern("Resumo: semana 51"), "resumo semana");
    assert_eq!(subject_pattern("12/12 - 13:45"), "");
}

#[test]
fn rn04_a_rule_takes_the_similar_email_of_the_same_sender() {
    let mut rules = LocalRules::new();
    assert!(rules.add(
        "Vagas@RedeProfissional.example",
        "Vagas de programador em 12 de dezembro",
        Category::PromocoesEAvisos
    ));
    let layer = Local::new(&rules);
    let similar = email(
        "vagas@redeprofissional.example",
        "Vagas de programador em 3 de janeiro",
    );
    assert_eq!(
        decided(&run(&similar, &[&layer])),
        Some((Category::PromocoesEAvisos, Layer::LocalRules))
    );
    let Triage::Decided(decision) = run(&similar, &[&layer]) else {
        panic!("the rule decides");
    };
    assert_eq!(decision.confidence, None);
    assert!(!decision.code);
    assert!(!decision.reason.contains("programador"));
}

#[test]
fn rn09_the_same_sender_with_another_pattern_is_not_caught() {
    let mut rules = LocalRules::new();
    assert!(rules.add(
        "notifications@codehub.example",
        "Novo no blog: o que mudou no editor",
        Category::PromocoesEAvisos
    ));
    let layer = Local::new(&rules);
    let failure = email(
        "notifications@codehub.example",
        "Falha no workflow do repositório meu-projeto",
    );
    assert_eq!(run(&failure, &[&layer]), Triage::NeedsAi(Vec::new()));
    let other_sender = email(
        "news@codehub.example",
        "Novo no blog: o que mudou no editor",
    );
    assert_eq!(run(&other_sender, &[&layer]), Triage::NeedsAi(Vec::new()));
}

#[test]
fn rn04_a_newer_rule_for_the_same_situation_replaces_the_older() {
    let mut rules = LocalRules::new();
    assert!(rules.add(
        "a@loja.example",
        "Ofertas da semana",
        Category::PromocoesEAvisos
    ));
    assert!(rules.add("a@loja.example", "Ofertas da Semana!", Category::Importante));
    assert_eq!(
        rules.category_of("A@loja.example", "ofertas da semana"),
        Some(Category::Importante)
    );
}

#[test]
fn a_rule_needs_an_address_and_a_pattern() {
    let mut rules = LocalRules::new();
    assert!(!rules.add("loja.example", "Ofertas", Category::PromocoesEAvisos));
    assert!(!rules.add("@loja.example", "Ofertas", Category::PromocoesEAvisos));
    assert!(!rules.add(
        "a@loja.example",
        "12/12 - 13:45",
        Category::PromocoesEAvisos
    ));
    assert_eq!(rules.category_of("a@loja.example", "Ofertas"), None);
}

#[test]
fn rn10_a_bill_stays_protected_even_with_a_useless_rule() {
    let mut rules = LocalRules::new();
    assert!(rules.add(
        "faturas@bancoaurora.example",
        "Sua fatura fechou",
        Category::PromocoesEAvisos
    ));
    let local = Local::new(&rules);
    let bill = email("faturas@bancoaurora.example", "Sua fatura fechou");
    assert_eq!(
        decided(&run(&bill, &[&local, &Protected])),
        Some((Category::Importante, Layer::Protected))
    );
}

#[test]
fn rn03_danger_of_layer_1_comes_before_a_rule() {
    let mut known = KnownSenders::new();
    known.add_domain("bancoaurora.example");
    let security = Security::new(&known);
    let mut rules = LocalRules::new();
    assert!(rules.add(
        "avisos@bancoaur0ra.example",
        "Atualize seus dados",
        Category::Importante
    ));
    let local = Local::new(&rules);
    let scam = EmailFacts::builder()
        .sender("Banco Aurora", "avisos@bancoaur0ra.example")
        .subject("Atualize seus dados")
        .build();
    assert_eq!(
        decided(&run(&scam, &[&security, &local])),
        Some((Category::Perigosos, Layer::Security))
    );
}

/// A fake bill from a sender on "sempre importante" that the person once
/// marked as useful: one technical sign of a scam.
fn fake_bill() -> EmailFacts {
    EmailFacts::builder()
        .sender("Banco Aurora", "avisos@bancoaurora.example")
        .subject("Aviso da sua conta")
        .spf(Status::Fail, "bancoaurora.example")
        .dmarc(Status::Fail, "bancoaurora.example")
        .build()
}

#[test]
fn arq62_with_a_technical_sign_a_rule_only_gives_a_signal() {
    let mut lists = SenderLists::new();
    assert!(lists.add(
        "avisos@bancoaurora.example",
        crate::triage::lists::List::AlwaysImportant
    ));
    let mut known = KnownSenders::new();
    lists.add_known(&mut known);
    let security = Security::new(&known);
    let layers = Lists::new(&lists, &Protected);
    let mut rules = LocalRules::new();
    assert!(rules.add(
        "avisos@bancoaurora.example",
        "Aviso da sua conta",
        Category::Importante
    ));
    let local = Local::new(&rules);
    assert_eq!(
        run(
            &fake_bill(),
            &[&security, &layers, &Protected, &Headers, &local]
        ),
        Triage::NeedsAi(vec![IMITATED_SENDER, LISTED_IMPORTANT, RULE_IMPORTANT])
    );
    let mut dangerous = LocalRules::new();
    assert!(dangerous.add(
        "avisos@bancoaurora.example",
        "Aviso da sua conta",
        Category::Perigosos
    ));
    let local = Local::new(&dangerous);
    assert_eq!(
        decided(&run(&fake_bill(), &[&security, &local])),
        Some((Category::Perigosos, Layer::LocalRules))
    );
}

#[test]
fn rn01_a_rule_does_not_take_an_important_email_to_promotions() {
    let mut rules = LocalRules::new();
    assert!(rules.add("a@loja.example", "Novidades", Category::PromocoesEAvisos));
    let local = Local::new(&rules);
    let found = local.check(&email("a@loja.example", "Novidades"), &[LISTED_IMPORTANT]);
    assert_eq!(found, Finding::Signals(vec![RULE_OTHER]));
    let plain = Signal::new(Layer::Headers, Mark::Plain, "tem link de descadastro");
    let found = local.check(&email("a@loja.example", "Novidades"), &[plain]);
    assert!(matches!(found, Finding::Decides(_)));
}

#[test]
fn every_category_can_be_a_rule() {
    for category in Category::ALL {
        let mut rules = LocalRules::new();
        assert!(rules.add("a@loja.example", "Assunto", category));
        let found = Local::new(&rules).check(&email("a@loja.example", "Assunto"), &[]);
        let Finding::Decides(verdict) = found else {
            panic!("{category:?} decides");
        };
        assert_eq!(verdict.category, category);
    }
}
