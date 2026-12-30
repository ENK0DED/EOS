//! What a message may not tell: passwords, tokens and keys.
//!
//! The log says what the reference says, also of answers from outside. Only what gives access
//! to something is replaced: the secrets of the running configuration ([`Known::refresh`]) and
//! what stands behind the usual names of a secret. [`Known::clean`] runs once, in front of
//! every output ([`crate::Outputs::write`]).
//!
//! Every rule marks ranges of the original message, and all of them are replaced at once:
//! no rule sees, or is misled by, what another one left.

use std::ops::Range;
use std::sync::LazyLock;

use eos_config::config::ConfigEos;
use eos_config::secretnames::is_secret_key;
use eos_pydantic::value::{Int, Value};
use regex::Regex;

const MASK: &str = "***";

/// Shorter values are no secrets, and would turn ordinary text into stars.
const SHORTEST: usize = 4;

/// A secret of fewer characters counts only as a word of its own.
const WORD: usize = 8;

/// Former secrets that stay protected after a change: work that began before still logs.
const FORMER: usize = 256;

/// The part of a message that is kept, in bytes: an answer from outside can be large, and the
/// filter runs while other messages wait.
///
/// A line of the log file holds a message three times, and a byte takes at most six in JSON.
/// The log endpoint reads such a line (`logread::MAX_LINE`, 1 MiB).
const LONGEST: usize = 16 * 1024;

/// The secrets of this installation.
#[derive(Default)]
pub(crate) struct Known {
    secrets: Vec<String>,
}

impl Known {
    /// Before the first configuration: the secrets of the environment.
    pub(crate) fn environment() -> Self {
        let mut found = Self::default();
        for (name, value) in std::env::vars_os() {
            let (Some(name), Some(value)) = (name.to_str(), value.to_str()) else {
                continue;
            };
            if is_secret_key(name.rsplit("__").next().unwrap_or(name)) {
                found.secret(value);
            }
            found.credentials(value);
        }
        found
    }

    /// Learn the secrets of the running configuration. The last former ones stay known.
    pub(crate) fn refresh(&mut self, config: &ConfigEos) {
        let mut found = Self::default();
        found.walk("", config.instance(), 0);
        self.learn(found);
    }

    fn learn(&mut self, found: Self) {
        let room = found.secrets.len() + FORMER;
        let former = std::mem::take(&mut self.secrets);
        for secret in found.secrets.into_iter().chain(former) {
            if self.secrets.len() < room && !self.secrets.contains(&secret) {
                self.secrets.push(secret);
            }
        }
    }

    /// The message without secrets, and of a bounded length.
    pub(crate) fn clean(&self, message: &str) -> String {
        let text = &message[..self.end(message)];
        let mut marks: Vec<Range<usize>> = Vec::new();
        for secret in &self.secrets {
            let part = secret.chars().count() < WORD;
            marks.extend(
                text.match_indices(secret.as_str())
                    .map(|(at, found)| at..at + found.len())
                    .filter(|range| !(part && within_word(text, range))),
            );
        }
        for (form, applies) in RULES.iter() {
            for found in form.captures_iter(text) {
                if let Some(value) = found.name("v")
                    && applies(value.as_str())
                {
                    marks.push(value.range());
                }
            }
        }
        let mut clean = replace(text, marks);
        if text.len() < message.len() {
            clean.push_str(&format!(
                " ... (cut: {} of {} bytes)",
                text.len(),
                message.len()
            ));
        }
        clean
    }

    /// Where a message is cut: after a word, and not inside of a secret.
    fn end(&self, text: &str) -> usize {
        if text.len() <= LONGEST {
            return text.len();
        }
        let longest = text.floor_char_boundary(LONGEST);
        let mut end = text[..longest].rfind(char::is_whitespace).unwrap_or(0);
        for secret in &self.secrets {
            let from = text.floor_char_boundary(end.saturating_sub(secret.len()));
            let to = text.floor_char_boundary(end.saturating_add(secret.len()));
            if let Some(at) = text[from..to].find(secret.as_str())
                && from + at + secret.len() > end
            {
                end = from + at;
            }
        }
        end
    }

    fn walk(&mut self, name: &str, value: &Value, depth: usize) {
        if depth > 64 {
            return;
        }
        match value {
            Value::Model(model) => {
                for (name, value) in model.dict.iter().chain(model.extra.iter().flatten()) {
                    self.walk(name, value, depth + 1);
                }
            }
            Value::Dict(dict) => {
                for (key, value) in dict.iter() {
                    self.walk(key.as_str_like().unwrap_or(name), value, depth + 1);
                }
            }
            Value::List(items) | Value::Tuple(items) | Value::Set(items) => {
                for item in items {
                    self.walk(name, item, depth + 1);
                }
            }
            Value::Int(Int::Small(number)) if is_secret_key(name) => {
                self.secret(&number.to_string());
            }
            _ => {
                if let Some(text) = value.as_str_like() {
                    if is_secret_key(name) {
                        self.secret(text);
                    }
                    self.credentials(text);
                }
            }
        }
    }

    fn secret(&mut self, text: &str) {
        // Of a token with a line break a message can hold one line.
        for part in std::iter::once(text).chain(text.lines()).map(str::trim) {
            if part.chars().count() >= SHORTEST
                && part != MASK
                && !self.secrets.iter().any(|known| known == part)
            {
                self.secrets.push(part.to_owned());
            }
        }
    }

    /// The passwords and keys inside a URL or a connection string.
    fn credentials(&mut self, text: &str) {
        if let Some((_, rest)) = text.split_once("://") {
            if let Some((login, _)) = rest.rsplit_once('@')
                && let Some((_, password)) = login.split_once(':')
                && no_port(password)
            {
                self.secret(password);
                self.secret(&unquote(password));
            }
            for pair in rest.split(['?', '&', '#']).skip(1) {
                if let Some((name, value)) = pair.split_once('=')
                    && (is_secret_key(name)
                        || matches!(name, "key" | "auth" | "pin" | "code" | "pwd" | "sig"))
                {
                    self.secret(value);
                    self.secret(&unquote(value));
                }
            }
            // The path of a webhook can hold its key.
            let path = rest.split(['?', '#']).next().unwrap_or_default();
            for part in path.split('/').skip(1).filter(|part| random(part)) {
                self.secret(part);
            }
        }
        for found in ASSIGNED.captures_iter(text) {
            if let Some(value) = found.name("v") {
                self.secret(value.as_str().trim_matches(['\'', '"']));
            }
        }
    }
}

/// Whether a part of the path of a configured URL looks drawn at random, like the id of a
/// webhook: long, with digits, and hexadecimal or with capital letters. The name of an entity
/// or of a flow is neither.
fn random(value: &str) -> bool {
    let any = |of: fn(&u8) -> bool| value.as_bytes().iter().any(of);
    let all = |of: fn(&u8) -> bool| value.bytes().all(|byte| byte == b'-' || of(&byte));
    value.len() >= 20
        && any(u8::is_ascii_digit)
        && (all(u8::is_ascii_hexdigit)
            || any(u8::is_ascii_uppercase)
                && all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_'))
}

/// Whether a range is only a part of a word.
fn within_word(text: &str, range: &Range<usize>) -> bool {
    let inside = |c: char| c.is_alphanumeric() || "_-".contains(c);
    text[..range.start].ends_with(inside) || text[range.end..].starts_with(inside)
}

/// `urllib.parse.unquote`, with the bytes that are no UTF-8 replaced.
fn unquote(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut plain = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = (bytes[at] == b'%')
            .then(|| bytes.get(at + 1..at + 3))
            .flatten()
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        plain.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&plain).into_owned()
}

/// A quoted text, as `repr` and JSON write it.
/// A text that was cut has no closing quote.
const QUOTED: &str = r#"(?:'(?:[^'\\]|\\.)*(?:'|$)|"(?:[^"\\]|\\.)*(?:"|$))"#;

/// The names of `name=value` pairs whose value is a secret.
const NAMES: &str =
    r"[\w-]*(?:token|password|passwd|pwd|passphrase|secret|api[_-]?key|sesskey|dsn)";

fn compile(form: &str) -> Regex {
    match Regex::new(form) {
        Ok(form) => form,
        // The expressions are constants, and a test compiles them all.
        Err(error) => unreachable!("{error}"),
    }
}

/// `password=value` of a connection string or a log line.
static ASSIGNED: LazyLock<Regex> = LazyLock::new(|| {
    compile(&format!(
        r#"(?is)\b{{start-half}}{NAMES}['"]?\s*=\s*(?P<v>{QUOTED}|[^\s'",;&)\]}}]+)"#
    ))
});

/// What is a secret by its place (the group `v`), and when.
type Rule = (Regex, fn(&str) -> bool);

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |form: &str, applies: fn(&str) -> bool| (compile(form), applies);
    let always: fn(&str) -> bool = |_| true;
    vec![
        // The header itself, quoted or up to the end of the line.
        rule(
            &format!(
                r#"(?i)authorization(?:['"]?\s*[:=]|['"]\s*,)\s*(?P<v>b?(?s:{QUOTED})|[^\s'"][^\n]*)"#
            ),
            always,
        ),
        rule(
            r#"\b(?:(?i:bearer)|Token|Basic|TOKEN|BASIC)[\s:]+['"]?(?P<v>[^\s'",;)]+)"#,
            credential,
        ),
        rule(r#"\b(?:token|basic)\s+(?P<v>[^\s'",;)]+)"#, looks_secret),
        (ASSIGNED.clone(), always),
        // `'token': 'value'` of a dict or JSON, `X-API-Key: value` of a header.
        rule(
            &format!(r#"(?is)\b{{start-half}}{NAMES}['"]?\s*:\s*(?P<v>{QUOTED})"#),
            always,
        ),
        rule(
            &format!(r#"(?i)\b{{start-half}}{NAMES}['"]?\s*:\s*(?P<v>[^\s'",;)\]}}]+)"#),
            looks_secret,
        ),
        // The password of a URL.
        rule(r"://[^\s/:@]*:(?P<v>[^\s/]+)@", no_port),
        // Who knows the address of a webhook of Home Assistant can call it.
        rule(r#"/api/webhook/(?P<v>[^\s/?#'",;)]+)"#, always),
    ]
});

/// Words that follow `token` or `Basic` in ordinary text.
const ORDINARY: [&str; 14] = [
    "auth",
    "authentication",
    "authorization",
    "available",
    "credentials",
    "expired",
    "found",
    "invalid",
    "missing",
    "rejected",
    "required",
    "token",
    "tokens",
    "format",
];

/// Whether the text between `:` and `@` of a URL is a password: after a port the `@` belongs to
/// the path or the query.
fn no_port(value: &str) -> bool {
    !value
        .trim_start_matches(|c: char| c.is_ascii_digit())
        .starts_with(['/', '?', '#'])
}

/// What follows the scheme of an authorization header.
fn credential(value: &str) -> bool {
    let word = value.trim_end_matches(['.', ':', '!', '?']);
    word.chars().count() >= SHORTEST && !ORDINARY.contains(&word)
}

/// A value no sentence contains: digits, capitals inside, signs, or very long.
fn looks_secret(value: &str) -> bool {
    let value = value.trim_end_matches(['.', ':', '!', '?']);
    value.chars().count() >= SHORTEST
        && (value.len() >= 20
            || value
                .chars()
                .skip(1)
                .any(|c| c.is_ascii_digit() || c.is_ascii_uppercase() || "+/=".contains(c)))
}

/// Replace all ranges at once. What overlaps goes together.
fn replace(text: &str, mut marks: Vec<Range<usize>>) -> String {
    marks.sort_by_key(|range| range.start);
    let mut clean = String::with_capacity(text.len());
    let mut at = 0;
    for range in marks {
        if range.start >= at {
            clean.push_str(&text[at..range.start]);
            clean.push_str(MASK);
        }
        at = at.max(range.end);
    }
    clean.push_str(&text[at..]);
    clean
}

#[cfg(test)]
#[path = "privacy/tests.rs"]
mod tests;
