//! The proof's commands on the mirror, for any mail connector, so the
//! tests run them on an invented mailbox. Every line they print is counts,
//! times, dates and the folders' names: never a subject, sender or body.

use std::collections::HashSet;
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use time::{Date, Time, UtcOffset};
use triador_ai::{Classifier, TokenUsage};
use triador_connector_api::{
    ConnectorError, FolderId, MailConnector, MessageChange, MessageId, OffsetDateTime,
};
use triador_connector_outlook::auth::RefreshTokenVault;
use triador_core::category::Category;
use triador_core::triage::Layer;
use triador_store::classifications::{self, Tally, TokensUsed};
use triador_store::first_organization::{self, OrganizationState, Progress};
use triador_store::mirror::{self, AccountId, FolderRole};
use triador_store::{Connection, KeyVault, StoreError, delete_database, queue};
use triador_sync::first_organization::organize;
use triador_sync::folders::{FolderNames, prepare_folders};
use triador_sync::queue::{QueueSummary, Sleep, run_queue};
use triador_sync::round::{SyncError, sync_folders};
use triador_sync::schedule::RuntimeClock;
use triador_sync::triage::{AiStop, NoAi, Triage, TriageSettings, TriageSummary, retry_pending};

/// The most delta pages read for one folder's count, so a loop on a bad
/// link ends.
const MAX_PAGES: u32 = 1000;

/// The mirror of one account, open.
pub struct Mirror<'a, C> {
    pub connector: &'a C,
    pub connection: &'a mut Connection,
    pub account: AccountId,
    pub names: &'a FolderNames,
}

/// Prints the first organization's progress while it runs, and pauses it
/// when the owner asks, from its own connection to the database.
pub struct Watcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Starts looking every `every`. A pause asked in `pause` takes effect
    /// after the page in progress, as the app's pause will.
    pub fn start(
        connection: Connection,
        account: AccountId,
        pause: Arc<AtomicBool>,
        mut out: Box<dyn Write + Send>,
        every: Duration,
    ) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::spawn(move || {
            let mut last = None;
            while !stopped.load(Ordering::SeqCst) {
                let Ok(Some(progress)) = first_organization::progress(&connection, account) else {
                    // Not started yet: a pause asked now waits for it.
                    std::thread::sleep(every);
                    continue;
                };
                let now = (progress.done, progress.total);
                if last != Some(now) {
                    let _ = writeln!(out, "  {} de {} e-mail(s)", now.0, now.1);
                    last = Some(now);
                }
                if progress.state == OrganizationState::Running
                    && pause.swap(false, Ordering::SeqCst)
                {
                    let _ = match first_organization::pause(&connection, account) {
                        Ok(()) => writeln!(
                            out,
                            "Pausa pedida: a organização para depois da página em andamento."
                        ),
                        Err(error) => writeln!(out, "Não deu para pausar: {error}"),
                    };
                }
                std::thread::sleep(every);
            }
        });
        Self {
            stop,
            thread: Some(thread),
        }
    }

    /// Stops looking and waits for the last line.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Runs the first organization, or goes on with a paused one when
/// `resume`, then the moves it queued.
pub async fn organize_command<C: MailConnector, S: Sleep>(
    mirror: Mirror<'_, C>,
    sleeper: &S,
    days: u32,
    now: OffsetDateTime,
    resume: bool,
    watch: &dyn Fn() -> Result<Watcher, String>,
    out: &mut dyn Write,
) -> Result<bool, String> {
    prepare_folders(
        mirror.connector,
        mirror.connection,
        mirror.account,
        mirror.names,
    )
    .await
    .map_err(explain_sync)?;
    let progress = first_organization::progress(mirror.connection, mirror.account).map_err(db)?;
    match (resume, progress) {
        (_, Some(progress)) if progress.state == OrganizationState::Finished => {
            let _ = writeln!(
                out,
                "A primeira organização já terminou: {} de {} e-mail(s).",
                progress.done, progress.total
            );
            return Ok(true);
        }
        (false, Some(progress)) if progress.state == OrganizationState::Paused => {
            let _ = writeln!(
                out,
                "A primeira organização está pausada em {} de {} e-mail(s).\n\
                 Para seguir, rode: prova-espelho retomar --conta <endereço>",
                progress.done, progress.total
            );
            return Ok(true);
        }
        (true, None) => {
            let _ = writeln!(
                out,
                "A primeira organização ainda não começou.\n\
                 Rode: prova-espelho organizar --conta <endereço>"
            );
            return Ok(false);
        }
        (true, Some(progress)) if progress.state == OrganizationState::Paused => {
            first_organization::resume(mirror.connection, mirror.account).map_err(db)?;
        }
        _ => {}
    }
    let _ = writeln!(
        out,
        "Organizando a Caixa de Entrada desde {}. Para pausar, digite P e aperte Enter.",
        day_of(progress.map_or(now - days_back(days), |progress| progress.since))
    );
    let watcher = watch()?;
    let started = Instant::now();
    // The triage has its own command, triar (M3-17): here nothing is
    // sorted and every email stays pending for it.
    let triage = Triage::<NoAi, _>::keep_pending(RuntimeClock);
    let result = organize(
        mirror.connector,
        &triage,
        mirror.connection,
        mirror.account,
        now,
        days,
    )
    .await;
    watcher.stop();
    let run = result.map_err(explain_sync)?;
    let _ = writeln!(
        out,
        "- primeira organização: {}, {} de {} e-mail(s), {} página(s), {} movimento(s) para \
         a fila, {} e-mail(s) com detalhes que falharam, {:.1} s",
        state_word(run.progress.state),
        run.progress.done,
        run.progress.total,
        run.pages,
        run.queued_moves,
        run.failed_details,
        started.elapsed().as_secs_f64()
    );
    let queue = run_queue(
        mirror.connector,
        sleeper,
        mirror.connection,
        mirror.account,
        now,
    )
    .await
    .map_err(explain_sync)?;
    let _ = writeln!(out, "{}", queue_line(&queue));
    if run.progress.state == OrganizationState::Paused {
        let _ = writeln!(
            out,
            "Pausada. Para seguir, rode: prova-espelho retomar --conta <endereço>"
        );
    }
    Ok(true)
}

/// One sync round, as the app runs it after the first organization
/// started: every followed folder read by delta, then the queue.
pub async fn sync_command<C: MailConnector, S: Sleep>(
    mirror: Mirror<'_, C>,
    sleeper: &S,
    now: OffsetDateTime,
    out: &mut dyn Write,
) -> Result<bool, String> {
    prepare_folders(
        mirror.connector,
        mirror.connection,
        mirror.account,
        mirror.names,
    )
    .await
    .map_err(explain_sync)?;
    let Some(progress) =
        first_organization::progress(mirror.connection, mirror.account).map_err(db)?
    else {
        let _ = writeln!(
            out,
            "A primeira organização ainda não começou, e a rodada lê só a partir dela.\n\
             Rode antes: prova-espelho organizar --conta <endereço>"
        );
        return Ok(false);
    };
    let started = Instant::now();
    let triage = Triage::<NoAi, _>::keep_pending(RuntimeClock);
    let summary = sync_folders(
        mirror.connector,
        &triage,
        mirror.connection,
        mirror.account,
        Some(progress.since),
        now,
    )
    .await
    .map_err(explain_sync)?;
    for (role, folder) in &summary.folders {
        let _ = writeln!(
            out,
            "- {}: {} página(s), {} novo(s), {} mudaram de pasta, {} saíram das pastas \
             acompanhadas, {} ignorado(s), {} com detalhes que falharam{}",
            label(*role, mirror.names),
            folder.pages,
            folder.added,
            folder.moved,
            folder.left,
            folder.unknown,
            folder.failed_details,
            if folder.read_again {
                ", lida de novo do começo"
            } else {
                ""
            }
        );
    }
    if summary.inbox_left_to_first_organization {
        let _ = writeln!(
            out,
            "- {}: fica com a primeira organização, que está em andamento",
            label(FolderRole::Inbox, mirror.names)
        );
    }
    for role in &summary.gone {
        let _ = writeln!(
            out,
            "- {}: a pasta não existe mais no Outlook",
            label(*role, mirror.names)
        );
    }
    for role in &summary.not_set_up {
        let _ = writeln!(
            out,
            "- {}: ainda sem pasta no banco",
            label(*role, mirror.names)
        );
    }
    let queue = run_queue(
        mirror.connector,
        sleeper,
        mirror.connection,
        mirror.account,
        now,
    )
    .await
    .map_err(explain_sync)?;
    let _ = writeln!(out, "{}", queue_line(&queue));
    let _ = writeln!(
        out,
        "Rodada feita em {:.1} s.",
        started.elapsed().as_secs_f64()
    );
    Ok(true)
}

/// How many emails, leaving the inbox, the pause before the moves lists.
const LISTED_BEFORE_MOVES: u32 = 10;

/// The triage, as the app's round runs it, on the test account: the
/// emails that wait in the inbox, those stopped by a wrong setting once
/// more, then a read of every followed folder, sorting the inbox's new
/// emails, and the moves. With `wait`, it stops before the moves, so the
/// owner can move an email by hand and see that the app leaves it where
/// they put it. Every line is counts, times and the folders' names.
pub async fn triage_command<C, A, S>(
    mirror: Mirror<'_, C>,
    triage: &Triage<A, S>,
    sleeper: &S,
    now: OffsetDateTime,
    wait: Option<&mut dyn BufRead>,
    out: &mut dyn Write,
) -> Result<bool, String>
where
    C: MailConnector,
    A: Classifier + Sync,
    S: Sleep + Sync,
{
    prepare_folders(
        mirror.connector,
        mirror.connection,
        mirror.account,
        mirror.names,
    )
    .await
    .map_err(explain_sync)?;
    let Some(progress) =
        first_organization::progress(mirror.connection, mirror.account).map_err(db)?
    else {
        let _ = writeln!(
            out,
            "A primeira organização ainda não começou, e a triagem lê só a partir dela.\n\
             Rode antes: prova-espelho organizar --conta <endereço>"
        );
        return Ok(false);
    };
    let started = Instant::now();
    // Running triar is the owner's sign that the configuration was fixed.
    let resumed = classifications::resume_stopped(mirror.connection, mirror.account).map_err(db)?;
    triage
        .start_round(mirror.connection, mirror.account, now)
        .map_err(db)?;
    let spent_before = triage.month_spend_micro_usd();
    let mut summary = retry_pending(triage, mirror.connection, mirror.account, now)
        .await
        .map_err(db)?;
    let read = sync_folders(
        mirror.connector,
        triage,
        mirror.connection,
        mirror.account,
        Some(progress.since),
        now,
    )
    .await;
    // A configuration error stops the pending emails even when the read
    // then failed.
    triage
        .finish_round(mirror.connection, mirror.account)
        .map_err(db)?;
    summary_add(&mut summary, read.map_err(explain_sync)?.triage);
    if resumed > 0 {
        let _ = writeln!(
            out,
            "- {resumed} e-mail(s) parados por configuração voltaram para a triagem"
        );
    }
    let _ = writeln!(out, "{}", triage_line(&summary));
    let spent = triage.month_spend_micro_usd();
    let settings = triage.settings();
    let _ = writeln!(
        out,
        "- custo estimado da IA: {} nesta rodada, {} no mês, teto de {} por mês",
        dollars(spent.saturating_sub(spent_before) as f64 / 1e6),
        dollars(spent as f64 / 1e6),
        dollars(settings.monthly_cap_usd)
    );
    if let Some(until) = triage.capped_until() {
        let _ = writeln!(
            out,
            "- o teto do mês foi atingido: até {until}, o que precisaria da IA vai para {}",
            mirror.names.look
        );
    }
    if let Some(why) = triage.stopped() {
        let _ = writeln!(out, "- {}", stop_line(why));
    }
    if let Some(input) = wait {
        wait_before_moves(&mirror, input, out)?;
    }
    let queue = run_queue(
        mirror.connector,
        sleeper,
        mirror.connection,
        mirror.account,
        now,
    )
    .await
    .map_err(explain_sync)?;
    let _ = writeln!(out, "{}", queue_line(&queue));
    let waiting = classifications::waiting(mirror.connection, mirror.account).map_err(db)?;
    let _ = writeln!(
        out,
        "- esperando a triagem: {} na Caixa de Entrada, {} parados por configuração",
        waiting.pending, waiting.stopped
    );
    let _ = writeln!(
        out,
        "Triagem feita em {:.1} s. Para ver os números, rode: prova-espelho relatorio --conta \
         <endereço>",
        started.elapsed().as_secs_f64()
    );
    Ok(true)
}

fn summary_add(summary: &mut TriageSummary, other: TriageSummary) {
    summary.by_layers += other.by_layers;
    summary.by_ai += other.by_ai;
    summary.fallbacks += other.fallbacks;
    summary.blocked += other.blocked;
    summary.left_pending += other.left_pending;
    summary.tokens += other.tokens;
    summary.capped += other.capped;
}

fn triage_line(summary: &TriageSummary) -> String {
    format!(
        "- triagem: {} decidido(s) pelas camadas 1 a 5, {} pela IA ({} bloqueado(s) pelo filtro \
         de segurança, {} resposta(s) ilegível(is)), {} pelo teto de custo, {} ficaram \
         esperando; {} token(s)",
        summary.by_layers,
        summary.by_ai,
        summary.blocked,
        summary.fallbacks.saturating_sub(summary.blocked),
        summary.capped,
        summary.left_pending,
        summary.tokens
    )
}

fn stop_line(why: AiStop) -> &'static str {
    match why {
        AiStop::NoAi => "a triagem rodou sem a IA",
        AiStop::Unavailable => {
            "a IA não respondeu; os e-mails que dependem dela ficaram esperando. Rode de novo \
             daqui a pouco"
        }
        AiStop::CredentialRefused => {
            "o Google recusou o token de acesso. Gere outro (ele vale uma hora) e rode de novo"
        }
        AiStop::Configuration => {
            "o Google recusou o projeto, a região ou o modelo da configuração. Os e-mails ficaram \
             parados; corrija a parte \"ai\" do arquivo e rode o triar de novo"
        }
    }
}

/// Lists, by arrival time, the emails about to leave the inbox, and waits
/// for Enter. Nothing else of an email is shown.
fn wait_before_moves<C>(
    mirror: &Mirror<'_, C>,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<(), String> {
    let mut destinations = Vec::new();
    for role in [
        FolderRole::Look,
        FolderRole::Promotions,
        FolderRole::Dangerous,
    ] {
        if let Some(folder) = mirror::folder(mirror.connection, mirror.account, role).map_err(db)? {
            destinations.push((folder, role));
        }
    }
    let moves = queue::pending_moves(mirror.connection, mirror.account, u32::MAX).map_err(db)?;
    let leaving: Vec<(MessageId, FolderRole)> = moves
        .iter()
        // The triage's moves all leave the inbox.
        .filter(|pending| pending.place == queue::ProviderPlace::Origin)
        .filter_map(|pending| {
            destinations
                .iter()
                .find(|(folder, _)| folder == &pending.destination)
                .map(|(_, role)| (pending.email.clone(), *role))
        })
        .collect();
    let total = leaving.len();
    let listed: Vec<_> = leaving
        .into_iter()
        .take(LISTED_BEFORE_MOVES as usize)
        .collect();
    let ids: Vec<MessageId> = listed.iter().map(|(id, _)| id.clone()).collect();
    let received =
        classifications::stored_emails(mirror.connection, mirror.account, &ids).map_err(db)?;
    let (offset, zone) = match UtcOffset::current_local_offset() {
        Ok(offset) => (offset, "horário deste computador"),
        Err(_) => (UtcOffset::UTC, "UTC"),
    };
    let _ = writeln!(
        out,
        "Parado antes de mover. {total} e-mail(s) vão sair da Caixa de Entrada; no Outlook, \
         eles ainda estão lá."
    );
    if total > 0 {
        let _ = writeln!(out, "Recebidos em ({zone}):");
        for (id, role) in &listed {
            if let Some(email) = received.iter().find(|email| &email.id == id) {
                let _ = writeln!(
                    out,
                    "  {} -> {}",
                    day_of(email.received_at.to_offset(offset)),
                    label(*role, mirror.names)
                );
            }
        }
        if total > listed.len() {
            let _ = writeln!(out, "  e mais {}", total - listed.len());
        }
        let _ = writeln!(
            out,
            "No Outlook, mova à mão um desses e-mails para outra pasta (por exemplo, Arquivo \
             morto). Depois aperte Enter: o app move os outros e deve deixar o seu onde você o \
             pôs."
        );
    } else {
        let _ = writeln!(out, "Aperte Enter para seguir.");
    }
    let _ = out.flush();
    let mut line = String::new();
    let _ = input.read_line(&mut line);
    Ok(())
}

/// Holds each followed folder of the database against the mailbox, over
/// the days of the first organization: how many emails the database has,
/// how many Outlook counts (`$count`) and how many a first delta read from
/// the start brings as new. It changes nothing, in the database or in the
/// mailbox.
pub async fn report<C: MailConnector>(
    mirror: Mirror<'_, C>,
    settings: &TriageSettings,
    now: OffsetDateTime,
    out: &mut dyn Write,
) -> Result<bool, String> {
    let _ = writeln!(out, "Relatório da prova do espelho");
    let _ = writeln!(out, "- conta: é a conta de teste");
    let Some(progress) =
        first_organization::progress(mirror.connection, mirror.account).map_err(db)?
    else {
        let _ = writeln!(
            out,
            "- primeira organização: ainda não começou.\n\
             Rode antes: prova-espelho organizar --conta <endereço>"
        );
        return Ok(false);
    };
    let since = progress.since;
    let _ = writeln!(out, "{}", progress_line(&progress));
    let pending = queue::pending_count(mirror.connection, mirror.account).map_err(db)?;
    let _ = writeln!(out, "- fila: {pending} movimento(s) pendente(s)");
    let _ = writeln!(
        out,
        "Por pasta, e-mails recebidos desde {} (UTC):",
        day_of(since)
    );
    let counts = mirror::count_by_provider_folder_since(mirror.connection, mirror.account, since)
        .map_err(db)?;
    let mut all_read = true;
    for (role, in_database) in counts {
        let name = label(role, mirror.names);
        let Some(folder) = mirror::folder(mirror.connection, mirror.account, role).map_err(db)?
        else {
            let _ = writeln!(out, "- {name}: ainda sem pasta no banco");
            continue;
        };
        let started = Instant::now();
        let outlook = mirror.connector.count_since(&folder, since).await;
        let delta = first_delta_count(mirror.connector, &folder, since).await;
        let took = started.elapsed().as_secs_f64();
        match (outlook, delta) {
            (Ok(outlook), Ok(delta)) => {
                let verdict = if in_database == outlook && outlook == delta {
                    "confere"
                } else {
                    "não confere"
                };
                let _ = writeln!(
                    out,
                    "- {name}: banco {in_database}, Outlook {outlook}, primeira delta \
                     {delta} nova(s); {verdict}; {took:.1} s"
                );
            }
            (Err(error), _) | (_, Err(error)) => {
                all_read = false;
                let _ = writeln!(
                    out,
                    "- {name}: banco {in_database}; erro ao contar no Outlook: {}",
                    explain_connector(&error)
                );
            }
        }
    }
    if progress.state != OrganizationState::Finished {
        let _ = writeln!(
            out,
            "A {} só confere quando a primeira organização terminar.",
            label(FolderRole::Inbox, mirror.names)
        );
    }
    triage_report(&mirror, settings, now, out)?;
    Ok(all_read)
}

/// The triage, from the classifications kept: by category and by layer,
/// the AI's share, its unusable answers, tokens and cost, and what waits.
/// Counts only: never a subject, sender or reason.
fn triage_report<C>(
    mirror: &Mirror<'_, C>,
    settings: &TriageSettings,
    now: OffsetDateTime,
    out: &mut dyn Write,
) -> Result<(), String> {
    let tally = classifications::tally(mirror.connection, mirror.account).map_err(db)?;
    let total: u64 = tally.iter().map(|row| row.emails).sum();
    let _ = writeln!(out, "Triagem: {total} e-mail(s) classificado(s)");
    for category in Category::ALL {
        let rows: Vec<&Tally> = tally
            .iter()
            .filter(|row| row.category == category)
            .collect();
        let count: u64 = rows.iter().map(|row| row.emails).sum();
        let layers: Vec<String> = rows
            .iter()
            .map(|row| format!("{} {}", layer_name(row.layer), row.emails))
            .collect();
        let _ = writeln!(
            out,
            "- {}: {count}{}",
            category_label(category, mirror.names),
            if layers.is_empty() {
                String::new()
            } else {
                format!(" ({})", layers.join(", "))
            }
        );
    }
    let mut by_layer = std::collections::BTreeMap::new();
    for row in &tally {
        *by_layer.entry(row.layer).or_insert(0u64) += row.emails;
    }
    let layers: Vec<String> = by_layer
        .iter()
        .map(|(layer, count)| format!("{} {count}", layer_name(*layer)))
        .collect();
    let _ = writeln!(
        out,
        "- por camada: {}",
        if layers.is_empty() {
            "nenhum".to_owned()
        } else {
            layers.join(", ")
        }
    );
    let ai: Vec<&Tally> = tally.iter().filter(|row| row.layer == Layer::Ai).collect();
    let reached: u64 = ai.iter().map(|row| row.emails).sum();
    let unusable: u64 = ai.iter().map(|row| row.unusable).sum();
    let tokens = ai
        .iter()
        .fold(TokensUsed::default(), |sum, row| TokensUsed {
            input: sum.input + row.tokens.input,
            output: sum.output + row.tokens.output,
            thinking: sum.thinking + row.tokens.thinking,
        });
    let share = if total == 0 {
        0.0
    } else {
        reached as f64 * 100.0 / total as f64
    };
    let _ = writeln!(
        out,
        "- chegaram à IA: {reached} ({share:.0}%), {unusable} resposta(s) sem uso (bloqueio do \
         filtro de segurança ou resposta ilegível), foram para {}",
        mirror.names.look
    );
    let _ = writeln!(
        out,
        "- tokens: {} de entrada, {} de saída, {} de raciocínio",
        tokens.input, tokens.output, tokens.thinking
    );
    let month = classifications::tokens_since(mirror.connection, mirror.account, month_start(now))
        .map_err(db)?;
    let _ = writeln!(
        out,
        "- custo estimado da IA: {} no total, {} no mês, teto de {} por mês (US$ {} e US$ {} \
         por milhão de tokens de entrada e de saída)",
        dollars(settings.price.cost(usage(tokens))),
        dollars(settings.price.cost(usage(month))),
        dollars(settings.monthly_cap_usd),
        settings.price.input,
        settings.price.output
    );
    let waiting = classifications::waiting(mirror.connection, mirror.account).map_err(db)?;
    let _ = writeln!(
        out,
        "- esperando a triagem: {} na Caixa de Entrada, {} parados por configuração",
        waiting.pending, waiting.stopped
    );
    Ok(())
}

fn usage(tokens: TokensUsed) -> TokenUsage {
    TokenUsage {
        input: tokens.input,
        output: tokens.output,
        thinking: tokens.thinking,
    }
}

/// The first instant of `now`'s month, in UTC, as the cost cap counts it.
fn month_start(now: OffsetDateTime) -> OffsetDateTime {
    let now = now.to_offset(UtcOffset::UTC);
    let first = Date::from_calendar_date(now.year(), now.month(), 1).unwrap_or(now.date());
    first.with_time(Time::MIDNIGHT).assume_utc()
}

/// Where each category puts an email.
fn category_label(category: Category, names: &FolderNames) -> String {
    match category {
        Category::Importante => "Importante, fica na Caixa de Entrada".into(),
        Category::ValeUmaOlhada => names.look.clone(),
        Category::PromocoesEAvisos => names.promotions.clone(),
        Category::Perigosos => names.dangerous.clone(),
    }
}

fn layer_name(layer: Layer) -> &'static str {
    match layer {
        Layer::Security => "segurança",
        Layer::Lists => "listas",
        Layer::Protected => "assuntos protegidos",
        Layer::Headers => "cabeçalho",
        Layer::LocalRules => "regras locais",
        Layer::Ai => "IA",
        Layer::CostCap => "teto de custo",
    }
}

fn dollars(value: f64) -> String {
    format!("US$ {value:.4}")
}

/// How many emails a delta read from the start, over the same days, brings
/// as new in `folder`. Nothing is saved: the stored cursor stays as it is.
async fn first_delta_count<C: MailConnector>(
    connector: &C,
    folder: &FolderId,
    since: OffsetDateTime,
) -> Result<u64, ConnectorError> {
    let mut seen = HashSet::new();
    let mut cursor = None;
    for _ in 0..MAX_PAGES {
        let page = connector
            .read_changes(folder, cursor.as_ref(), cursor.is_none().then_some(since))
            .await?;
        for change in page.changes {
            match change {
                MessageChange::Present { id, folder: at } if &at == folder => {
                    seen.insert(id);
                }
                MessageChange::Present { id, .. } | MessageChange::Removed { id } => {
                    seen.remove(&id);
                }
            }
        }
        if !page.has_more {
            return Ok(u64::try_from(seen.len()).unwrap_or(u64::MAX));
        }
        cursor = Some(page.cursor);
    }
    Err(ConnectorError::Unexpected(format!(
        "parei depois de {MAX_PAGES} páginas"
    )))
}

/// Deletes the database, its key and the saved sign-in from this computer,
/// after the owner types "sim". The mailbox is not touched.
pub fn clean(
    database: &Path,
    key_vault: &KeyVault,
    token_vault: &RefreshTokenVault,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> Result<bool, String> {
    let _ = writeln!(
        out,
        "Isso apaga deste computador o banco do Triador, a chave do banco e o login guardado.\n\
         Nada muda no Outlook. O app e a prova vão pedir login de novo.\n\
         Para seguir, digite sim e aperte Enter."
    );
    let _ = out.flush();
    let mut answer = String::new();
    let _ = input.read_line(&mut answer);
    if !answer.trim().eq_ignore_ascii_case("sim") {
        let _ = writeln!(out, "Nada foi apagado.");
        return Ok(false);
    }
    delete_database(database, key_vault).map_err(db)?;
    token_vault
        .forget()
        .map_err(|error| format!("O banco foi apagado, mas o login não: {error}"))?;
    let _ = writeln!(
        out,
        "Apagados: o banco, a chave do banco e o login guardado."
    );
    Ok(true)
}

/// The folder's name as the owner sees it in Outlook.
pub fn label(role: FolderRole, names: &FolderNames) -> String {
    match role {
        FolderRole::Inbox => "Caixa de Entrada".into(),
        FolderRole::DeletedItems => "Itens Excluídos".into(),
        FolderRole::Look => names.look.clone(),
        FolderRole::Promotions => names.promotions.clone(),
        FolderRole::Dangerous => names.dangerous.clone(),
    }
}

fn progress_line(progress: &Progress) -> String {
    format!(
        "- primeira organização: {}, {} de {} e-mail(s), desde {} (UTC)",
        state_word(progress.state),
        progress.done,
        progress.total,
        day_of(progress.since)
    )
}

fn queue_line(queue: &QueueSummary) -> String {
    format!(
        "- fila: {} movimento(s) feito(s), {} descartado(s), {} com falha, {} espera(s)",
        queue.done, queue.discarded, queue.failed, queue.waits
    )
}

fn state_word(state: OrganizationState) -> &'static str {
    match state {
        OrganizationState::Running => "em andamento",
        OrganizationState::Paused => "pausada",
        OrganizationState::Finished => "terminada",
    }
}

fn days_back(days: u32) -> Duration {
    Duration::from_secs(u64::from(days) * 24 * 60 * 60)
}

/// A date and time to the minute, in the offset it carries: as stored,
/// UTC.
fn day_of(date: OffsetDateTime) -> String {
    format!(
        "{}-{:02}-{:02} {:02}:{:02}",
        date.year(),
        u8::from(date.month()),
        date.day(),
        date.hour(),
        date.minute()
    )
}

fn db(error: StoreError) -> String {
    format!("O banco falhou: {error}")
}

/// What to do about a stopped round, in the owner's words.
pub fn explain_sync(error: SyncError) -> String {
    match error {
        SyncError::Offline => {
            "Sem conexão com a Microsoft. Confira a internet e rode de novo. O que já foi lido \
             fica salvo."
                .into()
        }
        SyncError::RateLimited { .. } => {
            "A Microsoft pediu para esperar. Rode de novo em alguns minutos. O que já foi lido \
             fica salvo."
                .into()
        }
        SyncError::SignInNeeded => {
            "O login guardado não vale mais. Rode: prova-espelho login --conta <endereço>".into()
        }
        SyncError::Provider(error) => explain_connector(&error),
        SyncError::Store(error) => db(error),
    }
}

/// A connector error in the owner's words.
pub fn explain_connector(error: &ConnectorError) -> String {
    match error {
        ConnectorError::Offline => "sem conexão com a Microsoft".into(),
        ConnectorError::RateLimited { .. } => "a Microsoft pediu para esperar".into(),
        ConnectorError::SignInNeeded => {
            "o login guardado não vale mais; rode: prova-espelho login --conta <endereço>".into()
        }
        other => format!("a Microsoft respondeu algo inesperado ({other})"),
    }
}
