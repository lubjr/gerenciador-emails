use super::*;
use crate::facts::Status;
use crate::triage::security::{IMITATED_SENDER, Security};
use crate::triage::{AiAnswer, Cutoffs, Triage, decide_with_ai, run};

/// A protected layer stand-in: bills are protected.
struct Bills;

impl Protects for Bills {
    fn protects(&self, facts: &EmailFacts) -> bool {
        facts.subject.expose().to_lowercase().contains("boleto")
    }
}

fn lists() -> SenderLists {
    let mut lists = SenderLists::new();
    assert!(lists.add("Faturas@BancoAurora.example", List::AlwaysImportant));
    assert!(lists.add("lojaexemplo.example", List::AlwaysRemove));
    assert!(lists.add("nfe@lojaexemplo.example", List::AlwaysImportant));
    assert!(lists.add("CodeHub.example", List::AlwaysImportant));
    lists
}

fn email(address: &str, subject: &str) -> EmailFacts {
    EmailFacts::builder()
        .sender("", address)
        .subject(subject)
        .spf(Status::Pass, "x")
        .dkim(Status::Pass, "x")
        .dmarc(Status::Pass, "x")
        .build()
}

fn finding(facts: &EmailFacts, signals: &[Signal]) -> Finding {
    let lists = lists();
    Lists::new(&lists, &Bills).check(facts, signals)
}

fn decides(finding: &Finding) -> Option<Category> {
    match finding {
        Finding::Decides(verdict) => Some(verdict.category),
        _ => None,
    }
}

#[test]
fn rf08_always_important_decides_importante() {
    let found = finding(&email("faturas@bancoaurora.example", "Sua fatura"), &[]);
    assert_eq!(decides(&found), Some(Category::Importante));
}

#[test]
fn rf08_a_domain_on_a_list_takes_every_address_of_it() {
    for address in [
        "ofertas@lojaexemplo.example",
        "OUTRO@LojaExemplo.example",
        "news@mail.lojaexemplo.example",
    ] {
        let found = finding(&email(address, "Ofertas da semana"), &[]);
        assert_eq!(
            decides(&found),
            Some(Category::PromocoesEAvisos),
            "{address}"
        );
    }
    let found = finding(&email("a@outralojaexemplo.example", "Ofertas"), &[]);
    assert_eq!(found, Finding::Nothing, "a longer name is another domain");
}

#[test]
fn rf08_an_address_on_one_list_wins_over_its_domain_on_the_other() {
    let found = finding(&email("nfe@lojaexemplo.example", "Sua nota fiscal"), &[]);
    assert_eq!(decides(&found), Some(Category::Importante));
    let mut lists = SenderLists::new();
    lists.add("codehub.example", List::AlwaysImportant);
    lists.add("noreply@codehub.example", List::AlwaysRemove);
    assert_eq!(
        lists.list_of("noreply@codehub.example"),
        Some(List::AlwaysRemove)
    );
    assert_eq!(
        lists.list_of("notifications@codehub.example"),
        Some(List::AlwaysImportant)
    );
}

#[test]
fn rf08_a_sender_on_no_list_is_left_to_the_next_layers() {
    let found = finding(&email("alguem@outro.example", "Oi"), &[]);
    assert_eq!(found, Finding::Nothing);
}

#[test]
fn rn10_a_bill_from_an_always_remove_sender_is_not_taken_out() {
    let found = finding(
        &email("cobranca@lojaexemplo.example", "Seu boleto chegou"),
        &[],
    );
    assert_eq!(found, Finding::Signals(vec![LISTED_REMOVE]));
}

#[test]
fn rn03_a_scam_sign_keeps_always_important_from_deciding() {
    let found = finding(
        &email("faturas@bancoaurora.example", "Seu boleto"),
        &[IMITATED_SENDER],
    );
    assert_eq!(found, Finding::Signals(vec![LISTED_IMPORTANT]));
    assert!(LISTED_IMPORTANT.is_importance());
}

#[test]
fn rn03_a_fake_bill_from_an_always_important_sender_goes_to_the_ai_and_perigosos_wins() {
    let lists = lists();
    let mut known = KnownSenders::new();
    lists.add_known(&mut known);
    let security = Security::new(&known);
    let layer = Lists::new(&lists, &Bills);
    // The bank's own address, forged: SPF and DMARC fail.
    let fake = EmailFacts::builder()
        .sender("Banco Aurora", "faturas@bancoaurora.example")
        .subject("Seu boleto vence hoje")
        .spf(Status::Fail, "bancoaurora.example")
        .dmarc(Status::Fail, "bancoaurora.example")
        .build();
    let Triage::NeedsAi(signals) = run(&fake, &[&layer, &security]) else {
        panic!("neither layer decides a forged listed sender");
    };
    assert_eq!(signals, [IMITATED_SENDER, LISTED_IMPORTANT]);
    let answer = AiAnswer::Usable {
        category: Category::Perigosos,
        confidence: 0.3,
        reason: "motivo da IA".into(),
        kind: EmailKind::Golpe,
    };
    let decision = decide_with_ai(answer, &signals, Cutoffs::default());
    assert_eq!(decision.category, Category::Perigosos);
}

#[test]
fn a_scam_sign_keeps_always_remove_from_deciding() {
    let found = finding(
        &email("ofertas@lojaexemplo.example", "Ofertas"),
        &[IMITATED_SENDER],
    );
    assert_eq!(found, Finding::Signals(vec![LISTED_REMOVE]));
}

#[test]
fn values_are_kept_in_lower_case_and_punycode() {
    assert_eq!(
        normalize(" Faturas@BancoAurora.Example "),
        Some("faturas@bancoaurora.example".into())
    );
    assert_eq!(normalize("Pão.example"), Some("xn--po-sia.example".into()));
    for bad in ["", "@banco.example", "semponto", "a@", "a b.example"] {
        assert_eq!(normalize(bad), None, "{bad}");
    }
    let mut lists = SenderLists::new();
    assert!(!lists.add("não é nada", List::AlwaysImportant));
    assert_eq!(
        List::from_code(List::AlwaysRemove.code()),
        Some(List::AlwaysRemove)
    );
    assert_eq!(List::from_code("outra"), None);
}

#[test]
fn the_lists_feed_the_known_senders() {
    let mut known = KnownSenders::new();
    lists().add_known(&mut known);
    let security = Security::new(&known);
    let lookalike = email("a@codehubb.example", "Oi");
    assert!(
        !security.signals(&lookalike).is_empty(),
        "a domain of the list is known"
    );
}

#[test]
fn rf08_a_public_email_domain_goes_on_a_list_only_as_an_address() {
    let mut lists = SenderLists::new();
    for public in [
        "gmail.com",
        "Outlook.com",
        "uol.com.br",
        "bol.com.br",
        "mail.yahoo.com",
    ] {
        assert!(!lists.add(public, List::AlwaysImportant), "{public}");
        assert_eq!(
            checked(public),
            Err(ListValueError::PublicDomain),
            "{public}"
        );
    }
    assert!(lists.add("amiga@gmail.com", List::AlwaysImportant));
    assert_eq!(
        lists.list_of("amiga@gmail.com"),
        Some(List::AlwaysImportant)
    );
    assert_eq!(lists.list_of("outra.pessoa@gmail.com"), None);
    assert_eq!(checked("nao e nada"), Err(ListValueError::Invalid));
    assert!(!is_public_domain("gmailcom.example"));
    assert!(!is_public_domain("bancoaurora.example"));
}
