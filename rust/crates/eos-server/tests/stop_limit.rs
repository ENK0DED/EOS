//! The longest times of a stop and of a restart, with the real process. `wattwerk-parity`
//! reads them from `EOS_PARITY_STOP_SECONDS` and `EOS_PARITY_RESTART_SECONDS`.
use std::{
    io::{PipeWriter, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::process::ExitStatusExt,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread::{JoinHandle, sleep},
    time::{Duration, Instant},
};

const PAUSE: Duration = Duration::from_millis(10);
const LONG: Duration = Duration::from_secs(30);

struct Process {
    child: Child,
    port: u16,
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

/// The seconds for a stop and for a restart. A healthy one gets [`LONG`], as the machine can be
/// busy.
fn start(name: &str, seconds: [u64; 2], stderr: Stdio, prepare: impl FnOnce(&PathBuf)) -> Process {
    let folder = format!("wattwerk-stop-{name}-{}", std::process::id());
    let root = std::env::temp_dir().join(folder);
    std::fs::create_dir_all(root.join("cache")).unwrap();
    prepare(&root);
    let free = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = free.local_addr().unwrap().port();
    drop(free);
    let child = Command::new(env!("CARGO_BIN_EXE_wattwerk-parity"))
        .args(["--host", "127.0.0.1", "--port", &port.to_string()])
        .env("EOS_DIR", &root)
        .env("EOS_CONFIG_DIR", &root)
        .env("EOS_PARITY_NOW", "2026-09-16T08:15:00+00:00")
        .env("EOS_PARITY_STOP_SECONDS", seconds[0].to_string())
        .env("EOS_PARITY_RESTART_SECONDS", seconds[1].to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .unwrap();
    let process = Process { child, port, root };
    wait_for("no handler for SIGTERM", || {
        let status = format!("/proc/{}/status", process.child.id());
        let status = std::fs::read_to_string(status).ok()?;
        let caught = status.lines().find_map(|l| l.strip_prefix("SigCgt:"))?;
        let caught = u64::from_str_radix(caught.trim(), 16).ok()?;
        (caught & (1 << 14) != 0).then_some(())
    });
    process
}

fn terminate(process: &Process) {
    let pid = process.child.id().to_string();
    let sent = Command::new("kill").args(["-TERM", &pid]).status();
    assert!(sent.unwrap().success());
}

/// The exit code and the time since `start`.
fn ended(process: &mut Process, start: Instant) -> (Option<i32>, Duration) {
    let status = wait_for("the process did not end", || {
        process.child.try_wait().unwrap()
    });
    assert_eq!(status.signal(), None);
    (status.code(), start.elapsed())
}

/// The exit code, and the time after the first of two SIGTERM.
fn stop(process: &mut Process) -> (Option<i32>, Duration) {
    let start = Instant::now();
    terminate(process);
    sleep(5 * PAUSE);
    terminate(process);
    ended(process, start)
}

#[test]
fn a_cache_index_that_cannot_be_read_does_not_prevent_the_end() {
    let mut eos = start("cache", [1, 60], Stdio::null(), |root| {
        let index = root.join("cache/cachefilestore.json");
        let made = Command::new("mkfifo").arg(&index).status().unwrap();
        assert!(made.success());
    });
    let (code, time) = stop(&mut eos);
    assert_eq!(code, Some(124));
    assert!(time >= Duration::from_secs(1));
}

/// Fills the pipe and stays blocked until the reader is closed.
fn fill(mut pipe: PipeWriter) -> JoinHandle<()> {
    let fill = std::thread::spawn(move || while pipe.write_all(&[b' '; 4096]).is_ok() {});
    sleep(5 * PAUSE);
    fill
}

#[test]
fn a_log_that_nobody_reads_does_not_prevent_the_end() {
    let (reader, writer) = std::io::pipe().unwrap();
    let stderr = Stdio::from(writer.try_clone().unwrap());
    let fill = fill(writer);
    let mut eos = start("log", [1, 60], stderr, |_| {});
    let (code, _) = stop(&mut eos);
    assert_eq!(code, Some(124));
    drop((eos, reader));
    fill.join().unwrap();
}

#[test]
fn a_log_that_nobody_reads_does_not_prevent_the_end_of_a_restart() {
    for (seconds, stops) in [([60, 1], false), ([1, 60], true)] {
        let (reader, writer) = std::io::pipe().unwrap();
        let stderr = Stdio::from(writer.try_clone().unwrap());
        let name = format!("restart-{stops}");
        let mut eos = start(&name, seconds, stderr, |_| {});
        let mut client = wait_for("no connection", || {
            TcpStream::connect(("127.0.0.1", eos.port)).ok()
        });
        let fill = fill(writer);
        let requested = Instant::now();
        let restart = "POST /v1/admin/server/restart HTTP/1.1\r\nhost: eos\r\n\
                       content-length: 0\r\n\r\n";
        client.write_all(restart.as_bytes()).unwrap();
        if stops {
            // The accepted restart blocks the server, the stop has its own time.
            sleep(20 * PAUSE);
            terminate(&eos);
        }
        let (code, time) = ended(&mut eos, requested);
        assert_eq!(code, Some(124), "{stops}");
        assert!(time >= Duration::from_secs(1));
        // It was accepted, but never answered.
        assert_eq!(client.read(&mut [0; 16]).unwrap_or_default(), 0);
        drop((eos, reader));
        fill.join().unwrap();
    }
}

#[test]
fn a_stop_in_time_is_not_cut_off() {
    let mut eos = start("in-time", [LONG.as_secs(); 2], Stdio::null(), |_| {});
    assert_eq!(stop(&mut eos).0, Some(0));
}
