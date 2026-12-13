//! Compatibility exports of the original section constructors.

pub use eos_cache::cachesettings::cache_common_settings;
use eos_pydantic::ext::PathObject;
use eos_pydantic::schema::ModelClass;
use std::sync::Arc;

/// `CacheCommonSettings.path()`: `/data/cache` in the Home Assistant add-on, else
/// `general.data_folder_path / subpath`, `None` without either.
#[must_use]
pub fn cache_path(
    home_assistant_addon: bool,
    data_folder_path: Option<&PathObject>,
    subpath: Option<&PathObject>,
) -> Option<PathObject> {
    if home_assistant_addon {
        return Some(PathObject::new("/data/cache", true));
    }
    let (base, sub) = (data_folder_path?, subpath?);
    if sub.text.starts_with('/') {
        return Some(sub.clone());
    }
    let joined = if base.text.ends_with('/') {
        format!("{}{}", base.text, sub.text)
    } else {
        format!("{}/{}", base.text, sub.text)
    };
    Some(PathObject::new(&joined, base.concrete))
}

/// `core/database.py:database_providers`.
pub const DATABASE_PROVIDERS: [&str; 3] = ["LMDB", "SQLite", "NoDB"];

/// Database settings with provider validation.
#[must_use]
pub fn database_common_settings() -> Arc<ModelClass> {
    Arc::clone(eos_database::settings::database_common_settings())
}

/// Thermal planning settings with zone and tracking validation.
#[must_use]
pub fn thermal_common_settings() -> Arc<ModelClass> {
    Arc::clone(eos_thermal::thermalsettings::thermal_common_settings())
}
