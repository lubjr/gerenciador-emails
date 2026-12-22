//! The classifications and where each email's triage stands (M3-12, Arq
//! 6, 8).
//!
//! An email that arrives in the inbox waits for the triage. Its
//! classification goes in with the move it calls for, in one transaction,
//! and with the page that brought the email when the triage ran on it
//! before the page was saved: a crash never leaves a classification
//! without its move, nor a move without its classification (M2-09). A
//! classification that is kept is never redone here; reclassifying is
//! M4's.
//!
//! The reason may quote the email, so it is read back as [`Sensitive`] and
//! nothing here logs.

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use triador_connector_api::MessageId;
use triador_core::category::{Category, EmailKind};
use triador_core::sensitive::Sensitive;
use triador_core::triage::{Decision, Layer};

use crate::cipher::StoreError;
use crate::mirror::{AccountId, FolderRole, Page, PageSummary, apply_page_in, date_text};
use crate::queue::enqueue_move_in;

/// The model and the tokens of the AI call that decided (RF31).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AiUsage {
    /// The model that answered.
    pub model: String,
    /// Tokens sent.
    pub input: u64,
    /// Tokens of the answer.
    pub output: u64,
    /// Tokens the model spent thinking.
    pub thinking: u64,
}

/// The triage's decision about one email, ready to keep.
#[derive(Clone, Debug, PartialEq)]
pub struct Classified {
    /// The email at the provider.
    pub email: MessageId,
    /// What the triage decided. Its `Debug` keeps the reason out.
    pub decision: Decision,
    /// The call, when the AI decided. Required then, and only then.
    pub ai: Option<AiUsage>,
    /// When an access code leaves the inbox: its arrival plus the hours of
    /// the configuration (RN11, M3-14). Required for a code, and only for
    /// one.
    pub leaves_at: Option<OffsetDateTime>,
}

/// Where an email's triage stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TriageState {
    /// Waiting to be classified.
    Pending,
    /// Classified.
    Done,
    /// Waiting, but a configuration error keeps the AI from answering, so
    /// it is not tried again until the configuration changes.
    Stopped,
}

impl TriageState {
    const fn code(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Done => "done",
            Self::Stopped => "stopped",
        }
    }

    fn from_code(code: &str) -> Option<Self> {
        [Self::Pending, Self::Done, Self::Stopped]
            .into_iter()
            .find(|state| state.code() == code)
    }
}

/// An email waiting for the triage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingEmail {
    /// The email at the provider.
    pub id: MessageId,
    /// When it arrived.
    pub received_at: OffsetDateTime,
}

/// A classification as the database keeps it.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredClassification {
    /// The category.
    pub category: Category,
    /// The layer that decided.
    pub layer: Layer,
    /// How sure the AI was, when the AI decided.
    pub confidence: Option<f64>,
    /// The reason shown to the person, as plain text (RF11).
    pub reason: Sensitive<String>,
    /// The kind of email.
    pub kind: EmailKind,
    /// An access or verification code (RN11).
    pub code: bool,
    /// The call, when the AI decided.
    pub ai: Option<AiUsage>,
    /// When the access code leaves the inbox, while its move is not queued
    /// yet.
    pub leaves_at: Option<OffsetDateTime>,
    /// When it was kept.
    pub classified_at: OffsetDateTime,
}

/// What keeping some classifications did, in counts only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Recorded {
    /// Classifications kept.
    pub kept: u32,
    /// Emails that already had one. They are left as they were.
    pub already: u32,
    /// Moves queued.
    pub moves: u32,
}

/// The folder a category sends an email to from the inbox. Importante
/// stays in the inbox.
pub const fn destination(category: Category) -> Option<FolderRole> {
    match category {
        Category::Importante => None,
        Category::ValeUmaOlhada => Some(FolderRole::Look),
        Category::PromocoesEAvisos => Some(FolderRole::Promotions),
        Category::Perigosos => Some(FolderRole::Dangerous),
    }
}

/// Writes one page of a followed folder with its cursor, the
/// classifications of its emails and the moves they call for, in a single
/// transaction. An email of the page left out of `classified` stays
/// pending.
pub fn save_page(
    connection: &mut Connection,
    account: AccountId,
    page: &Page,
    classified: &[Classified],
    now: OffsetDateTime,
) -> Result<(PageSummary, Recorded), StoreError> {
    let transaction = connection.transaction()?;
    let summary = apply_page_in(&transaction, account, page)?;
    let recorded = record_in(&transaction, account, classified, now)?;
    transaction.commit()?;
    Ok((summary, recorded))
}

/// Keeps the classifications of emails already in the database, such as
/// pending ones, with the moves they call for, in a single transaction.
pub fn save(
    connection: &mut Connection,
    account: AccountId,
    classified: &[Classified],
    now: OffsetDateTime,
) -> Result<Recorded, StoreError> {
    let transaction = connection.transaction()?;
    let recorded = record_in(&transaction, account, classified, now)?;
    transaction.commit()?;
    Ok(recorded)
}

/// [`save`] inside a transaction the caller commits.
///
/// Each classification is kept and its email's triage is done. The move
/// goes in the queue only while the app still shows the email in the
/// inbox: one the person moved meanwhile stays where they put it. An email
/// that already has a classification keeps it, and gets no move. An access
/// code whose time already passed, such as an old one of the first
/// organization, goes straight to Promoções e avisos.
pub(crate) fn record_in(
    transaction: &Transaction<'_>,
    account: AccountId,
    classified: &[Classified],
    now: OffsetDateTime,
) -> Result<Recorded, StoreError> {
    let classified_at = date_text(now)?;
    let mut recorded = Recorded::default();
    for item in classified {
        let row = check(item)?;
        let (email, in_inbox): (i64, bool) = transaction
            .query_row(
                "SELECT e.id, e.outside_tracked = 0 AND f.role = 'inbox'
                 FROM emails e JOIN folders f ON f.id = e.shown_folder_id
                 WHERE e.account_id = ?1 AND e.provider_id = ?2",
                params![account.0, item.email.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::UnknownEmail)?;
        let expired = item.leaves_at.is_some_and(|leaves_at| leaves_at <= now);
        let leaves_at = item
            .leaves_at
            .filter(|_| !expired)
            .map(date_text)
            .transpose()?;
        let kept = transaction.execute(
            "INSERT INTO classifications (email_id, category, layer, confidence, reason, kind,
                 code, model, input_tokens, output_tokens, thinking_tokens, classified_at,
                 leaves_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)
             ON CONFLICT (email_id) DO NOTHING",
            params![
                email,
                row.category,
                row.layer,
                row.confidence,
                row.reason,
                row.kind,
                row.code,
                row.model,
                row.input,
                row.output,
                row.thinking,
                classified_at,
                leaves_at,
            ],
        )?;
        if kept == 0 {
            recorded.already += 1;
            continue;
        }
        recorded.kept += 1;
        transaction.execute("UPDATE emails SET triage = 'done' WHERE id = ?1", [email])?;
        let role = if expired && item.decision.category == Category::Importante {
            Some(FolderRole::Promotions)
        } else {
            destination(item.decision.category)
        };
        if let Some(role) = role
            && in_inbox
            && enqueue_move_in(transaction, account, &item.email, role, now)?.is_some()
        {
            recorded.moves += 1;
        }
    }
    Ok(recorded)
}

/// A classification's columns, checked.
struct Row<'a> {
    category: &'static str,
    layer: &'static str,
    confidence: Option<f64>,
    reason: &'a str,
    kind: &'static str,
    code: bool,
    model: Option<&'a str>,
    input: Option<i64>,
    output: Option<i64>,
    thinking: Option<i64>,
}

/// Refuses a classification the table would not take: the AI's call
/// without the AI, or the AI without its call, a confidence outside 0 to 1
/// or not from the AI, and the cost cap anywhere but Vale uma olhada.
fn check(item: &Classified) -> Result<Row<'_>, StoreError> {
    let decision = &item.decision;
    let by_ai = decision.layer == Layer::Ai;
    if by_ai != item.ai.is_some()
        || decision.code != item.leaves_at.is_some()
        || (decision.layer == Layer::CostCap && decision.category != Category::ValeUmaOlhada)
    {
        return Err(StoreError::BadClassification);
    }
    if let Some(confidence) = decision.confidence
        && (!by_ai || !(0.0..=1.0).contains(&confidence))
    {
        return Err(StoreError::BadClassification);
    }
    let tokens = |count: u64| i64::try_from(count).map_err(|_| StoreError::BadClassification);
    let ai = item.ai.as_ref();
    Ok(Row {
        category: decision.category.code(),
        layer: decision.layer.code(),
        confidence: decision.confidence,
        reason: &decision.reason,
        kind: decision.kind.code(),
        code: decision.code,
        model: ai.map(|ai| ai.model.as_str()),
        input: ai.map(|ai| tokens(ai.input)).transpose()?,
        output: ai.map(|ai| tokens(ai.output)).transpose()?,
        thinking: ai.map(|ai| tokens(ai.thinking)).transpose()?,
    })
}

/// Queues for Promoções e avisos every access code of `account` whose time
/// passed by `now` and that is still in the inbox, in Outlook and in the
/// app (RN11). A code the person moved elsewhere is not touched. Each code
/// leaves once: its time is cleared with the move, so one the person
/// brings back stays. Answers how many moves were queued.
pub fn queue_expired_codes(
    connection: &mut Connection,
    account: AccountId,
    now: OffsetDateTime,
) -> Result<u32, StoreError> {
    let transaction = connection.transaction()?;
    let expired: Vec<(i64, String)> = {
        let mut statement = transaction.prepare(
            "SELECT e.id, e.provider_id FROM classifications c
             JOIN emails e ON e.id = c.email_id
             JOIN folders shown ON shown.id = e.shown_folder_id
             JOIN folders outlook ON outlook.id = e.outlook_folder_id
             WHERE e.account_id = ?1 AND c.leaves_at IS NOT NULL AND c.leaves_at <= ?2
               AND e.outside_tracked = 0 AND shown.role = 'inbox' AND outlook.role = 'inbox'
             ORDER BY c.leaves_at, e.id",
        )?;
        let rows = statement.query_map(params![account.0, date_text(now)?], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        rows.collect::<Result<_, _>>()?
    };
    let mut queued = 0;
    for (email, id) in expired {
        if enqueue_move_in(
            &transaction,
            account,
            &MessageId::new(id),
            FolderRole::Promotions,
            now,
        )?
        .is_some()
        {
            queued += 1;
        }
        transaction.execute(
            "UPDATE classifications SET leaves_at = NULL WHERE email_id = ?1",
            [email],
        )?;
    }
    transaction.commit()?;
    Ok(queued)
}

/// Up to `limit` emails of `account` waiting for the triage, oldest first,
/// that the app still shows in the inbox.
pub fn pending(
    connection: &Connection,
    account: AccountId,
    limit: u32,
) -> Result<Vec<PendingEmail>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT e.provider_id, e.received_at FROM emails e
         JOIN folders f ON f.id = e.shown_folder_id
         WHERE e.account_id = ?1 AND e.triage = 'pending'
           AND e.outside_tracked = 0 AND f.role = 'inbox'
         ORDER BY e.received_at, e.id
         LIMIT ?2",
    )?;
    let rows = statement.query_map(params![account.0, limit], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    rows.map(|row| {
        let (id, received_at) = row?;
        Ok(PendingEmail {
            id: MessageId::new(id),
            received_at: OffsetDateTime::parse(&received_at, &Rfc3339)
                .map_err(|_| StoreError::BadDate)?,
        })
    })
    .collect()
}

/// What the database keeps of an email, for the triage to read again. Its
/// text is [`Sensitive`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredEmail {
    /// The email at the provider.
    pub id: MessageId,
    /// When it arrived.
    pub received_at: OffsetDateTime,
    /// The sender's display name, which can be empty.
    pub sender_name: Sensitive<String>,
    /// The sender's address.
    pub sender_address: Sensitive<String>,
    /// The subject.
    pub subject: Sensitive<String>,
    /// The body as the provider sent it.
    pub body: Sensitive<String>,
    /// Whether the body is HTML.
    pub body_is_html: bool,
    /// The `List-Unsubscribe` header, when there is one.
    pub list_unsubscribe: Sensitive<Option<String>>,
    /// The `Precedence` header, when there is one.
    pub precedence: Sensitive<Option<String>>,
    /// The `Authentication-Results` headers, in order.
    pub authentication_results: Sensitive<Vec<String>>,
}

/// The emails of `ids` as the database keeps them, in the same order. An
/// ID the database does not have is left out.
pub fn stored_emails(
    connection: &Connection,
    account: AccountId,
    ids: &[MessageId],
) -> Result<Vec<StoredEmail>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT e.sender_name, e.sender_address, e.subject, b.content, b.is_html,
                e.list_unsubscribe, e.precedence, e.authentication_results, e.received_at
         FROM emails e JOIN bodies b ON b.email_id = e.id
         WHERE e.account_id = ?1 AND e.provider_id = ?2",
    )?;
    let mut emails = Vec::with_capacity(ids.len());
    for id in ids {
        let row = statement
            .query_row(params![account.0, id.as_str()], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, bool>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, String>(7)?,
                    row.get::<_, String>(8)?,
                ))
            })
            .optional()?;
        let Some((name, address, subject, body, is_html, unsubscribe, precedence, results, at)) =
            row
        else {
            continue;
        };
        let results: Vec<String> =
            serde_json::from_str(&results).map_err(|_| StoreError::BadHeaders)?;
        emails.push(StoredEmail {
            id: id.clone(),
            received_at: OffsetDateTime::parse(&at, &Rfc3339).map_err(|_| StoreError::BadDate)?,
            sender_name: Sensitive::new(name),
            sender_address: Sensitive::new(address),
            subject: Sensitive::new(subject),
            body: Sensitive::new(body),
            body_is_html: is_html,
            list_unsubscribe: Sensitive::new(unsubscribe),
            precedence: Sensitive::new(precedence),
            authentication_results: Sensitive::new(results),
        });
    }
    Ok(emails)
}

/// A sender of an email the triage kept in Importante, with what its
/// authentication said, for the known senders of layer 1 (Arq 6.1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportantSender {
    /// The sender's display name, which can be empty.
    pub name: Sensitive<String>,
    /// The sender's address.
    pub address: Sensitive<String>,
    /// The `Authentication-Results` headers of that email.
    pub authentication_results: Sensitive<Vec<String>>,
}

/// The senders of the emails of `account` classified as Importante, once
/// per name, address and authentication.
pub fn important_senders(
    connection: &Connection,
    account: AccountId,
) -> Result<Vec<ImportantSender>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT DISTINCT e.sender_name, e.sender_address, e.authentication_results
         FROM classifications c JOIN emails e ON e.id = c.email_id
         WHERE e.account_id = ?1 AND c.category = 'importante'",
    )?;
    let rows = statement.query_map([account.0], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (name, address, results) = row?;
        let results: Vec<String> =
            serde_json::from_str(&results).map_err(|_| StoreError::BadHeaders)?;
        Ok(ImportantSender {
            name: Sensitive::new(name),
            address: Sensitive::new(address),
            authentication_results: Sensitive::new(results),
        })
    })
    .collect()
}

/// The tokens the AI's kept classifications used, in total.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TokensUsed {
    /// Tokens sent.
    pub input: u64,
    /// Tokens of the answers.
    pub output: u64,
    /// Tokens spent thinking.
    pub thinking: u64,
}

/// The tokens of the AI's classifications of `account` kept at or after
/// `since`, such as the start of the month, for the monthly cost (RF31,
/// M3-16). They are read from the classifications, so they survive a
/// restart of the app.
pub fn tokens_since(
    connection: &Connection,
    account: AccountId,
    since: OffsetDateTime,
) -> Result<TokensUsed, StoreError> {
    let (input, output, thinking): (i64, i64, i64) = connection.query_row(
        "SELECT coalesce(sum(c.input_tokens), 0), coalesce(sum(c.output_tokens), 0),
                coalesce(sum(c.thinking_tokens), 0)
         FROM classifications c JOIN emails e ON e.id = c.email_id
         WHERE e.account_id = ?1 AND c.layer = 'ia' AND c.classified_at >= ?2",
        params![account.0, date_text(since)?],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let count = |value: i64| u64::try_from(value).unwrap_or(0);
    Ok(TokensUsed {
        input: count(input),
        output: count(output),
        thinking: count(thinking),
    })
}

/// The kept classifications of one category and layer, in counts only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tally {
    /// The category the emails went to.
    pub category: Category,
    /// The layer that decided.
    pub layer: Layer,
    /// How many emails.
    pub emails: u64,
    /// Of them, the AI's answers that could not be used, blocked by the
    /// provider's filters or unreadable, so sent to Vale uma olhada.
    pub unusable: u64,
    /// The tokens of the AI's calls.
    pub tokens: TokensUsed,
}

/// The kept classifications of `account`, by category and layer, in
/// counts only: for the proof tool's report (M3-17). Nothing of an email
/// is read, not even the reason.
pub fn tally(connection: &Connection, account: AccountId) -> Result<Vec<Tally>, StoreError> {
    let mut statement = connection.prepare(
        "SELECT c.category, c.layer, count(*),
                count(*) FILTER (WHERE c.layer = 'ia' AND c.confidence IS NULL),
                coalesce(sum(c.input_tokens), 0), coalesce(sum(c.output_tokens), 0),
                coalesce(sum(c.thinking_tokens), 0)
         FROM classifications c JOIN emails e ON e.id = c.email_id
         WHERE e.account_id = ?1
         GROUP BY c.category, c.layer
         ORDER BY c.category, c.layer",
    )?;
    let rows = statement.query_map([account.0], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            [
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
                row.get::<_, i64>(6)?,
            ],
        ))
    })?;
    let count = |value: i64| u64::try_from(value).unwrap_or(0);
    let mut tallies = Vec::new();
    for row in rows {
        let (category, layer, [emails, unusable, input, output, thinking]) = row?;
        tallies.push(Tally {
            category: Category::from_code(&category).ok_or(StoreError::BadClassification)?,
            layer: Layer::from_code(&layer).ok_or(StoreError::BadClassification)?,
            emails: count(emails),
            unusable: count(unusable),
            tokens: TokensUsed {
                input: count(input),
                output: count(output),
                thinking: count(thinking),
            },
        });
    }
    Ok(tallies)
}

/// How many emails of an account wait for the triage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Waiting {
    /// Pending, still shown in the inbox.
    pub pending: u64,
    /// Stopped by a configuration error.
    pub stopped: u64,
}

/// How many emails of `account` wait for the triage.
pub fn waiting(connection: &Connection, account: AccountId) -> Result<Waiting, StoreError> {
    let (pending, stopped): (i64, i64) = connection.query_row(
        "SELECT
             count(*) FILTER (WHERE e.triage = 'pending' AND e.outside_tracked = 0
                              AND f.role = 'inbox'),
             count(*) FILTER (WHERE e.triage = 'stopped')
         FROM emails e JOIN folders f ON f.id = e.shown_folder_id
         WHERE e.account_id = ?1",
        [account.0],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(Waiting {
        pending: u64::try_from(pending).unwrap_or(0),
        stopped: u64::try_from(stopped).unwrap_or(0),
    })
}

/// Stops the triage of every pending email of `account` after a
/// configuration error, such as a model the region does not have. Answers
/// how many stopped.
pub fn stop_pending(connection: &Connection, account: AccountId) -> Result<u64, StoreError> {
    let changed = connection.execute(
        "UPDATE emails SET triage = 'stopped' WHERE account_id = ?1 AND triage = 'pending'",
        [account.0],
    )?;
    Ok(u64::try_from(changed).unwrap_or(0))
}

/// Puts the stopped emails of `account` back in the triage, once the
/// configuration changed. Answers how many.
pub fn resume_stopped(connection: &Connection, account: AccountId) -> Result<u64, StoreError> {
    let changed = connection.execute(
        "UPDATE emails SET triage = 'pending' WHERE account_id = ?1 AND triage = 'stopped'",
        [account.0],
    )?;
    Ok(u64::try_from(changed).unwrap_or(0))
}

/// Where the triage of `id` stands. `None` when the database does not have
/// the email, or the triage does not look at it.
pub fn state_of(
    connection: &Connection,
    account: AccountId,
    id: &MessageId,
) -> Result<Option<TriageState>, StoreError> {
    let code: Option<Option<String>> = connection
        .query_row(
            "SELECT triage FROM emails WHERE account_id = ?1 AND provider_id = ?2",
            params![account.0, id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    code.flatten()
        .map(|code| TriageState::from_code(&code).ok_or(StoreError::BadClassification))
        .transpose()
}

/// The classification of `id`, if it has one.
pub fn classification_of(
    connection: &Connection,
    account: AccountId,
    id: &MessageId,
) -> Result<Option<StoredClassification>, StoreError> {
    connection
        .query_row(
            "SELECT c.category, c.layer, c.confidence, c.reason, c.kind, c.code, c.model,
                    c.input_tokens, c.output_tokens, c.thinking_tokens, c.classified_at,
                    c.leaves_at
             FROM classifications c JOIN emails e ON e.id = c.email_id
             WHERE e.account_id = ?1 AND e.provider_id = ?2",
            params![account.0, id.as_str()],
            |row| {
                Ok((
                    (
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<f64>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, bool>(5)?,
                    ),
                    (
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<i64>>(7)?,
                        row.get::<_, Option<i64>>(8)?,
                        row.get::<_, Option<i64>>(9)?,
                        row.get::<_, String>(10)?,
                        row.get::<_, Option<String>>(11)?,
                    ),
                ))
            },
        )
        .optional()?
        .map(|(decision, call)| {
            let (category, layer, confidence, reason, kind, code) = decision;
            let (model, input, output, thinking, classified_at, leaves_at) = call;
            let count = |value: Option<i64>| {
                value
                    .and_then(|value| u64::try_from(value).ok())
                    .ok_or(StoreError::BadClassification)
            };
            let ai = model
                .map(|model| {
                    Ok::<_, StoreError>(AiUsage {
                        model,
                        input: count(input)?,
                        output: count(output)?,
                        thinking: count(thinking)?,
                    })
                })
                .transpose()?;
            Ok(StoredClassification {
                category: Category::from_code(&category).ok_or(StoreError::BadClassification)?,
                layer: Layer::from_code(&layer).ok_or(StoreError::BadClassification)?,
                confidence,
                reason: Sensitive::new(reason),
                kind: EmailKind::from_code(&kind).ok_or(StoreError::BadClassification)?,
                code,
                ai,
                leaves_at: leaves_at
                    .map(|date| OffsetDateTime::parse(&date, &Rfc3339))
                    .transpose()
                    .map_err(|_| StoreError::BadDate)?,
                classified_at: OffsetDateTime::parse(&classified_at, &Rfc3339)
                    .map_err(|_| StoreError::BadDate)?,
            })
        })
        .transpose()
}

#[cfg(test)]
mod tests;
