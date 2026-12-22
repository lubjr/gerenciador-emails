//! The evaluation base: the short cases in `fixtures/base.toml` and the
//! full emails in `fixtures/emails`, one file each.
//!
//! Every case says which category it should land in and which rule
//! justifies that. Senders, subjects and bodies are invented: the
//! repository is public, so no real sender, subject or text may appear in
//! the files, and every domain ends in `.example`, which never points to a
//! real site.

use serde::Deserialize;
pub use triador_core::category::Category;
use triador_core::facts::{EmailFacts, MailParts};

/// The short cases as they are kept in the repository.
const BASE: &str = include_str!("../fixtures/base.toml");

/// The full emails, by file name, listed by the build script.
const EMAILS: &[(&str, &str)] = include!(concat!(env!("OUT_DIR"), "/emails.rs"));

/// The domain every address and link of the base ends in.
pub const DOMAIN: &str = ".example";

/// Where a case came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Source {
    /// One of the client's examples, anonymized.
    Cliente,
    /// A short case we wrote ourselves.
    Nossos,
}

/// One example message and what the triage should do with it.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Case {
    /// Short unique name.
    pub id: String,
    /// Where the case came from.
    pub source: Source,
    /// Invented sender's name, or the address when the email has no name.
    pub sender: String,
    /// Invented sender's address, always in [`DOMAIN`].
    pub address: String,
    /// Invented subject.
    pub subject: String,
    /// Start of the text, when the case has one.
    #[serde(default)]
    pub preview: Option<String>,
    /// The client's group or kind, or the [`Group`] of a full email.
    pub group: String,
    /// Whether the client finds it useful.
    pub useful: bool,
    /// The category the app should give it.
    pub expected: Category,
    /// The rule that justifies the expected category.
    pub rule: String,
    /// Left out of the targets until the doubt is settled.
    #[serde(default)]
    pub doubtful: bool,
    /// A remark, when there is one.
    #[serde(default)]
    pub note: Option<String>,
    /// The headers and the body, for a full email.
    #[serde(skip)]
    pub email: Option<FullEmail>,
}

/// What a full email has beyond a short case.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FullEmail {
    /// The headers, in the order the server gives them: the newest first.
    pub headers: Vec<Header>,
    /// The body.
    pub body: Body,
}

/// One header of a full email.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Header {
    /// The header's name, such as `Authentication-Results`.
    pub name: String,
    /// Its value.
    pub value: String,
}

/// The body of a full email, as the server keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// An HTML body.
    Html(String),
    /// A plain text body.
    Text(String),
}

/// What a full email covers (M3-02).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Group {
    /// Scams: fake bill, misleading link, imitated name, look-alike domain,
    /// request for a password.
    Golpe,
    /// Bills and invoices in Portuguese and English.
    Cobranca,
    /// Promotions that only mention a way to pay, such as "10% no PIX".
    PromocaoPagamento,
    /// Access and verification codes in Portuguese and English.
    Codigo,
    /// Generic scam warnings sent as a campaign (RN10).
    AvisoGolpe,
    /// One useful and one useless email from the same sender (RN09).
    MesmoRemetente,
}

impl Group {
    /// Every group.
    pub const ALL: [Self; 6] = [
        Self::Golpe,
        Self::Cobranca,
        Self::PromocaoPagamento,
        Self::Codigo,
        Self::AvisoGolpe,
        Self::MesmoRemetente,
    ];

    /// The name used in the files.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Golpe => "golpe",
            Self::Cobranca => "cobranca",
            Self::PromocaoPagamento => "promocao-pagamento",
            Self::Codigo => "codigo",
            Self::AvisoGolpe => "aviso-golpe",
            Self::MesmoRemetente => "mesmo-remetente",
        }
    }
}

/// A full email as it is kept in its file.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EmailFile {
    id: String,
    group: Group,
    useful: bool,
    expected: Category,
    rule: String,
    #[serde(default)]
    note: Option<String>,
    subject: String,
    sender: SenderFile,
    #[serde(default)]
    header: Vec<Header>,
    body: BodyFile,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SenderFile {
    #[serde(default)]
    name: Option<String>,
    address: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BodyFile {
    #[serde(default)]
    html: Option<String>,
    #[serde(default)]
    text: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    case: Vec<Case>,
}

/// Why the base could not be loaded.
#[derive(Debug)]
pub struct BaseError(String);

impl std::fmt::Display for BaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the evaluation base is invalid: {}", self.0)
    }
}

impl std::error::Error for BaseError {}

/// Loads the base kept in the repository: the short cases, then the full
/// emails in the order of their file names.
pub fn load() -> Result<Vec<Case>, BaseError> {
    let mut cases = parse(BASE)?;
    for (name, text) in EMAILS {
        cases.push(parse_email(name, text)?);
    }
    check(&cases)?;
    Ok(cases)
}

/// Reads short cases from TOML text and checks that every case is complete.
pub fn parse(text: &str) -> Result<Vec<Case>, BaseError> {
    let file: File = toml::from_str(text).map_err(|e| BaseError(e.to_string()))?;
    check(&file.case)?;
    Ok(file.case)
}

/// Reads one full email from the TOML text of the file `name`, whose name
/// must be the email's ID.
pub fn parse_email(name: &str, text: &str) -> Result<Case, BaseError> {
    let file: EmailFile = toml::from_str(text).map_err(|e| BaseError(format!("{name}: {e}")))?;
    if name.strip_suffix(".toml") != Some(file.id.as_str()) {
        return Err(BaseError(format!("{name} holds the case {}", file.id)));
    }
    let body = match (file.body.html, file.body.text) {
        (Some(html), None) => Body::Html(html),
        (None, Some(text)) => Body::Text(text),
        _ => {
            return Err(BaseError(format!(
                "case {} needs either an HTML or a text body",
                file.id
            )));
        }
    };
    if body_text(&body).trim().is_empty() {
        return Err(BaseError(format!("case {} has an empty body", file.id)));
    }
    if file.header.iter().any(|h| h.name.trim().is_empty()) {
        return Err(BaseError(format!(
            "case {} has a header with no name",
            file.id
        )));
    }
    let mut case = Case {
        id: file.id,
        source: Source::Nossos,
        sender: file
            .sender
            .name
            .unwrap_or_else(|| file.sender.address.clone()),
        address: file.sender.address,
        subject: file.subject,
        preview: None,
        group: file.group.code().to_owned(),
        useful: file.useful,
        expected: file.expected,
        rule: file.rule,
        doubtful: false,
        note: file.note,
        email: Some(FullEmail {
            headers: file.header,
            body,
        }),
    };
    case.preview = case
        .facts()
        .map(|facts| facts.text.into_inner())
        .filter(|text| !text.is_empty());
    Ok(case)
}

impl Case {
    /// The facts of a full email, read the way the app reads them. `None`
    /// for a short case.
    pub fn facts(&self) -> Option<EmailFacts> {
        let email = self.email.as_ref()?;
        let header = |name: &str| {
            email
                .headers
                .iter()
                .filter(|h| h.name.eq_ignore_ascii_case(name))
                .map(|h| h.value.as_str())
                .next()
        };
        let results: Vec<String> = email
            .headers
            .iter()
            .filter(|h| h.name.eq_ignore_ascii_case("Authentication-Results"))
            .map(|h| h.value.clone())
            .collect();
        let (body, body_is_html) = match &email.body {
            Body::Html(html) => (html.as_str(), true),
            Body::Text(text) => (text.as_str(), false),
        };
        Some(EmailFacts::read(MailParts {
            sender_name: if self.sender == self.address {
                ""
            } else {
                &self.sender
            },
            sender_address: &self.address,
            subject: &self.subject,
            body,
            body_is_html,
            list_unsubscribe: header("List-Unsubscribe"),
            precedence: header("Precedence"),
            authentication_results: &results,
        }))
    }
}

const fn body_text(body: &Body) -> &String {
    match body {
        Body::Html(text) | Body::Text(text) => text,
    }
}

fn check(cases: &[Case]) -> Result<(), BaseError> {
    let mut seen = std::collections::HashSet::new();
    for case in cases {
        if !seen.insert(case.id.as_str()) {
            return Err(BaseError(format!("case {} appears twice", case.id)));
        }
        for (field, value) in [
            ("sender", &case.sender),
            ("address", &case.address),
            ("subject", &case.subject),
            ("group", &case.group),
            ("rule", &case.rule),
        ] {
            if value.trim().is_empty() {
                return Err(BaseError(format!("case {} has no {field}", case.id)));
            }
        }
        if let Some(domain) = foreign_domain(case) {
            return Err(BaseError(format!(
                "case {} has a domain outside {DOMAIN}: {domain}",
                case.id
            )));
        }
    }
    Ok(())
}

/// The first domain of the case that does not end in [`DOMAIN`]: in the
/// address, in a header or in the body.
fn foreign_domain(case: &Case) -> Option<String> {
    let mut texts = vec![case.address.as_str()];
    if let Some(email) = &case.email {
        texts.extend(email.headers.iter().map(|h| h.value.as_str()));
        texts.push(body_text(&email.body));
    } else if !case.address.contains('@') {
        return Some(case.address.clone());
    }
    texts.into_iter().flat_map(domains).find(|domain| {
        let domain = domain.trim_end_matches('.');
        !(domain.ends_with(DOMAIN) || domain == "none")
    })
}

/// The domains a text names: after `@`, after `://` and after the `=` of
/// `smtp.mailfrom`, `header.d` and `header.from`.
fn domains(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for marker in ["@", "://", "smtp.mailfrom=", "header.d=", "header.from="] {
        let mut rest = text;
        while let Some(at) = rest.find(marker) {
            rest = &rest[at + marker.len()..];
            let domain: String = rest
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
                .collect();
            if !domain.is_empty() {
                found.push(domain.to_ascii_lowercase());
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Vec<Case> {
        load().expect("the base loads")
    }

    fn client(useful: bool) -> usize {
        base()
            .iter()
            .filter(|c| c.source == Source::Cliente && c.useful == useful)
            .count()
    }

    #[test]
    fn has_the_clients_fifteen_useful_and_thirty_six_useless() {
        assert_eq!(client(true), 15);
        assert_eq!(client(false), 36);
    }

    #[test]
    fn has_at_least_ten_cases_of_our_own() {
        let ours = base().iter().filter(|c| c.source == Source::Nossos).count();
        assert!(ours >= 10, "only {ours} cases of our own");
    }

    #[test]
    fn only_the_round_summary_is_doubtful() {
        let doubtful: Vec<_> = base().into_iter().filter(|c| c.doubtful).collect();
        assert_eq!(doubtful.len(), 1);
        let case = &doubtful[0];
        assert_eq!(case.source, Source::Cliente);
        assert!(case.note.as_deref().is_some_and(|n| n.contains("P9")));
    }

    #[test]
    fn useful_mail_never_lands_in_promotions() {
        for case in base().iter().filter(|c| c.useful) {
            assert_ne!(case.expected, Category::PromocoesEAvisos, "{}", case.id);
        }
    }

    #[test]
    fn covers_the_protected_subjects_and_scams() {
        let base = base();
        let has = |rule: &str| base.iter().any(|c| c.rule.starts_with(rule));
        assert!(has("RN10"));
        assert!(has("RN11"));
        assert!(base.iter().any(|c| c.expected == Category::Perigosos));
    }

    #[test]
    fn a_repeated_id_is_refused() {
        let one = "[[case]]\nid = \"a\"\nsource = \"nossos\"\nsender = \"s\"\naddress = \"a@b.example\"\nsubject = \"t\"\ngroup = \"g\"\nuseful = true\nexpected = \"importante\"\nrule = \"r\"\n";
        assert!(parse(one).is_ok());
        let error = parse(&format!("{one}{one}")).unwrap_err();
        assert!(error.to_string().contains("twice"));
    }

    #[test]
    fn a_case_without_a_rule_is_refused() {
        let text = "[[case]]\nid = \"a\"\nsource = \"nossos\"\nsender = \"s\"\naddress = \"a@b.example\"\nsubject = \"t\"\ngroup = \"g\"\nuseful = true\nexpected = \"importante\"\nrule = \" \"\n";
        assert!(parse(text).unwrap_err().to_string().contains("no rule"));
    }

    fn full() -> Vec<Case> {
        base().into_iter().filter(|c| c.email.is_some()).collect()
    }

    const EMAIL: &str = "id = \"x\"\ngroup = \"golpe\"\nuseful = false\nexpected = \"perigosos\"\nrule = \"r\"\nsubject = \"s\"\n\n[sender]\naddress = \"a@b.example\"\n\n[[header]]\nname = \"Precedence\"\nvalue = \"bulk\"\n\n[body]\n";

    #[test]
    fn has_about_thirty_full_emails() {
        let full = full();
        assert!(
            (28..=40).contains(&full.len()),
            "{} full emails",
            full.len()
        );
        for case in &full {
            assert_eq!(case.source, Source::Nossos, "{}", case.id);
            assert!(!case.doubtful, "{}", case.id);
        }
    }

    #[test]
    fn every_group_has_at_least_three_full_emails() {
        let full = full();
        for group in Group::ALL {
            let count = full.iter().filter(|c| c.group == group.code()).count();
            assert!(count >= 3, "{} has {count}", group.code());
        }
    }

    #[test]
    fn every_full_email_has_the_expected_category_of_its_group() {
        for case in full() {
            let allowed: &[Category] = match case.group.as_str() {
                "golpe" => &[Category::Perigosos],
                "cobranca" | "codigo" => &[Category::Importante],
                "promocao-pagamento" | "aviso-golpe" => &[Category::PromocoesEAvisos],
                _ => &[Category::Importante, Category::PromocoesEAvisos],
            };
            assert!(allowed.contains(&case.expected), "{}", case.id);
            assert_eq!(
                case.useful,
                case.expected == Category::Importante,
                "{}",
                case.id
            );
        }
    }

    #[test]
    fn rn09_each_sender_with_a_pair_has_a_useful_and_a_useless_email() {
        let full = full();
        let pairs: Vec<_> = full
            .iter()
            .filter(|c| c.group == "mesmo-remetente")
            .collect();
        let mut domains: Vec<_> = pairs
            .iter()
            .map(|c| c.address.split('@').nth(1).unwrap_or_default())
            .collect();
        domains.sort_unstable();
        domains.dedup();
        assert!(domains.len() >= 3, "{domains:?}");
        for domain in domains {
            let of = |useful: bool| {
                pairs
                    .iter()
                    .any(|c| c.address.ends_with(domain) && c.useful == useful)
            };
            assert!(of(true) && of(false), "{domain}");
        }
        for leftover in ["cliente-util-14", "cliente-util-15"] {
            assert!(
                pairs.iter().any(|c| c.rule.contains(leftover)),
                "no full email of the kind of {leftover}"
            );
        }
    }

    #[test]
    fn the_fake_bill_has_a_forged_header_below_the_real_one() {
        let case = base()
            .into_iter()
            .find(|c| c.id == "golpe-boleto-spf")
            .unwrap();
        let email = case.email.unwrap();
        let results: Vec<_> = email
            .headers
            .iter()
            .filter(|h| h.name == "Authentication-Results")
            .collect();
        assert_eq!(results.len(), 2);
        assert!(results[0].value.starts_with("spf=fail"));
        assert!(results[1].value.starts_with("spf=pass"));
    }

    #[test]
    fn every_full_email_reads_into_facts() {
        use triador_core::facts::Status;
        let full = full();
        for case in &full {
            let facts = case.facts().expect("a full email has facts");
            assert!(!facts.text.expose().is_empty(), "{}", case.id);
            assert!(facts.domain.expose().ends_with(DOMAIN), "{}", case.id);
            assert_eq!(case.preview.as_deref(), Some(facts.text.expose().as_str()));
        }
        let facts = |id: &str| full.iter().find(|c| c.id == id).unwrap().facts().unwrap();
        let fake_bill = facts("golpe-boleto-spf");
        assert_eq!(fake_bill.authentication.spf.status, Status::Fail);
        assert_eq!(fake_bill.authentication.dmarc.status, Status::Fail);
        for id in ["golpe-link-banco", "golpe-taxa-entrega"] {
            assert!(
                facts(id).links.expose().iter().any(|l| l.misleads()),
                "{id}"
            );
        }
        let bill = facts("cobranca-invoice-en");
        assert_eq!(bill.authentication.spf.status, Status::Pass);
        assert_eq!(bill.precedence.expose().as_deref(), Some("bulk"));
        assert!(bill.list_unsubscribe.expose().is_some());
        assert!(!bill.links.expose().iter().any(|l| l.misleads()));
    }

    /// The known senders as the app will build them: those of the base's
    /// full emails that landed in Importante and passed SPF and DKIM.
    fn known(full: &[Case]) -> triador_core::triage::security::KnownSenders {
        use triador_core::facts::Status;
        let mut known = triador_core::triage::security::KnownSenders::new();
        for case in full.iter().filter(|c| c.expected == Category::Importante) {
            let facts = case.facts().unwrap();
            let auth = &facts.authentication;
            if auth.spf.status == Status::Pass && auth.dkim.status == Status::Pass {
                known.add(facts.sender_name.expose(), facts.sender_address.expose());
            }
        }
        known
    }

    #[test]
    fn the_security_layer_catches_every_scam_of_the_base() {
        use triador_core::triage::security::{
            DATA_REQUEST, FAILED_CHECK, IMITATED_SENDER, LOOKALIKE_DOMAIN, MISLEADING_LINK,
            Security,
        };
        use triador_core::triage::{Check, Finding};
        let full = full();
        let known = known(&full);
        let layer = Security::new(&known);
        let signals = |id: &str| {
            let case = full.iter().find(|c| c.id == id).unwrap();
            layer.signals(&case.facts().unwrap())
        };
        // One case of the base for each signal.
        assert!(signals("golpe-pedido-senha").contains(&FAILED_CHECK));
        assert!(signals("golpe-nome-imitado").contains(&IMITATED_SENDER));
        assert!(signals("golpe-dominio-parecido").contains(&LOOKALIKE_DOMAIN));
        assert!(signals("golpe-dominio-cirilico").contains(&LOOKALIKE_DOMAIN));
        assert!(signals("golpe-link-banco").contains(&MISLEADING_LINK));
        assert!(signals("golpe-pedido-senha").contains(&DATA_REQUEST));
        // The fake bill of a known bank fails SPF and DMARC: one fact, one
        // signal. It goes on to the AI as a technical sign of a scam.
        assert_eq!(signals("golpe-boleto-spf"), [IMITATED_SENDER]);

        for case in &full {
            let facts = case.facts().unwrap();
            let finding = layer.check(&facts, &[]);
            let dangerous = matches!(
                &finding,
                Finding::Decides(verdict) if verdict.category == Category::Perigosos
            );
            let scam = case.group == "golpe" && case.id != "golpe-boleto-spf";
            assert_eq!(dangerous, scam, "{}: {finding:?}", case.id);
            if case.group != "golpe" {
                assert_eq!(layer.signals(&facts), [], "{}", case.id);
            }
        }
    }

    /// The facts of a case: a full email's own, or for a short case its
    /// sender, subject and the start of its text, with no headers.
    fn facts_of(case: &Case) -> EmailFacts {
        case.facts().unwrap_or_else(|| {
            EmailFacts::builder()
                .sender(&case.sender, &case.address)
                .subject(&case.subject)
                .text(case.preview.as_deref().unwrap_or_default())
                .build()
        })
    }

    #[test]
    fn rn10_rn11_the_protected_layer_keeps_money_account_and_codes_in_sight() {
        use triador_core::triage::protected::Protected;
        use triador_core::triage::{Check, Finding};
        let layer = Protected::new();
        for case in base().iter().filter(|c| c.expected != Category::Perigosos) {
            let protected = case.expected == Category::Importante
                && (case.rule.starts_with("RN10") || case.rule.starts_with("RN11"));
            match layer.check(&facts_of(case), &[]) {
                Finding::Decides(verdict) => {
                    assert!(protected, "{} is protected", case.id);
                    assert_eq!(verdict.category, Category::Importante, "{}", case.id);
                    assert_eq!(verdict.code, case.rule.starts_with("RN11"), "{}", case.id);
                }
                Finding::Nothing => assert!(!protected, "{} is not protected", case.id),
                Finding::Signals(signals) => panic!("{}: {signals:?}", case.id),
            }
        }
    }

    #[test]
    fn arq62_the_fake_bill_goes_to_the_ai_and_never_to_importante() {
        use triador_core::category::EmailKind;
        use triador_core::triage::lists::{Lists, SenderLists};
        use triador_core::triage::protected::{MONEY, Protected};
        use triador_core::triage::security::{IMITATED_SENDER, Security};
        use triador_core::triage::{AiAnswer, Cutoffs, Triage, decide_with_ai, run};
        let full = full();
        let known = known(&full);
        let security = Security::new(&known);
        let protected = Protected::new();
        let lists = SenderLists::new();
        let layers = Lists::new(&lists, &protected);
        let case = full.iter().find(|c| c.id == "golpe-boleto-spf").unwrap();
        let triage = run(&case.facts().unwrap(), &[&security, &layers, &protected]);
        let Triage::NeedsAi(signals) = triage else {
            panic!("the fake bill goes to the AI: {triage:?}");
        };
        assert_eq!(signals, [IMITATED_SENDER, MONEY]);
        let answer = |category, confidence| AiAnswer::Usable {
            category,
            confidence,
            reason: "motivo da IA falsa".to_owned(),
            kind: EmailKind::Dinheiro,
        };
        let lands = |category, confidence| {
            decide_with_ai(answer(category, confidence), &signals, Cutoffs::default()).category
        };
        assert_eq!(lands(Category::Perigosos, 0.40), Category::Perigosos);
        assert_eq!(lands(Category::Importante, 0.95), Category::ValeUmaOlhada);
        assert_eq!(
            lands(Category::PromocoesEAvisos, 0.99),
            Category::ValeUmaOlhada
        );
    }

    #[test]
    fn rn09_the_headers_never_decide_and_the_pairs_reach_the_ai() {
        use triador_core::triage::headers::{BULK, Headers, UNSUBSCRIBE};
        use triador_core::triage::lists::{Lists, SenderLists};
        use triador_core::triage::protected::Protected;
        use triador_core::triage::security::Security;
        use triador_core::triage::{Check, Finding, Layer, Triage, run};
        let full = full();
        let known = known(&full);
        let security = Security::new(&known);
        let protected = Protected::new();
        let lists = SenderLists::new();
        let layers = Lists::new(&lists, &protected);
        let headers = Headers::new();
        for case in &full {
            let facts = case.facts().unwrap();
            assert!(
                !matches!(headers.check(&facts, &[]), Finding::Decides(_)),
                "{}",
                case.id
            );
            if case.group != "mesmo-remetente" {
                continue;
            }
            let triage = run(&facts, &[&security, &layers, &protected, &headers]);
            let Triage::NeedsAi(signals) = triage else {
                panic!("{} reaches the AI: {triage:?}", case.id);
            };
            assert!(signals.contains(&UNSUBSCRIBE), "{}", case.id);
            assert!(
                signals.iter().all(|s| s.layer() == Layer::Headers),
                "{}",
                case.id
            );
        }
        let bill = full.iter().find(|c| c.id == "cobranca-invoice-en").unwrap();
        let bill = bill.facts().unwrap();
        assert_eq!(headers.signals(&bill), [UNSUBSCRIBE, BULK]);
        let Triage::Decided(decision) = run(&bill, &[&protected, &headers]) else {
            panic!("the bill is protected");
        };
        assert_eq!(decision.layer, Layer::Protected);
    }

    #[test]
    fn short_cases_have_an_address_too() {
        for case in base().iter().filter(|c| c.email.is_none()) {
            assert!(case.address.ends_with(DOMAIN), "{}", case.id);
            assert!(case.address.contains('@'), "{}", case.id);
        }
    }

    #[test]
    fn an_address_outside_example_is_refused() {
        let short = "[[case]]\nid = \"a\"\nsource = \"nossos\"\nsender = \"s\"\naddress = \"a@loja.com\"\nsubject = \"t\"\ngroup = \"g\"\nuseful = true\nexpected = \"importante\"\nrule = \"r\"\n";
        assert!(parse(short).unwrap_err().to_string().contains("loja.com"));
        let no_at = short.replace("a@loja.com", "loja.example");
        assert!(parse(&no_at).is_err());
        let email = EMAIL.replace("a@b.example", "a@banco.com.br");
        let case = parse_email("x.toml", &format!("{email}text = \"oi\"\n")).unwrap();
        assert!(
            check(&[case])
                .unwrap_err()
                .to_string()
                .contains("banco.com.br")
        );
    }

    #[test]
    fn a_link_or_header_outside_example_is_refused() {
        let link = format!("{EMAIL}html = \"<a href='https://www.banco.com/x'>banco</a>\"\n");
        let case = parse_email("x.toml", &link).unwrap();
        assert!(
            check(&[case])
                .unwrap_err()
                .to_string()
                .contains("www.banco.com")
        );
        let header = EMAIL.replace("bulk", "spf=pass smtp.mailfrom=banco.net") + "text = \"oi\"\n";
        let case = parse_email("x.toml", &header).unwrap();
        assert!(
            check(&[case])
                .unwrap_err()
                .to_string()
                .contains("banco.net")
        );
    }

    #[test]
    fn a_full_email_needs_one_body_and_its_file_name() {
        let ok = format!("{EMAIL}text = \"oi\"\n");
        let case = parse_email("x.toml", &ok).unwrap();
        assert_eq!(case.preview.as_deref(), Some("oi"));
        assert_eq!(case.sender, "a@b.example");
        assert!(
            parse_email("y.toml", &ok)
                .unwrap_err()
                .to_string()
                .contains("holds")
        );
        assert!(parse_email("x.toml", EMAIL).is_err());
        let both = format!("{EMAIL}text = \"oi\"\nhtml = \"<p>oi</p>\"\n");
        assert!(parse_email("x.toml", &both).is_err());
        let html = format!("{EMAIL}html = \"<p>oi</p><!-- escondido -->\"\n");
        assert_eq!(
            parse_email("x.toml", &html).unwrap().preview.as_deref(),
            Some("oi")
        );
    }

    #[test]
    fn an_unknown_group_is_refused() {
        let text = format!("{}text = \"oi\"\n", EMAIL.replace("golpe", "urgente"));
        assert!(parse_email("x.toml", &text).is_err());
    }

    #[test]
    fn an_unknown_category_is_refused() {
        let text = "[[case]]\nid = \"a\"\nsource = \"nossos\"\nsender = \"s\"\naddress = \"a@b.example\"\nsubject = \"t\"\ngroup = \"g\"\nuseful = true\nexpected = \"urgente\"\nrule = \"r\"\n";
        assert!(parse(text).is_err());
    }
}
