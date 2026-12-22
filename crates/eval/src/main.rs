//! `triador-eval`: runs the whole engine, layers 1 to 6, over the base and
//! prints the report (M3-11).
//!
//! ```text
//! triador-eval --projeto <id> [--regiao <região>]... [--modelo <modelo>] [--filtros padrao|so-alto]
//! triador-eval --ia-falsa
//! ```
//!
//! With `--ia-falsa` the AI is a fake that always answers Vale uma olhada,
//! and the run fails when a case breaks the CI's gate: a payment or
//! security case out of Importante, a useful case in the quarantine, or a
//! scam with a technical sign out of place. Every PR runs it.
//!
//! Otherwise the credential comes from the environment, never from the
//! command line: `TRIADOR_VERTEX_TOKEN` (an access token, as the CI's
//! identity federation gives) or `TRIADOR_VERTEX_API_KEY`. The regions are
//! tried in order until one offers the model. When `GITHUB_STEP_SUMMARY`
//! names a file, the report is added to it too.

use std::io::Write as _;
use std::process::ExitCode;

use triador_ai::config::{GeminiConfig, Model, Region};
use triador_ai::credential::Credential;
use triador_ai::fake::FakeClassifier;
use triador_ai::gemini::{GeminiClassifier, SafetyFilters};
use triador_ai::{Category, Classification, ClassifyError, EmailKind, TokenUsage};
use triador_core::sensitive::Sensitive;
use triador_eval::args::EvalModel;
use triador_eval::engine::{Engine, evaluate};
use triador_eval::engine_report::{Context, Summary, render};
use triador_eval::report::Price;
use triador_eval::run::{Retry, choose_region};
use triador_eval::{args, base};

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let args = match args::parse(&words) {
        Ok(args) => args,
        Err(why) => {
            eprintln!("{why}\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    if args.fake {
        return match fake_run().await {
            Ok((report, passed)) => {
                println!("{report}");
                if let Err(why) = add_to_summary(&report) {
                    eprintln!("o resumo do GitHub não foi gravado: {why}");
                }
                if passed {
                    ExitCode::SUCCESS
                } else {
                    eprintln!("a trava do motor reprovou: veja os casos no relatório");
                    ExitCode::FAILURE
                }
            }
            Err(why) => {
                eprintln!("a avaliação parou: {why}");
                ExitCode::FAILURE
            }
        };
    }
    let Some(credential) = credential() else {
        eprintln!("defina TRIADOR_VERTEX_TOKEN ou TRIADOR_VERTEX_API_KEY no ambiente");
        return ExitCode::from(2);
    };
    match run(&args, credential).await {
        Ok(report) => {
            println!("{report}");
            if let Err(why) = add_to_summary(&report) {
                eprintln!("o resumo do GitHub não foi gravado: {why}");
            }
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("a avaliação parou: {why}");
            ExitCode::FAILURE
        }
    }
}

fn credential() -> Option<Credential> {
    let read = |name| std::env::var(name).ok().filter(|v| !v.trim().is_empty());
    read("TRIADOR_VERTEX_TOKEN")
        .map(|token| Credential::AccessToken(Sensitive::new(token.trim().to_owned())))
        .or_else(|| {
            read("TRIADOR_VERTEX_API_KEY")
                .map(|key| Credential::ApiKey(Sensitive::new(key.trim().to_owned())))
        })
}

/// The engine with the fake AI, which always answers Vale uma olhada. The
/// report, and whether no case broke the gate.
async fn fake_run() -> Result<(String, bool), String> {
    let cases = base::load().map_err(|e| e.to_string())?;
    let engine = Engine::for_base(&cases);
    let fake = FakeClassifier::always(Classification {
        category: Category::ValeUmaOlhada,
        confidence: 0.5,
        reason: "IA falsa".to_owned(),
        kind: EmailKind::Outro,
        fallback: None,
        usage: TokenUsage::default(),
    });
    let traced = evaluate(&engine, &fake, &cases, Retry::default())
        .await
        .map_err(|stopped| stopped.to_string())?;
    let summary = Summary::of(&traced);
    let context = Context {
        model: "IA falsa (sempre Vale uma olhada)",
        reference: false,
        region: None,
        refused: &[],
        filters: "nenhum, a IA falsa não chama a rede",
        price: None,
    };
    Ok((render(&summary, &context), summary.breaches.is_empty()))
}

async fn run(args: &args::Args, credential: Credential) -> Result<String, String> {
    let cases = base::load().map_err(|e| e.to_string())?;
    let probe = cases.first().ok_or("the base is empty")?;
    let retry = Retry::default();
    let make = |region: Region| {
        let config = GeminiConfig::new(args.project.as_str(), region, Model::default())
            .map_err(|error| ClassifyError::Unexpected(error.to_string()))?;
        let classifier = match args.model {
            EvalModel::App(model) => {
                let config = GeminiConfig::new(args.project.as_str(), region, model)
                    .map_err(|error| ClassifyError::Unexpected(error.to_string()))?;
                GeminiClassifier::new(&config, credential.clone())
            }
            EvalModel::Reference(model) => {
                GeminiClassifier::reference(&config, model, credential.clone())
            }
        };
        classifier.map(|classifier| classifier.with_safety(args.filters))
    };
    let (check, classifier) = choose_region(&args.regions, make, probe, retry)
        .await
        .map_err(|error| error.to_string())?;
    let refused: Vec<(String, String)> = check
        .refused
        .iter()
        .map(|(region, error)| (region.name().to_owned(), error.to_string()))
        .collect();
    let (Some(region), Some(classifier)) = (check.chosen, classifier) else {
        let tried: Vec<_> = refused
            .iter()
            .map(|(region, error)| format!("{region} ({error})"))
            .collect();
        return Err(format!("no region offered the model: {}", tried.join(", ")));
    };
    let engine = Engine::for_base(&cases);
    let traced = evaluate(&engine, &classifier, &cases, retry)
        .await
        .map_err(|stopped| stopped.to_string())?;
    let summary = Summary::of(&traced);
    let context = Context {
        model: args.model.id(),
        reference: matches!(args.model, EvalModel::Reference(_)),
        region: Some(region.name()),
        refused: &refused,
        filters: match args.filters {
            SafetyFilters::Default => "padrão do Gemini",
            SafetyFilters::OnlyHigh => "só bloqueiam conteúdo de risco alto",
        },
        price: Some(match args.model {
            EvalModel::App(model) => Price::of(model),
            EvalModel::Reference(model) => Price::reference(model),
        }),
    };
    Ok(render(&summary, &context))
}

fn add_to_summary(report: &str) -> std::io::Result<()> {
    let Some(path) = std::env::var_os("GITHUB_STEP_SUMMARY") else {
        return Ok(());
    };
    let mut file = std::fs::OpenOptions::new().append(true).open(path)?;
    writeln!(file, "{report}")
}
