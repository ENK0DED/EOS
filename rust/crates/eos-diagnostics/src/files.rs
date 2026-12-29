//! The folder of the reports.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
    time::SystemTime,
};

use eos_config::config::ConfigEos;
use eos_coremodel::{persistence, pyjson};
use eos_data::timestamp::instant_us;
use eos_pydantic::{
    uuid::Uuid,
    value::{Dict, Value},
};
use eos_time::{
    datetime::DateTime,
    datetimeutil::{Input, to_aware_iso_datetime},
};

use crate::failed;

/// Reports kept: saving one more removes the oldest.
pub const REPORT_LIMIT: usize = 10;

/// Largest report written or read. One of an ordinary installation has about 20 KB.
pub const MAX_REPORT_BYTES: u64 = 4 * 1024 * 1024;

/// Reports in one list. Only files copied into the folder can exceed [`REPORT_LIMIT`].
const LISTED: usize = 100;

/// Files read for one list, the newest first, damaged ones included.
const READ: usize = 1000;

/// `config.general.data_output_path`.
#[must_use]
pub fn output_folder(config: &ConfigEos) -> Option<PathBuf> {
    match config.get_nested_value("general/data_output_path") {
        Ok(Value::None) | Err(_) => None,
        Ok(path) => Some(PathBuf::from(path.str())),
    }
}

/// The folder of the reports below the output folder. It is not created.
///
/// # Errors
/// `NotFound` without an output folder; a link, which could lead anywhere.
pub fn report_directory(output: Option<&Path>) -> io::Result<PathBuf> {
    let directory = output
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "No EOS output directory"))?
        .join("ems-reports");
    if directory.is_symlink() {
        return Err(failed("Invalid EMS report directory"));
    }
    Ok(directory)
}

/// A saved report exactly as it was written. Its name is made from the id alone.
///
/// # Errors
/// `NotFound` if there is none or it is not a regular file; a file that cannot be read or is
/// larger than [`MAX_REPORT_BYTES`].
pub fn load_report(output: Option<&Path>, id: &Uuid) -> io::Result<Vec<u8>> {
    let path = report_directory(output)?.join(file_name(id));
    let missing = || io::Error::new(io::ErrorKind::NotFound, "No such EMS report");
    let named = path.symlink_metadata()?;
    if !named.is_file() {
        return Err(missing());
    }
    let file = eos_settings::fs::open_regular(OpenOptions::new().read(true), &path)?;
    // The name can have become a link since it was looked up.
    let opened = file.metadata()?;
    if (opened.dev(), opened.ino()) != (named.dev(), named.ino()) {
        return Err(missing());
    }
    let too_large = || failed("The EMS report is too large");
    if opened.len() > MAX_REPORT_BYTES {
        return Err(too_large());
    }
    let mut content = Vec::new();
    file.take(MAX_REPORT_BYTES + 1).read_to_end(&mut content)?;
    if content.len() as u64 > MAX_REPORT_BYTES {
        return Err(too_large());
    }
    Ok(content)
}

fn file_name(id: &Uuid) -> String {
    format!("{}.json", id.hyphenated())
}

/// `_report_file_id`: the id in the name of a report file, `None` for any other file.
fn report_file_id(entry: &fs::DirEntry) -> Option<Uuid> {
    let name = entry.file_name();
    let id = Uuid::parse_str(name.to_str()?.strip_suffix(".json")?).ok()?;
    (file_name(&id).as_str() == name).then_some(id)
}

/// What the list says of a report (`ReportSummary`).
#[derive(Clone, Debug)]
pub struct Summary {
    /// The id.
    pub report_id: Uuid,
    /// The time of the failure in UTC.
    pub timestamp: DateTime,
}

fn summary(content: &[u8]) -> Option<Summary> {
    let Value::Dict(report) = pyjson::loads(std::str::from_utf8(content).ok()?).ok()? else {
        return None;
    };
    let text = |key| report.get_str(key).and_then(Value::as_str_like);
    let time = Input::Str(text("timestamp")?.to_owned());
    Some(Summary {
        report_id: Uuid::parse_str(text("report_id")?).ok()?,
        timestamp: to_aware_iso_datetime(&time, "UTC").ok()?,
    })
}

/// The reports by the time of the failure, newest first. Damaged and foreign files are left
/// out, the ones that cannot be read with a warning.
///
/// # Errors
/// A report folder that is a link or cannot be listed. A missing one has no reports.
pub fn list_reports(output: Option<&Path>) -> io::Result<Vec<Summary>> {
    let entries = match report_directory(output).and_then(fs::read_dir) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Some(id) = report_file_id(&entry) {
            found.push((modified(&entry).unwrap_or(SystemTime::UNIX_EPOCH), id));
        }
    }
    found.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    let mut reports = Vec::new();
    for (_, id) in found.iter().take(READ) {
        if reports.len() == LISTED {
            break;
        }
        match load_report(output, id) {
            Ok(content) => reports.extend(
                summary(&content)
                    .filter(|report| report.report_id == *id)
                    .and_then(|report| {
                        let time = instant_us(&report.timestamp).ok()?;
                        Some((report, time))
                    }),
            ),
            // Rotation can remove a report meanwhile.
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => eos_log::warning!(
                "core.emsdiagnostics",
                "Could not read EMS diagnostic report {}",
                id.hyphenated()
            ),
        }
    }
    reports.sort_by_key(|report| std::cmp::Reverse(report.1));
    let reports = reports.into_iter().map(|(report, _)| report).collect();
    Ok(reports)
}

fn modified(entry: &fs::DirEntry) -> io::Result<SystemTime> {
    entry.metadata()?.modified()
}

/// `_save`: a private file that is complete or absent, then the removal of the oldest.
pub(crate) fn store(output: Option<&Path>, id: &Uuid, content: &[u8]) -> io::Result<()> {
    if content.len() as u64 > MAX_REPORT_BYTES {
        return Err(failed("The EMS report is too large"));
    }
    let directory = report_directory(output)?;
    if let Some(parent) = directory.parent() {
        fs::create_dir_all(parent)?;
    }
    match fs::DirBuilder::new().mode(0o700).create(&directory) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
        _ => {}
    }
    persistence::replace(&directory.join(file_name(id)), content)?;
    if rotate(&directory, id).is_err() {
        eos_log::warning!("core.emsdiagnostics", "Could not rotate EMS reports");
    }
    Ok(())
}

fn rotate(directory: &Path, new: &Uuid) -> io::Result<()> {
    let mut reports = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if report_file_id(&entry).is_some_and(|id| id != *new) && entry.file_type()?.is_file() {
            reports.push((modified(&entry)?, entry.path()));
        }
    }
    reports.sort_by_key(|(time, _)| std::cmp::Reverse(*time));
    for (_, old) in reports.into_iter().skip(REPORT_LIMIT - 1) {
        fs::remove_file(old)?;
    }
    Ok(())
}

/// `platform.release()`.
pub(crate) fn os_release() -> String {
    let mut text = String::new();
    let read = File::open("/proc/sys/kernel/osrelease")
        .and_then(|file| file.take(256).read_to_string(&mut text));
    if read.is_ok() {
        text.trim().to_owned()
    } else {
        String::new()
    }
}

impl Summary {
    pub(crate) fn value(&self) -> Value {
        Value::Dict(Dict::from_str_pairs(vec![
            ("report_id".into(), self.report_id.hyphenated().into()),
            (
                "timestamp".into(),
                eos_pydantic_time::objects::from_datetime(self.timestamp.clone()),
            ),
        ]))
    }
}
