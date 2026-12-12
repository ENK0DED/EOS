//! The lines loguru 0.8 writes for a record, as `core/logging.py` configures its sinks:
//! the console sink of the default format (`logger.add(sys.stderr, ...)` without
//! `format=`) and the file sink with `serialize=True`.
//!
//! A record is given as data ([`Record`]): loguru builds it from the caller's frame, the
//! clock, the process and the thread, which the port does not look at. The console line
//! is [`console_line`]; the file line is `json.dumps(serialized, default=str,
//! ensure_ascii=False) + "\n"` of [`serialize`], whose text the port does not write (no
//! JSON writer in this crate, see `rust/PORTING.md`, section eos-core).
//!
//! Not ported: records with an exception (the `{exception}` field formatted by
//! `_better_exceptions`), messages coloured with `opt(colors=True)`, levels added with
//! `logger.level(name, no, ...)`, formats other than the default one, and `extra` values
//! other than `None`, bool, int, float and str.

use eos_time::datetime::DateTime;
use eos_time::error::{PyError, PyResult};
use eos_time::timedelta::TimeDelta;

/// A level of loguru (`_defaults.py`): name, number, icon and the ANSI codes of its
/// colour markup.
struct BuiltinLevel {
    name: &'static str,
    no: i64,
    icon: &'static str,
    ansi: &'static str,
}

/// The levels loguru registers at import, in the order of `_defaults.py`.
const LEVELS: [BuiltinLevel; 7] = [
    BuiltinLevel {
        name: "TRACE",
        no: 5,
        icon: "\u{270f}\u{fe0f}",
        ansi: "\x1b[36m\x1b[1m",
    },
    BuiltinLevel {
        name: "DEBUG",
        no: 10,
        icon: "\u{1f41e}",
        ansi: "\x1b[34m\x1b[1m",
    },
    BuiltinLevel {
        name: "INFO",
        no: 20,
        icon: "\u{2139}\u{fe0f}",
        ansi: "\x1b[1m",
    },
    BuiltinLevel {
        name: "SUCCESS",
        no: 25,
        icon: "\u{2705}",
        ansi: "\x1b[32m\x1b[1m",
    },
    BuiltinLevel {
        name: "WARNING",
        no: 30,
        icon: "\u{26a0}\u{fe0f}",
        ansi: "\x1b[33m\x1b[1m",
    },
    BuiltinLevel {
        name: "ERROR",
        no: 40,
        icon: "\u{274c}",
        ansi: "\x1b[31m\x1b[1m",
    },
    BuiltinLevel {
        name: "CRITICAL",
        no: 50,
        icon: "\u{2620}\u{fe0f}",
        ansi: "\x1b[41m\x1b[1m",
    },
];

/// The level of a record: `record["level"]` (`RecordLevel`) and the ANSI codes of its
/// `<level>` markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    /// `name`.
    pub name: String,
    /// `no`.
    pub no: i64,
    /// `icon`.
    pub icon: String,
    /// The codes `<level>` opens with (empty for a level given by number).
    pub ansi: String,
}

/// The level argument of `logger.log(level, ...)` and of `logger.add(..., level=...)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LevelArg<'a> {
    /// A level name.
    Name(&'a str),
    /// A level number.
    No(i64),
}

/// `logger.level(name)`: the registered level of that name.
///
/// # Errors
///
/// `ValueError: Level '<name>' does not exist` for any other name (case matters).
pub fn level_by_name(name: &str) -> PyResult<Level> {
    LEVELS
        .iter()
        .find(|level| level.name == name)
        .map(|level| Level {
            name: level.name.to_owned(),
            no: level.no,
            icon: level.icon.to_owned(),
            ansi: level.ansi.to_owned(),
        })
        .ok_or_else(|| PyError::value(format!("Level '{name}' does not exist")))
}

/// The level of `logger.log(level, ...)` (`Logger._log`): a registered level by name, or
/// for a number the level `"Level <no>"` with the icon `" "` and no colour.
///
/// # Errors
///
/// As [`level_by_name`]; `ValueError` for a negative number.
pub fn record_level(level: LevelArg<'_>) -> PyResult<Level> {
    match level {
        LevelArg::Name(name) => level_by_name(name),
        LevelArg::No(no) if no < 0 => Err(PyError::value(format!(
            "Invalid level value, it should be a positive integer, not: {no}"
        ))),
        LevelArg::No(no) => Ok(Level {
            name: format!("Level {no}"),
            no,
            icon: " ".to_owned(),
            ansi: String::new(),
        }),
    }
}

/// The number of the level of a sink (`logger.add(..., level=...)`).
///
/// # Errors
///
/// As [`record_level`].
pub fn sink_levelno(level: LevelArg<'_>) -> PyResult<i64> {
    Ok(record_level(level)?.no)
}

/// A value of `record["extra"]` the port writes.
#[derive(Debug, Clone, PartialEq)]
pub enum ExtraValue {
    /// `None`.
    None,
    /// A bool.
    Bool(bool),
    /// An int of 64 bits.
    Int(i64),
    /// A float.
    Float(f64),
    /// A str.
    Str(String),
}

/// A loguru record, given as data.
#[derive(Debug, Clone)]
pub struct Record {
    /// `elapsed`: the time since the start of the program.
    pub elapsed: TimeDelta,
    /// `extra`, in the order of the dict.
    pub extra: Vec<(String, ExtraValue)>,
    /// `file.name`.
    pub file_name: String,
    /// `file.path`.
    pub file_path: String,
    /// `function`.
    pub function: String,
    /// `level`.
    pub level: Level,
    /// `line`.
    pub line: i64,
    /// `message`.
    pub message: String,
    /// `module`.
    pub module: String,
    /// `name` (`None` when the caller's module has no `__name__`).
    pub name: Option<String>,
    /// `process.id`.
    pub process_id: i64,
    /// `process.name`.
    pub process_name: String,
    /// `template`: the message before `str.format` with the arguments of the call.
    pub template: String,
    /// `thread.id`.
    pub thread_id: i64,
    /// `thread.name`.
    pub thread_name: String,
    /// `time`: an aware date-time (loguru's `aware_now()`).
    pub time: DateTime,
}

/// `_format_timezone(dt, sep=":")` of `loguru/_datetime.py`: the offset as
/// `+HH:MM`, with `:SS` or `:SS.ffffff` when it has seconds.
fn format_timezone(offset: &TimeDelta) -> String {
    let total = offset.total_seconds();
    let sign = if total >= 0.0 { "+" } else { "-" };
    let magnitude = total.abs();
    let minutes = (magnitude / 60.0).floor();
    let (h, m) = ((minutes / 60.0).floor(), minutes % 60.0);
    let s = magnitude % 60.0;
    #[allow(clippy::cast_possible_truncation)]
    let mut z = format!("{sign}{:02}:{:02}", h as i64, m as i64);
    if s > 0.0 {
        if s.fract() == 0.0 {
            #[allow(clippy::cast_possible_truncation)]
            z.push_str(&format!(":{:02}", s as i64));
        } else {
            z.push_str(&format!(":{s:09.6}"));
        }
    }
    z
}

/// `_default_datetime_formatter(dt)`: `{time:YYYY-MM-DD HH:mm:ss.SSS Z}`.
///
/// # Errors
///
/// The errors of `utcoffset()`.
pub fn default_time(time: &DateTime) -> PyResult<String> {
    let n = time.n;
    let offset = time.utcoffset()?.unwrap_or(TimeDelta::ZERO);
    Ok(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} {}",
        n.year,
        n.month,
        n.day,
        n.hour,
        n.minute,
        n.second,
        n.microsecond / 1000,
        format_timezone(&offset)
    ))
}

/// The colour of a field of the default format: its ANSI codes, or none.
fn paint(out: &mut String, colorize: bool, ansi: &str, text: &str) {
    if colorize {
        out.push_str(ansi);
        out.push_str(text);
        out.push_str("\x1b[0m");
    } else {
        out.push_str(text);
    }
}

const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";

/// The text of the default format for a record (`_handler.py:emit` with the format
/// `LOGURU_FORMAT + "\n" + "{exception}"`), coloured or not: the line without the
/// exception and with its final new line.
///
/// # Errors
///
/// The errors of `utcoffset()` of the time.
pub fn format_record(record: &Record, colorize: bool) -> PyResult<String> {
    let mut out = String::new();
    paint(&mut out, colorize, GREEN, &default_time(&record.time)?);
    out.push_str(" | ");
    let level = format!("{:<8}", record.level.name);
    paint(&mut out, colorize, &record.level.ansi, &level);
    out.push_str(" | ");
    paint(
        &mut out,
        colorize,
        CYAN,
        record.name.as_deref().unwrap_or("None"),
    );
    out.push(':');
    paint(&mut out, colorize, CYAN, &record.function);
    out.push(':');
    paint(&mut out, colorize, CYAN, &record.line.to_string());
    out.push_str(" - ");
    paint(&mut out, colorize, &record.level.ansi, &record.message);
    out.push('\n');
    Ok(out)
}

/// What a console sink of the default format and of level `sink_levelno` writes for a
/// record: nothing below its level (`self._levelno > record["level"].no`), else the line.
///
/// # Errors
///
/// As [`format_record`].
pub fn console_line(
    record: &Record,
    sink_levelno: i64,
    colorize: bool,
) -> PyResult<Option<String>> {
    if sink_levelno > record.level.no {
        return Ok(None);
    }
    format_record(record, colorize).map(Some)
}

/// The dict `_serialize_record` passes to `json.dumps`, with the values `default=str`
/// turns into text already as text. Its fields are in the order of the dict.
#[derive(Debug, Clone, PartialEq)]
pub struct Serialized {
    /// `text`: the line of the default format, colourless.
    pub text: String,
    /// `record.elapsed.repr`: `str(elapsed)`.
    pub elapsed_repr: String,
    /// `record.elapsed.seconds`: `elapsed.total_seconds()`.
    pub elapsed_seconds: f64,
    /// `record.exception` is always `null` here (records with an exception are not
    /// ported).
    pub extra: Vec<(String, ExtraValue)>,
    /// `record.file.name`.
    pub file_name: String,
    /// `record.file.path`.
    pub file_path: String,
    /// `record.function`.
    pub function: String,
    /// `record.level.icon`.
    pub level_icon: String,
    /// `record.level.name`.
    pub level_name: String,
    /// `record.level.no`.
    pub level_no: i64,
    /// `record.line`.
    pub line: i64,
    /// `record.message`.
    pub message: String,
    /// `record.module`.
    pub module: String,
    /// `record.name`.
    pub name: Option<String>,
    /// `record.process.id`.
    pub process_id: i64,
    /// `record.process.name`.
    pub process_name: String,
    /// `record.template`.
    pub template: String,
    /// `record.thread.id`.
    pub thread_id: i64,
    /// `record.thread.name`.
    pub thread_name: String,
    /// `record.time.repr`: `str(time)`.
    pub time_repr: String,
    /// `record.time.timestamp`: `time.timestamp()`.
    pub time_timestamp: f64,
}

/// `_serialize_record(text, record)` before `json.dumps`, for a sink with
/// `serialize=True` (which is never coloured).
///
/// # Errors
///
/// The errors of formatting the time and of `timestamp()`.
pub fn serialize(record: &Record) -> PyResult<Serialized> {
    Ok(Serialized {
        text: format_record(record, false)?,
        elapsed_repr: record.elapsed.str(),
        elapsed_seconds: record.elapsed.total_seconds(),
        extra: record.extra.clone(),
        file_name: record.file_name.clone(),
        file_path: record.file_path.clone(),
        function: record.function.clone(),
        level_icon: record.level.icon.clone(),
        level_name: record.level.name.clone(),
        level_no: record.level.no,
        line: record.line,
        message: record.message.clone(),
        module: record.module.clone(),
        name: record.name.clone(),
        process_id: record.process_id,
        process_name: record.process_name.clone(),
        template: record.template.clone(),
        thread_id: record.thread_id,
        thread_name: record.thread_name.clone(),
        time_repr: record.time.str()?,
        time_timestamp: record.time.timestamp()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets_like_loguru() {
        for (us, text) in [
            (0_i128, "+00:00"),
            (-18_000_000_000, "-05:00"),
            (3_630_000_000, "+01:00:30"),
            (-3_630_500_000, "-01:00:30.500000"),
            (123, "+00:00:00.000123"),
        ] {
            let offset = TimeDelta::from_microseconds(us).unwrap_or(TimeDelta::ZERO);
            assert_eq!(format_timezone(&offset), text, "{us}");
        }
    }
}
