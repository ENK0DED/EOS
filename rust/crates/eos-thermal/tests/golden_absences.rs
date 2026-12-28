//! Replays the golden cases of `parity/targets/thermalabsences.py`: the absence store on a
//! folder below `CARGO_TARGET_TMPDIR`, with the clock, the ids and the log as inputs, and
//! `PresenceAbsence.resolve`.

mod common;
mod support;

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use eos_core::pathlib::Fs;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model::{model_construct, model_validate};
use eos_pydantic::value::Value;
use eos_pydantic_time::objects::as_datetime;
use eos_thermal::presence::{presence_absence, resolve};
use eos_thermal::pyjson::LONE_SURROGATE;
use eos_thermal::thermalabsences::{AbsenceStore, StoreIo, absence_input};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::tzdb::TzSource;
use support::{Skips, error_element, setup, value};

/// The call whose file holds a lone surrogate, which Rust text cannot hold.
const LONE: Skips<'static> = Skips {
    labels: &["lone surrogate in a label"],
    reason: "the file holds a lone surrogate, which Rust text cannot hold: the port returns \
             the typed error LoneSurrogateError (checked) where Python's validation refuses \
             the label",
};

/// A new empty folder for one call.
fn new_root() -> Result<PathBuf, Error> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("eos-thermal-absences")
        .join(format!("{}-{n}", std::process::id()));
    if root.exists() {
        unlock(&root);
        fs::remove_dir_all(&root).map_err(setup)?;
    }
    fs::create_dir_all(&root).map_err(setup)?;
    fs::canonicalize(&root).map_err(setup)
}

/// Every folder below `root` readable again, so that it can be removed.
fn unlock(root: &Path) {
    let _ = fs::set_permissions(root, fs::Permissions::from_mode(0o700));
    if let Ok(entries) = fs::read_dir(root) {
        for entry in entries.flatten() {
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                unlock(&entry.path());
            }
        }
    }
}

/// Latin-1 text as bytes.
fn latin1(text: &str) -> Vec<u8> {
    text.chars()
        .map(|c| u8::try_from(u32::from(c)).unwrap_or(b'?'))
        .collect()
}

/// Bytes as Latin-1 text.
fn latin1_text(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| char::from(b)).collect()
}

fn make(root: &Path, files: &Golden) -> Result<(), Error> {
    for entry in files.as_list()? {
        let [kind, name, content] = entry.as_list()? else {
            return Err(setup("an entry is [kind, name, content]"));
        };
        let path = root.join(name.as_str()?);
        match kind.as_str()? {
            "file" => fs::write(&path, latin1(content.as_str()?)).map_err(setup)?,
            "dir" => {
                fs::create_dir(&path).map_err(setup)?;
                if let Golden::Int(mode) = content {
                    let mode = u32::try_from(*mode).map_err(setup)?;
                    fs::set_permissions(&path, fs::Permissions::from_mode(mode)).map_err(setup)?;
                }
            }
            other => return Err(setup(format!("unknown entry kind {other}"))),
        }
    }
    Ok(())
}

/// `_listing(folder)` of the target.
fn listing(folder: &Path) -> Golden {
    let Ok(entries) = fs::read_dir(folder) else {
        return Golden::Null;
    };
    let mut names: Vec<Vec<u8>> = entries
        .flatten()
        .map(|entry| entry.file_name().as_bytes().to_vec())
        .collect();
    names.sort();
    Golden::List(
        names
            .into_iter()
            .map(|name| {
                let path = folder.join(std::ffi::OsStr::from_bytes(&name));
                let text = Golden::Str(latin1_text(&name));
                let is_dir = fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
                if is_dir {
                    Golden::list([Golden::from("dir"), text, listing(&path)])
                } else {
                    let content =
                        fs::read(&path).map_or(Golden::Null, |b| Golden::Str(latin1_text(&b)));
                    Golden::list([Golden::from("file"), text, content])
                }
            })
            .collect(),
    )
}

/// `value` with the folder written as `<root>`.
fn scrub(value: Golden, root: &str) -> Golden {
    match value {
        Golden::Str(text) => Golden::Str(text.replace(root, "<root>")),
        Golden::List(items) => Golden::List(items.into_iter().map(|v| scrub(v, root)).collect()),
        Golden::Map(map) => Golden::Map(
            map.iter()
                .map(|(k, v)| (k.clone(), scrub(v.clone(), root)))
                .collect(),
        ),
        other => other,
    }
}

/// The `AbsenceInput` of a body: validated or by `model_construct`.
fn body(spec: &Golden) -> Result<Result<Value, eos_thermal::Error>, Error> {
    let map = spec.as_map()?;
    if let Some(data) = map.get("validate") {
        return Ok(
            model_validate(absence_input(), &value(data), None).map_err(|e| match e {
                eos_pydantic::model::Error::Validation(v) => eos_thermal::Error::Validation(v),
                eos_pydantic::model::Error::Raised(r) => eos_thermal::Error::Other {
                    class: "Exception",
                    message: r.message,
                },
            }),
        );
    }
    let fields = map
        .get("construct")
        .ok_or_else(|| setup("a body is validate or construct"))?
        .as_map()?
        .iter()
        .map(|(key, item)| (key.clone(), value(item)))
        .collect();
    model_construct(absence_input(), fields)
        .map(Ok)
        .map_err(|e| setup(e.message))
}

fn now_of(op: &Golden) -> Result<Option<eos_time::datetime::DateTime>, Error> {
    match op.as_map()?.get("now") {
        None => Ok(None),
        Some(golden) => {
            let decoded = value(golden);
            as_datetime(&decoded)
                .cloned()
                .map(Some)
                .ok_or_else(|| setup("now is a date-time"))
        }
    }
}

fn run(store: &AbsenceStore, op: &Golden, root: &Path) -> Result<Golden, Error> {
    let now = now_of(op)?;
    let now = now.as_ref();
    let text = |name: &str| -> Result<String, Error> { Ok(op.get(name)?.as_str()?.to_owned()) };
    let outcome = match op.get("op")?.as_str()? {
        "add" => body(op.get("body")?)?.and_then(|b| store.add(&b, now)),
        "replace" => {
            let ident = text("id")?;
            body(op.get("body")?)?.and_then(|b| store.replace(&ident, &b, now))
        }
        "revoke" => store
            .revoke(&text("id")?, now)
            .map(|r| r.unwrap_or(Value::None)),
        "back_home" => store.back_home(now).map(Value::List),
        "summary" => store.summary(now),
        "entries" => store.entries().map(Value::List),
        "planning" => store.planning_absences().map(Value::List),
        "file" => {
            fs::write(root.join(text("name")?), latin1(&text("text")?)).map_err(setup)?;
            Ok(Value::None)
        }
        other => return Err(setup(format!("unknown operation {other}"))),
    };
    Ok(match outcome {
        Ok(result) => Golden::map([("value", common::encode(&result))]),
        Err(error) => Golden::map([("error", error_element(&error))]),
    })
}

/// The log line of the port for a recorded one. Pydantic quotes the rejected value of a
/// damaged file, which may be the label of an absence; the port names the field alone.
fn without_content(recorded: &str) -> Option<String> {
    let (_, text) = recorded.split_once("1 validation error for AbsenceRecord\n")?;
    let (text, end) = text.split_once("); moved to ")?;
    let mut lines = text.lines();
    let field = match lines.next()? {
        message if message.starts_with("  ") => String::new(),
        field @ ("id" | "start" | "end" | "zone_ids" | "label") => format!("{field}: "),
        _ => "unknown field: ".to_owned(),
    };
    let kind = text.split_once("[type=")?.1.split_once(',')?.0;
    Some(format!(
        "Absence store unreadable (invalid absence, {field}{kind}); moved to {end}"
    ))
}

/// `actual` with the recorded log lines in the place of those that say the same without the
/// content.
fn accept_without_content(actual: Golden, recorded: &Golden) -> Golden {
    match (actual, recorded) {
        (Golden::Str(line), Golden::Str(recorded)) => match without_content(recorded) {
            Some(expected) if line == expected => Golden::Str(recorded.clone()),
            Some(expected) => Golden::Str(format!("not {expected}: {line}")),
            None => Golden::Str(line),
        },
        (Golden::List(items), Golden::List(recorded)) if items.len() == recorded.len() => {
            let pairs = items.into_iter().zip(recorded);
            Golden::list(pairs.map(|(item, recorded)| accept_without_content(item, recorded)))
        }
        (Golden::Map(items), Golden::Map(recorded)) => {
            Golden::map(items.iter().map(|(key, item)| {
                let item = item.clone();
                let item = match recorded.get(key) {
                    Some(recorded) => accept_without_content(item, recorded),
                    None => item,
                };
                (key.to_owned(), item)
            }))
        }
        (actual, _) => actual,
    }
}

/// The steps of one call; the class of the first step error, for the pinned call.
fn store_call(call: &Call) -> Result<(Golden, Option<&'static str>), Error> {
    let root = new_root()?;
    make(&root, call.arg("files")?)?;
    let root_text = root.to_string_lossy().into_owned();
    let [now, step] = call.arg("clock")?.as_list()? else {
        return Err(setup("the clock is [now_us, step_us]"));
    };
    let context = Context::new(
        TzSource::Bundled,
        Environ::tz("UTC"),
        Clock::Advancing {
            start: now.as_i64()?,
            step: step.as_i64()?,
        },
    );
    let mut uuids = Vec::new();
    for text in call.arg("uuids")?.as_list()? {
        let text = text.as_str()?;
        let mut bytes = [0_u8; 16];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16).map_err(setup)?;
        }
        uuids.push(bytes);
    }
    let logged = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&logged);
    let mut ids = uuids.into_iter();
    let io = StoreIo {
        uuid4: Box::new(move || ids.next().unwrap_or([0; 16])),
        log_error: Box::new(move |line| {
            if let Ok(mut lines) = sink.lock() {
                lines.push(line.to_owned());
            }
        }),
    };
    let path = call.arg("path")?.as_str()?.replace("<root>", &root_text);
    let result = with_context(
        context,
        || -> Result<(Golden, Option<&'static str>), Error> {
            let store = match AbsenceStore::new(
                Fs::current().map_err(setup)?,
                path.as_bytes(),
                call.arg("timezone_name")?.as_str()?,
                call.arg("history_days")?.as_i64()?,
                io,
            ) {
                Ok(store) => store,
                Err(error) => return Ok((Golden::map([("store", error_element(&error))]), None)),
            };
            let mut steps = Vec::new();
            let mut first_error = None;
            for op in call.arg("ops")?.as_list()? {
                let outcome = run(&store, op, &root)?;
                if let (None, Ok(Golden::List(error))) = (first_error, outcome.get("error"))
                    && let Some(Golden::Str(class)) = error.first()
                {
                    first_error = Some(if class == LONE_SURROGATE {
                        LONE_SURROGATE
                    } else {
                        "other"
                    });
                }
                let log = logged
                    .lock()
                    .map(|mut lines| std::mem::take(&mut *lines))
                    .unwrap_or_default();
                steps.push(Golden::map([
                    ("outcome", outcome),
                    ("log", Golden::list(log.into_iter().map(Golden::Str))),
                    ("folder", listing(&root)),
                ]));
            }
            Ok((Golden::map([("steps", Golden::List(steps))]), first_error))
        },
    );
    unlock(&root);
    let _ = fs::remove_dir_all(&root);
    let (golden, first_error) = result?;
    Ok((scrub(golden, &root_text), first_error))
}

#[test]
fn absence_store() -> Result<(), Error> {
    let case = Case::load("thermalabsences/store")?;
    LONE.check(&case)?;
    let mut report = Report::new();
    for call in &case.calls {
        let (result, first_error) = store_call(call)?;
        if LONE.labels.contains(&call.label.as_str()) {
            if first_error != Some(LONE_SURROGATE) {
                return Err(setup(format!("{}: no {LONE_SURROGATE}", call.label)));
            }
            LONE.skip(call)?;
            continue;
        }
        let result = match call.result() {
            Some(recorded) => accept_without_content(result, recorded),
            None => result,
        };
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn absence_resolve() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalabsences/resolve")?.calls {
        let fields: Vec<(String, Value)> = call
            .arg("fields")?
            .as_map()?
            .iter()
            .map(|(key, item)| (key.clone(), value(item)))
            .collect();
        let zone = call.arg("timezone_name")?.as_str()?;
        let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0));
        let outcome = with_context(context, || {
            let absence = if call.arg("construct")?.as_bool()? {
                model_construct(presence_absence(), fields).map_err(|e| setup(e.message))?
            } else {
                let data = Value::Dict(eos_pydantic::value::Dict::from_str_pairs(fields));
                match model_validate(presence_absence(), &data, None) {
                    Ok(absence) => absence,
                    Err(eos_pydantic::model::Error::Validation(error)) => {
                        let error = eos_thermal::Error::Validation(error);
                        return Ok::<_, Error>(Golden::map([("error", error_element(&error))]));
                    }
                    Err(eos_pydantic::model::Error::Raised(raised)) => {
                        return Err(setup(raised.message));
                    }
                }
            };
            Ok(match resolve(&absence, zone) {
                Ok((start, end)) => Golden::map([(
                    "value",
                    Golden::list([
                        Golden::Float(start),
                        end.map_or(Golden::Null, Golden::Float),
                    ]),
                )]),
                Err(error) => Golden::map([("error", error_element(&error))]),
            })
        })?;
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

/// The variable that makes [`huge_string_under_a_memory_limit`] run its body: only in the
/// child process that [`a_damaged_file_with_a_huge_string_is_moved_aside`] starts under
/// an address-space limit.
const UNDER_LIMIT: &str = "EOS_THERMAL_ABSENCES_UNDER_LIMIT";

/// `{"absences": "<4,194,304 characters>"}`: Python validates the first character, refuses
/// it, moves the file aside and starts empty. The port does the same without building a
/// value per character (about 400 MB, beyond the 512 MiB limit of the child).
#[test]
fn a_damaged_file_with_a_huge_string_is_moved_aside() -> Result<(), Error> {
    let exe = std::env::current_exe().map_err(setup)?;
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(
            "ulimit -v 524288 && exec \"$0\" --exact huge_string_under_a_memory_limit \
             --test-threads=1 --nocapture",
        )
        .arg(&exe)
        .env(UNDER_LIMIT, "1")
        .output()
        .map_err(setup)?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() || !stdout.contains("1 passed") {
        return Err(setup(format!(
            "the child failed ({}): {stdout}{}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(())
}

/// The body of [`a_damaged_file_with_a_huge_string_is_moved_aside`].
#[test]
fn huge_string_under_a_memory_limit() -> Result<(), Error> {
    if std::env::var_os(UNDER_LIMIT).is_none() {
        return Ok(());
    }
    let root = new_root()?;
    let path = root.join("absences.json");
    let mut text = String::from("{\"absences\": \"");
    text.extend(std::iter::repeat_n('a', 4_194_304));
    text.push_str("\"}");
    fs::write(&path, text).map_err(setup)?;
    let logged = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&logged);
    let io = StoreIo {
        uuid4: Box::new(|| [0; 16]),
        log_error: Box::new(move |line| {
            if let Ok(mut lines) = sink.lock() {
                lines.push(line.to_owned());
            }
        }),
    };
    let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0));
    let entries = with_context(context, || -> Result<Vec<Value>, Error> {
        let store = AbsenceStore::new(
            Fs::current().map_err(setup)?,
            path.as_os_str().as_bytes(),
            "UTC",
            7,
            io,
        )
        .map_err(setup)?;
        store.entries().map_err(setup)
    })?;
    let log = logged
        .lock()
        .map(|lines| lines.join("\n"))
        .unwrap_or_default();
    let moved = !path.exists() && root.join("absences.json.damaged-0").exists();
    let _ = fs::remove_dir_all(&root);
    if !entries.is_empty() || !moved || !log.contains("(invalid absence, model_type)") {
        return Err(setup(format!(
            "entries {entries:?}, moved {moved}, log {log}"
        )));
    }
    Ok(())
}
