//! Where and how the Gemini provider is called.
//!
//! The region comes from the configuration. The default is the United
//! States multi-region, which keeps the processing in the US: the projects
//! reach the Flash-Lite models there and not in São Paulo or Iowa. The
//! global endpoint, which may process anywhere, is only plan B, if `us`
//! answers 404 (architect's decision of 2026-12-21). São Paulo and Iowa stay
//! for when the model is offered there. Each location has its own host,
//! taken from Google's documentation of Vertex AI locations.

use std::fmt;

use serde::Deserialize;

/// A Google Cloud region where the model may run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Region {
    /// São Paulo, for when the model is offered there.
    SouthAmericaEast1,
    /// Iowa, for when the model is offered there.
    UsCentral1,
    /// The United States multi-region, the default: the processing stays
    /// in the US.
    #[default]
    Us,
    /// The global endpoint, which may process anywhere. Plan B only, if
    /// `us` answers 404, with Vertex AI's cache off in the project.
    Global,
}

impl Region {
    /// Every region the app allows.
    pub const ALL: [Self; 4] = [
        Self::SouthAmericaEast1,
        Self::UsCentral1,
        Self::Us,
        Self::Global,
    ];

    /// The location's name in Google Cloud, as it goes in the path.
    pub const fn name(self) -> &'static str {
        match self {
            Self::SouthAmericaEast1 => "southamerica-east1",
            Self::UsCentral1 => "us-central1",
            Self::Us => "us",
            Self::Global => "global",
        }
    }

    /// The host that serves the location: `<region>-aiplatform` for a
    /// region, `aiplatform.us.rep` for the US multi-region and plain
    /// `aiplatform` for the global endpoint.
    pub const fn host(self) -> &'static str {
        match self {
            Self::SouthAmericaEast1 => "southamerica-east1-aiplatform.googleapis.com",
            Self::UsCentral1 => "us-central1-aiplatform.googleapis.com",
            Self::Us => "aiplatform.us.rep.googleapis.com",
            Self::Global => "aiplatform.googleapis.com",
        }
    }
}

impl TryFrom<String> for Region {
    type Error = ConfigError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.as_str().parse()
    }
}

impl std::str::FromStr for Region {
    type Err = ConfigError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim() {
            "southamerica-east1" => Ok(Self::SouthAmericaEast1),
            "us-central1" => Ok(Self::UsCentral1),
            "us" => Ok(Self::Us),
            "global" => Ok(Self::Global),
            _ => Err(ConfigError::UnknownRegion),
        }
    }
}

impl<'de> Deserialize<'de> for Region {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer)?;
        Self::try_from(value).map_err(serde::de::Error::custom)
    }
}

/// Which Gemini model answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub enum Model {
    /// Gemini 3.5 Flash-Lite, the default (Arq 7.1).
    #[default]
    #[serde(rename = "gemini-3.5-flash-lite")]
    Flash35Lite,
    /// Gemini 2.5 Flash-Lite, the cheaper fallback kept as an option.
    #[serde(rename = "gemini-2.5-flash-lite")]
    Flash25Lite,
}

impl Model {
    /// Every model the app may use.
    pub const ALL: [Self; 2] = [Self::Flash35Lite, Self::Flash25Lite];

    /// The model with this ID in Vertex AI.
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|model| model.id() == id)
    }

    /// The model's ID in Vertex AI.
    pub const fn id(self) -> &'static str {
        match self {
            Self::Flash35Lite => "gemini-3.5-flash-lite",
            Self::Flash25Lite => "gemini-2.5-flash-lite",
        }
    }
}

/// The Gemini provider's settings, as read from the configuration file.
///
/// ```json
/// { "project_id": "...", "region": "us" }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GeminiConfig {
    /// The Google Cloud project that runs the model.
    pub project_id: String,
    /// The region, the US multi-region when left out.
    #[serde(default)]
    pub region: Region,
    /// The model, Gemini 3.5 Flash-Lite when left out.
    #[serde(default)]
    pub model: Model,
}

impl GeminiConfig {
    /// Settings given in code, such as the eval tool's command line.
    pub fn new(
        project_id: impl Into<String>,
        region: Region,
        model: Model,
    ) -> Result<Self, ConfigError> {
        let config = Self {
            project_id: project_id.into(),
            region,
            model,
        };
        config.check()?;
        Ok(config)
    }

    /// Reads the settings from JSON text.
    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        let config: Self =
            serde_json::from_str(text).map_err(|error| ConfigError::Invalid(error.to_string()))?;
        config.check()?;
        Ok(config)
    }

    fn check(&self) -> Result<(), ConfigError> {
        let id = self.project_id.as_str();
        let valid = !id.is_empty()
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if valid {
            Ok(())
        } else {
            Err(ConfigError::InvalidProject)
        }
    }

    /// The `generateContent` address of the model: the location's host and
    /// the same location in the path.
    pub fn endpoint(&self) -> String {
        self.endpoint_for(self.model.id())
    }

    /// The `generateContent` address of another model in the same project
    /// and region.
    pub(crate) fn endpoint_for(&self, model: &str) -> String {
        format!(
            "https://{}/v1/projects/{}/locations/{}/publishers/google/models/{}:generateContent",
            self.region.host(),
            self.project_id,
            self.region.name(),
            model
        )
    }
}

/// Why the settings were refused.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ConfigError {
    /// The region is not one the app allows.
    UnknownRegion,
    /// The project ID is empty or has characters Google Cloud never uses.
    InvalidProject,
    /// The JSON could not be read.
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownRegion => {
                f.write_str("the region must be southamerica-east1, us-central1, us or global")
            }
            Self::InvalidProject => f.write_str("the project ID is not a Google Cloud project ID"),
            Self::Invalid(why) => write!(f, "the AI settings could not be read: {why}"),
        }
    }
}

impl std::error::Error for ConfigError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_us_multi_region_is_the_default() {
        let config = GeminiConfig::from_json(r#"{ "project_id": "triador-teste" }"#).unwrap();
        assert_eq!(config.region, Region::Us);
        assert_eq!(config.model, Model::Flash35Lite);
    }

    #[test]
    fn sao_paulo_can_still_be_chosen() {
        let config = GeminiConfig::from_json(
            r#"{ "project_id": "triador-teste", "region": "southamerica-east1" }"#,
        )
        .unwrap();
        assert_eq!(
            config.endpoint(),
            "https://southamerica-east1-aiplatform.googleapis.com/v1/projects/triador-teste/locations/southamerica-east1/publishers/google/models/gemini-3.5-flash-lite:generateContent"
        );
    }

    #[test]
    fn iowa_can_still_be_chosen() {
        let config = GeminiConfig::from_json(
            r#"{ "project_id": "triador-teste", "region": "us-central1" }"#,
        )
        .unwrap();
        assert_eq!(config.region, Region::UsCentral1);
        assert!(
            config
                .endpoint()
                .starts_with("https://us-central1-aiplatform.")
        );
    }

    #[test]
    fn the_us_multi_region_has_its_own_host() {
        let config =
            GeminiConfig::from_json(r#"{ "project_id": "triador-teste", "region": "us" }"#)
                .unwrap();
        assert_eq!(config.region, Region::Us);
        assert_eq!(
            config.endpoint(),
            "https://aiplatform.us.rep.googleapis.com/v1/projects/triador-teste/locations/us/publishers/google/models/gemini-3.5-flash-lite:generateContent"
        );
    }

    #[test]
    fn the_global_endpoint_has_no_region_in_the_host() {
        let config =
            GeminiConfig::from_json(r#"{ "project_id": "triador-teste", "region": "global" }"#)
                .unwrap();
        assert_eq!(config.region, Region::Global);
        assert_eq!(
            config.endpoint(),
            "https://aiplatform.googleapis.com/v1/projects/triador-teste/locations/global/publishers/google/models/gemini-3.5-flash-lite:generateContent"
        );
    }

    #[test]
    fn every_region_reads_back_from_its_name() {
        for region in Region::ALL {
            assert_eq!(region.name().parse::<Region>(), Ok(region));
            assert!(region.host().ends_with(".googleapis.com"));
        }
    }

    #[test]
    fn other_regions_are_refused() {
        let error = GeminiConfig::from_json(
            r#"{ "project_id": "triador-teste", "region": "europe-west1" }"#,
        )
        .unwrap_err();
        assert!(matches!(error, ConfigError::Invalid(_)), "{error:?}");
        assert_eq!(
            "europe-west1".parse::<Region>(),
            Err(ConfigError::UnknownRegion)
        );
    }

    #[test]
    fn a_project_that_could_change_the_address_is_refused() {
        for id in ["", "triador/../x", "triador.evil", "Triador"] {
            let text = format!(r#"{{ "project_id": "{id}" }}"#);
            assert_eq!(
                GeminiConfig::from_json(&text),
                Err(ConfigError::InvalidProject),
                "{id}"
            );
        }
    }

    #[test]
    fn settings_from_code_are_checked_too() {
        let config =
            GeminiConfig::new("triador-teste", Region::UsCentral1, Model::Flash25Lite).unwrap();
        assert!(config.endpoint().contains("gemini-2.5-flash-lite"));
        assert_eq!(
            GeminiConfig::new("x/../y", Region::default(), Model::default()),
            Err(ConfigError::InvalidProject)
        );
        assert_eq!(
            Model::from_id("gemini-3.5-flash-lite"),
            Some(Model::Flash35Lite)
        );
        assert_eq!(Model::from_id("gemini-pro"), None);
    }

    #[test]
    fn unknown_fields_are_refused() {
        let text =
            r#"{ "project_id": "triador-teste", "endpoint": "https://aiplatform.googleapis.com" }"#;
        assert!(GeminiConfig::from_json(text).is_err());
    }
}
