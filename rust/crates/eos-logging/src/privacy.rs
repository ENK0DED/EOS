//! What a message may not tell: secrets, logins, places, folders and rejected input.
//!
//! The library crates log what the reference logs, and quote errors and answers of others.
//! [`Known::clean`] runs once, in front of every output ([`crate::Outputs::write`]), so a
//! new message is safe without a thought about it. It knows the running configuration
//! ([`Known::refresh`]), and it knows the forms such values have in texts: URLs, headers,
//! `name=value`, coordinates, and the errors of requests, urllib3 and pydantic that quote
//! what they refuse.
//!
//! Every rule marks ranges of the original message, and all of them are replaced at once:
//! no rule sees, or is misled by, what another one left.

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;
use std::sync::LazyLock;

use eos_config::config::ConfigEos;
use eos_config::general::path_of;
use eos_config::secretnames::is_secret_key;
use eos_providersettings::idna;
use eos_pydantic::value::{Int, Value};
use regex::Regex;

const MASK: &str = "***";

/// Shorter values are no secrets, and would turn ordinary text into stars.
const SHORTEST: usize = 4;

/// A secret of fewer characters counts only as a word of its own.
const WORD: usize = 8;

/// Former values that stay protected after a change: work that began before still logs.
const FORMER: usize = 256;

/// A range of the message and what replaces it.
type Mark = (Range<usize>, Cow<'static, str>);

/// What the filter knows about this installation.
#[derive(Default)]
pub(crate) struct Known {
    secrets: Vec<Secret>,
    /// `latitude` and `longitude` settings.
    places: Vec<f64>,
    /// Hosts the user configured, in lower case.
    hosts: Vec<String>,
    /// Folders and the names that replace them.
    folders: Vec<(String, &'static str)>,
}

struct Secret {
    text: String,
    /// The value in any mixture of plain, percent-encoded and escaped characters.
    form: Option<Regex>,
}

impl Known {
    /// Before the first configuration: the secrets and folders of the environment.
    pub(crate) fn environment() -> Self {
        let mut found = Found::default();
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
        let mut known = Self::default();
        known.learn(found);
        known
    }

    /// Learn the values of the running configuration. Former ones stay known.
    pub(crate) fn refresh(&mut self, config: &ConfigEos) {
        let mut found = Found::default();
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

    fn learn(&mut self, found: Found) {
        let former = std::mem::take(&mut self.secrets);
        let count = found.secrets.len() + FORMER;
        for text in found.secrets {
            if !self.secrets.iter().any(|known| known.text == text) {
                let form = form(&text);
                self.secrets.push(Secret { text, form });
            }
        }
        for secret in former {
            if self.secrets.len() < count && !self.secrets.iter().any(|s| s.text == secret.text) {
                self.secrets.push(secret);
            }
        }
        let mut places = found.places;
        places.append(&mut self.places);
        self.places = distinct(places);
        let mut hosts = found.hosts;
        hosts.append(&mut self.hosts);
        let mut kept = std::collections::HashSet::new();
        hosts.retain(|host| kept.insert(host.clone()));
        hosts.truncate(FORMER);
        self.hosts = hosts;
        let mut folders = found.folders;
        folders.append(&mut self.folders);
        // The most specific name wins: of folders inside each other the longest, of the
        // same folder the first (the sort keeps the order of equals).
        folders.sort_by_key(|(folder, _)| std::cmp::Reverse(folder.len()));
        folders.dedup_by(|a, b| a.0 == b.0);
        folders.truncate(FORMER);
        self.folders = folders;
    }

    /// The message without what is private.
    pub(crate) fn clean<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut marks: Vec<Mark> = Vec::new();
        self.secrets(text, &mut marks);
        let urls = urls(text, &mut marks);
        for rule in RULES.iter() {
            for found in rule.form.captures_iter(text) {
                let Some(value) = found.name("v") else {
                    continue;
                };
                let whole = found.get(0).map_or(value.range(), |all| all.range());
                if (rule.applies)(value.as_str())
                    && !(rule.outside_urls
                        && urls
                            .iter()
                            .any(|url| url.start < whole.end && whole.start < url.end))
                {
                    marks.push((value.range(), rule.instead.into()));
                }
            }
        }
        phrases(text, &mut marks);
        self.places(text, &mut marks);
        self.hosts(text, &mut marks);
        self.folders(text, &mut marks);
        replace(text, marks)
    }

    fn secrets(&self, text: &str, marks: &mut Vec<Mark>) {
        // Where a text was cut, it can end with the beginning of a secret.
        let cuts: Vec<usize> = text
            .match_indices("...")
            .map(|(at, _)| at)
            .take(64)
            .chain([text.len()])
            .collect();
        for secret in &self.secrets {
            match &secret.form {
                Some(form) => {
                    marks.extend(form.find_iter(text).map(|m| (m.range(), MASK.into())));
                }
                None => marks.extend(
                    text.match_indices(&secret.text)
                        .map(|(at, found)| (at..at + found.len(), MASK.into())),
                ),
            }
            for &cut in &cuts {
                let start = secret
                    .text
                    .char_indices()
                    .map(|(at, _)| at)
                    .skip(SHORTEST)
                    .filter(|&end| text[..cut].ends_with(&secret.text[..end]))
                    .last()
                    .map(|end| cut - end);
                if let Some(start) = start
                    && !text[..start].ends_with(|c: char| c.is_alphanumeric() || c == '_')
                {
                    marks.push((start..cut, MASK.into()));
                }
            }
        }
    }

    /// The configured hosts, with and without a scheme.
    fn hosts(&self, text: &str, marks: &mut Vec<Mark>) {
        if self.hosts.is_empty() {
            return;
        }
        // ASCII only, so that the positions stay the same.
        let lowered = text.to_ascii_lowercase();
        for host in &self.hosts {
            let word = |c: char| c.is_alphanumeric() || "_-".contains(c);
            let single = !host.contains(['.', ':']);
            for (at, found) in lowered.match_indices(host.as_str()) {
                let (before, after) = (&lowered[..at], &lowered[at + found.len()..]);
                let mut next = after.chars();
                let (first, second) = (next.next(), next.next());
                let part = before.ends_with(word)
                    || first.is_some_and(word)
                    // `homeassistant` of the setting `adapter.homeassistant.token`.
                    || single
                        && (before.ends_with('.')
                            || first == Some('.') && second.is_some_and(word));
                // A name that says what runs there is a word of our own messages too.
                let address = before.ends_with(['/', '@', '\'', '"', '='])
                    || first == Some(':') && second.is_some_and(|c| c.is_ascii_digit());
                if !part && (address || !SERVICES.contains(&host.as_str())) {
                    marks.push((at..at + found.len(), "<host>".into()));
                }
            }
        }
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

    fn folders(&self, text: &str, marks: &mut Vec<Mark>) {
        for (folder, name) in &self.folders {
            for (at, found) in text.match_indices(folder.as_str()) {
                let end = at + found.len();
                let before = text[..at].chars().next_back();
                let after = text[end..].chars().next();
                let inside = |c: char| c.is_alphanumeric() || "_-".contains(c);
                if !before.is_some_and(|c| inside(c) || c == '.') && !after.is_some_and(inside) {
                    marks.push((at..end, (*name).into()));
                }
            }
        }
    }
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

fn distinct(values: Vec<f64>) -> Vec<f64> {
    let mut kept: Vec<f64> = Vec::new();
    for value in values {
        if kept.len() < FORMER && !kept.iter().any(|known| known.to_bits() == value.to_bits()) {
            kept.push(value);
        }
    }
    kept
}

/// The private values of a configuration.
#[derive(Default)]
struct Found {
    secrets: Vec<String>,
    places: Vec<f64>,
    hosts: Vec<String>,
    folders: Vec<(String, &'static str)>,
}

impl Found {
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
        let authority = match text.split_once("://") {
            Some((_, rest)) => rest
                .split(['/', '?', '#'])
                .next()
                .map(|authority| authority.rsplit('@').next().unwrap_or(authority)),
            None => {
                (name == "host" || name.ends_with("_host") || name == "base_url").then_some(text)
            }
        };
        let Some(authority) = authority else { return };
        let host = match authority.rsplit_once(':') {
            // The port, but not the end of an IPv6 address.
            Some((host, port))
                if port.bytes().all(|b| b.is_ascii_digit())
                    && (host.ends_with(']') || !host.contains(':')) =>
            {
                host
            }
            _ => authority,
        };
        let host = host.trim_matches(['[', ']', '.']).to_lowercase();
        // A connection names a host beyond ASCII by its ASCII form.
        let ascii = (!host.is_ascii())
            .then(|| idna::encode(&host).ok())
            .flatten();
        for host in ascii.into_iter().chain([host]) {
            if !host.is_empty() && !PUBLIC.contains(&host.as_str()) {
                self.hosts.push(host);
            }
        }
    }

    fn folder(&mut self, folder: &str, name: &'static str) {
        let folder = folder.trim_end_matches('/');
        if !folder.starts_with('/') {
            return;
        }
        self.folders.push((folder.to_owned(), name));
        if let Ok(real) = std::fs::canonicalize(folder)
            && let Some(real) = real.to_str()
            && real != folder
            && real.len() > 1
        {
            self.folders.push((real.to_owned(), name));
        }
    }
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

/// The expression for a secret in the forms texts give it: as it is, percent-encoded, or
/// escaped by the `repr` of Python or by JSON, character by character.
fn form(secret: &str) -> Option<Regex> {
    use std::fmt::Write as _;
    let mut form = String::new();
    let short = secret.chars().count() < WORD;
    if short {
        form.push_str(r"\b{start-half}");
    }
    for c in secret.chars() {
        let plain = regex::escape(c.encode_utf8(&mut [0; 4]));
        if c.is_ascii_alphanumeric() {
            form.push_str(&plain);
            continue;
        }
        let code = u32::from(c);
        let _ = write!(form, "(?:{plain}|");
        for byte in c.encode_utf8(&mut [0; 4]).bytes() {
            let _ = write!(form, "%(?i:{byte:02x})");
        }
        if code < 0x100 {
            let _ = write!(form, r"|\\x{code:02x}");
        }
        let mut units = [0; 2];
        form.push('|');
        for unit in c.encode_utf16(&mut units) {
            let _ = write!(form, r"\\u(?i:{unit:04x})");
        }
        form.push_str(match c {
            ' ' => r"|\+",
            '\n' => r"|\\n",
            '\r' => r"|\\r",
            '\t' => r"|\\t",
            '\'' => r"|\\'",
            '"' => r#"|\\""#,
            '\\' => r"|\\\\",
            '/' => r"|\\/",
            _ => "",
        });
        form.push(')');
    }
    if short {
        form.push_str(r"\b{end-half}");
    }
    Regex::new(&form).ok()
}

/// A quoted text, as `repr` and JSON write it.
/// A text that was cut has no closing quote.
const QUOTED: &str = r#"(?:'(?:[^'\\]|\\.)*(?:'|$)|"(?:[^"\\]|\\.)*(?:"|$))"#;

/// The names of `name=value` pairs whose value is a secret.
const NAMES: &str = r"[\w-]*(?:token|password|passwd|passphrase|secret|api[_-]?key|sesskey|dsn)";

struct Rule {
    /// The group `v` is what goes.
    form: Regex,
    applies: fn(&str) -> bool,
    instead: &'static str,
    /// Inside of a URL the rules for URLs decide.
    outside_urls: bool,
}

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

/// A URL up to its end in a text. `*` for a scheme this filter left behind.
static URL: LazyLock<Regex> =
    LazyLock::new(|| compile(r#"(?i)[a-z*][a-z0-9+.*-]*://(?P<rest>[^\s'"<>`]*)"#));

static HOST: LazyLock<Regex> =
    LazyLock::new(|| compile(r"^(?:[\w.-]+|\[[0-9A-Fa-f:.]+(?:%25[\w.-]+)?\])(?::\d{1,5})?$"));

/// `HTTPError` of requests, and of urllib.
static PHRASE: LazyLock<Regex> = LazyLock::new(|| {
    compile(
        r"(?s)\b(?P<code>\d{3}) (?:Client|Server) Error: (?P<v>.*?) for url\b|HTTP Error (?P<code2>\d{3}): (?P<v2>[^\n]*)",
    )
});

static RULES: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    let rule = |form: &str, applies: fn(&str) -> bool| Rule {
        form: compile(form),
        applies,
        instead: MASK,
        outside_urls: false,
    };
    let always: fn(&str) -> bool = |_| true;
    vec![
        // The header itself, quoted or up to the end of the line.
        rule(
            &format!(r#"(?i)authorization['"]?\s*[:=]\s*(?P<v>b?(?s:{QUOTED})|[^\s'"][^\n]*)"#),
            always,
        ),
        rule(
            &format!(r#"(?is)authorization['"]\s*,\s*(?P<v>b?{QUOTED})"#),
            always,
        ),
        // `InvalidHeader` of requests quotes the header it refuses.
        rule(r"(?s)in header (?:value|name|part): (?P<v>.+)$", always),
        rule(
            r#"(?i)\bbearer\s*(?:\s|:|%20|\+)\s*['"]?(?P<v>[^\s'",;)]+)"#,
            credential,
        ),
        rule(
            r#"\b(?:Token|Basic|TOKEN|BASIC)\s+['"]?(?P<v>[^\s'",;)]+)"#,
            credential,
        ),
        rule(r#"\b(?:token|basic)\s+(?P<v>[^\s'",;)]+)"#, looks_secret),
        Rule {
            form: ASSIGNED.clone(),
            applies: always,
            instead: MASK,
            outside_urls: false,
        },
        // `'token': 'value'` of a dict or JSON, `X-API-Key: value` of a header.
        rule(
            &format!(r#"(?is)\b{{start-half}}{NAMES}['"]?\s*:\s*(?P<v>{QUOTED})"#),
            always,
        ),
        rule(
            &format!(r#"(?i)\b{{start-half}}{NAMES}['"]?\s*:\s*(?P<v>[^\s'",;)\]}}]+)"#),
            looks_secret,
        ),
        // A login without a scheme.
        Rule {
            outside_urls: true,
            ..rule(r#"(?P<v>[^\s'"/@:(]+:[^\s'"@]+@)[\w\[]"#, always)
        },
        // `with url: /path` of urllib3, and a path or address without a scheme.
        rule(r#"(?i)\burl:\s*['"]?(?P<v>/[^\s'"]*)"#, always),
        rule(r#"\b[\w.-]+:\d{1,5}(?P<v>/[^\s'"]+)"#, always),
        Rule {
            outside_urls: true,
            ..rule(r#"(?P<v>[^\s'"(),=]*\?[\w.%~\[\]-]+=[^\s'"]*)"#, always)
        },
        rule(&format!(r"(?s)Invalid URL (?P<v>{QUOTED})"), |url| {
            !url.contains("://")
        }),
        rule(r"Failed to parse: (?P<v>[^\n]+)", |url| {
            !url.contains("://")
        }),
        // Coordinates of any precision with their names.
        rule(
            r#"(?i)(?:^|[^a-z])(?:lat|lon|lng|latitude|longitude)(?:_?deg)?['"]?(?:\s|=|:|%3D|\(|of\b)+['"]?(?P<v>[-+]?\d+(?:[.,]\d+)?(?:e[-+]?\d+)?)"#,
            always,
        ),
        // pydantic: the reason stays, the rejected value goes.
        Rule {
            instead: "",
            ..rule(
                r"(?s)(?P<v>input_value=.*?(?:, |$))(?:input_type=\w+\]|$)",
                always,
            )
        },
        // Errors that quote the text they could not read.
        rule(
            r"(?s)Unable to parse string \[(?P<v>.*?)(?:\](?:$|\s|[.,;:)])|$)",
            always,
        ),
        rule(
            &format!(
                r"(?:Unable to parse time string:|Invalid (?:date|isoformat|time) string:|could not convert string to float:|invalid literal for \w+\(\)[^:\n]*:|BadStatusLine\()\s*(?P<v>(?s:{QUOTED})|[^'\x22\s][^\n]*)"
            ),
            always,
        ),
        rule(r"(?s)The last 30x error message was:\s*(?P<v>.+)$", always),
        rule(
            r"(?s)Date string (?P<v>.*?) does not match any known formats",
            always,
        ),
        // The answers of the weather services, which their errors quote whole.
        rule(
            r#"(?s)schema change\..*?(?:data: |got None from |dates from )(?P<v>(?:b?['"]|[\[{<]).+)$"#,
            always,
        ),
        // A service explains itself at any length.
        Rule {
            instead: "...",
            ..rule(r"(?s)GraphQL error: .{200}(?P<v>.+)$", always)
        },
        // The account in a path.
        Rule {
            instead: "<home>",
            ..rule(r#"(?P<v>/(?:home|Users)/[^/\s'":,;)]+)"#, always)
        },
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

/// Leaves scheme, host and port of every URL. Returns where the URLs are.
fn urls(text: &str, marks: &mut Vec<Mark>) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    for url in URL.captures_iter(text) {
        let (Some(whole), Some(rest)) = (url.get(0), url.name("rest")) else {
            continue;
        };
        found.push(whole.range());
        let brackets = rest.as_str().contains('[');
        let body = rest
            .as_str()
            .trim_end_matches(|c: char| ").,;:}".contains(c) || (c == ']' && !brackets));
        let end = rest.start() + body.len();
        let split = body.find(['/', '?', '#', '\\']).unwrap_or(body.len());
        let (authority, tail) = body.split_at(split);
        let host = authority.rfind('@').map_or(0, |at| at + 1);
        // A login with a slash: nothing tells the host from the password.
        let path = tail.split(['?', '#']).next().unwrap_or(tail);
        if path.contains('@')
            || host > 0 && tail.contains('@')
            || !HOST.is_match(&authority[host..])
        {
            if !body.is_empty() {
                marks.push((rest.start()..end, MASK.into()));
            }
            continue;
        }
        if host > 0 {
            marks.push((rest.start()..rest.start() + host, "".into()));
        }
        if !tail.is_empty() {
            marks.push((rest.start() + split..end, "".into()));
        }
    }
    found
}

/// A server chooses the phrase of its status: write the one of the standard.
fn phrases(text: &str, marks: &mut Vec<Mark>) {
    for error in PHRASE.captures_iter(text) {
        let named = |a, b| error.name(a).or_else(|| error.name(b));
        let (Some(code), Some(phrase)) = (named("code", "code2"), named("v", "v2")) else {
            continue;
        };
        let standard = code
            .as_str()
            .parse()
            .ok()
            .and_then(eos_http::status::phrase);
        if standard != Some(phrase.as_str()) {
            marks.push((phrase.range(), standard.unwrap_or(MASK).into()));
        }
    }
}

/// Replace all ranges at once. What overlaps goes together.
fn replace(text: &str, mut marks: Vec<Mark>) -> Cow<'_, str> {
    if marks.is_empty() {
        return Cow::Borrowed(text);
    }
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
    Cow::Owned(clean)
}

#[cfg(test)]
#[path = "privacy/tests.rs"]
mod tests;
