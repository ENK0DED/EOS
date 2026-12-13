//! File sink of core/logging.py, with loguru's size rotation and age retention.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use eos_time::datetimeutil::from_timestamp;
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;

// loguru uses decimal MB. Retention runs on rotation, not on every message.
pub(crate) const ROTATION: u64 = 100_000_000;
const RETENTION_SECONDS: i64 = 3 * 24 * 60 * 60;

/// Only the regular file at the computed log name is eligible for either sink or reader.
pub(crate) fn open(path: &Path, write: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    if write {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        options.create(true).append(true).mode(0o600);
    } else {
        options.read(true);
    }
    // O_NOFOLLOW | O_NONBLOCK on Linux. A replaced eos.log must neither redirect
    // a write/read to another file nor block the worker opening a FIFO.
    let file = options.custom_flags(0o400_000 | 0o4_000).open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.nlink() != 1 {
        return Err(io::Error::other("expected a regular log file"));
    }
    Ok(file)
}

pub(crate) fn append(path: &Path, line: &str) -> io::Result<()> {
    let mut file = open(path, true)?;
    let meta = file.metadata()?;
    // Loguru tests the byte position plus len(message), a count of characters.
    if meta.len().saturating_add(line.chars().count() as u64) > ROTATION {
        rotate(path, &meta)?;
        file = open(path, true)?;
    }
    file.write_all(line.as_bytes())
}

fn rotate(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    // Loguru's Linux fallback for files without its user.loguru_crtime xattr.
    let modified = meta.mtime() as f64 + meta.mtime_nsec() as f64 * 1e-9;
    let n = from_timestamp(Num::Float(modified), &TzArg::Local)
        .map_err(|_| io::Error::other("invalid log timestamp"))?
        .n;
    let stamp = format!(
        "{:04}-{:02}-{:02}_{:02}-{:02}-{:02}_{:06}",
        n.year, n.month, n.day, n.hour, n.minute, n.second, n.microsecond
    );
    // Never overwrite an existing archive, even with a frozen or repeated clock.
    for index in 1..=1000 {
        let suffix = if index == 1 {
            String::new()
        } else {
            format!(".{index}")
        };
        let archive = path.with_file_name(format!("eos.{stamp}{suffix}.log"));
        match fs::hard_link(path, &archive) {
            Ok(()) => {
                if let Err(error) = fs::remove_file(path) {
                    let _ = fs::remove_file(archive);
                    return Err(error);
                }
                if let Some(directory) = path.parent() {
                    prune(directory, eos_time::context::now_us() / 1_000_000);
                }
                return Ok(());
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::other("log archive collision"))
}

fn archive_name(name: &str) -> bool {
    let Some(stamp) = name
        .strip_prefix("eos.")
        .and_then(|s| s.strip_suffix(".log"))
    else {
        return false;
    };
    let stamp = match stamp.split_once('.') {
        None => stamp,
        Some((base, suffix))
            if !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) =>
        {
            base
        }
        _ => return false,
    };
    let pattern = b"0000-00-00_00-00-00_000000";
    stamp.len() == pattern.len()
        && stamp.bytes().zip(pattern).all(|(byte, &expected)| {
            if expected == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == expected
            }
        })
}

fn prune(directory: &Path, now: i64) {
    let Ok(files) = fs::read_dir(directory) else {
        return;
    };
    for file in files.flatten() {
        if file.file_name().to_str().is_some_and(archive_name)
            && let Ok(meta) = file.metadata()
            && meta.is_file()
            && meta.mtime() <= now - RETENTION_SECONDS
        {
            let _ = fs::remove_file(file.path());
        }
    }
}
