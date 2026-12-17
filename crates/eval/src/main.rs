//! `triador-eval`: runs the AI layer over the base and prints the report
//! (M1-11).
//!
//! ```text
//! triador-eval --projeto <id> [--regiao <região>]... [--modelo <modelo>] [--filtros padrao|so-alto]
//! ```
//!
//! The credential comes from the environment, never from the command line:
//! `TRIADOR_VERTEX_TOKEN` (an access token, as the CI's identity federation
//! gives) or `TRIADOR_VERTEX_API_KEY`. The regions are tried in order until
//! one offers the model. When `GITHUB_STEP_SUMMARY` names a file, the report
//! is added to it too.

use std::io::Write as _;
use std::process::ExitCode;

use triador_ai::ClassifyError;
use triador_ai::config::{GeminiConfig, Region};
use triador_ai::credential::Credential;
use triador_ai::gemini::{GeminiClassifier, SafetyFilters};
use triador_core::sensitive::Sensitive;
use triador_eval::report::{Context, Price, Summary, render};
use triador_eval::run::{Retry, choose_region, evaluate};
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

async fn run(args: &args::Args, credential: Credential) -> Result<String, String> {
    let cases = base::load().map_err(|e| e.to_string())?;
    let probe = cases.first().ok_or("the base is empty")?;
    let retry = Retry::default();
    let make = |region: Region| {
        let config = GeminiConfig::new(args.project.as_str(), region, args.model)
            .map_err(|error| ClassifyError::Unexpected(error.to_string()))?;
        GeminiClassifier::new(&config, credential.clone())
            .map(|classifier| classifier.with_safety(args.filters))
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
    let outcomes = evaluate(&classifier, &cases, retry)
        .await
        .map_err(|stopped| stopped.to_string())?;
    let summary = Summary::of(&outcomes);
    let context = Context {
        model: args.model.id(),
        region: region.name(),
        refused: &refused,
        filters: match args.filters {
            SafetyFilters::Default => "padrão do Gemini",
            SafetyFilters::OnlyHigh => "só bloqueiam conteúdo de risco alto",
        },
        price: Price::of(args.model),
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
