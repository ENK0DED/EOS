//! Saves that do not wait for a long operation of the owner.
//!
//! The owner of the state can wait minutes for a provider or plan that long. Before such an
//! operation it saves the measurements and offers the rest: the configuration, and what the
//! operation itself reads. Until the operation ends, a job can write the offer from another
//! thread. The offer holds the data, not the result of an attempt, so every save can try
//! again. The owner takes it back before it touches a file again, and waits for a write in
//! progress, so an older state never replaces a newer one.
//!
//! The configuration and the measurements are saved independently and can be of different
//! moments.
//!
//! The lock of the offer is held while a part is built or written. The one of
//! [`StoredSettings`] can be taken while another one is held, and takes none itself.
use eos_config::config::{Autosaved, ConfigEos, PendingSave};
use eos_core::pathlib::{Fs, PyPath};
use eos_data::measurement::{Measurement, Unsaved};
use std::{
    io,
    panic::{AssertUnwindSafe, catch_unwind},
    sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, mpsc},
    thread,
};
use tokio::sync::{oneshot, watch};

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
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Saved {
    /// The file holds the offered state, or there was nothing to save.
    Done,
    /// The file was edited and is kept.
    Edited,
    /// Why the file does not hold it.
    Failed(String),
}

#[derive(Default)]
enum Offered<T> {
    /// Only the owner can save it.
    #[default]
    Not,
    /// Everything is saved.
    Nothing,
    /// To save. It stays until a write has succeeded.
    Unsaved(T),
}

impl<T> Offered<T> {
    /// Takes what was just written.
    fn written(&mut self) -> Option<T> {
        match std::mem::replace(self, Self::Nothing) {
            Self::Unsaved(save) => Some(save),
            _ => None,
        }
    }
}

/// Without a text for the file only the owner can tell the error.
impl<T, E> From<Result<Option<T>, E>> for Offered<T> {
    fn from(unsaved: Result<Option<T>, E>) -> Self {
        match unsaved {
            Ok(Some(save)) => Self::Unsaved(save),
            Ok(None) => Self::Nothing,
            Err(_) => Self::Not,
        }
    }
}

#[derive(Default)]
struct Offer {
    scope: Option<Scope>,
    configuration: Offered<PendingSave>,
    measurements: Offered<Unsaved>,
    /// The former offer, so that many reads do not build the same one again.
    former: Option<Unsaved>,
    /// What the owner still has to note, see [`Checkpoint::note`]. A configuration file that
    /// it does not know counts as an edit of the user.
    written: Option<PendingSave>,
    stored: Option<Unsaved>,
}

/// The parts that are offered now.
#[derive(Clone, Copy, Default)]
struct Available {
    configuration: bool,
    measurements: bool,
}

type Job = Box<dyn FnOnce() + Send>;

/// A thread for the saves alone. Work that waits for the network can not keep it busy.
struct Writer(mpsc::Sender<Job>);

impl Writer {
    fn start(name: &str) -> io::Result<Self> {
        let (jobs, queue) = mpsc::channel::<Job>();
        thread::Builder::new().name(name.into()).spawn(move || {
            for job in queue {
                let _ = catch_unwind(AssertUnwindSafe(job));
            }
        })?;
        Ok(Self(jobs))
    }

    /// `None` after a panic. The work is left out if nobody waits for it any more.
    async fn run<R: Send + 'static>(&self, work: impl FnOnce() -> R + Send + 'static) -> Option<R> {
        let (answer, result) = oneshot::channel();
        let job = Box::new(move || {
            if !answer.is_closed() {
                let _ = answer.send(work());
            }
        });
        self.0.send(job).ok()?;
        result.await.ok()
    }
}

type SaveCache = Box<dyn Fn() -> bool + Send + Sync>;

/// What the saves need besides the offer. It stays the same until a restart.
struct Installed {
    /// The folder of the measurement file.
    fs: Fs,
    folder: PyPath,
    /// The cache has its own lock and never needs the owner.
    cache: SaveCache,
    state: Writer,
    /// A thread of its own: a cache that hangs does not keep the state from being saved.
    index: Writer,
}

/// Whether the configuration file holds the settings that `GET /v1/config` shows: those in
/// effect (`ConfigEos::in_effect`) and those that a load of the file gives
/// (`ConfigEos::stored`), compared when one of them changes.
#[derive(Default)]
struct StoredSettings {
    shown: Option<Arc<str>>,
    stored: Option<Arc<str>>,
    equal: bool,
    autosaves: bool,
}

impl StoredSettings {
    fn compare(&mut self) {
        self.equal = self.shown.is_some() && self.shown == self.stored;
    }
}

#[derive(Default)]
struct Shared {
    settings: Mutex<StoredSettings>,
    offer: Mutex<Offer>,
    available: watch::Sender<Available>,
    installed: OnceLock<Installed>,
    #[cfg(test)]
    during_write: Mutex<Option<Job>>,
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
        offer.scope = None;
        offer.configuration = Offered::Not;
        if let Offered::Unsaved(save) = std::mem::take(&mut offer.measurements) {
            offer.former = Some(save);
        }
        self.0.0.available.send_replace(Available::default());
    }
}

impl Checkpoint {
    pub(crate) fn install(&self, fs: Fs, folder: PyPath, cache: SaveCache) -> io::Result<()> {
        let _ = self.0.installed.set(Installed {
            fs,
            folder,
            cache,
            state: Writer::start("eos-save")?,
            index: Writer::start("eos-save-cache")?,
        });
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn during_next_write(&self, work: impl FnOnce() + Send + 'static) {
        *self.0.during_write.lock().unwrap() = Some(Box::new(work));
    }

    fn lock(&self) -> MutexGuard<'_, Offer> {
        self.0.offer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn settings(&self) -> MutexGuard<'_, StoredSettings> {
        let settings = &self.0.settings;
        settings.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the configuration file holds the published settings, as this process last
    /// loaded or wrote it.
    pub(crate) fn settings_saved(&self) -> bool {
        self.settings().equal
    }

    /// Whether an automatic save puts the published settings into the file.
    pub(crate) fn settings_autosave(&self) -> bool {
        self.settings().autosaves
    }

    /// The settings that a load of the configuration file gives, `None` if that is not known.
    pub(crate) fn settings_stored(&self, stored: Option<Arc<str>>) {
        let mut settings = self.settings();
        settings.stored = stored;
        settings.compare();
    }

    /// The settings that are published now.
    pub(crate) fn settings_shown(&self, shown: Option<Arc<str>>, autosaves: bool) {
        let mut settings = self.settings();
        settings.shown = shown;
        settings.autosaves = autosaves;
        settings.compare();
    }

    /// Offers what is unsaved until the result is dropped. The measurements are saved before
    /// if the operation changes something (`changes`). In a database only their changes are
    /// written, so other operations save them, too. The file is written as a whole.
    pub(crate) fn open(
        &self,
        scope: Scope,
        changes: bool,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
    ) -> Open {
        self.note(config, measurement);
        if scope != Scope::Nothing
            && (changes || measurement.sequence.db_enabled())
            && !measurement.is_saved()
            && let Some(installed) = self.0.installed.get()
        {
            // Then only the changes of the operation are left to offer. A failure offers all.
            let _ = measurement.save(&installed.fs, Some(&installed.folder));
        }
        self.lock().scope = Some(scope);
        self.refresh(config, measurement);
        Open(self.clone())
    }

    /// Replaces the offer of a running operation by the state of this moment. Does nothing
    /// outside of one.
    pub(crate) fn refresh(&self, config: &mut ConfigEos, measurement: &mut Measurement) {
        let mut offer = self.lock();
        offer.note(config, measurement);
        let Some(scope) = offer.scope.filter(|scope| *scope != Scope::Nothing) else {
            return;
        };
        let former = offer.former.take();
        offer.measurements = match self.0.installed.get() {
            Some(installed) => measurement
                .unsaved(&installed.fs, Some(&installed.folder), former)
                .into(),
            None => Offered::Not,
        };
        offer.configuration = if scope == Scope::Everything {
            config.pending_autosave().into()
        } else {
            Offered::Not
        };
        self.0.available.send_replace(Available {
            configuration: !matches!(offer.configuration, Offered::Not),
            measurements: !matches!(offer.measurements, Offered::Not),
        });
    }

    /// Tells the owner what was written from its offer.
    pub(crate) fn note(&self, config: &mut ConfigEos, measurement: &mut Measurement) {
        self.lock().note(config, measurement);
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
            let stopped = || Saved::Failed("The service is not running".into());
            let Some(installed) = self.0.installed.get() else {
                return stopped();
            };
            let checkpoint = self.clone();
            match installed.state.run(move || checkpoint.write(part)).await {
                Some(Some(saved)) => return saved,
                // Taken back meanwhile.
                Some(None) => {}
                None => return stopped(),
            }
        }
    }

    fn write(&self, part: Part) -> Option<Saved> {
        let mut offer = self.lock();
        let offer = &mut *offer;
        #[cfg(test)]
        let during_write = || {
            let work = self.0.during_write.lock().unwrap().take();
            if let Some(work) = work {
                work();
            }
        };
        #[cfg(not(test))]
        let during_write = || {};
        Some(match part {
            Part::Configuration => match &offer.configuration {
                Offered::Not => return None,
                Offered::Nothing => Saved::Done,
                Offered::Unsaved(save) => {
                    during_write();
                    match save.write() {
                        Ok(Autosaved::Written) => {
                            self.settings_stored(save.stored().cloned());
                            offer.written = offer.configuration.written();
                            Saved::Done
                        }
                        Ok(Autosaved::Nothing) => Saved::Done,
                        Ok(Autosaved::Edited) => Saved::Edited,
                        Err(e) => Saved::Failed(e.to_string()),
                    }
                }
            },
            Part::Measurements => match &offer.measurements {
                Offered::Not => return None,
                Offered::Nothing => Saved::Done,
                Offered::Unsaved(save) => {
                    during_write();
                    match save.write() {
                        Ok(_) => {
                            offer.stored = offer.measurements.written();
                            Saved::Done
                        }
                        Err(e) => Saved::Failed(e.to_string()),
                    }
                }
            },
        })
    }

    /// Writes the index of the cache files.
    pub(crate) async fn save_cache(&self) -> bool {
        let Some(installed) = self.0.installed.get() else {
            return true;
        };
        let shared = self.0.clone();
        let save = move || {
            let installed = shared.installed.get();
            installed.is_some_and(|installed| (installed.cache)())
        };
        installed.index.run(save).await == Some(true)
    }
}

impl Offer {
    fn note(&mut self, config: &mut ConfigEos, measurement: &mut Measurement) {
        if let Some(written) = self.written.take() {
            config.autosaved(written);
        }
        if let Some(stored) = self.stored.take() {
            measurement.saved(&stored);
        }
    }
}
