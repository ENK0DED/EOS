//! Simultaneous first lookups of one zone get one instance: the zone cache keeps the
//! entry that was stored first and returns it to every caller, as `ZoneInfo(key)` of
//! Python returns one object per key.

use std::sync::{Arc, Barrier};

use eos_time::tzdb::{TzSource, lookup};

/// Keys this test binary looks up nowhere else, so each first lookup is cold.
const KEYS: [&str; 8] = [
    "UTC",
    "Europe/Berlin",
    "Europe/London",
    "America/New_York",
    "Asia/Tokyo",
    "Australia/Sydney",
    "America/Sao_Paulo",
    "Africa/Cairo",
];

#[test]
fn concurrent_first_lookups_return_one_instance() {
    const THREADS: usize = 4;
    for key in KEYS {
        let start = Arc::new(Barrier::new(THREADS));
        let threads: Vec<_> = (0..THREADS)
            .map(|_| {
                let start = Arc::clone(&start);
                std::thread::spawn(move || {
                    start.wait();
                    lookup(&TzSource::Bundled, key).expect("a bundled zone")
                })
            })
            .collect();
        let found: Vec<_> = threads
            .into_iter()
            .map(|thread| thread.join().expect("the thread ends"))
            .collect();
        let cached = lookup(&TzSource::Bundled, key).expect("a bundled zone");
        for data in &found {
            assert!(Arc::ptr_eq(data, &cached), "{key}: a second instance");
        }
    }
}
