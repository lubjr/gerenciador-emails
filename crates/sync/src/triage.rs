//! The triage in the sync: every new email of the inbox goes through the
//! layers, and the AI when they ask for it (RF06, Arq 6.1, 6.2, M3-13).
//!
//! The layers run on what the database holds: the known senders, the
//! lists and the local rules, read once per batch. The emails no layer
//! decides go to the AI, a few at a time and never in Vertex's batch mode.
//! What the triage could not finish stays pending in the inbox and is
//! tried again first in the next round:
//!
//! - the AI down or a 5xx: pending, and no more calls this round;
//! - a 429: wait as asked and try again, a few times; then pending;
//! - a refused credential (401, 403), or no AI at all: pending, without
//!   trying again this round;
//! - a 400 or 404, a wrong setting: the triage stops until the
//!   configuration changes, and no call is made while it is stopped.
//!
//! Nothing here logs, and the counts it gives hold no email text.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::StreamExt;
use futures_util::stream::FuturesUnordered;
use time::{Date, Month, Time, UtcOffset};
use triador_ai::config::Model;
use triador_ai::price::Price;
use triador_ai::{
    Classification, Classifier, ClassifyError, EmailKind, Fallback, Input, TokenUsage,
};
use triador_connector_api::{MessageDetails, MessageId, OffsetDateTime};
use triador_core::category::Category;
use triador_core::facts::{Authentication, EmailFacts, MailParts, Status};
use triador_core::triage::headers::Headers;
use triador_core::triage::lists::{Lists, SenderLists};
use triador_core::triage::local::{Local, LocalRules};
use triador_core::triage::protected::Protected;
use triador_core::triage::security::{KnownSenders, Security};
use triador_core::triage::{
    Cutoffs, Decision, Layer, Signal, Triage as Layers, decide_with_ai, run,
};
use triador_store::classifications::{self, AiUsage, Classified, StoredEmail};
use triador_store::lists::sender_lists;
use triador_store::local_rules::local_rules;
use triador_store::mirror::AccountId;
use triador_store::{Connection, StoreError};

use crate::queue::Sleep;

/// How the triage calls the AI. The values come from the configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TriageSettings {
    /// The most calls to the AI at the same time.
    pub concurrency: usize,
    /// How many times one email is sent after a 429, the first included.
    pub quota_tries: u32,
    /// The longest wait after a 429, whatever the provider asks.
    pub longest_wait: Duration,
    /// The wait after a 429 that names none.
    pub quota_wait: Duration,
    /// The AI's confidence an email needs to leave the inbox.
    pub cutoffs: Cutoffs,
    /// How long an access code stays in the inbox after it arrives (RN11).
    pub code_life: Duration,
    /// The most the AI may cost in a month, in US dollars, the first
    /// organization included (Arq 7.1, M3-16).
    pub monthly_cap_usd: f64,
    /// The model's price, for the month's cost.
    pub price: Price,
}

impl Default for TriageSettings {
    fn default() -> Self {
        Self {
            concurrency: 4,
            quota_tries: 3,
            longest_wait: Duration::from_secs(60),
            quota_wait: Duration::from_secs(5),
            cutoffs: Cutoffs::default(),
            code_life: Duration::from_secs(6 * 60 * 60),
            monthly_cap_usd: 2.0,
            price: Price::of(Model::default()),
        }
    }
}

/// No AI: only layers 1 to 5 decide, and the rest stays pending, as when
/// the app has no key in the vault.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoAi;

impl Classifier for NoAi {
    fn model(&self) -> &str {
        ""
    }

    async fn classify(&self, _input: &Input) -> Result<Classification, ClassifyError> {
        Err(ClassifyError::CredentialRefused)
    }
}

/// Why the triage stopped calling the AI.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AiStop {
    /// No AI: no key in the vault, or no settings for it.
    NoAi,
    /// The provider could not be reached, or answered 5xx.
    Unavailable,
    /// The credential was refused (401, 403).
    CredentialRefused,
    /// A wrong setting (400, 404): stopped until the configuration changes.
    Configuration,
}

/// The triage of the sync, with the AI `A` and the sleep `S` for the waits
/// after a 429.
pub struct Triage<A, S> {
    ai: Option<A>,
    sleeper: S,
    settings: TriageSettings,
    stop: Mutex<Option<AiStop>>,
    layers: bool,
    month: Mutex<MonthSpend>,
}

/// The month's spend on the AI, and when the cap comes back.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MonthSpend {
    /// US dollars spent this month, the calls of this round included.
    spent: f64,
    /// The first day of the next month, when the cap comes back.
    next: Option<Date>,
}

impl Default for MonthSpend {
    fn default() -> Self {
        Self {
            spent: 0.0,
            next: None,
        }
    }
}

impl<A, S> Triage<A, S> {
    /// A triage with layers 1 to 5 only, as when the app has no key in the
    /// vault or no settings for the AI.
    pub fn layers_only(sleeper: S, settings: TriageSettings) -> Self {
        Self {
            ai: None,
            sleeper,
            settings,
            stop: Mutex::new(Some(AiStop::NoAi)),
            layers: true,
            month: Mutex::new(MonthSpend::default()),
        }
    }

    /// A triage that sorts nothing: every new email stays pending in the
    /// inbox. Only the proof tool uses it, until it gets its own command
    /// for the triage (M3-17).
    pub fn keep_pending(sleeper: S) -> Self {
        Self {
            layers: false,
            ..Self::layers_only(sleeper, TriageSettings::default())
        }
    }
}

/// What the triage did, in counts only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TriageSummary {
    /// Emails a layer before the AI decided.
    pub by_layers: u32,
    /// Emails the AI decided.
    pub by_ai: u32,
    /// Answers the provider's filters blocked or that could not be used,
    /// sent to Vale uma olhada.
    pub fallbacks: u32,
    /// Of the fallbacks, the answers the provider's safety filters blocked.
    pub blocked: u32,
    /// Emails left pending.
    pub left_pending: u32,
    /// Tokens sent, in answers and spent thinking.
    pub tokens: u64,
    /// Emails that would have gone to the AI, sent to Vale uma olhada
    /// because the month's cost reached the cap (M3-16).
    pub capped: u32,
}

impl TriageSummary {
    pub(crate) fn add(&mut self, other: Self) {
        self.by_layers += other.by_layers;
        self.by_ai += other.by_ai;
        self.fallbacks += other.fallbacks;
        self.blocked += other.blocked;
        self.left_pending += other.left_pending;
        self.tokens += other.tokens;
        self.capped += other.capped;
    }
}

/// The classifications of a batch and what it did.
#[derive(Debug, Default)]
pub(crate) struct Sorted {
    pub(crate) classified: Vec<Classified>,
    pub(crate) summary: TriageSummary,
}

/// One email to sort: its ID and its facts.
pub(crate) struct ToSort {
    id: MessageId,
    received_at: OffsetDateTime,
    facts: EmailFacts,
}

impl ToSort {
    /// An email just read from the provider.
    pub(crate) fn from_details(email: &MessageDetails) -> Self {
        let (name, address) = match email.from.expose() {
            Some(sender) => (sender.name.as_str(), sender.address.as_str()),
            None => ("", ""),
        };
        let body = email.body.expose();
        let facts = EmailFacts::read(MailParts {
            sender_name: name,
            sender_address: address,
            subject: email.subject.expose(),
            body: &body.content,
            body_is_html: body.is_html,
            list_unsubscribe: email.list_unsubscribe.expose().as_deref(),
            precedence: email.precedence.expose().as_deref(),
            authentication_results: email.authentication_results.expose(),
        });
        Self {
            id: email.id.clone(),
            received_at: email.received_at,
            facts,
        }
    }

    /// An email the database keeps, such as a pending one.
    pub(crate) fn from_stored(email: &StoredEmail) -> Self {
        let facts = EmailFacts::read(MailParts {
            sender_name: email.sender_name.expose(),
            sender_address: email.sender_address.expose(),
            subject: email.subject.expose(),
            body: email.body.expose(),
            body_is_html: email.body_is_html,
            list_unsubscribe: email.list_unsubscribe.expose().as_deref(),
            precedence: email.precedence.expose().as_deref(),
            authentication_results: email.authentication_results.expose(),
        });
        Self {
            id: email.id.clone(),
            received_at: email.received_at,
            facts,
        }
    }
}

/// What the layers start from, read from the database: the known senders,
/// the lists and the local rules (Arq 6.1).
#[derive(Debug)]
pub(crate) struct Engine {
    known: KnownSenders,
    lists: SenderLists,
    rules: LocalRules,
}

impl Engine {
    /// The engine of `account` as the database is now. The known senders
    /// are those of the lists and those of an email kept in Importante that
    /// passed SPF and DKIM.
    pub(crate) fn load(connection: &Connection, account: AccountId) -> Result<Self, StoreError> {
        let lists = sender_lists(connection, account)?;
        let rules = local_rules(connection, account)?;
        let mut known = KnownSenders::new();
        lists.add_known(&mut known);
        for sender in classifications::important_senders(connection, account)? {
            let auth = Authentication::read(sender.authentication_results.expose());
            if auth.spf.status == Status::Pass && auth.dkim.status == Status::Pass {
                known.add(sender.name.expose(), sender.address.expose());
            }
        }
        Ok(Self {
            known,
            lists,
            rules,
        })
    }

    fn layers(&self, facts: &EmailFacts) -> Layers {
        let security = Security::new(&self.known);
        let protected = Protected::new();
        let lists = Lists::new(&self.lists, &protected);
        let local = Local::new(&self.rules);
        run(
            facts,
            &[&security, &lists, &protected, &Headers::new(), &local],
        )
    }
}

/// What one email's call to the AI came to.
enum Called {
    Answer(Classification),
    Pending,
    /// The month's cost reached the cap: no call was made.
    OverCap,
}

/// The reason kept with an email the cap sent to Vale uma olhada. The
/// person reads it, so it says nothing of cost (M3-16).
pub const CAPPED_REASON: &str = "Ficou em Vale uma olhada para você conferir.";

impl<A: Classifier + Sync, S: Sleep + Sync> Triage<A, S> {
    /// A triage that asks `ai` when the layers do not decide.
    pub fn new(ai: A, sleeper: S, settings: TriageSettings) -> Self {
        Self {
            ai: Some(ai),
            sleeper,
            settings,
            stop: Mutex::new(None),
            layers: true,
            month: Mutex::new(MonthSpend::default()),
        }
    }

    /// The settings the triage runs with.
    pub fn settings(&self) -> &TriageSettings {
        &self.settings
    }

    /// Why the AI is not being called, if it is not.
    pub fn stopped(&self) -> Option<AiStop> {
        *self
            .stop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn stop_with(&self, why: AiStop) {
        let mut stop = self
            .stop
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        // A wrong setting outlasts every other stop.
        if *stop != Some(AiStop::Configuration) && *stop != Some(AiStop::NoAi) {
            *stop = Some(why);
        }
    }

    /// Starts a round: the AI is called again, unless there is none or a
    /// configuration error still stops the triage of `account`, and the
    /// month's spend is read from the database. Call it before any sorting,
    /// as the app's round does; the proof tool calls it too.
    pub fn start_round(
        &self,
        connection: &Connection,
        account: AccountId,
        now: OffsetDateTime,
    ) -> Result<(), StoreError> {
        let stopped = classifications::waiting(connection, account)?.stopped > 0;
        {
            let mut stop = self
                .stop
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *stop = if self.ai.is_none() {
                Some(AiStop::NoAi)
            } else if stopped {
                Some(AiStop::Configuration)
            } else {
                None
            };
        }
        // The month's spend, read from the classifications kept, so it
        // survives a restart. The cap comes back on the first of the next
        // month, in UTC.
        let (start, next) = month_of(now);
        let used = classifications::tokens_since(connection, account, start)?;
        let spent = self.settings.price.cost(TokenUsage {
            input: used.input,
            output: used.output,
            thinking: used.thinking,
        });
        *self.month() = MonthSpend {
            spent,
            next: Some(next),
        };
        Ok(())
    }

    fn month(&self) -> std::sync::MutexGuard<'_, MonthSpend> {
        self.month
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// When the AI comes back, if the month's cost reached the cap: the
    /// first day of the next month.
    pub fn capped_until(&self) -> Option<Date> {
        let month = *self.month();
        (month.spent >= self.settings.monthly_cap_usd)
            .then_some(month.next)
            .flatten()
    }

    /// What the AI cost this month so far, in millionths of a US dollar.
    pub fn month_spend_micro_usd(&self) -> u64 {
        // The spend is small and never negative: the cast only rounds.
        (self.month().spent * 1_000_000.0).round().max(0.0) as u64
    }

    /// Ends a round: after a configuration error, every pending email of
    /// `account` stops until the configuration changes.
    pub fn finish_round(
        &self,
        connection: &Connection,
        account: AccountId,
    ) -> Result<(), StoreError> {
        if self.stopped() == Some(AiStop::Configuration) {
            classifications::stop_pending(connection, account)?;
        }
        Ok(())
    }

    /// Sorts `emails`: the layers first, then the AI for those no layer
    /// decides, up to the configured number at a time. An email the AI
    /// could not answer is left out, so it stays pending.
    pub(crate) async fn sort(&self, engine: &Engine, emails: Vec<ToSort>) -> Sorted {
        let mut sorted = Sorted::default();
        if !self.layers {
            sorted.summary.left_pending = u32::try_from(emails.len()).unwrap_or(u32::MAX);
            return sorted;
        }
        let mut asks = Vec::new();
        for email in emails {
            match engine.layers(&email.facts) {
                Layers::Decided(decision) => {
                    sorted.summary.by_layers += 1;
                    // An access code leaves the inbox some hours after it
                    // arrives (RN11).
                    let leaves_at = decision
                        .code
                        .then(|| email.received_at + self.settings.code_life);
                    sorted.classified.push(Classified {
                        email: email.id,
                        decision,
                        ai: None,
                        leaves_at,
                    });
                }
                Layers::NeedsAi(signals) => asks.push((email, signals)),
            }
        }
        let Some(ai) = &self.ai else {
            sorted.summary.left_pending += u32::try_from(asks.len()).unwrap_or(u32::MAX);
            return sorted;
        };
        let halted = AtomicBool::new(self.stopped().is_some());
        // Up to the configured number of calls at a time: a new one starts
        // each time one ends.
        let mut waiting = asks.iter().enumerate();
        let mut running = FuturesUnordered::new();
        let mut answers = Vec::with_capacity(asks.len());
        loop {
            while running.len() < self.settings.concurrency.max(1) {
                let Some((index, (email, signals))) = waiting.next() else {
                    break;
                };
                running.push(self.call(ai, index, email, signals, &halted));
            }
            match running.next().await {
                Some(answer) => answers.push(answer),
                None => break,
            }
        }
        answers.sort_by_key(|(index, _)| *index);
        for (index, called) in answers {
            let (email, signals) = &asks[index];
            let answer = match called {
                Called::Answer(answer) => answer,
                Called::Pending => {
                    sorted.summary.left_pending += 1;
                    continue;
                }
                Called::OverCap => {
                    // Never the quarantine: the person checks it (M3-16).
                    sorted.summary.capped += 1;
                    sorted.classified.push(Classified {
                        email: email.id.clone(),
                        decision: Decision {
                            category: Category::ValeUmaOlhada,
                            layer: Layer::CostCap,
                            confidence: None,
                            reason: CAPPED_REASON.to_owned(),
                            kind: EmailKind::Outro,
                            code: false,
                        },
                        ai: None,
                        leaves_at: None,
                    });
                    continue;
                }
            };
            let usage = answer.usage;
            if answer.fallback.is_some() {
                sorted.summary.fallbacks += 1;
            }
            if answer.fallback == Some(Fallback::Blocked) {
                sorted.summary.blocked += 1;
            }
            sorted.summary.by_ai += 1;
            sorted.summary.tokens += usage.input + usage.output + usage.thinking;
            let decision = decide_with_ai(answer.answer(), signals, self.settings.cutoffs);
            sorted.classified.push(Classified {
                email: email.id.clone(),
                decision,
                ai: Some(AiUsage {
                    model: ai.model().to_owned(),
                    input: usage.input,
                    output: usage.output,
                    thinking: usage.thinking,
                }),
                leaves_at: None,
            });
        }
        sorted
    }

    /// Asks the AI about one email, waiting and trying again after a 429.
    async fn call(
        &self,
        ai: &A,
        index: usize,
        email: &ToSort,
        signals: &[Signal],
        halted: &AtomicBool,
    ) -> (usize, Called) {
        (index, self.ask(ai, email, signals, halted).await)
    }

    async fn ask(&self, ai: &A, email: &ToSort, signals: &[Signal], halted: &AtomicBool) -> Called {
        let input = Input::from_facts(&email.facts).with_signals(signals.iter().map(Signal::text));
        let tries = self.settings.quota_tries.max(1);
        for attempt in 1..=tries {
            if halted.load(Ordering::SeqCst) {
                return Called::Pending;
            }
            if self.month().spent >= self.settings.monthly_cap_usd {
                return Called::OverCap;
            }
            match ai.classify(&input).await {
                Ok(answer) => {
                    self.month().spent += self.settings.price.cost(answer.usage);
                    return Called::Answer(answer);
                }
                Err(ClassifyError::QuotaExceeded { retry_after }) => {
                    if attempt == tries {
                        return Called::Pending;
                    }
                    let wait = retry_after
                        .unwrap_or(self.settings.quota_wait)
                        .min(self.settings.longest_wait);
                    self.sleeper.sleep(wait).await;
                }
                Err(error) => {
                    let why = if error.is_configuration() {
                        AiStop::Configuration
                    } else if matches!(error, ClassifyError::CredentialRefused) {
                        AiStop::CredentialRefused
                    } else {
                        AiStop::Unavailable
                    };
                    halted.store(true, Ordering::SeqCst);
                    self.stop_with(why);
                    return Called::Pending;
                }
            }
        }
        Called::Pending
    }
}

/// The first instant of the month of `now`, in UTC, and the first day of
/// the next month.
fn month_of(now: OffsetDateTime) -> (OffsetDateTime, Date) {
    let now = now.to_offset(UtcOffset::UTC);
    let first = Date::from_calendar_date(now.year(), now.month(), 1).unwrap_or(now.date());
    let next = match now.month() {
        Month::December => Date::from_calendar_date(now.year() + 1, Month::January, 1),
        month => Date::from_calendar_date(now.year(), month.next(), 1),
    }
    .unwrap_or(first);
    (first.with_time(Time::MIDNIGHT).assume_utc(), next)
}

/// Tries again every pending email of `account`, oldest first, once each:
/// what the triage decides goes in with its move, and the rest stays
/// pending for the next round. Call it between
/// [`Triage::start_round`] and [`Triage::finish_round`].
pub async fn retry_pending<A, S>(
    triage: &Triage<A, S>,
    connection: &mut Connection,
    account: AccountId,
    now: OffsetDateTime,
) -> Result<TriageSummary, StoreError>
where
    A: Classifier + Sync,
    S: Sleep + Sync,
{
    const BATCH: u32 = 50;
    let mut summary = TriageSummary::default();
    let pending = classifications::pending(connection, account, u32::MAX)?;
    for batch in pending.chunks(BATCH as usize) {
        let ids: Vec<MessageId> = batch.iter().map(|email| email.id.clone()).collect();
        let engine = Engine::load(connection, account)?;
        let emails = classifications::stored_emails(connection, account, &ids)?
            .iter()
            .map(ToSort::from_stored)
            .collect();
        let sorted = triage.sort(&engine, emails).await;
        classifications::save(connection, account, &sorted.classified, now)?;
        summary.add(sorted.summary);
    }
    Ok(summary)
}

#[cfg(test)]
mod tests;

/// A wait that never waits, for the tests.
#[cfg(test)]
pub(crate) struct NoSleep;

#[cfg(test)]
impl Sleep for NoSleep {
    async fn sleep(&self, _duration: Duration) {}
}

/// A triage that sorts nothing, for the tests of the reads.
#[cfg(test)]
pub(crate) fn untouched() -> Triage<NoAi, NoSleep> {
    Triage::keep_pending(NoSleep)
}
