//! The classifications and the triage's state on an encrypted test database
//! with invented emails.

use triador_connector_api::{Body, DeltaCursor, FolderId, MessageDetails, Sender};

use super::*;
use crate::cipher::{DatabaseKey, open};
use crate::migrations::migrate;
use crate::mirror::{count_by_folder, ensure_account, is_known, save_folder};
use crate::queue::{enqueue_move, pending_count};

/// A reason that must never reach a log or an error.
const REASON: &str = "Motivo inventado que cita o e-mail";

struct Mailbox {
    _dir: tempfile::TempDir,
    connection: Connection,
    account: AccountId,
}

fn mailbox_with(roles: &[FolderRole]) -> Mailbox {
    let dir = tempfile::tempdir().unwrap();
    let mut connection = open(
        &dir.path().join("db"),
        Some(&DatabaseKey::from_bytes([6; 32])),
    )
    .unwrap();
    migrate(&mut connection).unwrap();
    let account = ensure_account(&connection, "outlook", "conta-inventada").unwrap();
    for role in roles {
        save_folder(&connection, account, *role, &provider(*role)).unwrap();
    }
    Mailbox {
        _dir: dir,
        connection,
        account,
    }
}

fn mailbox() -> Mailbox {
    mailbox_with(&FolderRole::ALL)
}

fn provider(role: FolderRole) -> FolderId {
    FolderId::new(format!("f-{role:?}"))
}

fn at(day: u8) -> OffsetDateTime {
    OffsetDateTime::parse(&format!("2026-12-{day:02}T12:00:00Z"), &Rfc3339).unwrap()
}

fn email_in(id: &str, role: FolderRole, day: u8) -> MessageDetails {
    MessageDetails {
        id: MessageId::new(id),
        folder: provider(role),
        subject: Sensitive::new("Assunto inventado".into()),
        from: Sensitive::new(Some(Sender {
            name: "Loja Inventada".into(),
            address: "loja@exemplo.example".into(),
        })),
        received_at: at(day),
        preview: Sensitive::new("Começo inventado".into()),
        has_attachments: false,
        body: Sensitive::new(Body {
            is_html: false,
            content: "Corpo inventado".into(),
        }),
        web_link: Sensitive::new("https://exemplo.invalid/".into()),
        size: Some(10),
        list_unsubscribe: Sensitive::new(None),
        precedence: Sensitive::new(None),
        authentication_results: Sensitive::new(vec![]),
    }
}

fn page_of(role: FolderRole, emails: Vec<MessageDetails>, cursor: &str) -> Page {
    Page {
        folder: role,
        new_messages: emails,
        changes: vec![],
        cursor: DeltaCursor::new(cursor),
    }
}

fn inbox_page(ids: &[(&str, u8)]) -> Page {
    let emails = ids
        .iter()
        .map(|(id, day)| email_in(id, FolderRole::Inbox, *day))
        .collect();
    page_of(FolderRole::Inbox, emails, "c1")
}

/// A decision of a layer before the AI.
fn by_layer(id: &str, category: Category) -> Classified {
    Classified {
        email: MessageId::new(id),
        decision: Decision {
            category,
            layer: Layer::Protected,
            confidence: None,
            reason: "Assunto protegido".to_owned(),
            kind: EmailKind::Dinheiro,
            code: false,
        },
        ai: None,
        leaves_at: None,
    }
}

/// A decision of the AI.
fn by_ai(id: &str, category: Category) -> Classified {
    Classified {
        email: MessageId::new(id),
        decision: Decision {
            category,
            layer: Layer::Ai,
            confidence: Some(0.9),
            reason: REASON.to_owned(),
            kind: EmailKind::Promocao,
            code: false,
        },
        ai: Some(AiUsage {
            model: "modelo-inventado".to_owned(),
            input: 900,
            output: 40,
            thinking: 0,
        }),
        leaves_at: None,
    }
}

fn id(text: &str) -> MessageId {
    MessageId::new(text)
}

fn shown(mailbox: &Mailbox, role: FolderRole) -> u64 {
    count_by_folder(&mailbox.connection, mailbox.account)
        .unwrap()
        .into_iter()
        .find(|(folder, _)| *folder == role)
        .map_or(0, |(_, count)| count)
}

fn pending_ids(mailbox: &Mailbox) -> Vec<String> {
    pending(&mailbox.connection, mailbox.account, 100)
        .unwrap()
        .into_iter()
        .map(|email| email.id.as_str().to_owned())
        .collect()
}

#[test]
fn a_page_goes_in_with_its_classifications_and_moves() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let page = inbox_page(&[("a", 10), ("b", 11), ("c", 12)]);
    let classified = [
        by_layer("a", Category::Importante),
        by_ai("b", Category::PromocoesEAvisos),
    ];

    let (summary, recorded) =
        save_page(&mut mailbox.connection, account, &page, &classified, at(13)).unwrap();

    assert_eq!(summary.added, 3);
    assert_eq!(
        recorded,
        Recorded {
            kept: 2,
            already: 0,
            moves: 1
        }
    );
    let state = |text| state_of(&mailbox.connection, account, &id(text)).unwrap();
    assert_eq!(state("a"), Some(TriageState::Done));
    assert_eq!(state("b"), Some(TriageState::Done));
    assert_eq!(state("c"), Some(TriageState::Pending));
    assert_eq!(pending_count(&mailbox.connection, account).unwrap(), 1);
    assert_eq!(shown(&mailbox, FolderRole::Inbox), 2);
    assert_eq!(shown(&mailbox, FolderRole::Promotions), 1);

    let a = classification_of(&mailbox.connection, account, &id("a"))
        .unwrap()
        .unwrap();
    assert_eq!(a.category, Category::Importante);
    assert_eq!(a.layer, Layer::Protected);
    assert_eq!(a.confidence, None);
    assert_eq!(a.ai, None);
    let b = classification_of(&mailbox.connection, account, &id("b"))
        .unwrap()
        .unwrap();
    assert_eq!(b.category, Category::PromocoesEAvisos);
    assert_eq!(b.layer, Layer::Ai);
    assert_eq!(b.confidence, Some(0.9));
    assert_eq!(b.reason.expose(), REASON);
    assert_eq!(b.kind, EmailKind::Promocao);
    assert_eq!(b.ai, by_ai("b", Category::PromocoesEAvisos).ai);
    assert_eq!(b.classified_at, at(13));
    assert_eq!(
        classification_of(&mailbox.connection, account, &id("c")).unwrap(),
        None
    );
}

#[test]
fn a_failure_midway_keeps_neither_the_page_nor_a_classification_nor_a_move() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let page = inbox_page(&[("a", 10), ("b", 11)]);
    let classified = [
        by_ai("a", Category::PromocoesEAvisos),
        by_ai("nao-esta-na-pagina", Category::Perigosos),
    ];

    let result = save_page(&mut mailbox.connection, account, &page, &classified, at(13));

    assert!(matches!(result, Err(StoreError::UnknownEmail)));
    assert!(!is_known(&mailbox.connection, account, &id("a")).unwrap());
    assert_eq!(pending_count(&mailbox.connection, account).unwrap(), 0);
    let kept: i64 = mailbox
        .connection
        .query_row("SELECT count(*) FROM classifications", [], |row| row.get(0))
        .unwrap();
    assert_eq!(kept, 0);
}

#[test]
fn a_move_that_fails_keeps_no_classification() {
    // No "Promoções e avisos" folder: its move cannot go in the queue.
    let mut mailbox = mailbox_with(&[FolderRole::Inbox, FolderRole::DeletedItems]);
    let account = mailbox.account;
    save_page(
        &mut mailbox.connection,
        account,
        &inbox_page(&[("a", 10)]),
        &[],
        at(13),
    )
    .unwrap();

    let result = save(
        &mut mailbox.connection,
        account,
        &[by_ai("a", Category::PromocoesEAvisos)],
        at(14),
    );

    assert!(matches!(result, Err(StoreError::UnknownFolder)));
    assert_eq!(
        classification_of(&mailbox.connection, account, &id("a")).unwrap(),
        None
    );
    assert_eq!(
        state_of(&mailbox.connection, account, &id("a")).unwrap(),
        Some(TriageState::Pending)
    );
}

#[test]
fn pending_emails_come_back_in_arrival_order() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let page = inbox_page(&[("c", 12), ("a", 10), ("b2", 11), ("b1", 11), ("d", 13)]);
    save_page(&mut mailbox.connection, account, &page, &[], at(14)).unwrap();

    // The same arrival keeps the order the emails were saved in.
    assert_eq!(pending_ids(&mailbox), ["a", "b2", "b1", "c", "d"]);
    let first = pending(&mailbox.connection, account, 2).unwrap();
    assert_eq!(first[0].id, id("a"));
    assert_eq!(first[0].received_at, at(10));
    assert_eq!(first.len(), 2);

    save(
        &mut mailbox.connection,
        account,
        &[by_layer("a", Category::Importante)],
        at(15),
    )
    .unwrap();
    assert_eq!(pending_ids(&mailbox), ["b2", "b1", "c", "d"]);
}

#[test]
fn a_kept_classification_is_not_redone() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let page = inbox_page(&[("a", 10)]);
    save_page(
        &mut mailbox.connection,
        account,
        &page,
        &[by_ai("a", Category::PromocoesEAvisos)],
        at(13),
    )
    .unwrap();

    let again = save(
        &mut mailbox.connection,
        account,
        &[by_ai("a", Category::Perigosos)],
        at(14),
    )
    .unwrap();

    assert_eq!(
        again,
        Recorded {
            kept: 0,
            already: 1,
            moves: 0
        }
    );
    let kept = classification_of(&mailbox.connection, account, &id("a"))
        .unwrap()
        .unwrap();
    assert_eq!(kept.category, Category::PromocoesEAvisos);
    assert_eq!(kept.classified_at, at(13));
    assert_eq!(pending_count(&mailbox.connection, account).unwrap(), 1);
    assert_eq!(shown(&mailbox, FolderRole::Dangerous), 0);
}

#[test]
fn an_email_the_person_moved_keeps_its_folder() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    save_page(
        &mut mailbox.connection,
        account,
        &inbox_page(&[("a", 10)]),
        &[],
        at(13),
    )
    .unwrap();
    enqueue_move(
        &mut mailbox.connection,
        account,
        &id("a"),
        FolderRole::Look,
        at(13),
    )
    .unwrap();
    // Moved out of the inbox, it is no longer offered to the triage.
    assert!(pending_ids(&mailbox).is_empty());

    let recorded = save(
        &mut mailbox.connection,
        account,
        &[by_ai("a", Category::PromocoesEAvisos)],
        at(14),
    )
    .unwrap();

    assert_eq!(recorded.kept, 1);
    assert_eq!(recorded.moves, 0);
    assert_eq!(shown(&mailbox, FolderRole::Look), 1);
    assert_eq!(shown(&mailbox, FolderRole::Promotions), 0);
}

#[test]
fn only_emails_that_arrive_in_the_inbox_wait_for_the_triage() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let promotions = page_of(
        FolderRole::Promotions,
        vec![email_in("p", FolderRole::Promotions, 10)],
        "c1",
    );
    // Its details name a folder the app does not follow.
    let mut elsewhere = email_in("x", FolderRole::Inbox, 10);
    elsewhere.folder = FolderId::new("pasta-nao-acompanhada");
    let inbox = page_of(FolderRole::Inbox, vec![elsewhere], "c2");

    save_page(&mut mailbox.connection, account, &promotions, &[], at(13)).unwrap();
    save_page(&mut mailbox.connection, account, &inbox, &[], at(13)).unwrap();

    assert_eq!(
        state_of(&mailbox.connection, account, &id("p")).unwrap(),
        None
    );
    assert_eq!(
        state_of(&mailbox.connection, account, &id("x")).unwrap(),
        None
    );
    assert!(pending_ids(&mailbox).is_empty());
}

#[test]
fn the_ai_needs_its_call_and_only_the_ai_has_one() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    save_page(
        &mut mailbox.connection,
        account,
        &inbox_page(&[("a", 10)]),
        &[],
        at(13),
    )
    .unwrap();
    let mut no_call = by_ai("a", Category::Importante);
    no_call.ai = None;
    let mut layer_with_call = by_layer("a", Category::Importante);
    layer_with_call.ai = by_ai("a", Category::Importante).ai;
    let mut layer_with_confidence = by_layer("a", Category::Importante);
    layer_with_confidence.decision.confidence = Some(0.5);
    let mut too_sure = by_ai("a", Category::Importante);
    too_sure.decision.confidence = Some(1.5);
    let mut not_a_number = by_ai("a", Category::Importante);
    not_a_number.decision.confidence = Some(f64::NAN);

    for wrong in [
        no_call,
        layer_with_call,
        layer_with_confidence,
        too_sure,
        not_a_number,
    ] {
        let result = save(&mut mailbox.connection, account, &[wrong], at(14));
        assert!(matches!(result, Err(StoreError::BadClassification)));
    }
    assert_eq!(
        state_of(&mailbox.connection, account, &id("a")).unwrap(),
        Some(TriageState::Pending)
    );
}

/// The monthly cost cap's decision (M3-16): Vale uma olhada, without
/// calling the AI.
fn by_cost_cap(id: &str) -> Classified {
    Classified {
        email: MessageId::new(id),
        decision: Decision {
            category: Category::ValeUmaOlhada,
            layer: Layer::CostCap,
            confidence: None,
            reason: "Teto de custo do mês".to_owned(),
            kind: EmailKind::Outro,
            code: false,
        },
        ai: None,
        leaves_at: None,
    }
}

#[test]
fn the_cost_cap_keeps_its_decision_without_a_call() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    save_page(
        &mut mailbox.connection,
        account,
        &inbox_page(&[("a", 10), ("b", 11)]),
        &[],
        at(13),
    )
    .unwrap();
    let mut with_call = by_cost_cap("b");
    with_call.ai = by_ai("b", Category::ValeUmaOlhada).ai;
    let mut with_confidence = by_cost_cap("b");
    with_confidence.decision.confidence = Some(0.5);
    let mut important = by_cost_cap("b");
    important.decision.category = Category::Importante;

    for wrong in [with_call, with_confidence, important] {
        let result = save(&mut mailbox.connection, account, &[wrong], at(14));
        assert!(matches!(result, Err(StoreError::BadClassification)));
    }
    let recorded = save(
        &mut mailbox.connection,
        account,
        &[by_cost_cap("a")],
        at(14),
    )
    .unwrap();

    assert_eq!(recorded.kept, 1);
    assert_eq!(recorded.moves, 1);
    assert_eq!(shown(&mailbox, FolderRole::Look), 1);
    let kept = classification_of(&mailbox.connection, account, &id("a"))
        .unwrap()
        .unwrap();
    assert_eq!(kept.layer, Layer::CostCap);
    assert_eq!(kept.category, Category::ValeUmaOlhada);
    assert_eq!(kept.confidence, None);
    assert_eq!(kept.ai, None);
    assert_eq!(
        state_of(&mailbox.connection, account, &id("b")).unwrap(),
        Some(TriageState::Pending)
    );
}

#[test]
fn the_table_refuses_a_cost_cap_with_a_model_written_around_the_code() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    save_page(
        &mut mailbox.connection,
        account,
        &inbox_page(&[("a", 10)]),
        &[],
        at(13),
    )
    .unwrap();

    let result = mailbox.connection.execute(
        "INSERT INTO classifications (email_id, category, layer, reason, kind, code, model,
             input_tokens, output_tokens, thinking_tokens, classified_at)
         SELECT id, 'vale-uma-olhada', 'teto', 'Teto', 'outro', 0, 'modelo-inventado',
                1, 1, 0, '2026-12-14T12:00:00Z'
         FROM emails WHERE provider_id = 'a'",
        [],
    );

    assert!(result.is_err());
}

#[test]
fn the_table_refuses_the_cost_cap_in_any_other_category() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    save_page(
        &mut mailbox.connection,
        account,
        &inbox_page(&[("a", 10)]),
        &[],
        at(13),
    )
    .unwrap();

    let result = mailbox.connection.execute(
        "INSERT INTO classifications (email_id, category, layer, reason, kind, code,
             classified_at)
         SELECT id, 'importante', 'teto', 'Teto', 'outro', 0, '2026-12-14T12:00:00Z'
         FROM emails WHERE provider_id = 'a'",
        [],
    );

    assert!(result.is_err());
    assert_eq!(
        classification_of(&mailbox.connection, account, &id("a")).unwrap(),
        None
    );
}

#[test]
fn a_configuration_error_stops_the_pending_until_it_is_fixed() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let page = inbox_page(&[("a", 10), ("b", 11)]);
    save_page(
        &mut mailbox.connection,
        account,
        &page,
        &[by_layer("a", Category::Importante)],
        at(13),
    )
    .unwrap();

    assert_eq!(stop_pending(&mailbox.connection, account).unwrap(), 1);
    assert_eq!(
        state_of(&mailbox.connection, account, &id("b")).unwrap(),
        Some(TriageState::Stopped)
    );
    assert!(pending_ids(&mailbox).is_empty());

    assert_eq!(resume_stopped(&mailbox.connection, account).unwrap(), 1);
    assert_eq!(pending_ids(&mailbox), ["b"]);
    assert_eq!(
        state_of(&mailbox.connection, account, &id("a")).unwrap(),
        Some(TriageState::Done)
    );
}

#[test]
fn the_reason_stays_out_of_debug_and_errors() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let classified = by_ai("a", Category::PromocoesEAvisos);
    save_page(
        &mut mailbox.connection,
        account,
        &inbox_page(&[("a", 10)]),
        std::slice::from_ref(&classified),
        at(13),
    )
    .unwrap();
    let stored = classification_of(&mailbox.connection, account, &id("a"))
        .unwrap()
        .unwrap();

    assert!(!format!("{classified:?}").contains(REASON));
    assert!(!format!("{stored:?}").contains(REASON));
    let mut wrong = classified;
    wrong.ai = None;
    let error = save(&mut mailbox.connection, account, &[wrong], at(14)).unwrap_err();
    assert!(!format!("{error} {error:?}").contains(REASON));
}

#[test]
fn every_category_has_its_folder() {
    assert_eq!(destination(Category::Importante), None);
    assert_eq!(destination(Category::ValeUmaOlhada), Some(FolderRole::Look));
    assert_eq!(
        destination(Category::PromocoesEAvisos),
        Some(FolderRole::Promotions)
    );
    assert_eq!(
        destination(Category::Perigosos),
        Some(FolderRole::Dangerous)
    );
}

#[test]
fn the_triage_reads_back_what_it_needs() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let mut signed = email_in("a", FolderRole::Inbox, 10);
    signed.authentication_results = Sensitive::new(vec![
        "spf=pass smtp.mailfrom=exemplo.example; dkim=pass".into(),
    ]);
    let page = page_of(
        FolderRole::Inbox,
        vec![signed, email_in("b", FolderRole::Inbox, 11)],
        "c1",
    );
    save_page(
        &mut mailbox.connection,
        account,
        &page,
        &[by_layer("a", Category::Importante)],
        at(13),
    )
    .unwrap();

    let stored = stored_emails(&mailbox.connection, account, &[id("b"), id("nao-existe")]).unwrap();
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].id, id("b"));
    assert_eq!(stored[0].body.expose(), "Corpo inventado");
    assert!(!format!("{:?}", stored[0]).contains("Corpo inventado"));

    let senders = important_senders(&mailbox.connection, account).unwrap();
    assert_eq!(senders.len(), 1);
    assert_eq!(senders[0].address.expose(), "loja@exemplo.example");
    assert_eq!(senders[0].authentication_results.expose().len(), 1);

    assert_eq!(
        waiting(&mailbox.connection, account).unwrap(),
        Waiting {
            pending: 1,
            stopped: 0
        }
    );
    stop_pending(&mailbox.connection, account).unwrap();
    assert_eq!(
        waiting(&mailbox.connection, account).unwrap(),
        Waiting {
            pending: 0,
            stopped: 1
        }
    );
}

/// An access code of layer 3 that leaves at `leaves_at`.
fn code(id: &str, leaves_at: OffsetDateTime) -> Classified {
    let mut code = by_layer(id, Category::Importante);
    code.decision.kind = EmailKind::ContaESeguranca;
    code.decision.code = true;
    code.leaves_at = Some(leaves_at);
    code
}

#[test]
fn a_code_needs_its_time_and_only_a_code_has_one() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    save_page(
        &mut mailbox.connection,
        account,
        &inbox_page(&[("a", 10)]),
        &[],
        at(13),
    )
    .unwrap();
    let mut no_time = code("a", at(14));
    no_time.leaves_at = None;
    let mut not_a_code = by_layer("a", Category::Importante);
    not_a_code.leaves_at = Some(at(14));

    for wrong in [no_time, not_a_code] {
        let result = save(&mut mailbox.connection, account, &[wrong], at(13));
        assert!(matches!(result, Err(StoreError::BadClassification)));
    }
}

#[test]
fn an_expired_code_leaves_once_and_only_from_the_inbox() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let page = inbox_page(&[("vence", 10), ("depois", 10), ("velho", 1)]);
    save_page(
        &mut mailbox.connection,
        account,
        &page,
        &[
            code("vence", at(14)),
            code("depois", at(20)),
            // Its time already passed when it was sorted.
            code("velho", at(2)),
        ],
        at(13),
    )
    .unwrap();

    // The old one went straight out, with no time left to keep.
    assert_eq!(shown(&mailbox, FolderRole::Promotions), 1);
    let old = classification_of(&mailbox.connection, account, &id("velho"))
        .unwrap()
        .unwrap();
    assert_eq!(old.leaves_at, None);
    assert_eq!(
        queue_expired_codes(&mut mailbox.connection, account, at(13)).unwrap(),
        0
    );
    assert_eq!(
        queue_expired_codes(&mut mailbox.connection, account, at(15)).unwrap(),
        1
    );
    assert_eq!(shown(&mailbox, FolderRole::Promotions), 2);
    assert_eq!(
        queue_expired_codes(&mut mailbox.connection, account, at(16)).unwrap(),
        0,
        "each code leaves once"
    );
    let left = classification_of(&mailbox.connection, account, &id("vence"))
        .unwrap()
        .unwrap();
    assert_eq!(left.leaves_at, None);
    let waiting = classification_of(&mailbox.connection, account, &id("depois"))
        .unwrap()
        .unwrap();
    assert_eq!(waiting.leaves_at, Some(at(20)));
}

#[test]
fn the_tokens_of_the_month_come_from_the_ais_classifications() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let page = inbox_page(&[("a", 10), ("b", 10), ("c", 10)]);
    save_page(
        &mut mailbox.connection,
        account,
        &page,
        &[
            by_ai("a", Category::PromocoesEAvisos),
            by_layer("b", Category::Importante),
        ],
        at(13),
    )
    .unwrap();
    save(
        &mut mailbox.connection,
        account,
        &[by_ai("c", Category::PromocoesEAvisos)],
        at(20),
    )
    .unwrap();

    let all = tokens_since(&mailbox.connection, account, at(1)).unwrap();
    assert_eq!(
        all,
        TokensUsed {
            input: 1800,
            output: 80,
            thinking: 0
        }
    );
    let late = tokens_since(&mailbox.connection, account, at(14)).unwrap();
    assert_eq!(late.input, 900);
    let none = tokens_since(&mailbox.connection, account, at(21)).unwrap();
    assert_eq!(none, TokensUsed::default());
}

#[test]
fn the_tally_counts_by_category_and_layer_without_any_text() {
    let mut mailbox = mailbox();
    let account = mailbox.account;
    let page = inbox_page(&[("a", 10), ("b", 10), ("c", 10), ("d", 10)]);
    let mut unusable = by_ai("d", Category::ValeUmaOlhada);
    unusable.decision.confidence = None;
    unusable.decision.layer = Layer::Ai;
    save_page(
        &mut mailbox.connection,
        account,
        &page,
        &[
            by_ai("a", Category::PromocoesEAvisos),
            by_ai("b", Category::PromocoesEAvisos),
            by_layer("c", Category::Importante),
            unusable,
        ],
        at(13),
    )
    .unwrap();

    let tally = tally(&mailbox.connection, account).unwrap();

    assert_eq!(
        tally,
        vec![
            Tally {
                category: Category::Importante,
                layer: Layer::Protected,
                emails: 1,
                unusable: 0,
                tokens: TokensUsed::default(),
            },
            Tally {
                category: Category::PromocoesEAvisos,
                layer: Layer::Ai,
                emails: 2,
                unusable: 0,
                tokens: TokensUsed {
                    input: 1800,
                    output: 80,
                    thinking: 0
                },
            },
            Tally {
                category: Category::ValeUmaOlhada,
                layer: Layer::Ai,
                emails: 1,
                unusable: 1,
                tokens: TokensUsed {
                    input: 900,
                    output: 40,
                    thinking: 0
                },
            },
        ]
    );
    assert!(!format!("{tally:?}").contains(REASON));
}
