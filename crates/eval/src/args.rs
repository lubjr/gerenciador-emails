//! The eval tool's command line.

use triador_ai::config::{ConfigError, GeminiConfig, Model, Region};
use triador_ai::gemini::{ReferenceModel, SafetyFilters};

/// How to call the tool.
pub const USAGE: &str = "uso: triador-eval --projeto <id> [--regiao <região>]... [--modelo <modelo>] [--filtros padrao|so-alto]\n     triador-eval --ia-falsa";

/// A model the evaluation runs: one of the app's, or a reference that is
/// never an app option (Arq 7.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvalModel {
    /// A model the app may use.
    App(Model),
    /// A model only for comparison.
    Reference(ReferenceModel),
}

impl EvalModel {
    /// The model's ID in Vertex AI.
    pub const fn id(self) -> &'static str {
        match self {
            Self::App(model) => model.id(),
            Self::Reference(model) => model.id(),
        }
    }

    fn from_id(id: &str) -> Option<Self> {
        Model::from_id(id)
            .map(Self::App)
            .or_else(|| ReferenceModel::from_id(id).map(Self::Reference))
    }
}

/// What the command line asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    /// Run with the fake AI, which always answers Vale uma olhada, and
    /// fail on a breach of the CI's gate. Needs no project or credential.
    pub fake: bool,
    /// The Google Cloud project; empty with the fake AI.
    pub project: String,
    /// The regions to try, in order. The US multi-region alone when none
    /// is given; the global endpoint only when asked for.
    pub regions: Vec<Region>,
    /// The model.
    pub model: EvalModel,
    /// How strict the safety filters are.
    pub filters: SafetyFilters,
}

/// Reads the command line, without the program's name.
pub fn parse(words: &[String]) -> Result<Args, String> {
    let mut fake = false;
    let mut project = None;
    let mut regions = Vec::new();
    let mut model = EvalModel::App(Model::default());
    let mut filters = SafetyFilters::Default;
    let mut words = words.iter();
    while let Some(word) = words.next() {
        let mut value = || {
            words
                .next()
                .map(String::as_str)
                .ok_or_else(|| format!("{word} pede um valor"))
        };
        match word.as_str() {
            "--ia-falsa" => fake = true,
            "--projeto" => project = Some(value()?.to_owned()),
            "--regiao" => regions.push(value()?.parse::<Region>().map_err(region_error)?),
            "--modelo" => {
                let id = value()?;
                model =
                    EvalModel::from_id(id).ok_or_else(|| format!("modelo desconhecido: {id}"))?;
            }
            "--filtros" => {
                filters = match value()? {
                    "padrao" => SafetyFilters::Default,
                    "so-alto" => SafetyFilters::OnlyHigh,
                    other => return Err(format!("filtros desconhecidos: {other}")),
                };
            }
            other => return Err(format!("opção desconhecida: {other}")),
        }
    }
    if fake {
        if project.is_some() || !regions.is_empty() {
            return Err("--ia-falsa não usa projeto nem região".into());
        }
        return Ok(Args {
            fake,
            project: String::new(),
            regions,
            model,
            filters,
        });
    }
    let project = project.ok_or("falta --projeto")?;
    if regions.is_empty() {
        regions = vec![Region::default()];
    }
    for &region in &regions {
        GeminiConfig::new(project.as_str(), region, Model::default()).map_err(|e| e.to_string())?;
    }
    Ok(Args {
        fake,
        project,
        regions,
        model,
        filters,
    })
}

fn region_error(error: ConfigError) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<String> {
        line.split_whitespace().map(str::to_owned).collect()
    }

    #[test]
    fn the_us_multi_region_by_default() {
        let args = parse(&words("--projeto triador-teste")).unwrap();
        assert_eq!(args.regions, [Region::Us]);
        assert_eq!(args.model, EvalModel::App(Model::Flash35Lite));
        assert!(!args.fake);
        assert_eq!(args.filters, SafetyFilters::Default);
    }

    #[test]
    fn every_option_is_read() {
        let args = parse(&words(
            "--projeto triador-teste --regiao us-central1 --modelo gemini-2.5-flash-lite --filtros so-alto",
        ))
        .unwrap();
        assert_eq!(args.regions, [Region::UsCentral1]);
        assert_eq!(args.model, EvalModel::App(Model::Flash25Lite));
        assert_eq!(args.filters, SafetyFilters::OnlyHigh);
    }

    #[test]
    fn the_reference_model_is_read_but_is_no_app_model() {
        let args = parse(&words("--projeto triador-teste --modelo gemini-3.5-flash")).unwrap();
        assert_eq!(args.model, EvalModel::Reference(ReferenceModel::Flash35));
        assert_eq!(args.model.id(), "gemini-3.5-flash");
        assert_eq!(Model::from_id("gemini-3.5-flash"), None);
    }

    #[test]
    fn the_fake_ai_needs_no_project() {
        let args = parse(&words("--ia-falsa")).unwrap();
        assert!(args.fake);
        assert!(parse(&words("--ia-falsa --projeto triador-teste")).is_err());
        assert!(parse(&words("--ia-falsa --regiao us")).is_err());
    }

    #[test]
    fn bad_input_is_refused() {
        for line in [
            "--projeto triador-teste --regiao europe-west1",
            "--projeto Triador/../x",
            "--regiao us-central1",
            "--projeto triador-teste --modelo gemini-pro",
            "--projeto triador-teste --filtros nenhum",
            "--projeto triador-teste --chave abc",
            "--projeto",
        ] {
            assert!(parse(&words(line)).is_err(), "{line}");
        }
        let error = parse(&words("--projeto triador-teste --regiao europe-west1")).unwrap_err();
        assert!(error.contains("region must be"), "{error}");
    }

    #[test]
    fn the_us_multi_region_then_global_can_be_asked_for() {
        let args = parse(&words(
            "--projeto triador-teste --regiao us --regiao global",
        ))
        .unwrap();
        assert_eq!(args.regions, [Region::Us, Region::Global]);
    }
}
