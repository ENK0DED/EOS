//! The part of babel 2.19.0 that `TimeWindow.validate_day_of_week_with_locale` calls:
//! `babel.dates.get_day_names("wide", locale=...)`, which is
//! `Locale.parse(locale).days["format"]["wide"]` (`babel/dates.py:get_day_names`,
//! `babel/core.py:Locale.parse`, `parse_locale`, `get_locale_identifier`,
//! `Locale.__init__`, `babel/localedata.py:exists`, `load`).
//!
//! The locale data are the files of `babel/locale-data`, compiled into the crate by
//! `tools/generate.py` (`babel_tables.rs`): the day names of every file, merged with the
//! data it inherits, and the alias and likely-subtag tables of `babel/global.dat`.
//!
//! An identifier that `localedata.exists` accepts only through `normalize_locale` (its
//! `strip().lower()` equals the lowered name of a file, as for the variant `"POSIX "` of
//! `"en_US_POSIX "`) makes Babel load the data of the parent and then open the file of the
//! identifier itself, which does not exist: `FileNotFoundError` naming
//! `<folder>/<identifier>.dat`, the folder being [`locale_data_dir`].
//! `normalize_locale` also compares the names in `localedata._cache`, but only data whose
//! file was opened go there, so they are names of files as well.
//!
//! Not ported (`NotImplementedError`): the empty identifier, which Babel replaces by the
//! locale of the process (`LC_TIME`); the validator never passes it (`if self.locale:`).

use std::sync::RwLock;

use eos_time::error::Kind;
use eos_time::pystr;

use crate::babel_tables::{
    CASED, DAY_NAMES, LANGUAGE_ALIASES, LIKELY_SUBTAGS, SCRIPT_ALIASES, STEMS, TERRITORY_ALIASES,
    TITLE, VARIANT_ALIASES,
};
use crate::error::{Error, Result};

/// The parts of a locale identifier: `(language, territory, script, variant, modifier)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parts {
    /// Language, lower case.
    pub language: String,
    /// Territory.
    pub territory: Option<String>,
    /// Script.
    pub script: Option<String>,
    /// Variant.
    pub variant: Option<String>,
    /// Modifier (after `@`); `parse_locale` returns it only when it is not empty.
    pub modifier: Option<String>,
}

fn lookup(table: &'static [(&'static str, &'static str)], key: &str) -> Option<&'static str> {
    table
        .binary_search_by(|(k, _)| k.as_bytes().cmp(key.as_bytes()))
        .ok()
        .map(|i| table[i].1)
}

fn stem(name: &str) -> Option<usize> {
    STEMS
        .binary_search_by(|(k, _)| k.as_bytes().cmp(name.as_bytes()))
        .ok()
        .map(|i| STEMS[i].1)
}

fn in_ranges(table: &[(u32, u32)], c: char) -> bool {
    let code = u32::from(c);
    table
        .binary_search_by(|&(start, end)| {
            if end < code {
                std::cmp::Ordering::Less
            } else if start > code {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// `s.title()` (`Objects/unicodeobject.c:do_title`): a character after a cased one is
/// lowered (with the final-sigma rule of the whole string), any other one title-cased.
pub fn title(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let lowered = pystr::lower(s);
    let lowered: Vec<char> = lowered.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut previous_is_cased = false;
    // Where the lower-case mapping of each character starts in `lowered`.
    let mut offset = 0;
    for &c in &chars {
        let own = pystr::lower(&c.to_string());
        let length = if c == '\u{3a3}' {
            1
        } else {
            own.chars().count()
        };
        if previous_is_cased {
            out.extend(&lowered[offset..offset + length]);
        } else {
            let code = u32::from(c);
            match TITLE.binary_search_by_key(&code, |&(k, _)| k) {
                Ok(i) => out.extend(
                    TITLE[i]
                        .1
                        .into_iter()
                        .take_while(|&p| p != 0)
                        .filter_map(char::from_u32),
                ),
                Err(_) => out.push_str(&pystr::upper(&c.to_string())),
            }
        }
        offset += length;
        previous_is_cased = in_ranges(CASED, c);
    }
    out
}

/// `parse_locale(identifier, sep="_")`.
///
/// # Errors
///
/// The `ValueError`s of babel: `empty locale identifier`, `expected only letters, got
/// '...'`, `'...' is not a valid locale identifier`.
pub fn parse_locale(identifier: &str) -> Result<Parts> {
    if identifier.is_empty() {
        return Err(Error::value("empty locale identifier"));
    }
    let (identifier, modifier) = match identifier.split_once('@') {
        Some((head, tail)) => (head, tail),
        None => (identifier, ""),
    };
    let identifier = match identifier.split_once('.') {
        Some((head, _)) => head,
        None => identifier,
    };
    let mut parts: Vec<&str> = identifier.split('_').collect();
    let language = pystr::lower(parts.remove(0));
    if !pystr::str_is_alpha(&language) {
        return Err(Error::value(format!(
            "expected only letters, got {}",
            pystr::repr(&language)
        )));
    }
    let (mut script, mut territory, mut variant) = (None, None, None);
    let length = |s: &str| s.chars().count();
    if !parts.is_empty() && length(parts[0]) == 4 && pystr::str_is_alpha(parts[0]) {
        script = Some(title(parts.remove(0)));
    }
    if !parts.is_empty() {
        if length(parts[0]) == 2 && pystr::str_is_alpha(parts[0]) {
            territory = Some(pystr::upper(parts.remove(0)));
        } else if length(parts[0]) == 3 && pystr::str_is_digit(parts[0]) {
            territory = Some(parts.remove(0).to_owned());
        }
    }
    if let Some(first) = parts.first() {
        let lead = first.chars().next();
        if (length(first) == 4 && lead.is_some_and(pystr::is_digit))
            || (length(first) >= 5 && lead.is_some_and(pystr::is_alpha))
        {
            // `parts.pop()`: the last part, after the first was tested.
            variant = parts.pop().map(pystr::upper);
        }
    }
    if !parts.is_empty() {
        return Err(Error::value(format!(
            "{} is not a valid locale identifier",
            pystr::repr(identifier)
        )));
    }
    Ok(Parts {
        language,
        territory,
        script,
        variant,
        modifier: (!modifier.is_empty()).then(|| modifier.to_owned()),
    })
}

/// `get_locale_identifier((language, territory, script, variant, modifier))`: the parts
/// that are not empty, joined by `_`, and `@modifier`.
pub fn get_locale_identifier(parts: &Parts) -> String {
    let joined: Vec<&str> = [
        Some(parts.language.as_str()),
        parts.script.as_deref(),
        parts.territory.as_deref(),
        parts.variant.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect();
    let ret = joined.join("_");
    match parts.modifier.as_deref() {
        Some(modifier) if !modifier.is_empty() => format!("{ret}@{modifier}"),
        _ => ret,
    }
}

/// The default of [`locale_data_dir`]: where `babel/locale-data` lies relative to the
/// `site-packages` folder of a Python installation.
pub const DEFAULT_LOCALE_DATA_DIR: &str = "babel/locale-data";

static LOCALE_DATA_DIR: RwLock<Option<String>> = RwLock::new(None);

/// The folder of Babel's locale data (`localedata._dirname`), which the `FileNotFoundError`
/// of a missing locale file names: [`DEFAULT_LOCALE_DATA_DIR`] until
/// [`set_locale_data_dir`] sets another one.
pub fn locale_data_dir() -> String {
    LOCALE_DATA_DIR
        .read()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone()
        .unwrap_or_else(|| DEFAULT_LOCALE_DATA_DIR.to_owned())
}

/// Set the folder of Babel's locale data for the whole process (the absolute path of the
/// installation's `babel/locale-data` gives the message of Python).
pub fn set_locale_data_dir(dir: impl Into<String>) {
    *LOCALE_DATA_DIR
        .write()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(dir.into());
}

/// `localedata.resolve_locale_filename(name)`: `os.path.join(folder, f"{base}.dat")` of the
/// base name of `name`.
fn locale_filename(name: &str) -> String {
    let base = name.rsplit('/').next().unwrap_or(name);
    let dir = locale_data_dir();
    if dir.is_empty() || dir.ends_with('/') {
        format!("{dir}{base}.dat")
    } else {
        format!("{dir}/{base}.dat")
    }
}

/// What `localedata.exists(name)` and a later `load(name)` give.
enum Exists {
    /// No data.
    No,
    /// The data of the file `stem` (the base name of `name`).
    Data(usize),
}

/// `localedata.exists(name)`, and the data `load(name)` reads for it.
fn exists(name: &str) -> Result<Exists> {
    if name.is_empty() {
        return Ok(Exists::No);
    }
    // `os.path.basename`: `load` reads the same base name.
    let base = name.rsplit('/').next().unwrap_or(name);
    if let Some(days) = stem(base) {
        return Ok(Exists::Data(days));
    }
    let normalized = pystr::lower(pystr::strip(name));
    let matches = STEMS
        .iter()
        .any(|(k, _)| *k != "root" && pystr::lower(k) == normalized);
    if matches {
        // `Locale` takes `name`; reading `.days` loads the parent, then opens `name.dat`.
        return Err(Error::FileNotFound(locale_filename(name)));
    }
    Ok(Exists::No)
}

/// `Locale(*parts)`: the data of the locale, `None` for `UnknownLocaleError`.
fn try_load(parts: &Parts) -> Result<Option<usize>> {
    let identifier = get_locale_identifier(parts);
    if let Exists::Data(days) = exists(&identifier)? {
        return Ok(Some(days));
    }
    let without_modifier = identifier.split('@').next().unwrap_or(&identifier);
    if let Exists::Data(days) = exists(without_modifier)? {
        return Ok(Some(days));
    }
    Ok(None)
}

/// `_try_load_reducing(parts)`: the parts, then language and territory alone.
fn try_load_reducing(parts: &Parts) -> Result<Option<usize>> {
    if let Some(days) = try_load(parts)? {
        return Ok(Some(days));
    }
    try_load(&Parts {
        language: parts.language.clone(),
        territory: parts.territory.clone(),
        script: None,
        variant: None,
        modifier: None,
    })
}

/// `Locale.parse(identifier)` (`sep="_"`, `resolve_likely_subtags=True`): the index of the
/// day names of the locale it finds.
fn parse(identifier: &str) -> Result<usize> {
    if identifier.is_empty() {
        return Err(Error::new(
            Kind::NotImplementedError,
            "babel replaces an empty locale by the locale of the process (LC_TIME): not ported",
        ));
    }
    let posix_stem = identifier.split('.').next().unwrap_or(identifier);
    let upper = pystr::upper(posix_stem);
    let identifier = if upper == "C" || upper == "POSIX" {
        "en_US_POSIX"
    } else {
        identifier
    };
    let parts = parse_locale(identifier)?;
    let input_id = get_locale_identifier(&parts);
    if let Some(days) = try_load(&parts)? {
        return Ok(days);
    }
    let language = lookup(LANGUAGE_ALIASES, &parts.language)
        .map_or_else(|| parts.language.clone(), str::to_owned);
    let territory = match parts.territory.as_deref() {
        Some(t) => {
            lookup(TERRITORY_ALIASES, t).map_or_else(|| Some(t.to_owned()), |a| Some(a.to_owned()))
        }
        // `.get(territory or '', (territory,))[0]`: there is no alias of ''.
        None => lookup(TERRITORY_ALIASES, "").map(str::to_owned),
    };
    let alias = |table, value: &Option<String>| match value.as_deref() {
        Some(v) => lookup(table, v).map_or_else(|| Some(v.to_owned()), |a| Some(a.to_owned())),
        None => lookup(table, "").map(str::to_owned),
    };
    let script = alias(SCRIPT_ALIASES, &parts.script);
    let variant = alias(VARIANT_ALIASES, &parts.variant);
    let territory = territory.filter(|t| t != "ZZ");
    let script = script.filter(|s| s != "Zzzz");
    let parts = Parts {
        language,
        territory,
        script,
        variant,
        modifier: parts.modifier,
    };
    let new_id = get_locale_identifier(&parts);
    if let Some(likely) = lookup(LIKELY_SUBTAGS, &new_id)
        && let Some(days) = try_load_reducing(&parse_locale(likely)?)?
    {
        return Ok(days);
    }
    if let Some(likely) = lookup(LIKELY_SUBTAGS, &parts.language) {
        let likely = parse_locale(likely)?;
        if let Some(days) = try_load_reducing(&Parts {
            language: likely.language,
            territory: parts.territory,
            script: likely.script,
            variant: likely.variant,
            modifier: likely.modifier,
        })? {
            return Ok(days);
        }
    }
    Err(Error::UnknownLocale(input_id))
}

/// `[get_day_names("wide", locale=locale)[i] for i in range(7)]`: the wide format day
/// names of the locale, Monday first.
///
/// # Errors
///
/// The `ValueError` of `parse_locale`, `UnknownLocaleError`, the `FileNotFoundError` of an
/// identifier that only `normalize_locale` accepts, and `NotImplementedError` for the empty
/// identifier.
pub fn day_names(locale: &str) -> Result<[&'static str; 7]> {
    Ok(DAY_NAMES[parse(locale)?])
}
