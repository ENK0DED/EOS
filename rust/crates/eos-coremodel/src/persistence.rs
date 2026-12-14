//! Durable local snapshots for native configuration and measurement files.
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

/// Publish a complete snapshot in the same directory. Reject non-regular
/// destinations and never truncate the last valid file while writing.
///
/// # Errors
/// Reports creation, write, synchronization or replacement errors.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_snapshot(path, |file| file.write_all(bytes))
}

fn write_snapshot(
    path: &Path,
    write: impl FnOnce(&mut fs::File) -> io::Result<()>,
) -> io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    match path.symlink_metadata() {
        Ok(meta) if !meta.is_file() => return Err(io::Error::other("Expected a regular file")),
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let directory = fs::File::open(dir)?;
    let (temp, mut file) = loop {
        let temp = dir.join(format!(
            ".wattwerk-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&temp)
        {
            Ok(f) => break (temp, f),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let result = write(&mut file)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result?;
    directory.sync_all()
}

#[test]
fn full_volume_preserves_previous_snapshot() -> io::Result<()> {
    let dir = std::env::temp_dir().join(format!("wattwerk-write-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("state");
    replace(&path, b"saved")?;
    let result = write_snapshot(&path, |file| {
        file.write_all(b"partial")?;
        Err(io::ErrorKind::StorageFull.into())
    });
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::StorageFull);
    assert_eq!(fs::read(&path)?, b"saved");
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    fs::remove_file(path)?;
    fs::remove_dir(dir)
}

#[test]
fn unwritable_directory_preserves_previous_snapshot() -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("wattwerk-readonly-{}", std::process::id()));
    fs::create_dir(&dir)?;
    let path = dir.join("state");
    replace(&path, b"saved")?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500))?;
    let writable = fs::File::create_new(dir.join("probe")).is_ok();
    let result = replace(&path, b"changed");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    // A privileged test runner may bypass ordinary Unix directory permissions.
    if writable {
        fs::remove_file(dir.join("probe"))?;
        result?;
    } else {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&path)?, b"saved");
    }
    assert_eq!(fs::read_dir(&dir)?.count(), 1);
    fs::remove_file(path)?;
    fs::remove_dir(dir)
}
