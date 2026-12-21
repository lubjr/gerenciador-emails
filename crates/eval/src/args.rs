//! The eval tool's command line.

use triador_ai::config::{ConfigError, GeminiConfig, Model, Region};
use triador_ai::gemini::SafetyFilters;

/// How to call the tool.
pub const USAGE: &str = "uso: triador-eval --projeto <id> [--regiao <região>]... [--modelo <modelo>] [--filtros padrao|so-alto]";

/// What the command line asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Args {
    /// The Google Cloud project.
    pub project: String,
    /// The regions to try, in order. São Paulo, then Iowa, when none is
    /// given.
    pub regions: Vec<Region>,
    /// The model.
    pub model: Model,
    /// How strict the safety filters are.
    pub filters: SafetyFilters,
}

/// Reads the command line, without the program's name.
pub fn parse(words: &[String]) -> Result<Args, String> {
    let mut project = None;
    let mut regions = Vec::new();
    let mut model = Model::default();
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
            "--projeto" => project = Some(value()?.to_owned()),
            "--regiao" => regions.push(value()?.parse::<Region>().map_err(region_error)?),
            "--modelo" => {
                let id = value()?;
                model = Model::from_id(id).ok_or_else(|| format!("modelo desconhecido: {id}"))?;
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
    let project = project.ok_or("falta --projeto")?;
    if regions.is_empty() {
        regions = vec![Region::SouthAmericaEast1, Region::UsCentral1];
    }
    for &region in &regions {
        GeminiConfig::new(project.as_str(), region, model).map_err(|e| e.to_string())?;
    }
    Ok(Args {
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
    fn sao_paulo_then_iowa_by_default() {
        let args = parse(&words("--projeto triador-teste")).unwrap();
        assert_eq!(
            args.regions,
            [Region::SouthAmericaEast1, Region::UsCentral1]
        );
        assert_eq!(args.model, Model::Flash35Lite);
        assert_eq!(args.filters, SafetyFilters::Default);
    }

    #[test]
    fn every_option_is_read() {
        let args = parse(&words(
            "--projeto triador-teste --regiao us-central1 --modelo gemini-2.5-flash-lite --filtros so-alto",
        ))
        .unwrap();
        assert_eq!(args.regions, [Region::UsCentral1]);
        assert_eq!(args.model, Model::Flash25Lite);
        assert_eq!(args.filters, SafetyFilters::OnlyHigh);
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
