//! The locks of the stores and the registry against `src/akkudoktoreos/core/cache.py` and
//! `core/coreabc.py`: what may come back into a store while it holds its lock, and which
//! reads of the clock happen before or under a lock.
//!
//! The threads are coordinated by the clock: the clock of every thread of one process
//! counts its reads (`eos_time::context::Context::clock_reads`), so a thread can wait for
//! another one's read. A wait has a deadline only to fail instead of hanging.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use eos_cache::coreabc::{ConfigInit, Handle, Registry, Singleton};
use eos_cache::filestore::{
    CacheFileStore, CreateOptions, Validity, register_cache_path, set_tempdir,
};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetimeutil::Input;
use eos_time::tzdb::TzSource;

/// 2024-06-15T12:00:00Z.
const NOON: i64 = 1_718_452_800_000_000;
/// One hour in microseconds.
const HOUR: i64 = 3_600_000_000;

struct StandInConfig;

impl Singleton for StandInConfig {
    fn class_name() -> &'static str {
        "ConfigEOS"
    }
    fn blank() -> Self {
        Self
    }
}

/// A folder of its own, removed at the end.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let path =
            std::env::temp_dir().join(format!("eos-cache-locking-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("tmp")).expect("temporary folder");
        Self(path)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

type Hook = Arc<dyn Fn(&Registry) + Send + Sync>;

/// A process with a configuration whose `cache.path()` runs `hook` first.
fn process(folder: &Folder, hook: Hook) -> Arc<Registry> {
    let registry = Arc::new(Registry::new());
    registry.register_config::<StandInConfig>(Arc::new(|_| Ok(Arc::new(()) as Handle)));
    registry
        .get_config(&ConfigInit::Bool(true))
        .expect("configuration");
    let weak: Weak<Registry> = Arc::downgrade(&registry);
    let cache = folder.0.join("cache");
    register_cache_path(
        &registry,
        Arc::new(move |_| {
            if let Some(registry) = weak.upgrade() {
                hook(&registry);
            }
            Ok(Some(cache.clone()))
        }),
    );
    set_tempdir(&registry, Some(folder.0.join("tmp")));
    registry
}

fn frozen(at: i64) -> Context {
    Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(at))
}

fn until(text: &str) -> CreateOptions {
    CreateOptions {
        validity: Validity {
            until_datetime: Input::Str(text.to_owned()),
            ..Validity::default()
        },
        ..CreateOptions::default()
    }
}

/// Waits until the clock of `base`'s process was read more than `reads` times.
fn wait_for_read(base: &Context, reads: i64) -> bool {
    let deadline = Instant::now() + Duration::from_secs(20);
    while base.clock_reads() <= reads {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::yield_now();
    }
    true
}

/// `cache.py:614`: `_store_lock` is an `RLock`. A path hook that reads `current_store()`
/// while `create` makes a new file gets the store without the new record (Python: `{}`),
/// and `create` goes on.
#[test]
fn a_path_hook_can_read_the_store_while_create_runs() {
    let folder = Folder::new("reenter");
    let seen: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let shared = seen.clone();
    let registry = process(
        &folder,
        Arc::new(move |registry| {
            let store = CacheFileStore::new(registry).expect("store");
            let current = store.current_store().expect("current_store");
            shared.lock().expect("seen").push(current.repr());
        }),
    );
    let (done, finished) = mpsc::channel();
    let worker = registry.clone();
    std::thread::spawn(move || {
        let outcome = with_context(frozen(NOON), || {
            let store = CacheFileStore::new(&worker)?;
            store.create(&worker, "k", &until("2024-06-16T12:00:00+00:00"))?;
            store.current_store()
        });
        let _ = done.send(outcome.map(|v| v.repr()));
    });
    let outcome = finished
        .recv_timeout(Duration::from_secs(20))
        .expect("create returns (a non-reentrant store lock deadlocks here)")
        .expect("create");
    assert_eq!(*seen.lock().expect("seen"), vec!["{}".to_owned()]);
    assert!(outcome.contains("'cache_file'"), "{outcome}");
}

/// `cache.py:771–781`: `delete` computes its cutoff (tomorrow's start) before it waits
/// for `_store_lock`. Thread A holds the lock inside a path hook until thread B read the
/// clock; then A reads it twice more (two hours of B's clock) and lets B in. B read the
/// clock at 23:00, so its cutoff is the next midnight and the record valid until
/// tomorrow noon stays. A cutoff computed under the lock would be read at 01:00 of the
/// next day and delete it.
#[test]
fn delete_takes_its_cutoff_before_the_lock() {
    let folder = Folder::new("cutoff");
    let base = frozen(NOON);
    let block = Arc::new(AtomicBool::new(false));
    let (in_hook, entered) = mpsc::channel::<i64>();
    let in_hook = Arc::new(Mutex::new(in_hook));
    let (hook_base, hook_block) = (base.clone(), block.clone());
    let registry = process(
        &folder,
        Arc::new(move |_| {
            if !hook_block.swap(false, Ordering::SeqCst) {
                return;
            }
            let reads = hook_base.clock_reads();
            let _ = in_hook.lock().expect("channel").send(reads);
            wait_for_read(&hook_base, reads);
            with_context(hook_base.clone(), || {
                eos_time::context::now_us();
                eos_time::context::now_us();
            });
        }),
    );
    with_context(base.clone(), || {
        let store = CacheFileStore::new(&registry)?;
        store.create(&registry, "kept", &until("2024-06-16T12:00:00+00:00"))?;
        Ok::<_, eos_coremodel::error::PyError>(())
    })
    .expect("record");
    block.store(true, Ordering::SeqCst);
    let (a_registry, a_base) = (registry.clone(), base.clone());
    let a = std::thread::spawn(move || {
        with_context(a_base, || {
            let store = CacheFileStore::new(&a_registry)?;
            store.create(&a_registry, "other", &until("2024-06-17T12:00:00+00:00"))?;
            Ok::<_, eos_coremodel::error::PyError>(())
        })
    });
    let reads = entered
        .recv_timeout(Duration::from_secs(20))
        .expect("A in the hook");
    let b_clock = Context::new(
        TzSource::Bundled,
        Environ::tz("UTC"),
        Clock::Advancing {
            start: NOON + 11 * HOUR - reads * HOUR,
            step: HOUR,
        },
    )
    .same_process(&base);
    let b_registry = registry.clone();
    let b = std::thread::spawn(move || {
        with_context(b_clock, || {
            let store = CacheFileStore::new(&b_registry)?;
            store.delete(
                &b_registry,
                "kept",
                &Input::None,
                &Input::None,
                &Input::None,
            )
        })
    });
    a.join().expect("A").expect("create");
    b.join().expect("B").expect("delete");
    let store = with_context(base, || CacheFileStore::new(&registry)).expect("store");
    assert_eq!(
        store.keys().len(),
        2,
        "the record valid until tomorrow noon stays"
    );
}

/// `coreabc.py:217–219`: `_config_eos = ConfigEOS()` before `finally:
/// _config_eos_setup_running = False`. A reader's two checks (`_config_eos is None`, then
/// the flag) can straddle the end of the setup in both orders, so a reader may still see
/// "Config access before init."; with the reference's order the configuration is
/// published by then, as the flag was cleared after it.
///
/// The opposite order leaves a gap of two statements, which a run finds only by chance;
/// the test repeats the race.
#[test]
fn the_configuration_is_published_before_its_setup_ends() {
    for _ in 0..3000 {
        let registry = Arc::new(Registry::new());
        let (seen_setup, setup_seen) = mpsc::channel::<()>();
        let setup_seen = Arc::new(Mutex::new(setup_seen));
        registry.register_config::<StandInConfig>(Arc::new(move |_| {
            let _ = setup_seen
                .lock()
                .expect("channel")
                .recv_timeout(Duration::from_secs(20));
            Ok(Arc::new(()) as Handle)
        }));
        let reader = registry.clone();
        let b = std::thread::spawn(move || {
            let mut setup = false;
            loop {
                match reader.get_config(&ConfigInit::Bool(false)) {
                    Ok(_) => return Ok(setup),
                    Err(e) if e.message == "Config access before its settings are loaded." => {
                        if !setup {
                            setup = true;
                            let _ = seen_setup.send(());
                        }
                    }
                    Err(e) if e.message == "Config access before init." => {
                        if setup && !reader.config_initialized() {
                            return Err("the setup ended before the configuration was published");
                        }
                    }
                    Err(_) => return Err("another error"),
                }
            }
        });
        registry
            .get_config(&ConfigInit::Bool(true))
            .expect("configuration");
        let outcome = b.join().expect("reader");
        assert_eq!(outcome, Ok(true));
    }
}

/// The registry of [`a_losing_class_variable_drops_after_the_lock`].
static RACE_REGISTRY: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();
/// Both first calls of `class_vars::<Raced>()` build their value before either stores it.
static RACE_START: std::sync::OnceLock<std::sync::Barrier> = std::sync::OnceLock::new();

/// Class variables whose `Drop` asks the registry for other class variables.
struct Raced;

impl Default for Raced {
    fn default() -> Self {
        if let Some(barrier) = RACE_START.get() {
            barrier.wait();
        }
        Self
    }
}

impl Drop for Raced {
    fn drop(&mut self) {
        if let Some(registry) = RACE_REGISTRY.get() {
            registry.class_vars::<u64>();
        }
    }
}

/// Two threads make the first call of `class_vars::<Raced>()` at once (a barrier in
/// `Default`): one value is kept, the other drops, and its `Drop` uses the registry. It
/// drops after the registry's lock is released; dropped under it, the thread hung.
#[test]
fn a_losing_class_variable_drops_after_the_lock() {
    RACE_REGISTRY.get_or_init(Registry::new);
    RACE_START.get_or_init(|| std::sync::Barrier::new(2));
    let (done, finished) = std::sync::mpsc::channel();
    for _ in 0..2 {
        let done = done.clone();
        std::thread::spawn(move || {
            if let Some(registry) = RACE_REGISTRY.get() {
                registry.class_vars::<Raced>();
            }
            let _ = done.send(());
        });
    }
    for _ in 0..2 {
        assert!(
            finished
                .recv_timeout(std::time::Duration::from_secs(20))
                .is_ok(),
            "a first call of class_vars hung"
        );
    }
}
