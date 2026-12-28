//! What a message may not tell: secrets, logins, places, hosts, folders and rejected input.
//!
//! [`Known::clean`] runs once, in front of every output ([`crate::Outputs::write`]), so a
//! new message is safe without a thought about it. It is made for our own messages. What
//! others write does not get here: `eos_data::foreign` and `eos_requests::Error::told`
//! keep it out where it is read. So this filter looks for the values of the running
//! configuration ([`Known::refresh`]) as they are, and for the few forms our messages have.
//!
//! Every rule marks ranges of the original message, and all of them are replaced at once:
//! no rule sees, or is misled by, what another one left. In doubt a rule takes too much.

use std::borrow::Cow;
use std::net::IpAddr;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use eos_config::config::ConfigEos;
use eos_config::general::path_of;
use eos_config::secretnames::is_secret_key;
use eos_log::Address;
use eos_providersettings::idna;
use eos_pydantic::value::{Int, Value};
use regex::Regex;

const MASK: &str = "***";

/// Shorter values are no secrets, and would turn ordinary text into stars.
const SHORTEST: usize = 4;

/// A secret of fewer characters counts only as a word of its own.
const WORD: usize = 8;

/// Former values of a kind that stay protected after a change: work that began before
/// still logs.
const FORMER: usize = 256;

/// The part of a message that is read, in bytes: the filter runs while other messages wait.
/// The longest recorded message of the reference has 546 characters.
///
/// A line of the log file holds a message three times, a byte takes at most six in JSON, and
/// `<host>` can replace a single letter. The log endpoint reads such a line
/// (`logread::MAX_LINE`, 1 MiB).
const LONGEST: usize = 16 * 1024;

/// A range of the message and what replaces it.
type Mark = (Range<usize>, Cow<'static, str>);

/// What the filter knows about this installation, or found in a configuration.
#[derive(Default)]
pub(crate) struct Known {
    secrets: Vec<String>,
    /// `latitude` and `longitude` settings.
    places: Vec<f64>,
    /// Hosts the user configured, in their [`canonical`] form.
    hosts: Vec<String>,
    /// Folders and the names that replace them.
    folders: Vec<(String, &'static str)>,
}

/// Puts the values found now before the former ones.
fn remember<T: PartialEq>(known: &mut Vec<T>, found: Vec<T>) {
    let room = found.len() + FORMER;
    let former = std::mem::replace(known, Vec::with_capacity(found.len()));
    for value in found.into_iter().chain(former) {
        if known.len() < room && !known.contains(&value) {
            known.push(value);
        }
    }
}

impl Known {
    /// Before the first configuration: the secrets and folders of the environment.
    pub(crate) fn environment() -> Self {
        let mut found = Self::default();
        for (name, value) in std::env::vars_os() {
            let (Some(name), Some(value)) = (name.to_str(), value.to_str()) else {
                continue;
            };
            let name = name.rsplit("__").next().unwrap_or(name);
            if is_secret_key(name) {
                found.secret(value);
            }
            found.credentials(value);
            found.host(&name.to_ascii_lowercase(), value);
            match name {
                "EOS_DIR" => found.folder(value, "<data>"),
                "EOS_CONFIG_DIR" => found.folder(value, "<config>"),
                "HOME" => found.folder(value, "<home>"),
                _ => {}
            }
        }
        found
    }

    /// Learn the values of the running configuration. The last former ones stay known.
    pub(crate) fn refresh(&mut self, config: &ConfigEos) {
        let mut found = Self::default();
        found.walk("", config.instance(), 0);
        let folder = |key| {
            let value = config.get_nested_value(key).ok()?;
            path_of(Some(&value)).map(|path| path.text)
        };
        let data = folder("general/data_folder_path");
        let addon = matches!(
            config.get_nested_value("general/home_assistant_addon"),
            Ok(Value::Bool(true))
        );
        if let Some(cache) = config.section("cache").and_then(|cache| {
            let general = eos_cache::cachesettings::General {
                home_assistant_addon: addon,
                data_folder_path: data.clone(),
            };
            path_of(
                eos_cache::cachesettings::path(cache, &general)
                    .ok()?
                    .as_ref(),
            )
        }) {
            found.folder(&cache.text, "<cache>");
        }
        if let Some(data) = data {
            found.folder(&data, "<data>");
        }
        if let Some(file) = config.config_file_on_disk()
            && let Some(folder) = file.parent().and_then(Path::to_str)
        {
            found.folder(folder, "<config>");
        }
        self.learn(found);
    }

    fn learn(&mut self, found: Self) {
        remember(&mut self.secrets, found.secrets);
        remember(&mut self.places, found.places);
        remember(&mut self.hosts, found.hosts);
        remember(&mut self.folders, found.folders);
    }

    /// The message without what is private, and of a bounded length.
    pub(crate) fn clean(&self, message: &str) -> String {
        let text = &message[..self.end(message)];
        let mut marks: Vec<Mark> = Vec::new();
        for secret in &self.secrets {
            let part = secret.chars().count() < WORD;
            marks.extend(
                text.match_indices(secret.as_str())
                    .map(|(at, found)| at..at + found.len())
                    .filter(|range| !(part && within_word(text, range)))
                    .map(|range| (range, MASK.into())),
            );
        }
        urls(text, &mut marks);
        for (form, applies, instead) in RULES.iter() {
            for found in form.captures_iter(text) {
                if let Some(value) = found.name("v")
                    && applies(value.as_str())
                {
                    marks.push((value.range(), (*instead).into()));
                }
            }
        }
        self.places(text, &mut marks);
        self.hosts(text, &mut marks);
        self.folders(text, &mut marks);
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

    /// The configured hosts, with and without a scheme, however they are written.
    fn hosts(&self, text: &str, marks: &mut Vec<Mark>) {
        for name in NAME.find_iter(text) {
            // An IPv6 address, or else names with a port or a colon behind them.
            let whole = name.as_str();
            // A colon behind an address belongs to the sentence.
            let whole = whole
                .strip_suffix(':')
                .filter(|ip| !ip.ends_with(':'))
                .unwrap_or(whole);
            let whole = [(name.start(), whole)];
            let parts = name.as_str().split(':').scan(name.start(), |at, part| {
                let start = *at;
                *at += part.len() + 1;
                Some((start, part))
            });
            for (at, host) in whole.into_iter().chain(parts) {
                let Some(known) = self.host_of(host) else {
                    continue;
                };
                let end = at + host.len();
                let mut next = text[end..].chars();
                let address = text[..at].ends_with(['/', '@', '\'', '"', '='])
                    || next.next() == Some(':') && next.next().is_some_and(|c| c.is_ascii_digit());
                // A name that says what runs there is a word of our own messages too.
                if address || !SERVICES.contains(&known) {
                    marks.push((at..end, "<host>".into()));
                    break;
                }
            }
        }
    }

    /// The configured host that `name` is, or is a part of.
    fn host_of(&self, name: &str) -> Option<&str> {
        let known = |name: &str| {
            let name = canonical(name);
            self.hosts.iter().find(|host| **host == name)
        };
        // Not even a host name of the longest length has more labels.
        let parents = name
            .rmatch_indices('.')
            .take(127)
            .map(|(at, _)| &name[at + 1..])
            .filter(|parent| parent.contains('.') && parent.parse::<IpAddr>().is_err());
        std::iter::once(name)
            .chain(parents)
            .find_map(known)
            .map(String::as_str)
    }

    /// The configured coordinates without their names.
    fn places(&self, text: &str, marks: &mut Vec<Mark>) {
        let mut former: Option<Range<usize>> = None;
        for number in NUMBER.find_iter(text) {
            let range = number.range();
            let (whole, decimals) = number.as_str().split_once('.').unwrap_or_default();
            let digits = whole.trim_start_matches('0').len();
            let same = self.same_place(number.as_str(), decimals.len());
            // Two of them next to each other are a place with any precision, one alone
            // only if it says more than a price or a temperature.
            if same && let Some(former) = &former {
                let between = &text[former.end..range.start];
                if between.len() <= 4 && between.chars().all(|c| ",;:/()+- ".contains(c)) {
                    marks.push((former.clone(), MASK.into()));
                    marks.push((range.clone(), MASK.into()));
                }
            }
            if same && decimals.len() >= 2 && digits + decimals.len() >= 4 {
                marks.push((range.clone(), MASK.into()));
            }
            former = same.then_some(range);
        }
    }

    /// Whether a number is a configured coordinate, rounded or cut to its decimals.
    fn same_place(&self, number: &str, decimals: usize) -> bool {
        let Ok(value) = number.parse::<f64>() else {
            return false;
        };
        let step: f64 = format!("1e-{decimals}").parse().unwrap_or_default();
        self.places
            .iter()
            .map(|place| (place.abs() - value).abs())
            .any(|distance| distance < step || distance <= 1e-12)
    }

    /// The folders at the borders of a path, relative ones as they are configured.
    fn folders(&self, text: &str, marks: &mut Vec<Mark>) {
        for (folder, name) in &self.folders {
            let relative = !folder.starts_with('/');
            // `data` is a word of its own: it is the folder only before a slash.
            let word = relative && folder.chars().all(char::is_lowercase);
            for (at, found) in text.match_indices(folder.as_str()) {
                let range = at..at + found.len();
                let before = text[..at].strip_suffix("./").unwrap_or(&text[..at]);
                if !within_word(text, &range)
                    && !before.ends_with('.')
                    && !(relative && before.ends_with('/'))
                    && (!word || text[range.end..].starts_with('/'))
                {
                    marks.push((range, (*name).into()));
                }
            }
        }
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
            Value::Float(number) => self.number(name, *number),
            Value::Int(Int::Small(number)) => {
                #[expect(clippy::cast_precision_loss, reason = "a coordinate is small")]
                self.number(name, *number as f64);
                if is_secret_key(name) {
                    self.secret(&number.to_string());
                }
            }
            _ => {
                if let Some(text) = value.as_str_like() {
                    if is_secret_key(name) {
                        self.secret(text);
                    }
                    self.credentials(text);
                    self.host(name, text);
                }
            }
        }
    }

    fn number(&mut self, name: &str, number: f64) {
        if matches!(name, "latitude" | "longitude") && number != 0.0 && number.is_finite() {
            self.places.push(number);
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
            {
                self.secret(password);
                self.secret(&unquote(password));
            }
            for pair in rest.split(['?', '&', '#']).skip(1) {
                if let Some((name, value)) = pair.split_once('=')
                    && (is_secret_key(name)
                        || value.len() >= WORD
                        || matches!(name, "key" | "auth" | "pin" | "code"))
                {
                    self.secret(value);
                    self.secret(&unquote(value));
                }
            }
        }
        for found in ASSIGNED.captures_iter(text) {
            if let Some(value) = found.name("v") {
                self.secret(value.as_str().trim_matches(['\'', '"']));
            }
        }
    }

    /// The host of any URL, and of a setting that names a host.
    fn host(&mut self, name: &str, text: &str) {
        let text = text.trim();
        let rest = match text.split_once("://") {
            Some((_, rest)) => rest,
            None if name == "host" || name.ends_with("_host") || name == "base_url" => text,
            None => return,
        };
        // The same parser as for the URLs of a message, once more behind a login with a slash.
        let server = |rest: &str| Some(canonical(Address::of(&format!("x://{rest}"))?.host));
        let host = if rest.parse::<IpAddr>().is_ok() {
            Some(canonical(rest))
        } else {
            server(rest).or_else(|| server(rest.rsplit('@').next()?))
        };
        if let Some(host) = host.filter(|host| !host.is_empty() && !PUBLIC.contains(&&**host)) {
            self.hosts.push(host);
        }
    }

    /// A folder as it is configured, and where it is.
    fn folder(&mut self, folder: &str, name: &'static str) {
        let configured = folder.trim_end_matches('/');
        let configured = configured.strip_prefix("./").unwrap_or(configured);
        let absolute = std::path::absolute(folder).ok();
        let real = std::fs::canonicalize(folder).ok();
        let places = [absolute, real].into_iter().flatten();
        let places =
            places.filter_map(|path| Some(path.to_str()?.trim_end_matches('/').to_owned()));
        for folder in std::iter::once(configured.to_owned()).chain(places) {
            if !matches!(folder.as_str(), "" | "." | "..") {
                self.folders.push((folder, name));
            }
        }
    }
}

/// One form for all the ways to write a host: percent-encoded, in capitals, an IPv6 address
/// long, short, in brackets or with a zone, a name beyond ASCII.
fn canonical(host: &str) -> String {
    let host = unquote(host.trim_matches(['[', ']'])).to_lowercase();
    let host = host.trim_end_matches('.');
    if let Ok(ip) = host.split('%').next().unwrap_or(host).parse::<IpAddr>() {
        return ip.to_canonical().to_string();
    }
    if host.is_ascii() {
        return host.to_owned();
    }
    // A connection names a host beyond ASCII by its ASCII form.
    idna::encode(host).unwrap_or_else(|_| host.to_owned())
}

/// Whether a range is only a part of a word.
fn within_word(text: &str, range: &Range<usize>) -> bool {
    let inside = |c: char| c.is_alphanumeric() || "_-".contains(c);
    text[..range.start].ends_with(inside) || text[range.end..].starts_with(inside)
}

/// Hosts that say nothing about the installation: the service whose address is a default
/// setting, this machine, the network of the add-ons.
const PUBLIC: [&str; 7] = [
    "dvhub.online",
    "www.dvhub.online",
    "localhost",
    "127.0.0.1",
    "0.0.0.0",
    "::1",
    "supervisor",
];

/// Names of hosts that are names of services.
const SERVICES: [&str; 11] = [
    "homeassistant",
    "home-assistant",
    "hass",
    "mosquitto",
    "core-mosquitto",
    "mqtt",
    "broker",
    "nodered",
    "node-red",
    "server",
    "wattwerk",
];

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
const NAMES: &str = r"[\w-]*(?:token|password|passwd|passphrase|secret|api[_-]?key|sesskey|dsn)";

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

static NUMBER: LazyLock<Regex> = LazyLock::new(|| compile(r"\d+\.\d+"));

/// A URL. Only white space is sure to end it.
static URL: LazyLock<Regex> = LazyLock::new(|| compile(r"(?i)[a-z][a-z0-9+.-]*://\S*"));

/// What can be a host: an IPv6 address, or a name or an IPv4 address.
static NAME: LazyLock<Regex> = LazyLock::new(|| {
    compile(r"[0-9A-Fa-f]*:[0-9A-Fa-f:.]*:[0-9A-Fa-f:.]*(?:%[\w.-]+)?|[\w%-]+(?:\.[\w%-]+)*")
});

/// What goes in our own messages (the group `v`), when, and what replaces it.
type Rule = (Regex, fn(&str) -> bool, &'static str);

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |form: &str, applies: fn(&str) -> bool| (compile(form), applies, MASK);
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
        (ASSIGNED.clone(), always, MASK),
        // `'token': 'value'` of a dict or JSON, `X-API-Key: value` of a header.
        rule(
            &format!(r#"(?is)\b{{start-half}}{NAMES}['"]?\s*:\s*(?P<v>{QUOTED})"#),
            always,
        ),
        rule(
            &format!(r#"(?i)\b{{start-half}}{NAMES}['"]?\s*:\s*(?P<v>[^\s'",;)\]}}]+)"#),
            looks_secret,
        ),
        // Coordinates of any precision with their names.
        rule(
            r#"(?i)(?:^|[^a-z])(?:lat|lon|lng|latitude|longitude)(?:_?deg)?['"]?(?:\s|=|:|%3D|\(|of\b)+['"]?(?P<v>[-+]?\d+(?:[.,]\d+)?(?:e[-+]?\d+)?)"#,
            always,
        ),
        // The place and the reason of an error stay. Nothing tells where the value ends, so
        // the line goes, or the whole rest if the value is not escaped.
        rule(r"input_value=(?P<v>[^\n]*)", always),
        rule(
            r"(?s)(?:Date string|Unable to parse (?:time )?string:?|could not convert string to float:|Invalid (?:date|isoformat|time) string:?|invalid literal for \w+\(\)[^:\n]*:) (?P<v>.+)$",
            always,
        ),
        // The account in a path.
        (
            compile(r#"(?P<v>/(?:home|Users)/[^/\s'":,;)]+)"#),
            always,
            "<home>",
        ),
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

/// Leaves scheme, host and port of every URL.
fn urls(text: &str, marks: &mut Vec<Mark>) {
    for url in URL.find_iter(text) {
        let ipv6 = url.as_str().contains('[');
        let body = url
            .as_str()
            .trim_end_matches(|c: char| "'\")}>.,;:`".contains(c) || (c == ']' && !ipv6));
        let end = url.start() + body.len();
        let start = url.start() + body.find("://").map_or(body.len(), |at| at + 3);
        if Address::of(body).is_none() {
            marks.push((start..end, MASK.into()));
            continue;
        }
        let rest = &text[start..end];
        let path = rest.find(['/', '?', '#', '\\']).unwrap_or(rest.len());
        let host = rest[..path].rfind('@').map_or(0, |at| at + 1);
        marks.push((start..start + host, "".into()));
        marks.push((start + path..end, "".into()));
    }
}

/// Replace all ranges at once. What overlaps goes together.
fn replace(text: &str, mut marks: Vec<Mark>) -> String {
    marks.sort_by(|(a, _), (b, _)| a.start.cmp(&b.start).then(b.end.cmp(&a.end)));
    let mut joined: Vec<Mark> = Vec::new();
    for (range, instead) in marks {
        match joined.last_mut() {
            Some((last, text)) if range.start < last.end => {
                if range.end > last.end {
                    last.end = range.end;
                    *text = MASK.into();
                }
            }
            _ => joined.push((range, instead)),
        }
    }
    let mut clean = String::with_capacity(text.len());
    let mut at = 0;
    for (range, instead) in joined {
        clean.push_str(&text[at..range.start]);
        clean.push_str(&instead);
        at = range.end;
    }
    clean.push_str(&text[at..]);
    clean
}

#[cfg(test)]
#[path = "privacy/tests.rs"]
mod tests;
