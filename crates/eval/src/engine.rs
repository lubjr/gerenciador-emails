//! Runs the whole engine, layers 1 to 6, over the base (M3-11).
//!
//! Each case goes through the layers as the app will run them: a full
//! email with its headers and body, a short case with its sender, subject
//! and preview only. A case no layer decides goes to the classifier with
//! the signals found, and the domain's rules turn the answer into the
//! decision. The lists and the local rules are empty, as in a new install;
//! the known senders are those of the base that passed SPF and DKIM and
//! are expected in Importante.

use std::time::{Duration, Instant};

use triador_ai::{Classification, Classifier, Input};
use triador_core::facts::{EmailFacts, Status};
use triador_core::triage::headers::{Headers, marketing_words};
use triador_core::triage::lists::{Lists, SenderLists};
use triador_core::triage::local::{Local, LocalRules};
use triador_core::triage::protected::{Protected, matching};
use triador_core::triage::security::{KnownSenders, Security};
use triador_core::triage::{Cutoffs, Layer, Signal, Triage, decide_with_ai, run};

use crate::base::{Case, Category};
use crate::run::{Retry, Stopped, classify_input};

/// What the layers start from.
#[derive(Debug, Clone)]
pub struct Engine {
    known: KnownSenders,
    lists: SenderLists,
    rules: LocalRules,
}

impl Engine {
    /// The engine for the base: no list and no rule, and the known senders
    /// of its full emails expected in Importante that passed SPF and DKIM.
    pub fn for_base(cases: &[Case]) -> Self {
        let mut known = KnownSenders::new();
        for case in cases.iter().filter(|c| c.expected == Category::Importante) {
            let Some(facts) = case.facts() else {
                continue;
            };
            let auth = &facts.authentication;
            if auth.spf.status == Status::Pass && auth.dkim.status == Status::Pass {
                known.add(facts.sender_name.expose(), facts.sender_address.expose());
            }
        }
        Self {
            known,
            lists: SenderLists::new(),
            rules: LocalRules::new(),
        }
    }

    /// The layers before the AI over one email.
    pub fn triage(&self, facts: &EmailFacts) -> Triage {
        let security = Security::new(&self.known);
        let protected = Protected::new();
        let lists = Lists::new(&self.lists, &protected);
        let local = Local::new(&self.rules);
        run(
            facts,
            &[&security, &lists, &protected, &Headers::new(), &local],
        )
    }

    /// How many technical signs of a scam layer 1 sees in the email.
    pub fn technical_signs(&self, facts: &EmailFacts) -> usize {
        Security::new(&self.known).signals(facts).len()
    }
}

/// The facts of a case: a full email's own, or a short case's sender,
/// subject and preview, with no headers.
pub fn facts_of(case: &Case) -> EmailFacts {
    case.facts().unwrap_or_else(|| {
        EmailFacts::builder()
            .sender(
                if case.sender == case.address {
                    ""
                } else {
                    &case.sender
                },
                &case.address,
            )
            .subject(&case.subject)
            .text(case.preview.as_deref().unwrap_or_default())
            .build()
    })
}

/// The classifier's input for a case that reached the AI, with the
/// signals of the earlier layers.
pub fn input_for(case: &Case, facts: &EmailFacts, signals: &[Signal]) -> Input {
    let input = if case.email.is_some() {
        Input::from_facts(facts)
    } else {
        Input::new(
            case.sender.as_str(),
            case.subject.as_str(),
            case.preview.as_deref().unwrap_or(""),
        )
    };
    input.with_signals(signals.iter().map(Signal::text))
}

/// What the engine did with one case. Only IDs, categories and the app's
/// own words: never a sender, a subject or the AI's reason.
#[derive(Debug, Clone)]
pub struct Traced {
    /// The case's ID in the base.
    pub id: String,
    /// The category the case should land in.
    pub expected: Category,
    /// Whether the client finds it useful.
    pub useful: bool,
    /// Left out of the targets.
    pub doubtful: bool,
    /// A payment, account security or code case (RN10, RN11) expected in
    /// Importante.
    pub guarded: bool,
    /// A scam of the base.
    pub scam: bool,
    /// How many technical signs of a scam layer 1 saw.
    pub technical: usize,
    /// The layer that decided.
    pub layer: Layer,
    /// Where the case landed.
    pub category: Category,
    /// The AI's answer, when the AI was asked.
    pub ai: Option<Classification>,
    /// How long the AI took, when it was asked.
    pub ai_time: Option<Duration>,
    /// The expression of `patterns.txt` that layer 3 matched, if any.
    pub protected_by: Option<&'static str>,
    /// The marketing expressions of `patterns.txt` in the subject.
    pub marketing: Vec<&'static str>,
}

/// Runs the engine over every case, in order.
pub async fn evaluate<C: Classifier>(
    engine: &Engine,
    classifier: &C,
    cases: &[Case],
    retry: Retry,
) -> Result<Vec<Traced>, Stopped> {
    let mut traced = Vec::with_capacity(cases.len());
    for case in cases {
        let facts = facts_of(case);
        let (layer, category, ai, ai_time) = match engine.triage(&facts) {
            Triage::Decided(decision) => (decision.layer, decision.category, None, None),
            Triage::NeedsAi(signals) => {
                let input = input_for(case, &facts, &signals);
                let started = Instant::now();
                let answer = classify_input(classifier, &input, retry)
                    .await
                    .map_err(|error| Stopped {
                        case: case.id.clone(),
                        error,
                    })?;
                let elapsed = started.elapsed();
                let decision = decide_with_ai(answer.answer(), &signals, Cutoffs::default());
                (
                    decision.layer,
                    decision.category,
                    Some(answer),
                    Some(elapsed),
                )
            }
        };
        traced.push(Traced {
            id: case.id.clone(),
            expected: case.expected,
            useful: case.useful,
            doubtful: case.doubtful,
            guarded: is_guarded(case),
            scam: case.group == "golpe" || case.expected == Category::Perigosos,
            technical: engine.technical_signs(&facts),
            layer,
            category,
            ai,
            ai_time,
            protected_by: matching(&facts).map(|(_, phrase)| phrase),
            marketing: marketing_words(&facts),
        });
    }
    Ok(traced)
}

/// Whether a case is one of payment, account security or codes (RN10,
/// RN11) that must land in Importante (Arq 9.1).
pub fn is_guarded(case: &Case) -> bool {
    case.expected == Category::Importante
        && (case.rule.starts_with("RN10") || case.rule.starts_with("RN11"))
}

#[cfg(test)]
mod tests;
