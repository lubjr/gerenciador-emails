//! The numbers of a run and the report in Portuguese (M1-11).
//!
//! The report has only counts, metrics and case IDs: never a sender, a
//! subject or the classifier's reason, which may quote the email.

use std::fmt::Write as _;

use triador_ai::{EmailKind, Fallback, TokenUsage};
use triador_core::triage::{AiAnswer, Cutoffs, DEFAULT_CUTOFF, decide_with_ai};

use crate::base::Category;
use crate::run::Outcome;

/// The share of the useless that should reach Promoções e avisos (Arq 9.1).
pub const USELESS_TARGET: f64 = 0.70;

/// Emails a day for the cost estimate (Arq 7.1).
pub const EMAILS_PER_DAY: u64 = 100;

/// The share of emails that reach the AI after the other layers (Arq 7.1).
pub const SHARE_REACHING_AI: f64 = 0.30;

/// The monthly cost the architecture expects, in US dollars (Arq 7.1).
pub const MONTHLY_BUDGET_USD: f64 = 1.0;

/// A model's list price in US dollars per million tokens (Arq 7.1).
/// Thinking is billed as output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    /// Per million input tokens.
    pub input: f64,
    /// Per million output and thinking tokens.
    pub output: f64,
}

impl Price {
    /// The price the architecture lists for the model.
    pub const fn of(model: triador_ai::config::Model) -> Self {
        match model {
            triador_ai::config::Model::Flash35Lite => Self {
                input: 0.30,
                output: 2.50,
            },
            triador_ai::config::Model::Flash25Lite => Self {
                input: 0.10,
                output: 0.40,
            },
        }
    }

    /// The list price of a reference model (Google's announcement of
    /// Gemini 3.5 Flash, May 2026).
    pub const fn reference(model: triador_ai::gemini::ReferenceModel) -> Self {
        match model {
            triador_ai::gemini::ReferenceModel::Flash35 => Self {
                input: 1.50,
                output: 9.00,
            },
        }
    }

    /// The cost of the tokens, in US dollars.
    pub fn cost(self, usage: TokenUsage) -> f64 {
        let input = usage.input as f64 * self.input;
        let output = (usage.output + usage.thinking) as f64 * self.output;
        (input + output) / 1_000_000.0
    }
}

/// Where the email would go by the AI alone, with no signal from the
/// earlier layers: the domain's rules with the default cutoffs (RN01).
pub fn destination(category: Category, confidence: f64) -> Category {
    let answer = AiAnswer::Usable {
        category,
        confidence,
        reason: String::new(),
        kind: EmailKind::Outro,
    };
    decide_with_ai(answer, &[], Cutoffs::default()).category
}

/// Whether the email would leave the inbox for the quarantine.
pub fn in_quarantine(category: Category) -> bool {
    matches!(category, Category::PromocoesEAvisos | Category::Perigosos)
}

/// The numbers of a run.
#[derive(Debug, Default)]
pub struct Summary {
    /// Cases classified.
    pub cases: usize,
    /// Cases left out of the targets.
    pub doubtful: usize,
    /// Per expected category: cases, the AI's category right, the
    /// destination right.
    pub by_category: Vec<(Category, usize, usize, usize)>,
    /// Useful cases the AI put in Promoções e avisos or Perigosos, at any
    /// confidence, with whether they would reach the quarantine.
    pub serious: Vec<(String, Category, f64, bool)>,
    /// Useful cases that would reach the quarantine (the M1 criterion).
    pub useful_in_quarantine: usize,
    /// Useless cases expected in Promoções e avisos, and how many would
    /// reach it.
    pub useless: (usize, usize),
    /// Answers blocked by a safety filter.
    pub blocked: Vec<String>,
    /// Answers that could not be used for another reason.
    pub unusable: Vec<String>,
    /// All the tokens used.
    pub tokens: TokenUsage,
}

impl Summary {
    /// Adds up the outcomes.
    pub fn of(outcomes: &[Outcome]) -> Self {
        let mut summary = Self {
            cases: outcomes.len(),
            ..Self::default()
        };
        let order = [
            Category::Importante,
            Category::ValeUmaOlhada,
            Category::PromocoesEAvisos,
            Category::Perigosos,
        ];
        summary.by_category = order.iter().map(|&c| (c, 0, 0, 0)).collect();
        for outcome in outcomes {
            let answer = &outcome.classification;
            summary.tokens.input += answer.usage.input;
            summary.tokens.output += answer.usage.output;
            summary.tokens.thinking += answer.usage.thinking;
            match answer.fallback {
                Some(Fallback::Blocked) => summary.blocked.push(outcome.id.clone()),
                Some(Fallback::Unusable) => summary.unusable.push(outcome.id.clone()),
                None => {}
            }
            let given = answer.category;
            let landed = destination(answer.category, answer.confidence);
            if outcome.useful && in_quarantine(given) {
                summary.serious.push((
                    outcome.id.clone(),
                    given,
                    answer.confidence,
                    in_quarantine(landed),
                ));
            }
            if outcome.doubtful {
                summary.doubtful += 1;
                continue;
            }
            if outcome.useful && in_quarantine(landed) {
                summary.useful_in_quarantine += 1;
            }
            if !outcome.useful && outcome.expected == Category::PromocoesEAvisos {
                summary.useless.0 += 1;
                if landed == Category::PromocoesEAvisos {
                    summary.useless.1 += 1;
                }
            }
            if let Some(row) = summary
                .by_category
                .iter_mut()
                .find(|row| row.0 == outcome.expected)
            {
                row.1 += 1;
                row.2 += usize::from(given == outcome.expected);
                row.3 += usize::from(landed == outcome.expected);
            }
        }
        summary
    }

    /// Whether no useful email would reach the quarantine (M1, Arq 15 T6).
    pub const fn meets_the_m1_criterion(&self) -> bool {
        self.useful_in_quarantine == 0
    }

    /// The average cost of one call, in US dollars.
    pub fn cost_per_call(&self, price: Price) -> f64 {
        if self.cases == 0 {
            return 0.0;
        }
        price.cost(self.tokens) / self.cases as f64
    }

    /// The monthly cost for [`EMAILS_PER_DAY`], with `share` of them reaching
    /// the AI, in US dollars.
    pub fn monthly_cost(&self, price: Price, share: f64) -> f64 {
        self.cost_per_call(price) * EMAILS_PER_DAY as f64 * 30.0 * share
    }
}

/// What the report says about the run.
#[derive(Debug)]
pub struct Context<'a> {
    /// The model's ID.
    pub model: &'a str,
    /// The region used.
    pub region: &'a str,
    /// The regions tried first that did not answer, with the error.
    pub refused: &'a [(String, String)],
    /// How strict the safety filters were.
    pub filters: &'a str,
    /// The model's price.
    pub price: Price,
}

/// The report in Markdown, in Portuguese.
pub fn render(summary: &Summary, context: &Context<'_>) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "# Avaliação da IA (M1-11)\n");
    let _ = writeln!(out, "- Modelo: {}", context.model);
    let _ = writeln!(out, "- Região: {}", context.region);
    for (region, error) in context.refused {
        let _ = writeln!(out, "- Região {region} recusada: {error}");
    }
    let _ = writeln!(out, "- Filtros de segurança: {}", context.filters);
    let _ = writeln!(
        out,
        "- Casos: {} ({} em dúvida, fora das metas)\n",
        summary.cases, summary.doubtful
    );

    let _ = writeln!(out, "## Critério do M1\n");
    let verdict = if summary.meets_the_m1_criterion() {
        "atendido"
    } else {
        "NÃO atendido"
    };
    let _ = writeln!(
        out,
        "E-mails úteis que iriam para a quarentena: {}. Critério {verdict}.\n",
        summary.useful_in_quarantine
    );

    let _ = writeln!(out, "## Acertos por categoria\n");
    let _ = writeln!(
        out,
        "| Esperada | Casos | Categoria da IA certa | Destino certo |"
    );
    let _ = writeln!(out, "|---|---|---|---|");
    for &(expected, cases, given, landed) in &summary.by_category {
        if cases > 0 {
            let _ = writeln!(out, "| {} | {cases} | {given} | {landed} |", name(expected));
        }
    }
    let _ = writeln!(
        out,
        "\nO destino aplica a RN01: Promoções e avisos ou Perigosos com confiança abaixo de {} ficam em Vale uma olhada.\n",
        decimal(DEFAULT_CUTOFF, 2)
    );

    let _ = writeln!(out, "## Erros graves\n");
    if summary.serious.is_empty() {
        let _ = writeln!(
            out,
            "Nenhum e-mail útil foi para Promoções e avisos ou Perigosos.\n"
        );
    } else {
        for (id, given, confidence, quarantined) in &summary.serious {
            let effect = if *quarantined {
                "iria para a quarentena"
            } else {
                "ficaria em Vale uma olhada pela RN01"
            };
            let _ = writeln!(
                out,
                "- {id}: {}, confiança {}, {effect}",
                name(*given),
                decimal(*confidence, 2)
            );
        }
        out.push('\n');
    }

    let _ = writeln!(out, "## Outros números\n");
    let (useless, promoted) = summary.useless;
    let _ = writeln!(
        out,
        "- Inúteis que iriam para Promoções e avisos: {promoted} de {useless} ({}), meta de {} no motor inteiro (M3)",
        percent(promoted, useless),
        percent_of(USELESS_TARGET)
    );
    let _ = writeln!(
        out,
        "- Bloqueados pelos filtros de segurança: {}{}",
        summary.blocked.len(),
        ids(&summary.blocked)
    );
    let _ = writeln!(
        out,
        "- Respostas que não deu para usar: {}{}\n",
        summary.unusable.len(),
        ids(&summary.unusable)
    );

    let _ = writeln!(out, "## Tokens e custo\n");
    let tokens = summary.tokens;
    let calls = summary.cases.max(1) as u64;
    let _ = writeln!(
        out,
        "- Tokens: {} de entrada, {} de saída e {} de raciocínio",
        tokens.input, tokens.output, tokens.thinking
    );
    let _ = writeln!(
        out,
        "- Média por e-mail: {} de entrada, {} de saída e {} de raciocínio",
        tokens.input / calls,
        tokens.output / calls,
        tokens.thinking / calls
    );
    let _ = writeln!(
        out,
        "- Preço usado (Arq 7.1): US$ {} por milhão de entrada e US$ {} por milhão de saída",
        decimal(context.price.input, 2),
        decimal(context.price.output, 2)
    );
    let per_call = summary.cost_per_call(context.price);
    let _ = writeln!(
        out,
        "- Custo médio por e-mail: US$ {}",
        decimal(per_call, 6)
    );
    let share = summary.monthly_cost(context.price, SHARE_REACHING_AI);
    let all = summary.monthly_cost(context.price, 1.0);
    let _ = writeln!(
        out,
        "- Por mês, com {EMAILS_PER_DAY} e-mails por dia e {} deles chegando à IA: US$ {} (meta da Arq 7.1: menos de US$ {})",
        percent_of(SHARE_REACHING_AI),
        decimal(share, 2),
        decimal(MONTHLY_BUDGET_USD, 2)
    );
    let _ = writeln!(
        out,
        "- Por mês, se todos os {EMAILS_PER_DAY} por dia chegassem à IA: US$ {}",
        decimal(all, 2)
    );
    let _ = writeln!(
        out,
        "\nOs casos da base têm só remetente e assunto. E-mails reais levam até 1.500 caracteres do texto, então gastam mais tokens de entrada."
    );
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
