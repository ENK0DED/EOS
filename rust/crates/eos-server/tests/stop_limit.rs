//! The longest time of a stop, with the real process. `wattwerk-parity` reads its limit from
//! `EOS_PARITY_STOP_SECONDS`.
use std::{
    io::Write,
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};

const PAUSE: Duration = Duration::from_millis(10);
const LONG: Duration = Duration::from_secs(30);

struct Process {
    child: Child,
    root: PathBuf,
}

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn wait_for<T>(what: &str, mut done: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(result) = done() {
            return result;
        }
        assert!(start.elapsed() < LONG, "{what}");
        sleep(PAUSE);
    }
}

fn start(name: &str, stderr: Stdio, prepare: impl FnOnce(&PathBuf)) -> Process {
    let folder = format!("wattwerk-stop-{name}-{}", std::process::id());
    let root = std::env::temp_dir().join(folder);
    std::fs::create_dir_all(root.join("cache")).unwrap();
    prepare(&root);
    let child = Command::new(env!("CARGO_BIN_EXE_wattwerk-parity"))
        .args(["--host", "127.0.0.1", "--port", "0"])
        .env("EOS_DIR", &root)
        .env("EOS_CONFIG_DIR", &root)
        .env("EOS_PARITY_NOW", "2026-09-16T08:15:00+00:00")
        .env("EOS_PARITY_STOP_SECONDS", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .unwrap();
    let process = Process { child, root };
    wait_for("no handler for SIGTERM", || {
        let status = format!("/proc/{}/status", process.child.id());
        let status = std::fs::read_to_string(status).ok()?;
        let caught = status.lines().find_map(|l| l.strip_prefix("SigCgt:"))?;
        let caught = u64::from_str_radix(caught.trim(), 16).ok()?;
        (caught & (1 << 14) != 0).then_some(())
    });
    process
}

/// The exit code, and the time after the first of two SIGTERM.
fn stop(process: &mut Process) -> (Option<i32>, Duration) {
    let pid = process.child.id().to_string();
    let terminate = || Command::new("kill").args(["-TERM", &pid]).status().unwrap();
    let start = Instant::now();
    assert!(terminate().success());
    sleep(5 * PAUSE);
    assert!(terminate().success());
    let status = wait_for("the process did not end", || {
        process.child.try_wait().unwrap()
    });
    assert_eq!(status.signal(), None);
    (status.code(), start.elapsed())
}

#[test]
fn a_cache_index_that_cannot_be_read_does_not_prevent_the_end() {
    let mut eos = start("cache", Stdio::null(), |root| {
        let index = root.join("cache/cachefilestore.json");
        let made = Command::new("mkfifo").arg(&index).status().unwrap();
        assert!(made.success());
    });
    let (code, time) = stop(&mut eos);
    assert_eq!(code, Some(124));
    assert!(time >= Duration::from_secs(1));
}

#[test]
fn a_log_that_nobody_reads_does_not_prevent_the_end() {
    let (reader, mut writer) = std::io::pipe().unwrap();
    let stderr = Stdio::from(writer.try_clone().unwrap());
    // Fills the pipe and stays blocked until the reader is closed.
    let fill = std::thread::spawn(move || while writer.write_all(&[b' '; 4096]).is_ok() {});
    sleep(5 * PAUSE);
    let mut eos = start("log", stderr, |_| {});
    let (code, _) = stop(&mut eos);
    assert_eq!(code, Some(124));
    drop((eos, reader));
    fill.join().unwrap();
}

#[test]
fn a_stop_in_time_is_not_cut_off() {
    let mut eos = start("in-time", Stdio::null(), |_| {});
    assert_eq!(stop(&mut eos).0, Some(0));
}
