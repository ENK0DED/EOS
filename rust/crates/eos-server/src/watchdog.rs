//! The longest time of a stop.
//!
//! Every step of a stop has a limit (see [`crate::lifecycle`]), but a limit only helps while
//! the event loop runs: a full pipe of the log or a disk that does not answer blocks it, also
//! during the start. A thread with an event loop of its own waits for the signals and ends the
//! process when its time is over.
use crate::lifecycle::Exit;
use std::{io, sync::mpsc, thread, time::Duration};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::watch,
};

/// The longest times until the process ends.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    /// After the first request of a stop.
    pub(crate) stop: Duration,
    /// After a restart was accepted.
    pub(crate) restart: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            // Below the 60 s that the container settings grant, above the limits of the steps.
            stop: Duration::from_secs(57),
            // In addition the save before the answer (15 s) and the pause after it (5 s), see
            // [`crate::lifecycle::Limits`].
            restart: Duration::from_secs(77),
        }
    }
}

/// The exit code of a stop that took too long, the one of `timeout`.
pub(crate) const EXIT_CODE: i32 = 124;

/// uvicorn's `handle_exit` for the whole life of the process: SIGTERM and SIGINT stop the
/// server, also instead of a requested restart (`cancel_restart_on_stop`). SIGINT while it
/// stops ends it without waiting: the result becomes `true`. As the first process of a
/// container (PID 1) Linux would ignore a signal without a handler, also during the start.
///
/// An accepted restart and the first request of a stop, also during a restart, each start their
/// time of `limits`. When the first one is over, the process ends as after a kill: without a
/// message, which could block, and without a save. SQLite and the files that are replaced as a
/// whole stay valid.
///
/// # Errors
///
/// The thread or the handlers cannot be installed.
pub(crate) fn start(
    stop: watch::Sender<Option<Exit>>,
    ending: watch::Sender<bool>,
    limits: Limits,
) -> io::Result<watch::Receiver<bool>> {
    let (force, forced) = watch::channel(false);
    let (ready, started) = mpsc::channel();
    let watch = async move {
        let handlers = (
            signal(SignalKind::terminate()),
            signal(SignalKind::interrupt()),
        );
        let (mut terminate, mut interrupt) = match handlers {
            (Ok(terminate), Ok(interrupt)) => (terminate, interrupt),
            (Err(error), _) | (_, Err(error)) => {
                let _ = ready.send(Err(error));
                return;
            }
        };
        let _ = ready.send(Ok(()));
        let signals = async {
            loop {
                let interrupted = tokio::select! {
                    _ = terminate.recv() => false,
                    _ = interrupt.recv() => true,
                };
                if interrupted && (*ending.borrow() || *stop.borrow() == Some(Exit::Stop)) {
                    force.send_replace(true);
                }
                stop.send_replace(Some(Exit::Stop));
            }
        };
        let after = async |limit, requested: fn(&Exit) -> bool| {
            // The sender lives as long as this thread.
            let mut exit = stop.subscribe();
            let _ = exit
                .wait_for(|exit| exit.as_ref().is_some_and(requested))
                .await;
            tokio::time::sleep(limit).await;
        };
        let end = async {
            tokio::select! {
                () = after(limits.stop, |exit| *exit == Exit::Stop) => {}
                () = after(limits.restart, |exit| *exit != Exit::Stop) => {}
            }
            std::process::exit(EXIT_CODE);
        };
        tokio::join!(signals, end);
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    thread::Builder::new()
        .name("eos-stop".into())
        .spawn(move || runtime.block_on(watch))?;
    started
        .recv()
        .map_err(|_| io::Error::other("Cannot wait for signals"))??;
    Ok(forced)
}

/// Runs the writes in a child process, which this function also is.
#[test]
fn the_end_leaves_a_valid_database_and_a_complete_file() {
    use eos_database::sqlite3::{Connection, Param, SqlValue};
    use std::{os::unix::ffi::OsStrExt, path::Path, process::Command};
    const FOLDER: &str = "EOS_TEST_WATCHDOG_FOLDER";
    let open = |folder: &Path| {
        let path = folder.join("data.db");
        Connection::connect(path.as_os_str().as_bytes()).unwrap()
    };
    if let Some(folder) = std::env::var_os(FOLDER) {
        let folder = Path::new(&folder);
        let stop = watch::Sender::new(None);
        let limits = Limits {
            stop: Duration::from_millis(400),
            ..Limits::default()
        };
        let _forced = start(stop.clone(), watch::Sender::new(false), limits).unwrap();
        let file = folder.join("state.json");
        let (written, first) = mpsc::channel();
        thread::spawn(move || {
            for n in 0..=i32::MAX {
                let state = serde_json::json!({"n": n, "values": vec![n; 20_000]});
                eos_coremodel::persistence::replace(&file, state.to_string().as_bytes()).unwrap();
                if n == 0 {
                    written.send(()).unwrap();
                }
            }
        });
        let mut db = open(folder);
        db.enable_local_wal().unwrap();
        db.execute("CREATE TABLE pairs (n TEXT, half TEXT, fill BLOB)", &[])
            .unwrap();
        db.commit().unwrap();
        for n in 0..=i32::MAX {
            let number = i32::to_string(&n);
            db.transaction(|db| {
                db.execute("BEGIN IMMEDIATE", &[])?;
                for half in ["0", "1"] {
                    let row = [
                        Param::Text(&number),
                        Param::Text(half),
                        Param::Blob(&[7; 5000]),
                    ];
                    db.execute("INSERT INTO pairs VALUES (?, ?, ?)", &row)?;
                }
                Ok(())
            })
            .unwrap();
            if n == 0 {
                // The time begins when both have written once.
                first.recv().unwrap();
                stop.send_replace(Some(Exit::Stop));
            }
        }
    }
    for round in 0..5 {
        let folder = format!("wattwerk-watchdog-{}-{round}", std::process::id());
        let folder = std::env::temp_dir().join(folder);
        std::fs::create_dir_all(&folder).unwrap();
        let test = "watchdog::the_end_leaves_a_valid_database_and_a_complete_file";
        let child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test])
            .env(FOLDER, &folder)
            .output()
            .unwrap();
        assert_eq!(child.status.code(), Some(EXIT_CODE));
        let mut db = open(&folder);
        let check = db.execute("PRAGMA integrity_check", &[]).unwrap();
        assert_eq!(check, [vec![SqlValue::Text("ok".into())]]);
        let count = |db: &mut Connection, sql: &str| match db.execute(sql, &[]).unwrap()[0][0] {
            SqlValue::Int(count) => count,
            _ => panic!("{sql}"),
        };
        let rows = count(&mut db, "SELECT count(*) FROM pairs");
        let pairs = count(&mut db, "SELECT count(DISTINCT n) FROM pairs");
        assert!(pairs > 0 && rows == 2 * pairs, "{rows} rows, {pairs} pairs");
        let state = std::fs::read(folder.join("state.json")).unwrap();
        let state: serde_json::Value = serde_json::from_slice(&state).unwrap();
        assert_eq!(state["values"].as_array().unwrap().len(), 20_000);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
