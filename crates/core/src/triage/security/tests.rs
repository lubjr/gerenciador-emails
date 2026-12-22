use super::*;
use crate::facts::Builder;

fn known() -> KnownSenders {
    let mut known = KnownSenders::new();
    known.add("Banco Aurora", "faturas@bancoaurora.example");
    known.add("PagaFácil", "avisos@pagafacil.example");
    known.add("Marina Lopes", "marina@financeira.example");
    known.add_domain("codehub.example");
    known
}

fn passing(builder: Builder, domain: &str) -> Builder {
    builder
        .spf(Status::Pass, domain)
        .dkim(Status::Pass, domain)
        .dmarc(Status::Pass, domain)
}

fn signals(facts: &EmailFacts) -> Vec<Signal> {
    Security::new(&known()).signals(facts)
}

fn finding(facts: &EmailFacts) -> Finding {
    Security::new(&known()).check(facts, &[])
}

fn is_danger(finding: &Finding) -> bool {
    matches!(
        finding,
        Finding::Decides(Verdict {
            category: Category::Perigosos,
            kind: EmailKind::Golpe,
            ..
        })
    )
}

#[test]
fn a_known_domain_that_passes_every_check_gives_no_signal() {
    let facts = passing(
        EmailFacts::builder()
            .sender("Banco Aurora", "faturas@bancoaurora.example")
            .subject("Sua fatura chegou")
            .text("Pague pelo aplicativo ou informe o código de barras.")
            .link(
                "www.bancoaurora.example",
                "https://app.bancoaurora.example/fatura",
            ),
        "bancoaurora.example",
    )
    .build();
    assert_eq!(signals(&facts), []);
    assert_eq!(finding(&facts), Finding::Nothing);
}

#[test]
fn a_failed_check_alone_is_one_signal_that_goes_on() {
    let facts = EmailFacts::builder()
        .sender("Loja Nova", "ofertas@lojanova.example")
        .spf(Status::Fail, "lojanova.example")
        .build();
    assert_eq!(finding(&facts), Finding::Signals(vec![FAILED_CHECK]));
}

#[test]
fn a_name_like_a_known_sender_from_another_domain_is_imitation() {
    for name in [
        "PagaFácil",
        "pagafacil",
        "PagaFácil Suporte",
        "PagaFacll",
        "Pаgafácil",
    ] {
        let facts = passing(
            EmailFacts::builder().sender(name, "suporte@correio-gratis.example"),
            "correio-gratis.example",
        )
        .build();
        assert_eq!(signals(&facts), [IMITATED_SENDER], "{name}");
    }
    let own = EmailFacts::builder()
        .sender("PagaFácil", "seguranca@pagafacil.example")
        .build();
    assert_eq!(signals(&own), []);
}

#[test]
fn a_known_domain_that_fails_its_checks_counts_once_as_imitation() {
    let facts = EmailFacts::builder()
        .sender("Banco Aurora", "cobranca@bancoaurora.example")
        .spf(Status::Fail, "bancoaurora.example")
        .dmarc(Status::Fail, "bancoaurora.example")
        .build();
    assert_eq!(signals(&facts), [IMITATED_SENDER]);
    assert_eq!(finding(&facts), Finding::Signals(vec![IMITATED_SENDER]));
}

#[test]
fn a_forwarded_email_of_a_known_sender_has_no_signal() {
    let facts = EmailFacts::builder()
        .sender("Banco Aurora", "faturas@bancoaurora.example")
        .spf(Status::Fail, "encaminhador.example")
        .dkim(Status::Pass, "bancoaurora.example")
        .dmarc(Status::Pass, "bancoaurora.example")
        .build();
    assert_eq!(signals(&facts), []);
}

#[test]
fn only_dmarc_or_spf_without_dkim_is_a_failed_check() {
    let unknown = |spf, dkim, dmarc| {
        EmailFacts::builder()
            .sender("Loja Nova", "ofertas@lojanova.example")
            .spf(spf, "lojanova.example")
            .dkim(dkim, "lojanova.example")
            .dmarc(dmarc, "lojanova.example")
            .build()
    };
    for (spf, dkim, dmarc, failed) in [
        (Status::Fail, Status::Pass, Status::Pass, false),
        (Status::Pass, Status::Fail, Status::Pass, false),
        (Status::Fail, Status::Absent, Status::Absent, true),
        (Status::Fail, Status::Fail, Status::Absent, true),
        (Status::Pass, Status::Pass, Status::Fail, true),
    ] {
        let found = signals(&unknown(spf, dkim, dmarc));
        assert_eq!(
            found.contains(&FAILED_CHECK),
            failed,
            "{spf:?} {dkim:?} {dmarc:?}"
        );
    }
}

#[test]
fn a_known_newsletter_with_click_trackers_and_a_soft_fail_is_not_dangerous() {
    let facts = EmailFacts::builder()
        .sender("Banco Aurora", "novidades@bancoaurora.example")
        .subject("Novidades do mês")
        .link(
            "www.bancoaurora.example",
            "https://click.rastreador.example/a1",
        )
        .link(
            "bancoaurora.example/app",
            "https://click.rastreador.example/a2",
        )
        .spf(Status::Fail, "bancoaurora.example")
        .dkim(Status::Pass, "bancoaurora.example")
        .dmarc(Status::Pass, "bancoaurora.example")
        .list_unsubscribe("<mailto:sair@bancoaurora.example>")
        .build();
    assert_eq!(signals(&facts), []);
    assert_eq!(finding(&facts), Finding::Nothing);
}

#[test]
fn rn03_an_imitated_always_important_sender_is_dangerous() {
    // "Marina Lopes" stands for a sender of the "sempre importante" list.
    let facts = passing(
        EmailFacts::builder()
            .sender("Marina Lopes", "marina.lopes@correio-gratis.example")
            .text("Preciso que você me envie o número do cartão da empresa hoje."),
        "correio-gratis.example",
    )
    .build();
    assert_eq!(signals(&facts), [IMITATED_SENDER, DATA_REQUEST]);
    assert!(is_danger(&finding(&facts)));
}

#[test]
fn a_domain_with_a_digit_for_a_letter_looks_like_a_known_one() {
    let facts = passing(
        EmailFacts::builder().sender("", "avisos@pagafaci1.example"),
        "pagafaci1.example",
    )
    .build();
    assert_eq!(signals(&facts), [LOOKALIKE_DOMAIN]);
}

#[test]
fn a_punycode_domain_with_a_cyrillic_letter_looks_like_a_known_bank() {
    // xn--bncoaurora-zqi is "bаncoaurora" with a Cyrillic "а".
    let facts = passing(
        EmailFacts::builder().sender("", "atendimento@xn--bncoaurora-zqi.example"),
        "xn--bncoaurora-zqi.example",
    )
    .build();
    assert_eq!(signals(&facts), [LOOKALIKE_DOMAIN]);
    let accented = EmailFacts::builder()
        .sender("", "atendimento@bancoáurora.example")
        .build();
    assert_eq!(signals(&accented), [LOOKALIKE_DOMAIN]);
}

#[test]
fn a_known_brand_as_a_subdomain_or_one_letter_away_looks_like_it() {
    for address in [
        "a@bancoaurora.example.cobranca-segura.example",
        "a@bancoaurorra.example",
        "a@banco-aurora.example",
    ] {
        let facts = EmailFacts::builder().sender("", address).build();
        assert_eq!(signals(&facts), [LOOKALIKE_DOMAIN], "{address}");
    }
    for address in [
        "a@lojaexemplo.example",
        "a@aurora.example",
        "a@codehub.example",
    ] {
        let facts = EmailFacts::builder().sender("", address).build();
        assert_eq!(signals(&facts), [], "{address}");
    }
}

#[test]
fn a_link_that_shows_a_known_domain_and_leads_to_another_is_a_signal() {
    let facts = EmailFacts::builder()
        .sender("Correio Rápido", "entregas@correiorapido.example")
        .link(
            "https://www.bancoaurora.example/rastreio",
            "https://liberar-pacote.example/pagar",
        )
        .build();
    assert_eq!(signals(&facts), [MISLEADING_LINK]);
}

#[test]
fn a_link_to_another_domain_counts_only_with_a_known_domain_or_a_request() {
    let newsletter = EmailFacts::builder()
        .sender("Loja Nova", "ofertas@lojanova.example")
        .link("www.lojanova.example", "https://click.rastreador.example/x")
        .build();
    assert_eq!(signals(&newsletter), []);
    let asking = EmailFacts::builder()
        .sender("Correio Rápido", "entregas@correiorapido.example")
        .text("Pague a taxa com o seu cartão de crédito.")
        .link(
            "https://www.correiorapido.example/rastreio",
            "https://liberar-pacote.example/pagar",
        )
        .build();
    assert_eq!(signals(&asking), [MISLEADING_LINK, DATA_REQUEST]);
    assert!(is_danger(&finding(&asking)));
}

#[test]
fn a_request_for_data_counts_only_next_to_another_signal() {
    let alone = EmailFacts::builder()
        .sender("Loja Nova", "suporte@lojanova.example")
        .text("Se não foi você, troque sua senha.")
        .build();
    assert_eq!(signals(&alone), []);
    let with_failed_check = EmailFacts::builder()
        .sender("Suporte", "suporte@caixapostal-ajuda.example")
        .subject("Caixa cheia")
        .text("Responda com o seu endereço e a SUA SENHA ATUAL.")
        .spf(Status::Fail, "caixapostal-ajuda.example")
        .build();
    assert_eq!(signals(&with_failed_check), [FAILED_CHECK, DATA_REQUEST]);
    assert!(is_danger(&finding(&with_failed_check)));
}

#[test]
fn rn06_no_reason_promises_certainty() {
    let cases = [
        EmailFacts::builder()
            .sender("Banco Aurora", "x@outro.example")
            .spf(Status::Fail, "outro.example")
            .build(),
        EmailFacts::builder()
            .sender("", "a@pagafaci1.example")
            .spf(Status::Fail, "pagafaci1.example")
            .build(),
        EmailFacts::builder()
            .sender("", "a@outro.example")
            .link("www.bancoaurora.example", "https://golpe.example")
            .spf(Status::Fail, "outro.example")
            .build(),
        EmailFacts::builder()
            .sender("", "a@outro.example")
            .text("informe a senha")
            .dmarc(Status::Fail, "outro.example")
            .build(),
    ];
    let mut reasons = Vec::new();
    for facts in &cases {
        let Finding::Decides(verdict) = finding(facts) else {
            panic!("two signals decide");
        };
        reasons.push(verdict.reason);
    }
    reasons.sort_unstable();
    reasons.dedup();
    assert_eq!(reasons.len(), 4, "each case has its own reason");
    for reason in reasons {
        let lower = reason.to_lowercase();
        assert!(lower.starts_with("possível golpe"), "{reason}");
        assert!(
            !lower.contains("certeza") && !reason.contains("100%"),
            "{reason}"
        );
    }
}

#[test]
fn the_layer_runs_first_and_its_decision_ends_the_triage() {
    let known = known();
    let layer = Security::new(&known);
    let facts = EmailFacts::builder()
        .sender("Banco Aurora", "x@outro.example")
        .spf(Status::Fail, "outro.example")
        .build();
    let super::super::Triage::Decided(decision) = super::super::run(&facts, &[&layer]) else {
        panic!("the security layer decides");
    };
    assert_eq!(decision.layer, Layer::Security);
    assert_eq!(decision.category, Category::Perigosos);
    assert_eq!(decision.confidence, None);
}

#[test]
fn skeletons_read_look_alike_letters_as_latin() {
    use super::lookalike::{close, skeleton};
    assert_eq!(skeleton("PagaFácil"), skeleton("pagafaci1"));
    assert_eq!(skeleton("bаncoaurora"), "bancoaurora");
    assert_eq!(skeleton("rnicrosoft-exemplo"), skeleton("microsoftexemplo"));
    assert!(close("bancoaurora", "bancoaurorra"));
    assert!(!close("codehub", "codeforge"));
    assert!(!close("loja", "lola"), "short names must match exactly");
}
