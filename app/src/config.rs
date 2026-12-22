//! The app's configuration file, `config.json` in the app's configuration
//! folder (`%APPDATA%\io.github.lubjr.triador` on Windows).
//!
//! It holds the Entra client ID, which is not a secret but lives here and
//! not in code, and the values the plan leaves to configuration: the app
//! folders' names, the first organization's days and the sync rhythm. No
//! key, password or token ever goes in it.
//!
//! ```json
//! {
//!   "outlook": { "client_id": "..." },
//!   "folders": { "look": "Vale uma olhada", "promotions": "Promoções e avisos", "dangerous": "Perigosos" },
//!   "first_organization_days": 30,
//!   "rhythm": { "window_open_seconds": 60, "window_closed_seconds": 300, "first_retry_seconds": 5 },
//!   "ai": { "project_id": "...", "region": "us", "model": "gemini-3.5-flash-lite" },
//!   "triage": {
//!     "ai_calls_at_once": 4, "cutoffs": { "promotions": 0.85, "danger": 0.85 }, "code_hours": 6,
//!     "monthly_cap_usd": 2, "price": { "input": 0.30, "output": 2.50 }
//!   }
//! }
//! ```
//!
//! Only `outlook` is required. Without `ai`, or without the Vertex key in
//! the vault, only layers 1 to 5 of the triage decide and the rest waits
//! in the inbox (M3-13).

use std::fmt;
use std::path::Path;
use std::time::Duration;

use serde::Deserialize;
use triador_ai::config::GeminiConfig;
use triador_ai::price::Price;
use triador_connector_outlook::auth::AuthConfig;
use triador_core::triage::Cutoffs;
use triador_sync::first_organization::DEFAULT_DAYS;
use triador_sync::folders::FolderNames;
use triador_sync::schedule::Rhythm;
use triador_sync::triage::TriageSettings;

/// The file's name in the configuration folder.
pub const FILE_NAME: &str = "config.json";

/// The configuration, read.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppConfig {
    /// Sign-in settings.
    pub outlook: AuthConfig,
    /// The app folders' names.
    #[serde(default)]
    pub folders: Folders,
    /// How many days back the first organization reads.
    #[serde(default = "default_days")]
    pub first_organization_days: u32,
    /// How often rounds run.
    #[serde(default)]
    pub rhythm: RhythmSeconds,
    /// The AI's project, region and model. The key is in the vault.
    #[serde(default)]
    pub ai: Option<GeminiConfig>,
    /// How the triage calls the AI.
    #[serde(default)]
    pub triage: TriageValues,
}

/// How the triage calls the AI, as written in the file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TriageValues {
    #[serde(default = "default_calls")]
    ai_calls_at_once: usize,
    #[serde(default)]
    cutoffs: Cutoffs,
    #[serde(default = "default_code_hours")]
    code_hours: u64,
    #[serde(default = "default_cap")]
    monthly_cap_usd: f64,
    /// The model's price per million tokens; the list price of the
    /// configured model when left out.
    #[serde(default)]
    price: Option<PriceValues>,
}

/// A price per million tokens, as written in the file.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PriceValues {
    input: f64,
    output: f64,
}

impl Default for TriageValues {
    fn default() -> Self {
        Self {
            ai_calls_at_once: default_calls(),
            cutoffs: Cutoffs::default(),
            code_hours: default_code_hours(),
            monthly_cap_usd: default_cap(),
            price: None,
        }
    }
}

fn default_cap() -> f64 {
    TriageSettings::default().monthly_cap_usd
}

fn default_code_hours() -> u64 {
    TriageSettings::default().code_life.as_secs() / 3600
}

fn default_calls() -> usize {
    TriageSettings::default().concurrency
}

/// The app folders' names, as written in the file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folders {
    look: String,
    promotions: String,
    dangerous: String,
}

impl Default for Folders {
    fn default() -> Self {
        let names = FolderNames::default();
        Self {
            look: names.look,
            promotions: names.promotions,
            dangerous: names.dangerous,
        }
    }
}

/// The sync rhythm in seconds, as written in the file.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RhythmSeconds {
    window_open_seconds: u64,
    window_closed_seconds: u64,
    first_retry_seconds: u64,
}

impl Default for RhythmSeconds {
    fn default() -> Self {
        let rhythm = Rhythm::default();
        Self {
            window_open_seconds: rhythm.window_open.as_secs(),
            window_closed_seconds: rhythm.window_closed.as_secs(),
            first_retry_seconds: rhythm.first_retry.as_secs(),
        }
    }
}

fn default_days() -> u32 {
    DEFAULT_DAYS
}

/// Why the configuration could not be used. The text never repeats the
/// file's content.
#[derive(Debug)]
pub enum ConfigError {
    /// There is no configuration file.
    Missing,
    /// The file could not be read.
    Unreadable(std::io::Error),
    /// The file is not valid configuration. The text says where.
    Invalid(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("there is no configuration file"),
            Self::Unreadable(error) => write!(f, "the configuration could not be read: {error}"),
            Self::Invalid(reason) => write!(f, "the configuration is not valid: {reason}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl AppConfig {
    /// Reads the configuration from `dir`.
    pub fn read(dir: &Path) -> Result<Self, ConfigError> {
        let path = dir.join(FILE_NAME);
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(ConfigError::Missing);
            }
            Err(error) => return Err(ConfigError::Unreadable(error)),
        };
        Self::from_json(&text)
    }

    /// Reads the configuration from JSON text.
    pub fn from_json(text: &str) -> Result<Self, ConfigError> {
        let config: Self = serde_json::from_str(text).map_err(|error| {
            // Only the place: serde's message can quote a value.
            ConfigError::Invalid(format!("line {}, column {}", error.line(), error.column()))
        })?;
        if config.outlook.client_id.trim().is_empty() {
            return Err(ConfigError::Invalid("the client ID is empty".into()));
        }
        if config.first_organization_days == 0 {
            return Err(ConfigError::Invalid(
                "the first organization reads no day".into(),
            ));
        }
        if config.rhythm.window_open_seconds == 0
            || config.rhythm.window_closed_seconds == 0
            || config.rhythm.first_retry_seconds == 0
        {
            return Err(ConfigError::Invalid("a sync interval is zero".into()));
        }
        if config.triage.ai_calls_at_once == 0 {
            return Err(ConfigError::Invalid("the triage makes no AI call".into()));
        }
        let cap = config.triage.monthly_cap_usd;
        let price_ok = config.triage.price.is_none_or(|price| {
            price.input.is_finite()
                && price.input >= 0.0
                && price.output.is_finite()
                && price.output >= 0.0
        });
        if !cap.is_finite() || cap < 0.0 || !price_ok {
            return Err(ConfigError::Invalid(
                "the AI's monthly cap or price is not valid".into(),
            ));
        }
        if config.triage.code_hours == 0 {
            return Err(ConfigError::Invalid(
                "an access code would leave the inbox at once".into(),
            ));
        }
        if let Some(ai) = &config.ai {
            GeminiConfig::new(ai.project_id.clone(), ai.region, ai.model)
                .map_err(|_| ConfigError::Invalid("the AI project ID is not valid".into()))?;
        }
        Ok(config)
    }

    /// The app folders' names.
    pub fn folder_names(&self) -> FolderNames {
        FolderNames {
            look: self.folders.look.clone(),
            promotions: self.folders.promotions.clone(),
            dangerous: self.folders.dangerous.clone(),
        }
    }

    /// How the triage calls the AI.
    pub fn triage_settings(&self) -> TriageSettings {
        TriageSettings {
            concurrency: self.triage.ai_calls_at_once,
            cutoffs: self.triage.cutoffs,
            code_life: Duration::from_secs(self.triage.code_hours * 3600),
            monthly_cap_usd: self.triage.monthly_cap_usd,
            price: match self.triage.price {
                Some(price) => Price {
                    input: price.input,
                    output: price.output,
                },
                None => Price::of(self.ai.as_ref().map(|ai| ai.model).unwrap_or_default()),
            },
            ..TriageSettings::default()
        }
    }

    /// The sync rhythm.
    pub fn rhythm(&self) -> Rhythm {
        Rhythm {
            window_open: Duration::from_secs(self.rhythm.window_open_seconds),
            window_closed: Duration::from_secs(self.rhythm.window_closed_seconds),
            first_retry: Duration::from_secs(self.rhythm.first_retry_seconds),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_client_id_is_required() {
        let config = AppConfig::from_json(r#"{ "outlook": { "client_id": "abc" } }"#).unwrap();

        assert_eq!(config.folder_names(), FolderNames::default());
        assert_eq!(config.first_organization_days, 30);
        assert_eq!(config.rhythm(), Rhythm::default());
        assert_eq!(config.ai, None);
        assert_eq!(config.triage_settings(), TriageSettings::default());
    }

    #[test]
    fn every_value_can_be_set() {
        let config = AppConfig::from_json(
            r#"{
                "outlook": { "client_id": "abc" },
                "folders": { "look": "Olhar", "promotions": "Ofertas", "dangerous": "Suspeitos" },
                "first_organization_days": 15,
                "rhythm": { "window_open_seconds": 30, "window_closed_seconds": 600, "first_retry_seconds": 2 },
                "ai": { "project_id": "projeto-inventado", "region": "global", "model": "gemini-3.5-flash-lite" },
                "triage": { "ai_calls_at_once": 2, "cutoffs": { "promotions": 0.9 }, "code_hours": 8,
                            "monthly_cap_usd": 1.5, "price": { "input": 0.2, "output": 1.0 } }
            }"#,
        )
        .unwrap();

        assert_eq!(config.folder_names().promotions, "Ofertas");
        assert_eq!(config.ai.as_ref().unwrap().project_id, "projeto-inventado");
        let triage = config.triage_settings();
        assert_eq!(triage.concurrency, 2);
        assert_eq!(triage.cutoffs.promotions(), 0.9);
        assert_eq!(triage.cutoffs.danger(), 0.85);
        assert_eq!(triage.code_life, Duration::from_secs(8 * 3600));
        assert_eq!(triage.monthly_cap_usd, 1.5);
        assert_eq!(
            triage.price,
            Price {
                input: 0.2,
                output: 1.0
            }
        );
        assert_eq!(config.first_organization_days, 15);
        assert_eq!(config.rhythm().window_closed, Duration::from_secs(600));
    }

    #[test]
    fn a_wrong_file_says_where_without_its_content() {
        let error = AppConfig::from_json(r#"{ "outlook": { "client_id": "abc" }, "secret": "x" }"#)
            .unwrap_err();

        let text = error.to_string();
        assert!(text.contains("line 1"), "{text}");
        assert!(!text.contains("secret"), "{text}");
    }

    #[test]
    fn empty_or_zero_values_are_refused() {
        for text in [
            r#"{ "outlook": { "client_id": " " } }"#,
            r#"{ "outlook": { "client_id": "abc" }, "first_organization_days": 0 }"#,
            r#"{ "outlook": { "client_id": "abc" }, "rhythm": { "window_open_seconds": 0, "window_closed_seconds": 300, "first_retry_seconds": 5 } }"#,
            r#"{ "outlook": { "client_id": "abc" }, "triage": { "ai_calls_at_once": 0 } }"#,
            r#"{ "outlook": { "client_id": "abc" }, "triage": { "code_hours": 0 } }"#,
            r#"{ "outlook": { "client_id": "abc" }, "triage": { "monthly_cap_usd": -1 } }"#,
            r#"{ "outlook": { "client_id": "abc" }, "triage": { "price": { "input": -0.3, "output": 2.5 } } }"#,
            r#"{ "outlook": { "client_id": "abc" }, "triage": { "cutoffs": { "promotions": 0.3 } } }"#,
            r#"{ "outlook": { "client_id": "abc" }, "ai": { "project_id": "Projeto Inventado" } }"#,
        ] {
            assert!(matches!(
                AppConfig::from_json(text),
                Err(ConfigError::Invalid(_))
            ));
        }
    }

    #[test]
    fn a_missing_file_is_told_apart() {
        let dir = tempfile::tempdir().unwrap();

        assert!(matches!(
            AppConfig::read(dir.path()),
            Err(ConfigError::Missing)
        ));
    }
}
