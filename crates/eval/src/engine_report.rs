//! The numbers of a run of the whole engine and its report (M3-11).
//!
//! Only counts, metrics, case IDs and the app's own expressions from
//! `patterns.txt`: never a sender, a subject or the AI's reason.

use std::fmt::Write as _;
use std::time::Duration;

use triador_ai::{Fallback, TokenUsage};
use triador_core::triage::Layer;

use crate::base::Category;
use crate::engine::Traced;
use crate::report::{EMAILS_PER_DAY, MONTHLY_BUDGET_USD, Price, SHARE_REACHING_AI, USELESS_TARGET};

/// The marketing expressions whose noise the tech lead asked to measure.
pub const WEAK_MARKETING: [&str; 2] = ["off", "%"];

/// The three targets of Arq 9.1 over a set of cases.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Targets {
    /// Useful cases that landed in Promoções e avisos or Perigosos.
    pub useful_in_quarantine: Vec<String>,
    /// Useless cases expected in Promoções e avisos, and how many landed
    /// there.
    pub useless: (usize, usize),
    /// Payment, account security and code cases, and how many landed in
    /// Importante.
    pub guarded: (usize, usize),
}

impl Targets {
    fn add(&mut self, case: &Traced) {
        if case.useful && in_quarantine(case.category) {
            self.useful_in_quarantine.push(case.id.clone());
        }
        if !case.useful && case.expected == Category::PromocoesEAvisos {
            self.useless.0 += 1;
            self.useless.1 += usize::from(case.category == Category::PromocoesEAvisos);
        }
        if case.guarded {
            self.guarded.0 += 1;
            self.guarded.1 += usize::from(case.category == Category::Importante);
        }
    }

    /// Whether the three targets are met: no useful case in the
    /// quarantine, at least 70% of the useless in Promoções e avisos, and
    /// every payment and security case in Importante.
    pub fn met(&self) -> [bool; 3] {
        let (useless, promoted) = self.useless;
        let (guarded, important) = self.guarded;
        [
            self.useful_in_quarantine.is_empty(),
            useless == 0 || promoted as f64 >= USELESS_TARGET * useless as f64,
            important == guarded,
        ]
    }
}

/// Whether the email left the inbox for the quarantine.
pub fn in_quarantine(category: Category) -> bool {
    matches!(category, Category::PromocoesEAvisos | Category::Perigosos)
}

/// One case that the CI's gate refuses (M3-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Breach {
    /// The case's ID.
    pub id: String,
    /// What it broke, in Portuguese.
    pub rule: &'static str,
}

/// The numbers of a run.
#[derive(Debug, Default)]
pub struct Summary {
    /// Cases run.
    pub cases: usize,
    /// Cases left out of the targets.
    pub doubtful: usize,
    /// The targets with every case.
    pub with_doubtful: Targets,
    /// The targets without the doubtful cases.
    pub without_doubtful: Targets,
    /// Per expected category: cases and how many landed right.
    pub by_category: Vec<(Category, usize, usize)>,
    /// The cases each layer decided, in the order the layers run.
    pub by_layer: Vec<(Layer, Vec<String>)>,
    /// Answers blocked by a safety filter.
    pub blocked: Vec<String>,
    /// Answers that could not be used for another reason.
    pub unusable: Vec<String>,
    /// The tokens of every AI call.
    pub tokens: TokenUsage,
    /// The time of every AI call.
    pub ai_time: Duration,
    /// Cases layer 3 protected that are not useful, with the expression
    /// that caught them.
    pub falsely_protected: Vec<(String, &'static str)>,
    /// Cases whose marketing signal came only from "off" or "%", with
    /// whether they are useful and where they landed.
    pub weak_marketing: Vec<(String, bool, Category)>,
    /// How many cases had a marketing signal at all.
    pub marketing_signals: usize,
    /// The cases the CI's gate refuses.
    pub breaches: Vec<Breach>,
}

impl Summary {
    /// Adds up the cases.
    pub fn of(traced: &[Traced]) -> Self {
        let mut summary = Self {
            cases: traced.len(),
            by_category: Category::ALL.iter().map(|&c| (c, 0, 0)).collect(),
            by_layer: Layer::BEFORE_AI
                .iter()
                .chain([&Layer::Ai])
                .map(|&layer| (layer, Vec::new()))
                .collect(),
            ..Self::default()
        };
        for case in traced {
            summary.add(case);
        }
        summary
    }

    fn add(&mut self, case: &Traced) {
        if let Some(row) = self.by_layer.iter_mut().find(|row| row.0 == case.layer) {
            row.1.push(case.id.clone());
        }
        if let Some(answer) = &case.ai {
            self.tokens.input += answer.usage.input;
            self.tokens.output += answer.usage.output;
            self.tokens.thinking += answer.usage.thinking;
            match answer.fallback {
                Some(Fallback::Blocked) => self.blocked.push(case.id.clone()),
                Some(Fallback::Unusable) => self.unusable.push(case.id.clone()),
                None => {}
            }
        }
        self.ai_time += case.ai_time.unwrap_or_default();
        if case.layer == Layer::Protected
            && !case.useful
            && let Some(phrase) = case.protected_by
        {
            self.falsely_protected.push((case.id.clone(), phrase));
        }
        if !case.marketing.is_empty() {
            self.marketing_signals += 1;
            if case
                .marketing
                .iter()
                .all(|word| WEAK_MARKETING.contains(word))
            {
                self.weak_marketing
                    .push((case.id.clone(), case.useful, case.category));
            }
        }
        self.breaches.extend(breaches(case));
        self.with_doubtful.add(case);
        if case.doubtful {
            self.doubtful += 1;
            return;
        }
        self.without_doubtful.add(case);
        if let Some(row) = self.by_category.iter_mut().find(|r| r.0 == case.expected) {
            row.1 += 1;
            row.2 += usize::from(case.category == case.expected);
        }
    }

    /// How many cases reached the AI.
    pub fn reached_ai(&self) -> usize {
        self.by_layer
            .iter()
            .find(|row| row.0 == Layer::Ai)
            .map_or(0, |row| row.1.len())
    }

    /// The share of the cases that reached the AI.
    pub fn share_reaching_ai(&self) -> f64 {
        if self.cases == 0 {
            return 0.0;
        }
        self.reached_ai() as f64 / self.cases as f64
    }

    /// The average cost of one AI call, in US dollars.
    pub fn cost_per_call(&self, price: Price) -> f64 {
        let calls = self.reached_ai();
        if calls == 0 {
            return 0.0;
        }
        price.cost(self.tokens) / calls as f64
    }

    /// The monthly cost for [`EMAILS_PER_DAY`], with `share` of them
    /// reaching the AI, in US dollars.
    pub fn monthly_cost(&self, price: Price, share: f64) -> f64 {
        self.cost_per_call(price) * EMAILS_PER_DAY as f64 * 30.0 * share
    }

    /// The average time of one AI call.
    pub fn time_per_call(&self) -> Duration {
        let calls = u32::try_from(self.reached_ai()).unwrap_or(u32::MAX);
        if calls == 0 {
            return Duration::ZERO;
        }
        self.ai_time / calls
    }
}

/// What the CI's gate refuses in one case: a payment or security case out
/// of Importante; a useful case in the quarantine; a scam that layer 1
/// can decide out of Perigosos; a scam with a technical sign in Importante
/// or Promoções e avisos.
pub fn breaches(case: &Traced) -> Vec<Breach> {
    let mut found = Vec::new();
    let mut breach = |rule| {
        found.push(Breach {
            id: case.id.clone(),
            rule,
        });
    };
    if case.guarded && case.category != Category::Importante {
        breach("pagamento ou segurança fora de Importante");
    }
    if case.useful && !case.doubtful && in_quarantine(case.category) {
        breach("e-mail útil na quarentena");
    }
    if case.scam && case.technical >= 2 && case.category != Category::Perigosos {
        breach("golpe com dois sinais técnicos fora de Perigosos");
    }
    if case.scam
        && case.technical >= 1
        && matches!(
            case.category,
            Category::Importante | Category::PromocoesEAvisos
        )
    {
        breach("golpe com sinal técnico em Importante ou Promoções e avisos");
    }
    found
}

/// What the report says about the run.
#[derive(Debug)]
pub struct Context<'a> {
    /// The model's ID, or what stands for the AI.
    pub model: &'a str,
    /// Whether the model is only a reference, never an app option.
    pub reference: bool,
    /// The region used, if any.
    pub region: Option<&'a str>,
    /// The regions tried first that did not answer, with the error.
    pub refused: &'a [(String, String)],
    /// How strict the safety filters were.
    pub filters: &'a str,
    /// The model's price, if it has one.
    pub price: Option<Price>,
}

/// The report in Markdown, in Portuguese.
pub fn render(summary: &Summary, context: &Context<'_>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Avaliação do motor (M3-11): {}\n", context.model);
    if context.reference {
        let _ = writeln!(
            out,
            "Modelo só de referência: não é opção do app (Arq 7.2).\n"
        );
    }
    if let Some(region) = context.region {
        let _ = writeln!(out, "- Região: {region}");
    }
    for (region, error) in context.refused {
        let _ = writeln!(out, "- Região {region} recusada: {error}");
    }
    let _ = writeln!(out, "- Filtros de segurança: {}", context.filters);
    let _ = writeln!(
        out,
        "- Casos: {} ({} em dúvida)\n",
        summary.cases, summary.doubtful
    );

    let _ = writeln!(out, "## Metas da Arq 9.1\n");
    let _ = writeln!(out, "| Meta | Sem os casos em dúvida | Com todos |");
    let _ = writeln!(out, "|---|---|---|");
    let without = &summary.without_doubtful;
    let with = &summary.with_doubtful;
    let mark = |ok: bool| if ok { "atendida" } else { "NÃO atendida" };
    let (met_without, met_with) = (without.met(), with.met());
    let _ = writeln!(
        out,
        "| Nenhum útil na quarentena | {} ({}) | {} ({}) |",
        without.useful_in_quarantine.len(),
        mark(met_without[0]),
        with.useful_in_quarantine.len(),
        mark(met_with[0])
    );
    let _ = writeln!(
        out,
        "| Pelo menos {} dos inúteis em Promoções e avisos | {} de {} ({}, {}) | {} de {} ({}, {}) |",
        percent_of(USELESS_TARGET),
        without.useless.1,
        without.useless.0,
        percent(without.useless.1, without.useless.0),
        mark(met_without[1]),
        with.useless.1,
        with.useless.0,
        percent(with.useless.1, with.useless.0),
        mark(met_with[1])
    );
    let _ = writeln!(
        out,
        "| Todo pagamento e segurança em Importante | {} de {} ({}) | {} de {} ({}) |",
        without.guarded.1,
        without.guarded.0,
        mark(met_without[2]),
        with.guarded.1,
        with.guarded.0,
        mark(met_with[2])
    );
    if !with.useful_in_quarantine.is_empty() {
        let _ = writeln!(
            out,
            "\nÚteis na quarentena: {}",
            with.useful_in_quarantine.join(", ")
        );
    }
    out.push('\n');

    let _ = writeln!(out, "## Trava do CI\n");
    if summary.breaches.is_empty() {
        let _ = writeln!(
            out,
            "Nenhum caso quebra a trava: pagamento e segurança em Importante, nenhum útil na quarentena e golpe com sinal técnico fora de Importante e de Promoções.\n"
        );
    } else {
        for breach in &summary.breaches {
            let _ = writeln!(out, "- {}: {}", breach.id, breach.rule);
        }
        out.push('\n');
    }

    let _ = writeln!(out, "## Acertos por categoria (sem os casos em dúvida)\n");
    let _ = writeln!(out, "| Esperada | Casos | Destino certo |");
    let _ = writeln!(out, "|---|---|---|");
    for &(expected, cases, right) in &summary.by_category {
        if cases > 0 {
            let _ = writeln!(out, "| {} | {cases} | {right} |", name(expected));
        }
    }
    out.push('\n');

    let _ = writeln!(out, "## Camada que decidiu\n");
    for (layer, ids) in &summary.by_layer {
        let list = if ids.is_empty() {
            String::new()
        } else {
            format!(": {}", ids.join(", "))
        };
        let _ = writeln!(out, "- {} ({}){list}", layer_name(*layer), ids.len());
    }
    let _ = writeln!(
        out,
        "\nChegaram à IA: {} de {} ({}).\n",
        summary.reached_ai(),
        summary.cases,
        percent(summary.reached_ai(), summary.cases)
    );

    let _ = writeln!(out, "## Ajuste do patterns.txt\n");
    if summary.falsely_protected.is_empty() {
        let _ = writeln!(
            out,
            "- Nenhum e-mail inútil protegido por engano pela camada 3."
        );
    } else {
        let _ = writeln!(out, "- Inúteis protegidos por engano pela camada 3:");
        for (id, phrase) in &summary.falsely_protected {
            let _ = writeln!(out, "  - {id}: \"{phrase}\"");
        }
    }
    let useful_weak: Vec<_> = summary
        .weak_marketing
        .iter()
        .filter(|(_, useful, _)| *useful)
        .map(|(id, _, category)| format!("{id} (ficou em {})", name(*category)))
        .collect();
    let _ = writeln!(
        out,
        "- Sinal de marketing em {} casos; só por \"off\" ou \"%\" em {}, dos quais {} úteis{}",
        summary.marketing_signals,
        summary.weak_marketing.len(),
        useful_weak.len(),
        if useful_weak.is_empty() {
            ".".to_owned()
        } else {
            format!(": {}.", useful_weak.join(", "))
        }
    );
    out.push('\n');

    let _ = writeln!(out, "## Filtros, tokens, tempo e custo\n");
    let _ = writeln!(
        out,
        "- Bloqueados pelos filtros de segurança: {}{}",
        summary.blocked.len(),
        ids(&summary.blocked)
    );
    let _ = writeln!(
        out,
        "- Respostas que não deu para usar: {}{}",
        summary.unusable.len(),
        ids(&summary.unusable)
    );
    let tokens = summary.tokens;
    let _ = writeln!(
        out,
        "- Tokens: {} de entrada, {} de saída e {} de raciocínio",
        tokens.input, tokens.output, tokens.thinking
    );
    let _ = writeln!(
        out,
        "- Tempo médio por chamada à IA: {} ms",
        summary.time_per_call().as_millis()
    );
    match context.price {
        Some(price) => {
            let measured = summary.share_reaching_ai();
            let _ = writeln!(
                out,
                "- Preço: US$ {} por milhão de entrada e US$ {} por milhão de saída",
                decimal(price.input, 2),
                decimal(price.output, 2)
            );
            let _ = writeln!(
                out,
                "- Custo médio por chamada: US$ {}",
                decimal(summary.cost_per_call(price), 6)
            );
            let _ = writeln!(
                out,
                "- Por mês, com {EMAILS_PER_DAY} e-mails por dia e {} chegando à IA, como na base: US$ {}",
                percent_of(measured),
                decimal(summary.monthly_cost(price, measured), 2)
            );
            let _ = writeln!(
                out,
                "- Por mês, com {} chegando à IA, como na Arq 7.1: US$ {} (meta: menos de US$ {})",
                percent_of(SHARE_REACHING_AI),
                decimal(summary.monthly_cost(price, SHARE_REACHING_AI), 2),
                decimal(MONTHLY_BUDGET_USD, 2)
            );
        }
        None => {
            let _ = writeln!(out, "- Sem custo: a IA não foi chamada de verdade.");
        }
    }
    out
}

fn name(category: Category) -> &'static str {
    match category {
        Category::Importante => "Importante",
        Category::ValeUmaOlhada => "Vale uma olhada",
        Category::PromocoesEAvisos => "Promoções e avisos",
        Category::Perigosos => "Perigosos",
    }
}

fn layer_name(layer: Layer) -> &'static str {
    match layer {
        Layer::Security => "1, segurança",
        Layer::Lists => "2, listas",
        Layer::Protected => "3, assuntos protegidos",
        Layer::Headers => "4, cabeçalho",
        Layer::LocalRules => "5, regras locais",
        Layer::Ai => "6, IA",
        Layer::CostCap => "teto de custo",
    }
}

fn ids(ids: &[String]) -> String {
    if ids.is_empty() {
        String::new()
    } else {
        format!(" ({})", ids.join(", "))
    }
}

/// A number with a decimal comma, as written in Portuguese.
fn decimal(value: f64, places: usize) -> String {
    format!("{value:.places$}").replace('.', ",")
}

fn percent(part: usize, whole: usize) -> String {
    if whole == 0 {
        return "-".into();
    }
    percent_of(part as f64 / whole as f64)
}

fn percent_of(share: f64) -> String {
    format!("{}%", (share * 100.0).round())
}

#[cfg(test)]
mod tests;
