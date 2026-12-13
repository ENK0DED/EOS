//! Two threads that open one LMDB environment at once: LMDB forbids two opens in a
//! process, so one open succeeds and the other raises py-lmdb's "already open" error.

use std::path::Path;
use std::sync::{Arc, Barrier};

use eos_database::lmdb::Environment;

/// A small map: the test never writes.
const MAP_SIZE: usize = 1 << 20;

#[test]
fn two_threads_open_one_environment_once() {
    let base = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("eos-lmdb-threads-{}", std::process::id()));
    for round in 0..20 {
        let folder = base.join(format!("env-{round}"));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&base).ok();
        let path = folder.display().to_string();
        let start = Arc::new(Barrier::new(2));
        let opened = Arc::new(Barrier::new(2));
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let (path, start, opened) = (path.clone(), start.clone(), opened.clone());
                std::thread::spawn(move || {
                    start.wait();
                    let result = Environment::open(&path, MAP_SIZE, 128);
                    // Both results exist before either environment closes.
                    opened.wait();
                    result
                        .map(|_| ())
                        .map_err(|error| (error.class_name, error.message))
                })
            })
            .collect();
        let results: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().expect("the thread ends"))
            .collect();
        let successes = results.iter().filter(|result| result.is_ok()).count();
        assert_eq!(successes, 1, "round {round}: {results:?}");
        let refused = results
            .iter()
            .find_map(|result| result.as_ref().err())
            .expect("one refusal");
        assert_eq!(refused.0, "Error");
        assert!(
            refused.1.ends_with("is already open in this process."),
            "{}",
            refused.1
        );
        // Closed again, the environment opens.
        assert!(Environment::open(&path, MAP_SIZE, 128).is_ok());
    }
    let _ = std::fs::remove_dir_all(&base);
}
