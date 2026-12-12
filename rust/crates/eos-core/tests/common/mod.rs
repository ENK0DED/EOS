//! Helpers of the replays: file trees built from the descriptors of the recorder
//! (`parity/targets/corever.py:_build`) in a fresh folder below the target folder.

#![allow(dead_code)]

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, PoisonError};

use eos_parity::{Error, Value};

/// The fake git of the recorder (`_FAKE_GIT`), byte for byte.
pub const FAKE_GIT: &[u8] = b"#!/bin/sh
d=${0%/*}
for a in \"$@\"; do printf '%s\\001' \"$a\" >> \"$d/calls\"; done
printf '\\002' >> \"$d/calls\"
[ -f \"$d/$1.out\" ] && /bin/cat \"$d/$1.out\"
[ -f \"$d/$1.err\" ] && /bin/cat \"$d/$1.err\" >&2
[ -f \"$d/$1.code\" ] && exit \"$(/bin/cat \"$d/$1.code\")\"
exit 0
";

static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Held while a test runs in another working folder: the folder is the process's.
static WORKING_FOLDER: Mutex<()> = Mutex::new(());

/// Runs `run` with the working folder of the process set to `folder`, as the recorder
/// changes into its folder: `Fs` hands relative paths to the system as they are. The
/// tests of one binary that use relative paths take turns.
pub fn in_folder<T>(folder: &Path, run: impl FnOnce() -> T) -> Result<T, Error> {
    let _turn = WORKING_FOLDER
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    let previous = std::env::current_dir().map_err(io)?;
    std::env::set_current_dir(folder).map_err(io)?;
    let result = run();
    std::env::set_current_dir(previous).map_err(io)?;
    Ok(result)
}

/// A folder that is removed when dropped (after making its folders writable again).
pub struct Tree {
    /// The resolved folder.
    pub root: PathBuf,
}

impl Drop for Tree {
    fn drop(&mut self) {
        fn unlock(path: &Path) {
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    if entry.file_type().is_ok_and(|t| t.is_dir()) {
                        let _ =
                            fs::set_permissions(entry.path(), fs::Permissions::from_mode(0o755));
                        unlock(&entry.path());
                    }
                }
            }
        }
        // Folders made unreadable by a `mode` entry: open them before removing.
        for _ in 0..3 {
            unlock(&self.root);
        }
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Tree {
    /// The resolved folder as text.
    pub fn root_text(&self) -> String {
        self.root.to_string_lossy().into_owned()
    }

    /// A text with the folder written as `<tmp>`, as the recorder writes messages.
    pub fn relative(&self, text: &str) -> String {
        text.replace(&self.root_text(), "<tmp>")
    }

    /// The bytes of a path below the folder relative to it, other paths as they are.
    pub fn rel(&self, path: &[u8]) -> Vec<u8> {
        let mut prefix = self.root.as_os_str().as_bytes().to_vec();
        prefix.push(b'/');
        path.strip_prefix(prefix.as_slice())
            .unwrap_or(path)
            .to_vec()
    }
}

fn io(e: std::io::Error) -> Error {
    Error::Value(format!("building the tree: {e}"))
}

/// Build a tree descriptor in a new folder and return it.
pub fn build(tree: &Value) -> Result<Tree, Error> {
    let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    let n = COUNTER.fetch_add(1, Ordering::SeqCst);
    let folder = base.join(format!("eos-core-{}-{n}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).map_err(io)?;
    let tree_handle = Tree {
        root: fs::canonicalize(&folder).map_err(io)?,
    };
    let root = tree_handle.root.clone();
    for entry in tree.as_list()? {
        let kind = entry.get("kind")?.as_str()?;
        let path = root.join(std::ffi::OsStr::from_bytes(entry.get("path")?.as_bytes()?));
        match kind {
            "dir" => fs::create_dir_all(&path).map_err(io)?,
            "file" => fs::write(&path, entry.get("data")?.as_bytes()?).map_err(io)?,
            "symlink" => std::os::unix::fs::symlink(
                std::ffi::OsStr::from_bytes(entry.get("target")?.as_bytes()?),
                &path,
            )
            .map_err(io)?,
            "mode" => {
                let mode = u32::try_from(entry.get("mode")?.as_i64()?)
                    .map_err(|e| Error::Value(e.to_string()))?;
                fs::set_permissions(&path, fs::Permissions::from_mode(mode)).map_err(io)?;
            }
            "git" => {
                fs::write(&path, FAKE_GIT).map_err(io)?;
                fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).map_err(io)?;
            }
            other => return Err(Error::Value(format!("unknown entry {other}"))),
        }
    }
    Ok(tree_handle)
}

/// A list of `bytes` values.
pub fn byte_list(value: &Value) -> Result<Vec<Vec<u8>>, Error> {
    value
        .as_list()?
        .iter()
        .map(|v| v.as_bytes().map(<[u8]>::to_vec))
        .collect()
}

/// A list of `str` values.
pub fn str_list(value: &Value) -> Result<Vec<String>, Error> {
    value
        .as_list()?
        .iter()
        .map(|v| v.as_str().map(str::to_owned))
        .collect()
}

/// A list of `bytes` values as a value.
pub fn bytes_value(items: impl IntoIterator<Item = Vec<u8>>) -> Value {
    Value::List(items.into_iter().map(Value::Bytes).collect())
}
