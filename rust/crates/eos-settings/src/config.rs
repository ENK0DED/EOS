//! `SettingsConfigDict` and the `model_config` of `BaseSettings` (`pydantic_settings/main.py`):
//! the keys that EOS sets or inherits by default, with their defaults.

use eos_pydantic::schema::{Config, Extra};

/// `env_prefix_target`: where `env_prefix` applies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrefixTarget {
    /// `'variable'` (the default): to the environment name of a field's name.
    Variable,
    /// `'alias'`: to the environment name of a field's alias.
    Alias,
    /// `'all'`: to both.
    All,
}

/// The settings keys of a settings class's `model_config`. [`Default`] holds the values of
/// `BaseSettings.model_config`.
#[derive(Debug, Clone)]
pub struct SettingsConfig {
    /// `case_sensitive`.
    pub case_sensitive: bool,
    /// `nested_model_default_partial_update`.
    pub nested_model_default_partial_update: bool,
    /// `env_prefix`.
    pub env_prefix: String,
    /// `env_prefix_target`.
    pub env_prefix_target: PrefixTarget,
    /// `env_ignore_empty`.
    pub env_ignore_empty: bool,
    /// `env_nested_delimiter`.
    pub env_nested_delimiter: Option<String>,
    /// `env_nested_max_split`.
    pub env_nested_max_split: Option<i64>,
    /// `env_parse_none_str`.
    pub env_parse_none_str: Option<String>,
    /// `env_parse_enums`.
    pub env_parse_enums: Option<bool>,
    /// `env_file`: reading a dotenv file is not ported (`rust/PORTING.md`), so only `None`
    /// builds a dotenv source.
    pub env_file: Option<String>,
    /// `secrets_dir`: reading secret files is not ported, so only `None` builds a secrets
    /// source.
    pub secrets_dir: Option<String>,
    /// `json_file`: the files of a `JsonConfigSettingsSource` built without `json_file=`.
    pub json_file: Option<Vec<String>>,
    /// `json_file_encoding`: `None` and the names Python's codec lookup takes for UTF-8
    /// (`json::is_utf8_encoding`) are ported.
    pub json_file_encoding: Option<String>,
    /// `enable_decoding`.
    pub enable_decoding: bool,
}

impl Default for SettingsConfig {
    fn default() -> Self {
        Self {
            case_sensitive: false,
            nested_model_default_partial_update: false,
            env_prefix: String::new(),
            env_prefix_target: PrefixTarget::Variable,
            env_ignore_empty: false,
            env_nested_delimiter: None,
            env_nested_max_split: None,
            env_parse_none_str: None,
            env_parse_enums: None,
            env_file: None,
            secrets_dir: None,
            json_file: None,
            json_file_encoding: None,
            enable_decoding: true,
        }
    }
}

/// The pydantic keys of `BaseSettings.model_config`: `extra='forbid'`,
/// `arbitrary_types_allowed=True`, `validate_default=True`. A settings class declares its
/// model with this config and changes what its own `model_config` sets.
#[must_use]
pub fn base_settings_model_config() -> Config {
    Config {
        extra: Extra::Forbid,
        arbitrary_types_allowed: true,
        validate_default: true,
        ..Config::default()
    }
}
