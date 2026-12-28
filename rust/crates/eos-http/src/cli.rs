//! `server/rest/cli.py`: the command line of the server, `cli_argument_parser()` and
//! `cli_parse_args(argv)`, with Python 3.13's `argparse` as that parser uses it.
//!
//! The parser has only optionals (no positionals, groups or required options), each
//! with one argument except `-h/--help`; `parse_known_args` keeps what it does not know.
//! Ported: the recognition of options (exact, `--opt=value`, abbreviations, attached
//! short options, negative numbers and strings with a space as arguments, `--`), the
//! conversions (`int`, `str`, `str2bool`) and their errors, the exits of argparse (help
//! on stdout with status 0, usage and error on stderr with status 2), and the layout of
//! usage and help (`HelpFormatter`, `textwrap`) by the terminal width
//! (`shutil.get_terminal_size`) and the program name (`os.path.basename(sys.argv[0])`).
//! `textwrap` is ported for ASCII text: the wrapped texts are the constants below.

use eos_time::pystr;
use num_bigint::BigInt;

/// `ArgumentParser(description=...)`.
pub const DESCRIPTION: &str = "Start EOS server.";

/// How an action converts its argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// `-h/--help`: no argument, prints the help and exits.
    Help,
    /// `type=str`.
    Str,
    /// `type=int`.
    Int,
    /// `type=str2bool`.
    Bool,
}

/// One action of the parser, in the order `add_argument` added it.
struct Action {
    options: &'static [&'static str],
    dest: &'static str,
    kind: Kind,
    help: &'static str,
}

const ACTIONS: [Action; 7] = [
    Action {
        options: &["-h", "--help"],
        dest: "help",
        kind: Kind::Help,
        help: "show this help message and exit",
    },
    Action {
        options: &["--host"],
        dest: "host",
        kind: Kind::Str,
        help: "Host for the EOS server (default: value from config)",
    },
    Action {
        options: &["--port"],
        dest: "port",
        kind: Kind::Int,
        help: "Port for the EOS server (default: value from config)",
    },
    Action {
        options: &["--log_level", "--log-level"],
        dest: "log_level",
        kind: Kind::Str,
        help: "Log level for the server console. Options: \"critical\", \"error\", \"warning\", \"info\", \"debug\", \"trace\" (default: \"none\")",
    },
    Action {
        options: &["--reload"],
        dest: "reload",
        kind: Kind::Bool,
        help: "Enable or disable auto-reload. Useful for development. Options: True or False (default: value from config)",
    },
    Action {
        options: &["--startup_eosdash"],
        dest: "startup_eosdash",
        kind: Kind::Bool,
        help: "Enable or disable automatic EOSdash startup. Options: True or False (default: value from config)",
    },
    Action {
        options: &["--run_as_user"],
        dest: "run_as_user",
        kind: Kind::Str,
        help: "The unprivileged user account the EOS server shall switch to after performing root-level startup tasks.",
    },
];

/// A value of the namespace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliValue {
    /// `None`.
    None,
    /// A `str`.
    Str(String),
    /// An `int` (any size).
    Int(BigInt),
    /// A `bool`.
    Bool(bool),
}

impl CliValue {
    /// `repr(value)`.
    #[must_use]
    pub fn repr(&self) -> String {
        match self {
            Self::None => "None".to_owned(),
            Self::Str(text) => pystr::repr(text),
            Self::Int(number) => number.to_string(),
            Self::Bool(flag) => if *flag { "True" } else { "False" }.to_owned(),
        }
    }
}

/// The namespace of `cli_parse_args`: each option, or its default.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliArgs {
    /// `--host` (default `None`).
    pub host: Option<String>,
    /// `--port` (default `None`).
    pub port: Option<BigInt>,
    /// `--log_level` (default `"none"`).
    pub log_level: String,
    /// `--reload` (default `None`).
    pub reload: Option<bool>,
    /// `--startup_eosdash` (default `None`).
    pub startup_eosdash: Option<bool>,
    /// `--run_as_user` (default `None`).
    pub run_as_user: Option<String>,
}

impl CliArgs {
    /// `vars(args)`: the values by name, in the order of the actions.
    #[must_use]
    pub fn values(&self) -> Vec<(&'static str, CliValue)> {
        let text = |value: &Option<String>| value.clone().map_or(CliValue::None, CliValue::Str);
        vec![
            ("host", text(&self.host)),
            (
                "port",
                self.port.clone().map_or(CliValue::None, CliValue::Int),
            ),
            ("log_level", CliValue::Str(self.log_level.clone())),
            ("reload", self.reload.map_or(CliValue::None, CliValue::Bool)),
            (
                "startup_eosdash",
                self.startup_eosdash.map_or(CliValue::None, CliValue::Bool),
            ),
            ("run_as_user", text(&self.run_as_user)),
        ]
    }
}

/// What `shutil.get_terminal_size` reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Terminal {
    /// `COLUMNS`.
    pub columns: Option<String>,
    /// `LINES`.
    pub lines: Option<String>,
    /// The columns of the terminal on stdout (`os.get_terminal_size`), `None` when stdout
    /// is no terminal.
    pub stdout_columns: Option<u16>,
}

impl Terminal {
    /// The terminal of a process: `COLUMNS` and `LINES` of its environment; stdout is
    /// taken for no terminal (the size of a terminal needs a system call the port does
    /// not make).
    #[must_use]
    pub fn of_process() -> Self {
        Self {
            columns: std::env::var("COLUMNS").ok(),
            lines: std::env::var("LINES").ok(),
            stdout_columns: None,
        }
    }

    /// `shutil.get_terminal_size().columns` with the fallback `(80, 24)`.
    #[must_use]
    pub fn columns(&self) -> i64 {
        let read = |value: &Option<String>| {
            value
                .as_deref()
                .and_then(py_int)
                .map_or(0, |number| clamp(&number))
        };
        let columns = read(&self.columns);
        let lines = read(&self.lines);
        if columns > 0 && lines > 0 {
            return columns;
        }
        if columns > 0 {
            return columns;
        }
        match self.stdout_columns {
            Some(size) if size > 0 => i64::from(size),
            _ => 80,
        }
    }
}

/// An int as `i64`, the huge ones at the bounds (every layout is the same beyond).
fn clamp(number: &BigInt) -> i64 {
    i64::try_from(number).unwrap_or(if number.sign() == num_bigint::Sign::Minus {
        i64::MIN / 4
    } else {
        i64::MAX / 4
    })
}

/// How argparse ended the program: `SystemExit(status)` after writing its text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CliExit {
    /// The exit status: 0 after the help, 2 after an error.
    pub status: i32,
    /// What it wrote to stdout (the help).
    pub stdout: String,
    /// What it wrote to stderr (usage and error).
    pub stderr: String,
}

/// `os.path.basename(path)`: the part after the last `/`.
#[must_use]
pub fn prog_name(argv0: &str) -> String {
    argv0.rsplit('/').next().unwrap_or_default().to_owned()
}

/// `int(text)` of Python: surrounding white space, a sign, decimal digits of any script
/// with single underscores between them, at most 4300 digits.
#[must_use]
pub fn py_int(text: &str) -> Option<BigInt> {
    // `_PyUnicode_TransformDecimalAndSpaceToASCII`: ASCII stays, other white space is a
    // space, other decimal digits their ASCII digit, anything else invalid.
    let mut ascii = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_ascii() {
            ascii.push(c);
        } else if pystr::is_space(c) {
            ascii.push(' ');
        } else {
            let digit = pystr::decimal_value(c)?;
            ascii.push(char::from_digit(digit, 10)?);
        }
    }
    let is_space = |c: char| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r');
    let trimmed = ascii.trim_matches(is_space);
    let (negative, body) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    let mut digits = String::with_capacity(body.len());
    let mut previous_underscore = true;
    for c in body.chars() {
        if c == '_' {
            if previous_underscore {
                return None;
            }
            previous_underscore = true;
        } else if c.is_ascii_digit() {
            digits.push(c);
            previous_underscore = false;
        } else {
            return None;
        }
    }
    if digits.is_empty() || previous_underscore || digits.len() > 4300 {
        return None;
    }
    let number: BigInt = digits.parse().ok()?;
    Some(if negative { -number } else { number })
}

/// `str2bool(value)` of `akkudoktoreos.utils.stringutil`.
fn str2bool(value: &str) -> Option<bool> {
    match pystr::lower(pystr::strip(value)).as_str() {
        "yes" | "y" | "true" | "t" | "1" | "on" => Some(true),
        "no" | "n" | "false" | "f" | "0" | "off" => Some(false),
        _ => None,
    }
}

/// `parser._option_string_actions` in its order.
fn option_strings() -> impl Iterator<Item = (&'static str, usize)> {
    ACTIONS
        .iter()
        .enumerate()
        .flat_map(|(index, action)| action.options.iter().map(move |option| (*option, index)))
}

fn action_of(option: &str) -> Option<usize> {
    option_strings()
        .find(|(found, _)| *found == option)
        .map(|(_, index)| index)
}

/// One interpretation of an argument as an option: the action (`None`: unknown), the
/// option string, the separator and the explicit argument.
#[derive(Clone, Debug)]
struct OptionTuple {
    action: Option<usize>,
    option: String,
    sep: Option<String>,
    explicit: Option<String>,
}

fn tuple(
    action: Option<usize>,
    option: &str,
    sep: Option<&str>,
    explicit: Option<&str>,
) -> OptionTuple {
    OptionTuple {
        action,
        option: option.to_owned(),
        sep: sep.map(str::to_owned),
        explicit: explicit.map(str::to_owned),
    }
}

/// `str.partition('=')`: before, the separator if found, after.
fn partition(text: &str) -> (&str, Option<&str>, &str) {
    match text.split_once('=') {
        Some((before, after)) => (before, Some("="), after),
        None => (text, None, ""),
    }
}

/// `_negative_number_matcher`: `^-\d+$|^-\d*\.\d+$` (Unicode digits; `$` also before a
/// final newline).
fn looks_like_negative_number(text: &str) -> bool {
    let body = text.strip_suffix('\n').unwrap_or(text);
    let Some(rest) = body.strip_prefix('-') else {
        return false;
    };
    let digit = |c: char| pystr::decimal_value(c).is_some();
    if !rest.is_empty() && rest.chars().all(digit) {
        return true;
    }
    match rest.split_once('.') {
        Some((whole, fraction)) => {
            whole.chars().all(digit) && !fraction.is_empty() && fraction.chars().all(digit)
        }
        None => false,
    }
}

/// `_get_option_tuples(option_string)`.
fn option_tuples(text: &str) -> Vec<OptionTuple> {
    let mut result = Vec::new();
    let second = text.chars().nth(1);
    if second == Some('-') {
        let (prefix, sep, explicit) = partition(text);
        let explicit = sep.map(|_| explicit);
        for (option, index) in option_strings() {
            if option.starts_with(prefix) {
                result.push(tuple(Some(index), option, sep, explicit));
            }
        }
    } else {
        let (prefix, sep, explicit) = partition(text);
        let explicit = sep.map(|_| explicit);
        let short: String = text.chars().take(2).collect();
        let short_explicit: String = text.chars().skip(2).collect();
        for (option, index) in option_strings() {
            if option == short {
                result.push(tuple(Some(index), option, Some(""), Some(&short_explicit)));
            } else if option.starts_with(prefix) {
                result.push(tuple(Some(index), option, sep, explicit));
            }
        }
    }
    result
}

/// `_parse_optional(arg_string)`: `None` for an argument, else its interpretations.
fn parse_optional(text: &str) -> Option<Vec<OptionTuple>> {
    if !text.starts_with('-') {
        return None;
    }
    if let Some(index) = action_of(text) {
        return Some(vec![tuple(Some(index), text, None, None)]);
    }
    if text.chars().count() == 1 {
        return None;
    }
    let (option, sep, explicit) = partition(text);
    if sep.is_some()
        && let Some(index) = action_of(option)
    {
        return Some(vec![tuple(Some(index), option, sep, Some(explicit))]);
    }
    let found = option_tuples(text);
    if !found.is_empty() {
        return Some(found);
    }
    if looks_like_negative_number(text) || text.contains(' ') {
        return None;
    }
    Some(vec![tuple(None, text, None, None)])
}

/// `ArgumentError`: its text.
struct ArgumentError(String);

fn argument_error(action: usize, message: &str) -> ArgumentError {
    ArgumentError(format!(
        "argument {}: {message}",
        ACTIONS[action].options.join("/")
    ))
}

/// What a parse ends with besides the namespace.
enum Stop {
    Error(ArgumentError),
    Help,
}

impl From<ArgumentError> for Stop {
    fn from(error: ArgumentError) -> Self {
        Self::Error(error)
    }
}

/// The parse in progress: the namespace and the unknown arguments.
struct Parse {
    args: CliArgs,
    extras: Vec<String>,
}

impl Parse {
    /// `take_action(action, argument_strings)`.
    fn take_action(&mut self, action: usize, arguments: &[String]) -> Result<(), Stop> {
        let entry = &ACTIONS[action];
        if entry.kind == Kind::Help {
            return Err(Stop::Help);
        }
        let Some(argument) = arguments.first() else {
            return Err(argument_error(action, "expected one argument").into());
        };
        let invalid = |type_name: &str| {
            argument_error(
                action,
                &format!("invalid {type_name} value: {}", pystr::repr(argument)),
            )
        };
        match entry.dest {
            "host" => self.args.host = Some(argument.clone()),
            "port" => self.args.port = Some(py_int(argument).ok_or_else(|| invalid("int"))?),
            "log_level" => self.args.log_level = argument.clone(),
            "reload" => {
                self.args.reload = Some(str2bool(argument).ok_or_else(|| invalid("str2bool"))?);
            }
            "startup_eosdash" => {
                self.args.startup_eosdash =
                    Some(str2bool(argument).ok_or_else(|| invalid("str2bool"))?);
            }
            _ => self.args.run_as_user = Some(argument.clone()),
        }
        Ok(())
    }

    /// `consume_optional(start_index)`: the index after the option and its arguments.
    fn consume_optional(
        &mut self,
        arguments: &[String],
        pattern: &[u8],
        tuples: &[OptionTuple],
        start: usize,
    ) -> Result<usize, Stop> {
        if tuples.len() > 1 {
            let options: Vec<&str> = tuples.iter().map(|found| found.option.as_str()).collect();
            return Err(ArgumentError(format!(
                "ambiguous option: {} could match {}",
                arguments[start],
                options.join(", ")
            ))
            .into());
        }
        let Some(first) = tuples.first() else {
            return Ok(start + 1);
        };
        let Some(mut action) = first.action else {
            self.extras.push(arguments[start].clone());
            return Ok(start + 1);
        };
        let mut option = first.option.clone();
        let mut sep = first.sep.clone();
        let mut explicit = first.explicit.clone();
        let mut taken: Vec<(usize, Vec<String>)> = Vec::new();
        let stop;
        loop {
            let count_of = |action: usize| usize::from(ACTIONS[action].kind != Kind::Help);
            if let Some(argument) = explicit.clone() {
                let count = count_of(action);
                if count == 0 && !option[1..].starts_with('-') && !argument.is_empty() {
                    if sep.as_deref().is_some_and(|sep| !sep.is_empty())
                        || argument.starts_with('-')
                    {
                        return Err(argument_error(
                            action,
                            &format!("ignored explicit argument {}", pystr::repr(&argument)),
                        )
                        .into());
                    }
                    taken.push((action, Vec::new()));
                    let first_char = argument.chars().next().unwrap_or_default();
                    let short = format!("-{first_char}");
                    if let Some(next) = action_of(&short) {
                        action = next;
                        option = short;
                        let rest: String = argument.chars().skip(1).collect();
                        if rest.is_empty() {
                            sep = None;
                            explicit = None;
                        } else if let Some(value) = rest.strip_prefix('=') {
                            sep = Some("=".to_owned());
                            explicit = Some(value.to_owned());
                        } else {
                            sep = Some(String::new());
                            explicit = Some(rest);
                        }
                    } else {
                        self.extras.push(format!("-{argument}"));
                        stop = start + 1;
                        break;
                    }
                } else if count == 1 {
                    stop = start + 1;
                    taken.push((action, vec![argument]));
                    break;
                } else {
                    return Err(argument_error(
                        action,
                        &format!("ignored explicit argument {}", pystr::repr(&argument)),
                    )
                    .into());
                }
            } else {
                let next = start + 1;
                let count = if count_of(action) == 0 {
                    0
                } else if pattern.get(next) == Some(&b'A') {
                    1
                } else {
                    return Err(argument_error(action, "expected one argument").into());
                };
                stop = next + count;
                taken.push((action, arguments[next..stop].to_vec()));
                break;
            }
        }
        for (action, values) in taken {
            self.take_action(action, &values)?;
        }
        Ok(stop)
    }
}

/// `parser._parse_known_args(arg_strings, namespace)` of this parser.
fn parse_known(arguments: &[String]) -> Result<(CliArgs, Vec<String>), Stop> {
    let mut pattern = Vec::with_capacity(arguments.len());
    let mut options: Vec<Option<Vec<OptionTuple>>> = Vec::with_capacity(arguments.len());
    let mut rest_are_arguments = false;
    for argument in arguments {
        if rest_are_arguments {
            pattern.push(b'A');
            options.push(None);
        } else if argument == "--" {
            pattern.push(b'-');
            options.push(None);
            rest_are_arguments = true;
        } else {
            let found = parse_optional(argument);
            pattern.push(if found.is_some() { b'O' } else { b'A' });
            options.push(found);
        }
    }
    let mut parse = Parse {
        args: CliArgs {
            host: None,
            port: None,
            log_level: "none".to_owned(),
            reload: None,
            startup_eosdash: None,
            run_as_user: None,
        },
        extras: Vec::new(),
    };
    let last_option = options.iter().rposition(Option::is_some);
    let mut start = 0;
    if let Some(last_option) = last_option {
        while start <= last_option {
            let mut next = start;
            while next <= last_option && options[next].is_none() {
                next += 1;
            }
            if options[start].is_none() {
                parse.extras.extend_from_slice(&arguments[start..next]);
                start = next;
            }
            let tuples = options[start].clone().unwrap_or_default();
            start = parse.consume_optional(arguments, &pattern, &tuples, start)?;
        }
    }
    parse
        .extras
        .extend_from_slice(&arguments[start.min(arguments.len())..]);
    Ok((parse.args, parse.extras))
}

/// `cli_parse_args(argv)` with `sys.argv[0] == argv0` and the terminal `terminal`.
///
/// # Errors
///
/// The exit of argparse: the help (status 0) or an error (status 2), with its text.
pub fn cli_parse_args(
    argv0: &str,
    arguments: &[String],
    terminal: &Terminal,
) -> Result<(CliArgs, Vec<String>), CliExit> {
    let prog = prog_name(argv0);
    match parse_known(arguments) {
        Ok(parsed) => Ok(parsed),
        Err(Stop::Help) => Err(CliExit {
            status: 0,
            stdout: format_help(&prog, terminal.columns()),
            stderr: String::new(),
        }),
        Err(Stop::Error(ArgumentError(message))) => Err(CliExit {
            status: 2,
            stdout: String::new(),
            stderr: format!(
                "{}{prog}: error: {message}\n",
                format_usage(&prog, terminal.columns())
            ),
        }),
    }
}

/// The invocation of an action in the help: `-h, --help`, `--host HOST`.
fn invocation(action: &Action) -> String {
    if action.kind == Kind::Help {
        action.options.join(", ")
    } else {
        format!(
            "{} {}",
            action.options.join(", "),
            action.dest.to_uppercase()
        )
    }
}

/// The usage parts of the actions: `[-h]`, `[--host HOST]`.
fn usage_parts() -> Vec<String> {
    ACTIONS
        .iter()
        .map(|action| {
            if action.kind == Kind::Help {
                format!("[{}]", action.options[0])
            } else {
                format!("[{} {}]", action.options[0], action.dest.to_uppercase())
            }
        })
        .collect()
}

fn char_len(text: &str) -> i64 {
    i64::try_from(text.chars().count()).unwrap_or(i64::MAX)
}

fn spaces(count: i64) -> String {
    " ".repeat(usize::try_from(count).unwrap_or(0))
}

/// `HelpFormatter._format_usage` with the prefix `usage: ` at indent 0, without the
/// two newlines that follow it.
fn usage_text(prog: &str, width: i64) -> String {
    const PREFIX: &str = "usage: ";
    let prefix_len = char_len(PREFIX);
    let parts = usage_parts();
    let action_usage = parts.join(" ");
    let usage = if prog.is_empty() {
        action_usage
    } else {
        format!("{prog} {action_usage}")
    };
    let text_width = width;
    if prefix_len + char_len(&usage) <= text_width {
        return format!("{PREFIX}{usage}");
    }
    let get_lines = |parts: &[String], indent: &str, prefix: Option<&str>| -> Vec<String> {
        let mut lines = Vec::new();
        let mut line: Vec<&str> = Vec::new();
        let indent_length = char_len(indent);
        let mut line_len = match prefix {
            Some(prefix) => char_len(prefix) - 1,
            None => indent_length - 1,
        };
        for part in parts {
            if line_len + 1 + char_len(part) > text_width && !line.is_empty() {
                lines.push(format!("{indent}{}", line.join(" ")));
                line.clear();
                line_len = indent_length - 1;
            }
            line.push(part);
            line_len += char_len(part) + 1;
        }
        if !line.is_empty() {
            lines.push(format!("{indent}{}", line.join(" ")));
        }
        if prefix.is_some()
            && let Some(first) = lines.first_mut()
        {
            *first = first
                .chars()
                .skip(usize::try_from(indent_length).unwrap_or(0))
                .collect();
        }
        lines
    };
    #[allow(clippy::cast_precision_loss)]
    let fits = (prefix_len + char_len(prog)) as f64 <= 0.75 * text_width as f64;
    let lines = if fits {
        let indent = spaces(prefix_len + char_len(prog) + 1);
        let mut all = vec![prog.to_owned()];
        all.extend(parts.iter().cloned());
        get_lines(&all, &indent, Some(PREFIX))
    } else {
        let indent = spaces(prefix_len);
        let mut lines = vec![prog.to_owned()];
        lines.extend(get_lines(&parts, &indent, None));
        lines
    };
    format!("{PREFIX}{}", lines.join("\n"))
}

/// `parser.format_usage()` for a terminal of `columns`.
#[must_use]
pub fn format_usage(prog: &str, columns: i64) -> String {
    format!("{}\n", usage_text(prog, columns.saturating_sub(2)))
}

/// `parser.format_help()` for a terminal of `columns`.
#[must_use]
pub fn format_help(prog: &str, columns: i64) -> String {
    let width = columns.saturating_sub(2);
    let max_help_position = 24.min((width - 20).max(4));
    let indent = 2;
    let action_max_length = ACTIONS
        .iter()
        .map(|action| char_len(&invocation(action)) + indent)
        .max()
        .unwrap_or(0);
    let help_position = (action_max_length + 2).min(max_help_position);
    let help_width = (width - help_position).max(11);
    let action_width = help_position - indent - 2;
    let mut actions = String::new();
    for action in &ACTIONS {
        let header = invocation(action);
        let indent_first = if char_len(&header) <= action_width {
            let padding = spaces(action_width - char_len(&header));
            actions.push_str(&format!("{}{header}{padding}  ", spaces(indent)));
            0
        } else {
            actions.push_str(&format!("{}{header}\n", spaces(indent)));
            help_position
        };
        let lines = wrap(action.help, help_width);
        for (number, line) in lines.iter().enumerate() {
            let lead = if number == 0 {
                indent_first
            } else {
                help_position
            };
            actions.push_str(&format!("{}{line}\n", spaces(lead)));
        }
    }
    let description = wrap(DESCRIPTION, width.max(11)).join("\n");
    let help = format!(
        "\n{}\n\n{description}\n\n\noptions:\n{actions}\n\n",
        usage_text(prog, width)
    );
    let mut collapsed = String::with_capacity(help.len());
    let mut newlines = 0;
    for c in help.chars() {
        if c == '\n' {
            newlines += 1;
            continue;
        }
        collapsed.push_str(if newlines >= 2 {
            "\n\n"
        } else if newlines == 1 {
            "\n"
        } else {
            ""
        });
        newlines = 0;
        collapsed.push(c);
    }
    format!("{}\n", collapsed.trim_matches('\n'))
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn is_letter(c: Option<char>) -> bool {
    c.is_some_and(|c| is_word(c) && !c.is_ascii_digit())
}

fn is_word_punct(c: char) -> bool {
    is_word(c) || "!\"'&.,?".contains(c)
}

fn is_ws(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\x0b' | '\x0c' | '\r' | ' ')
}

/// The chunks of `TextWrapper._split` (`wordsep_re`, hyphenated words split after the
/// hyphen), for ASCII text.
fn chunks(text: &str) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let at = |index: usize| chars.get(index).copied();
    let mut result = Vec::new();
    let mut start = 0;
    while start < chars.len() {
        if is_ws(chars[start]) {
            let mut end = start;
            while end < chars.len() && is_ws(chars[end]) {
                end += 1;
            }
            result.push(chars[start..end].iter().collect());
            start = end;
            continue;
        }
        // An em-dash between words: `(?<=wp) -{2,} (?=\w)`.
        if start > 0 && is_word_punct(chars[start - 1]) && chars[start] == '-' {
            let mut end = start;
            while at(end) == Some('-') {
                end += 1;
            }
            if end - start >= 2 && at(end).is_some_and(is_word) {
                result.push(chars[start..end].iter().collect());
                start = end;
                continue;
            }
        }
        // A word, possibly hyphenated: the shortest run of non-white space that ends
        // before a hyphen of a hyphenated word (with it), at white space or the end, or
        // before an em-dash.
        let mut end = start + 1;
        loop {
            let hyphenated = at(end) == Some('-')
                && ((end >= 2 && is_letter(at(end - 2)) && is_letter(at(end - 1)))
                    || (end >= 3
                        && is_letter(at(end - 3))
                        && at(end - 2) == Some('-')
                        && is_letter(at(end - 1))))
                && is_letter(at(end + 1))
                && (is_letter(at(end + 2)) || (at(end + 2) == Some('-') && is_letter(at(end + 3))));
            if hyphenated {
                end += 1;
                break;
            }
            if end >= chars.len() || is_ws(chars[end]) {
                break;
            }
            if is_word_punct(chars[end - 1]) && at(end) == Some('-') && at(end + 1) == Some('-') {
                let mut dash = end;
                while at(dash) == Some('-') {
                    dash += 1;
                }
                if at(dash).is_some_and(is_word) {
                    break;
                }
            }
            end += 1;
        }
        result.push(chars[start..end].iter().collect());
        start = end;
    }
    result
}

/// `textwrap.wrap(text, width)` with the defaults, for ASCII text and `width > 0`.
fn wrap(text: &str, width: i64) -> Vec<String> {
    let mut reversed: Vec<String> = chunks(text);
    reversed.reverse();
    let mut lines: Vec<String> = Vec::new();
    let blank = |chunk: &str| chunk.trim_matches(is_ws).is_empty();
    while !reversed.is_empty() {
        let mut line: Vec<String> = Vec::new();
        let mut length = 0;
        if !lines.is_empty() && reversed.last().is_some_and(|chunk| blank(chunk)) {
            reversed.pop();
        }
        while let Some(chunk) = reversed.last() {
            let size = char_len(chunk);
            if length + size <= width {
                length += size;
                if let Some(chunk) = reversed.pop() {
                    line.push(chunk);
                }
            } else {
                break;
            }
        }
        if reversed.last().is_some_and(|chunk| char_len(chunk) > width) {
            // `_handle_long_word`.
            let space_left = if width < 1 { 1 } else { width - length };
            if space_left > 0
                && let Some(chunk) = reversed.last_mut()
            {
                let chars: Vec<char> = chunk.chars().collect();
                let mut end = usize::try_from(space_left).unwrap_or(0).min(chars.len());
                if char_len(chunk) > space_left
                    && let Some(hyphen) = chars[..end].iter().rposition(|c| *c == '-')
                    && hyphen > 0
                    && chars[..hyphen].iter().any(|c| *c != '-')
                {
                    end = hyphen + 1;
                }
                line.push(chars[..end].iter().collect());
                *chunk = chars[end..].iter().collect();
            } else if line.is_empty()
                && let Some(chunk) = reversed.pop()
            {
                line.push(chunk);
            }
        }
        if reversed.last().is_some_and(String::is_empty) {
            reversed.pop();
        }
        if line.last().is_some_and(|chunk| blank(chunk)) {
            line.pop();
        }
        if !line.is_empty() {
            lines.push(line.concat());
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_of_hyphenated_words() {
        assert_eq!(
            chunks("auto-reload. root-level x-y"),
            ["auto-", "reload.", " ", "root-", "level", " ", "x-y"]
        );
        assert_eq!(chunks("a--b"), ["a", "--", "b"]);
    }

    #[test]
    fn python_int() {
        assert_eq!(py_int(" 1_000 "), Some(BigInt::from(1000)));
        assert_eq!(py_int("1__0"), None);
        assert_eq!(py_int("\u{0661}\u{0662}"), Some(BigInt::from(12)));
        assert_eq!(py_int("\x1c12"), None);
    }
}
