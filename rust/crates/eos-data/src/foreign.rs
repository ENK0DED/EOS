//! What a message says of an answer from outside: kind, position and size, never the text.
//!
//! The reference quotes damaged entries whole. An entry of Home Assistant can hold an
//! address, and an answer can hold thousands of damaged entries, one message each. Here a
//! message names an entry by its place in the answer, and only the first ones singly.
//!
//! The same holds for the errors a provider returns, because its callers log them. So the
//! text of an answer stays where the answer is read:
//!
//! - [`unread`] is the error of a value that cannot be converted,
//! - [`places`] are the places and reasons of an answer with another schema,
//! - [`plain`] is what is left of a sentence the service wrote itself.

use std::fmt::{Display, Write as _};

use eos_log::Level;
use eos_pydantic::errors::ValidationError;
use eos_pydantic::value::Value;

use crate::DataError;

/// The damaged entries of one answer that are named one by one.
pub const NAMED: usize = 5;

/// The kind and the size of a value (`dict of size 3`, `str of size 12`, `float`).
#[must_use]
pub fn kind(value: &Value) -> String {
    let size = match value {
        Value::Dict(dict) => dict.len(),
        Value::List(items) | Value::Tuple(items) => items.len(),
        Value::Str(text) => text.chars().count(),
        _ => return value.type_name(),
    };
    format!("{} of size {size}", value.type_name())
}

/// Why an entry is damaged. A `KeyError` names the missing key and a `TypeError` the types;
/// any other error can quote the value, so only its class is told.
#[must_use]
pub fn reason(error: &DataError) -> String {
    if error.is_key_error() || error.is_type_error() {
        format!("{}: {}", error.class, error.py_str())
    } else {
        error.class.clone()
    }
}

/// The error of a value from outside that cannot be read, with the class of `error`. `place`
/// names the value. A `KeyError` and a `TypeError` name a key or types, and stay.
#[must_use]
pub fn unread(place: impl Display, value: &Value, error: impl Into<DataError>) -> DataError {
    let error = error.into();
    if error.is_key_error() || error.is_type_error() {
        return error;
    }
    DataError::new(
        &error.class,
        format!("{place} cannot be read ({})", kind(value)),
    )
}

/// Field, reason and type of every error of an answer, without the values.
#[must_use]
pub fn places(error: &ValidationError) -> String {
    let mut text = String::new();
    for line in &error.errors {
        let path: Vec<_> = line.loc.iter().map(ToString::to_string).collect();
        let kind = &line.kind;
        let reason = match kind.type_name.as_str() {
            // These reasons quote the value.
            "value_error" | "assertion_error" | "union_tag_invalid" => "Invalid value".to_owned(),
            _ if kind.custom => "Invalid value".to_owned(),
            _ => kind.message(error.input_type),
        };
        let _ = writeln!(
            text,
            "Field: {}\nError: {reason}\nType: {}",
            path.join(" -> "),
            kind.type_name
        );
    }
    text
}

/// The characters of a foreign text that are looked at, and those that are passed on.
const READ: usize = 2000;
const SAID: usize = 200;

/// The plain words of a sentence a service wrote, in at most 200 characters. A word with
/// anything but letters and punctuation can be a number, an address, a key or an encoded
/// form of one, and becomes `…`, as does a word of `secrets`. JSON is no sentence, and
/// any of its values can be private: what follows the first bracket is one `…`.
#[must_use]
pub fn plain(text: &str, secrets: &[&str]) -> String {
    let long = text.char_indices().nth(READ).map(|(end, _)| end);
    let read = match long.into_iter().chain(text.find(['{', '['])).min() {
        // The last word can be the beginning of a longer one.
        Some(end) => text[..end]
            .rsplit_once(char::is_whitespace)
            .map_or("", |(whole, _)| whole),
        None => text,
    };
    let secrets: Vec<String> = secrets
        .iter()
        .flat_map(|secret| secret.split_whitespace())
        .map(str::to_lowercase)
        .collect();
    let secret = |word: &str| {
        let word = word.to_lowercase();
        let bare = word.trim_matches(|c: char| !c.is_alphabetic());
        // A short word of a passphrase is a part of many others.
        secrets
            .iter()
            .any(|secret| bare == secret || secret.chars().count() >= 4 && word.contains(secret))
    };
    let mut said = Vec::new();
    let mut length = 0;
    let mut cut = read.len() < text.len();
    for word in read.split_whitespace() {
        let known = word
            .chars()
            .all(|c| c.is_alphabetic() || ".,;:!?()'\"-".contains(c));
        let word = if known && !secret(word) { word } else { "…" };
        length += word.chars().count() + 1;
        // The mark of the cut has to fit too.
        if length >= SAID {
            cut = true;
            break;
        }
        said.push(word);
    }
    if cut {
        said.push("…");
    }
    said.join(" ")
}

/// Logs the damaged entries of one answer: the first [`NAMED`] by their position, then, when
/// it is dropped, one message with their number if there were more.
pub struct Skipped {
    level: Level,
    module: &'static str,
    /// `Skipping malformed forecast entry`: the message up to the position.
    message: &'static str,
    count: usize,
    quiet: bool,
}

impl Skipped {
    /// Nothing skipped yet.
    #[must_use]
    pub fn new(level: Level, module: &'static str, message: &'static str) -> Self {
        Self {
            level,
            module,
            message,
            count: 0,
            quiet: false,
        }
    }

    /// Without messages, for an answer that is read again: the first reading wrote them.
    #[must_use]
    pub fn read_before(self) -> Self {
        Self {
            quiet: true,
            ..self
        }
    }

    /// The entry at `index` (from 0) is skipped because of `error`. `value` is what is
    /// damaged: the entry or its time stamp.
    #[track_caller]
    pub fn entry(&mut self, index: usize, value: &Value, error: &DataError) {
        self.count += 1;
        if self.count <= NAMED && !self.quiet {
            eos_log::log(
                self.level,
                self.module,
                format_args!(
                    "{} at index {index} ({}): {}",
                    self.message,
                    kind(value),
                    reason(error)
                ),
            );
        }
    }
}

impl Drop for Skipped {
    fn drop(&mut self) {
        if self.count > NAMED && !self.quiet {
            eos_log::log(
                self.level,
                self.module,
                format_args!(
                    "{}: {} in this answer, the first {NAMED} are named above.",
                    self.message, self.count
                ),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_are_named_by_position_and_then_counted() {
        let secret = Value::from("Main Street 1");
        let error = DataError::value("Unable to parse string [Main Street 1]");
        for (count, lines) in [(0, 0), (1, 1), (NAMED, NAMED), (8192, NAMED + 1)] {
            let ((), logged) = eos_log::capture(Level::Debug, || {
                let mut skipped = Skipped::new(Level::Warning, "a", "Skipping entry");
                for index in 0..count {
                    skipped.entry(index, &secret, &error);
                }
            });
            assert_eq!(logged.len(), lines, "{count}");
            assert!(logged.iter().all(|e| !e.message.contains("Main")));
            if lines > 0 {
                assert_eq!(
                    logged[0].message,
                    "Skipping entry at index 0 (str of size 13): ValueError"
                );
            }
            if lines > NAMED {
                assert_eq!(
                    logged[NAMED].message,
                    "Skipping entry: 8192 in this answer, the first 5 are named above."
                );
            }
        }
        assert_eq!(reason(&DataError::key("watts")), "KeyError: 'watts'");
        assert_eq!(kind(&Value::List(vec![secret])), "list of size 1");
        assert_eq!(kind(&Value::None), "NoneType");
    }

    #[test]
    fn an_unread_value_is_named_and_not_quoted() {
        let value = Value::from("Main Street 1");
        let error = eos_time::pystr::float("Main Street 1").unwrap_err();
        let error = unread("The price at index 3", &value, error);
        assert_eq!(
            error,
            DataError::value("The price at index 3 cannot be read (str of size 13)")
        );
        assert_eq!(
            unread("x", &value, DataError::key("watts")),
            DataError::key("watts")
        );
    }

    #[test]
    fn only_plain_words_of_a_service_pass() {
        let said = |text: &str| plain(text, &["geheimnis", "two words"]);
        for (text, plain) in [
            (
                "Not allowed: \"viewer\" (home-id), sorry!",
                "Not allowed: \"viewer\" (home-id), sorry!",
            ),
            ("for example%2BPriva now", "for … now"),
            (r"for \u0065xample now", "for … now"),
            ("ToKeN A1B2C3D4", "ToKeN …"),
            ("at 4.8137154e1 / 11.5", "at … … …"),
            ("see https://ken:pw@a.example/x", "see …"),
            ("a\nb\tc", "a b c"),
            ("got 'Geheimnis', of two, words.", "got … of … …"),
            (r#"{"password": "swordfish"}"#, "…"),
            (r#"Refused: ["swordfish", "x"] sorry"#, "Refused: …"),
            ("", ""),
        ] {
            assert_eq!(said(text), plain);
        }
        let long = said(&"word ".repeat(1000));
        assert!((190..=SAID).contains(&long.chars().count()));
        assert!(long.ends_with("word …"));
        // Neither the end of a word that was cut nor a word without an end is told.
        assert_eq!(said(&format!("{} geheim", "x".repeat(READ - 5))), "…");
        assert_eq!(said(&"x".repeat(READ + 1)), "…");
        assert_eq!(said("two networks"), "… networks");
    }
}
