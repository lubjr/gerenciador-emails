use super::*;
use crate::facts::Status;
use crate::triage::{Triage, run};

fn email(address: &str, subject: &str) -> crate::facts::Builder {
    EmailFacts::builder()
        .sender("Remetente", address)
        .subject(subject)
        .spf(Status::Pass, "remetente.example")
        .dkim(Status::Pass, "remetente.example")
        .dmarc(Status::Pass, "remetente.example")
}

fn signals(facts: &EmailFacts) -> Vec<Signal> {
    Headers::new().signals(facts)
}

/// One subject for every marketing expression of `patterns.txt`.
const MARKETING_SUBJECTS: &[&str] = &[
    "Desconto de verão",
    "Descontos da semana",
    "Oferta relâmpago",
    "Ofertas para você",
    "Seu cupom chegou",
    "Cupons novos",
    "Promoção de aniversário",
    "Promoções da loja",
    "Liquidação total",
    "Black Friday começou",
    "Newsletter de dezembro",
    "Winter sale",
    "30 off",
    "Até 50% em tudo",
];

/// One address for every bit of `patterns.txt` that marks a sender that
/// takes no replies.
const NO_REPLY_ADDRESSES: &[&str] = &[
    "noreply@loja.example",
    "no-reply-faturas@loja.example",
    "no_reply@loja.example",
    "DoNotReply@loja.example",
    "do-not-reply@loja.example",
    "NaoResponda@loja.example",
    "nao-responda@loja.example",
    "nao_responda@loja.example",
];

#[test]
fn rn09_an_unsubscribe_link_is_a_signal() {
    let with = email("avisos@loja.example", "Aviso")
        .list_unsubscribe("<mailto:sair@loja.example>")
        .build();
    assert_eq!(signals(&with), [UNSUBSCRIBE]);
    let empty = email("avisos@loja.example", "Aviso")
        .list_unsubscribe("  ")
        .build();
    assert_eq!(signals(&empty), []);
}

#[test]
fn rn09_precedence_bulk_or_list_is_a_signal() {
    for value in ["bulk", "LIST", " Bulk "] {
        let facts = email("avisos@loja.example", "Aviso")
            .precedence(value)
            .build();
        assert_eq!(signals(&facts), [BULK], "{value}");
    }
    for value in ["junk", "first-class", "bulky"] {
        let facts = email("avisos@loja.example", "Aviso")
            .precedence(value)
            .build();
        assert_eq!(signals(&facts), [], "{value}");
    }
}

#[test]
fn rn09_no_precedence_says_nothing() {
    let old = email("avisos@loja.example", "Aviso").build();
    assert_eq!(*old.precedence.expose(), None);
    assert_eq!(signals(&old), []);
    let empty = email("avisos@loja.example", "Aviso").precedence("").build();
    assert_eq!(signals(&empty), []);
}

#[test]
fn rn09_a_sender_that_takes_no_replies_is_a_signal() {
    let patterns = patterns();
    for bit in &patterns.no_reply {
        assert!(
            NO_REPLY_ADDRESSES
                .iter()
                .any(|address| words(address).contains(bit.as_str())),
            "{bit} has no example"
        );
    }
    for address in NO_REPLY_ADDRESSES {
        let facts = email(address, "Aviso").build();
        assert_eq!(signals(&facts), [NO_REPLY], "{address}");
    }
    for address in ["avisos@loja.example", "ana@noreply.example", "sem-arroba"] {
        let facts = email(address, "Aviso").build();
        assert_eq!(signals(&facts), [], "{address}");
    }
}

#[test]
fn rn09_marketing_words_in_the_subject_are_a_signal() {
    let patterns = patterns();
    for phrase in &patterns.marketing {
        assert!(
            MARKETING_SUBJECTS
                .iter()
                .any(|subject| has_phrase(&words(subject), phrase)),
            "{phrase} has no example"
        );
    }
    for subject in MARKETING_SUBJECTS {
        let facts = email("avisos@loja.example", subject).build();
        assert_eq!(signals(&facts), [MARKETING], "{subject}");
    }
    for subject in [
        "Relatório de sales",
        "Modo offline disponível",
        "Sua fatura fechou",
        "Ofertamos o melhor",
    ] {
        let facts = email("avisos@loja.example", subject).build();
        assert_eq!(signals(&facts), [], "{subject}");
    }
}

#[test]
fn rn09_marketing_words_in_the_text_alone_are_no_signal() {
    let facts = email("avisos@loja.example", "Seu pedido saiu")
        .text("Aproveite o desconto de 10% na próxima compra.")
        .build();
    assert_eq!(signals(&facts), []);
}

#[test]
fn every_signal_comes_in_order() {
    let facts = email("noreply@loja.example", "Ofertas da semana")
        .list_unsubscribe("<mailto:sair@loja.example>")
        .precedence("bulk")
        .build();
    assert_eq!(signals(&facts), [UNSUBSCRIBE, BULK, NO_REPLY, MARKETING]);
    for signal in [UNSUBSCRIBE, BULK, NO_REPLY, MARKETING] {
        assert_eq!(signal.layer(), Layer::Headers);
        assert_eq!(signal.mark(), Mark::Plain);
        assert!(!signal.is_importance() && !signal.is_technical_scam());
    }
}

#[test]
fn rn09_the_layer_never_decides() {
    let layer = Headers::new();
    let all = email("noreply@loja.example", "Black Friday: 70% off")
        .list_unsubscribe("<mailto:sair@loja.example>")
        .precedence("bulk")
        .build();
    assert!(matches!(layer.check(&all, &[]), Finding::Signals(_)));
    let none = email("ana@loja.example", "Oi").build();
    assert_eq!(layer.check(&none, &[]), Finding::Nothing);
}

#[test]
fn rn09_a_useful_and_a_useless_email_of_one_sender_reach_the_ai_alike() {
    let useful = email(
        "notifications@codehub.example",
        "Falha no workflow do repositório meu-projeto",
    )
    .list_unsubscribe("<mailto:sair@codehub.example>")
    .build();
    let useless = email(
        "notifications@codehub.example",
        "Novo no blog: o que mudou no editor",
    )
    .list_unsubscribe("<mailto:sair@codehub.example>")
    .build();
    let layer = Headers::new();
    let triage = |facts: &EmailFacts| run(facts, &[&layer]);
    assert_eq!(triage(&useful), Triage::NeedsAi(vec![UNSUBSCRIBE]));
    assert_eq!(triage(&useless), triage(&useful));
}

#[test]
fn the_signals_are_the_apps_own_words() {
    let facts = email("noreply@loja.example", "Cupom secreto XPTO-99")
        .list_unsubscribe("<https://sair.loja.example/token-secreto>")
        .precedence("bulk")
        .build();
    for signal in signals(&facts) {
        let text = signal.text().to_lowercase();
        for bit in ["xpto", "secreto", "sair.loja", "token"] {
            assert!(!text.contains(bit), "{text}");
        }
    }
}

#[test]
fn the_marketing_words_found_are_listed() {
    let facts = email("avisos@loja.example", "Black Friday: 50% off em ofertas").build();
    assert_eq!(
        marketing_words(&facts),
        ["ofertas", "black friday", "off", "%"]
    );
    let none = email("avisos@loja.example", "Sua fatura fechou").build();
    assert!(marketing_words(&none).is_empty());
}
