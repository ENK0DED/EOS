//! Saves that do not wait for a long operation of the owner.
//!
//! The owner of the state can wait minutes for a provider or plan that long. Before such an
//! operation it offers what is not saved: the configuration and the measurements of one
//! moment. Until the operation ends, a job can write them from another thread. The owner
//! takes the offer back before it touches a file again, and waits for a write in progress,
//! so an older state never replaces a newer one.
//!
//! The lock of the offer is held while a part is built or written, and never together with
//! another one.
use eos_config::config::{ConfigEos, Pending, PendingSave};
use eos_core::pathlib::{Fs, PyPath};
use eos_data::measurement::{Measurement, Snapshot};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use tokio::sync::watch;

/// What the owner offers to save.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Scope {
    /// The operation does not wait.
    Nothing,
    /// The operation reads or writes the configuration file.
    Measurements,
    Everything,
}

/// A part of the state with a file of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Part {
    Configuration,
    Measurements,
}

/// The result of a save.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Saved {
    /// The file holds the offered state, or there was nothing to save.
    Done,
    /// The file was edited since the offer and is kept.
    Edited,
    Failed,
}

#[derive(Default)]
enum Offered<T> {
    /// Only the owner can save it.
    #[default]
    Not,
    Unsaved(T),
    /// There is nothing to save any more, with the result to tell.
    Settled(Saved),
}

impl<T> Offered<T> {
    fn of<E>(pending: Result<Option<T>, E>) -> Self {
        match pending {
            Ok(Some(save)) => Self::Unsaved(save),
            Ok(None) => Self::Settled(Saved::Done),
            Err(_) => Self::Settled(Saved::Failed),
        }
    }
}

#[derive(Default)]
struct Offer {
    scope: Option<Scope>,
    configuration: Offered<PendingSave>,
    measurements: Offered<Snapshot>,
    /// The owner has to note this save, or it takes the file for an edit of the user. It does
    /// when it offers the next time, which every operation begins with.
    written: Option<PendingSave>,
}

/// The parts that are offered now.
#[derive(Clone, Copy, Default)]
struct Available {
    configuration: bool,
    measurements: bool,
}

type SaveCache = Box<dyn Fn() -> bool + Send + Sync>;

#[derive(Default)]
struct Shared {
    offer: Mutex<Offer>,
    available: watch::Sender<Available>,
    /// The folder of the measurement file. It stays the same until a restart.
    folder: OnceLock<(Fs, PyPath)>,
    /// The cache has its own lock and never needs the owner.
    cache: OnceLock<SaveCache>,
}

/// Shared by the owner, which offers, and the jobs, which save.
#[derive(Clone, Default)]
pub(crate) struct Checkpoint(Arc<Shared>);

/// Takes the offer back at the end of an operation, also after a panic.
#[must_use]
pub(crate) struct Open(Checkpoint);

impl Drop for Open {
    fn drop(&mut self) {
        let mut offer = self.0.lock();
        let written = offer.written.take();
        *offer = Offer {
            written,
            ..Offer::default()
        };
        self.0.0.available.send_replace(Available::default());
    }
}

impl Checkpoint {
    pub(crate) fn install(&self, fs: Fs, folder: PyPath, cache: SaveCache) {
        let _ = self.0.folder.set((fs, folder));
        let _ = self.0.cache.set(cache);
    }

    fn lock(&self) -> MutexGuard<'_, Offer> {
        self.0.offer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers the unsaved state until the result is dropped.
    pub(crate) fn open(
        &self,
        scope: Scope,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
    ) -> Open {
        self.lock().scope = Some(scope);
        self.refresh(config, measurement);
        Open(self.clone())
    }

    /// Replaces the offer of a running operation by the state of this moment. Does nothing
    /// outside of one.
    pub(crate) fn refresh(&self, config: &mut ConfigEos, measurement: &mut Measurement) {
        let mut offer = self.lock();
        note(&mut offer, config);
        let Some(scope) = offer.scope.filter(|scope| *scope != Scope::Nothing) else {
            return;
        };
        offer.measurements = if measurement.sequence.pending_writes() == 0 {
            Offered::Settled(Saved::Done)
        } else if let Some((fs, folder)) = self.0.folder.get() {
            if measurement.sequence.db_enabled() {
                // A transaction of the changed records. A copy for another connection would
                // cost as much.
                Offered::of(measurement.save(fs, Some(folder)).map(|_| None))
            } else {
                Offered::of(measurement.snapshot(fs, Some(folder)))
            }
        } else {
            Offered::Not
        };
        offer.configuration = if scope == Scope::Everything {
            match config.pending_autosave() {
                Ok(Pending::Save(save)) => Offered::Unsaved(save),
                Ok(Pending::Nothing) => Offered::Settled(Saved::Done),
                Ok(Pending::Edited) => Offered::Settled(Saved::Edited),
                Err(_) => Offered::Settled(Saved::Failed),
            }
        } else {
            Offered::Not
        };
        self.0.available.send_replace(Available {
            configuration: !matches!(offer.configuration, Offered::Not),
            measurements: !matches!(offer.measurements, Offered::Not),
        });
    }

    /// Waits until the owner offers the part, and saves it.
    pub(crate) async fn save(&self, part: Part) -> Saved {
        let mut available = self.0.available.subscribe();
        loop {
            // The sender lives as long as `self`.
            let _ = available
                .wait_for(|now| match part {
                    Part::Configuration => now.configuration,
                    Part::Measurements => now.measurements,
                })
                .await;
            let checkpoint = self.clone();
            match tokio::task::spawn_blocking(move || checkpoint.write(part)).await {
                Ok(Some(saved)) => return saved,
                // Taken back meanwhile.
                Ok(None) => {}
                Err(_) => return Saved::Failed,
            }
        }
    }

    fn write(&self, part: Part) -> Option<Saved> {
        let mut offer = self.lock();
        match part {
            Part::Configuration => match std::mem::take(&mut offer.configuration) {
                Offered::Not => None,
                Offered::Unsaved(save) => {
                    let (saved, next) = match save.write() {
                        Ok(true) => {
                            offer.written = Some(save);
                            (Saved::Done, Offered::Settled(Saved::Done))
                        }
                        Ok(false) => (Saved::Edited, Offered::Settled(Saved::Edited)),
                        Err(_) => (Saved::Failed, Offered::Unsaved(save)),
                    };
                    offer.configuration = next;
                    Some(saved)
                }
                Offered::Settled(saved) => {
                    offer.configuration = Offered::Settled(saved);
                    Some(saved)
                }
            },
            Part::Measurements => match std::mem::take(&mut offer.measurements) {
                Offered::Not => None,
                Offered::Unsaved(save) => {
                    let (saved, next) = match save.write() {
                        Ok(()) => (Saved::Done, Offered::Settled(Saved::Done)),
                        Err(_) => (Saved::Failed, Offered::Unsaved(save)),
                    };
                    offer.measurements = next;
                    Some(saved)
                }
                Offered::Settled(saved) => {
                    offer.measurements = Offered::Settled(saved);
                    Some(saved)
                }
            },
        }
    }

    /// Writes the index of the cache files.
    pub(crate) fn save_cache(&self) -> bool {
        self.0.cache.get().is_none_or(|save| save())
    }
}

fn note(offer: &mut Offer, config: &mut ConfigEos) {
    if let Some(written) = offer.written.take() {
        config.autosaved(written);
    }
}
