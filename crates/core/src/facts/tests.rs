use super::*;

fn header(text: &str) -> Vec<String> {
    vec![text.to_owned()]
}

const MICROSOFT_FAIL: &str = "spf=fail (sender IP is 198.51.100.23) smtp.mailfrom=bancoaurora.example; dkim=none (message not signed) header.d=none;dmarc=fail action=quarantine header.from=bancoaurora.example;compauth=fail reason=001";
const FORGED_PASS: &str = "spf=pass (sender IP is 203.0.113.10) smtp.mailfrom=bancoaurora.example; dkim=pass (signature was verified) header.d=bancoaurora.example;dmarc=pass action=none header.from=bancoaurora.example;compauth=pass reason=100";

fn html(body: &str) -> EmailFacts {
    EmailFacts::read(MailParts {
        sender_name: "Loja Inventada",
        sender_address: "ofertas@loja.example",
        subject: "Assunto inventado",
        body,
        body_is_html: true,
        list_unsubscribe: None,
        precedence: None,
        authentication_results: &[],
    })
}

#[test]
fn text_hidden_in_comments_scripts_and_styles_is_left_out() {
    let facts = html(
        "<html><head><title>Título escondido</title><style>.x { color: red }</style></head>\
         <body><p>Olá,</p><!-- texto escondido no comentário -->\
         <script>var escondido = 1;</script><p>pague   a fatura &amp; o boleto.</p></body></html>",
    );
    assert_eq!(facts.text.expose(), "Olá,\npague a fatura & o boleto.");
}

#[test]
fn a_link_that_shows_one_domain_and_leads_to_another_misleads() {
    let facts = html(
        "<p>Acesse <a href=\"https://aurora-verificacao.example/login\">\
         https://www.bancoaurora.example/atualizar</a></p>\
         <p><a href=\"https://www.bancoaurora.example/app\">bancoaurora.example</a></p>\
         <p><a href=\"https://aurora-verificacao.example/x\">Clique aqui</a></p>",
    );
    let links = facts.links.expose();
    assert_eq!(links.len(), 3);
    assert_eq!(links[0].text, "https://www.bancoaurora.example/atualizar");
    assert_eq!(
        links[0].shown_domain.as_deref(),
        Some("www.bancoaurora.example")
    );
    assert_eq!(
        links[0].target_domain.as_deref(),
        Some("aurora-verificacao.example")
    );
    assert!(links[0].misleads());
    assert!(!links[1].misleads(), "same registrable domain");
    assert_eq!(links[2].shown_domain, None);
    assert!(!links[2].misleads(), "no domain shown");
}

#[test]
fn link_destinations_give_their_host() {
    for (target, host) in [
        (
            "https://user@Pagar.Example:8443/x?y#z",
            Some("pagar.example"),
        ),
        ("HTTP://sub.loja.example", Some("sub.loja.example")),
        ("//cdn.loja.example/a.png", Some("cdn.loja.example")),
        (
            "mailto:Sair@Loja.Example?subject=sair",
            Some("loja.example"),
        ),
        ("/relativo", None),
        ("javascript:void(0)", None),
    ] {
        assert_eq!(
            Link::new("x", target).target_domain.as_deref(),
            host,
            "{target}"
        );
    }
}

#[test]
fn a_forged_header_below_the_real_one_is_ignored() {
    let headers = vec![MICROSOFT_FAIL.to_owned(), FORGED_PASS.to_owned()];
    let auth = Authentication::read(&headers);
    assert_eq!(auth.spf.status, Status::Fail);
    assert_eq!(
        auth.spf.domain.expose().as_deref(),
        Some("bancoaurora.example")
    );
    assert_eq!(auth.dkim.status, Status::Absent);
    assert_eq!(*auth.dkim.domain.expose(), None);
    assert_eq!(auth.dmarc.status, Status::Fail);
    assert_eq!(
        auth.dmarc.domain.expose().as_deref(),
        Some("bancoaurora.example")
    );
}

#[test]
fn a_header_without_compauth_on_top_is_not_trusted() {
    let sender_made =
        "spf=pass smtp.mailfrom=bancoaurora.example; dkim=pass header.d=bancoaurora.example";
    let headers = vec![sender_made.to_owned(), FORGED_PASS.to_owned()];
    assert_eq!(Authentication::read(&headers), Authentication::absent());
    assert_eq!(Authentication::read(&[]), Authentication::absent());
}

#[test]
fn every_result_becomes_pass_fail_or_absent() {
    for (header_text, spf, dkim, dmarc) in [
        (FORGED_PASS, Status::Pass, Status::Pass, Status::Pass),
        (
            "spf=softfail (sender IP is 198.51.100.1) smtp.mailfrom=a.example; dkim=fail (body hash did not verify) header.d=a.example;dmarc=bestguesspass action=none header.from=a.example;compauth=softpass reason=201",
            Status::Fail,
            Status::Fail,
            Status::Absent,
        ),
        (
            "spf=none (sender IP is 198.51.100.1) smtp.mailfrom=a.example; dkim=none (message not signed) header.d=none;dmarc=none action=none header.from=a.example;compauth=none reason=905",
            Status::Absent,
            Status::Absent,
            Status::Absent,
        ),
        (
            "SPF=TempError (sender IP is 198.51.100.1) smtp.mailfrom=a.example;compauth=fail reason=001",
            Status::Absent,
            Status::Absent,
            Status::Absent,
        ),
    ] {
        let auth = Authentication::read(&header(header_text));
        assert_eq!(
            (auth.spf.status, auth.dkim.status, auth.dmarc.status),
            (spf, dkim, dmarc),
            "{header_text}"
        );
    }
}

#[test]
fn the_sender_domain_is_lower_case_punycode_and_registrable() {
    for (address, domain, registrable) in [
        (
            "Contato@Pão.Example",
            "xn--po-sia.example",
            "xn--po-sia.example",
        ),
        ("avisos@mail.Loja.com.br", "mail.loja.com.br", "loja.com.br"),
        (
            "a@x.y.bancoaurora.example",
            "x.y.bancoaurora.example",
            "bancoaurora.example",
        ),
        ("billing@cloud.co.uk", "cloud.co.uk", "cloud.co.uk"),
        ("sem-arroba", "", ""),
    ] {
        let facts = EmailFacts::builder().sender("", address).build();
        assert_eq!(facts.domain.expose(), domain, "{address}");
        assert_eq!(facts.registrable_domain.expose(), registrable, "{address}");
    }
}

#[test]
fn a_sender_without_a_name_and_a_text_only_email() {
    let results = header(FORGED_PASS);
    let facts = EmailFacts::read(MailParts {
        sender_name: "  ",
        sender_address: "noreply@codehub.example",
        subject: "Run failed",
        body: "Run failed for main.\r\n\r\nSee https://www.codehub.example/run/1, or\nreply.",
        body_is_html: false,
        list_unsubscribe: Some("<mailto:sair@codehub.example>"),
        precedence: Some("bulk"),
        authentication_results: &results,
    });
    assert_eq!(facts.sender_name.expose(), "");
    assert_eq!(facts.domain.expose(), "codehub.example");
    assert_eq!(
        facts.text.expose(),
        "Run failed for main.\nSee https://www.codehub.example/run/1, or\nreply."
    );
    let links = facts.links.expose();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].target, "https://www.codehub.example/run/1");
    assert!(!links[0].misleads());
    assert_eq!(facts.precedence.expose().as_deref(), Some("bulk"));
    assert_eq!(facts.authentication.spf.status, Status::Pass);
}

#[test]
fn the_builder_gives_facts_for_the_layer_tests() {
    let facts = EmailFacts::builder()
        .sender("PagaFácil", "avisos@pagafaci1.example")
        .subject("Cartão recusado")
        .text("Atualize o cartão")
        .link("pagafacil.example", "https://pagafaci1.example/cartao")
        .spf(Status::Pass, "PagaFaci1.example")
        .dkim(Status::Fail, "pagafaci1.example")
        .list_unsubscribe("<mailto:x@pagafaci1.example>")
        .precedence("bulk")
        .build();
    assert_eq!(facts.registrable_domain.expose(), "pagafaci1.example");
    assert!(facts.links.expose()[0].misleads());
    assert_eq!(
        facts.authentication.spf.domain.expose().as_deref(),
        Some("pagafaci1.example")
    );
    assert_eq!(facts.authentication.dkim.status, Status::Fail);
    assert_eq!(facts.authentication.dmarc, Check::absent());
}

#[test]
fn debug_never_shows_the_email() {
    let results = header(FORGED_PASS);
    let facts = EmailFacts::read(MailParts {
        sender_name: "nome-inventado",
        sender_address: "endereco@dominio-inventado.example",
        subject: "assunto-inventado",
        body: "<p>texto-inventado <a href=\"https://destino-inventado.example\">link-inventado</a></p>",
        body_is_html: true,
        list_unsubscribe: Some("<mailto:descadastro-inventado@x.example>"),
        precedence: Some("bulk"),
        authentication_results: &results,
    });
    let shown = format!("{facts:?} {:?}", facts.links.expose());
    for text in [
        "nome-inventado",
        "dominio-inventado",
        "assunto-inventado",
        "texto-inventado",
        "destino-inventado",
        "link-inventado",
        "descadastro-inventado",
        "bancoaurora",
        "bulk",
    ] {
        assert!(!shown.contains(text), "{text} in {shown}");
    }
}
