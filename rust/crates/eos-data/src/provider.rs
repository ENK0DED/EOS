//! `DataProvider` of `core/dataabc.py` (lines 1785–1862) and `DataImportProvider` (line
//! 2374).
//!
//! A provider is a sequence of records with an id, an `enabled()` that reads the
//! configuration and an `_update_data(force_update)` that fills the records. Python reads
//! the configuration, the energy management and the network through singletons; here they
//! are the `inputs` of type `C` the caller passes to every call, and the provider owns its
//! records ([`ProviderBase`]). `update_data` needs no locks: it takes the provider as
//! `&mut`.
//!
//! [`DataProvider`] is the trait a container holds; [`Provider`] implements it with two
//! functions, which is all most providers need:
//!
//! ```no_run
//! use eos_data::import::ImportOptions;
//! use eos_data::provider::{DataProvider, Provider};
//! use eos_data::record::RecordClass;
//! use eos_time::datetime::DateTime;
//!
//! /// What the provider reads: its settings and the start of the energy management.
//! struct Inputs { import_json: Option<String>, ems_start: Option<DateTime> }
//!
//! let class = RecordClass::new("ElecPriceDataRecord", None, &[], |builder| builder);
//! let mut provider = Provider::new(
//!     "ElecPriceImport",
//!     class,
//!     |inputs: &Inputs| inputs.import_json.is_some(),
//!     |base, inputs: &mut Inputs, _force_update| {
//!         if let Some(text) = &inputs.import_json {
//!             let options = ImportOptions {
//!                 key_prefix: "elecprice".into(),
//!                 ems_start: inputs.ems_start.clone(),
//!                 ..ImportOptions::default()
//!             };
//!             base.sequence.import_from_json(text, &options)?;
//!         }
//!         Ok(())
//!     },
//! );
//! let mut inputs = Inputs { import_json: Some("{}".into()), ems_start: None };
//! provider.update_data(&mut inputs, false, false)?;
//! assert_eq!(provider.provider_id(), "ElecPriceImport");
//! # Ok::<(), eos_data::DataError>(())
//! ```

use eos_time::datetime::DateTime;

use crate::error::Result;
use crate::record::RecordClass;
use crate::sequence::DataSequence;

/// The state of every `DataProvider`: its records (a `DataSequence` in the database
/// namespace of the provider id, `db_namespace()`) and the field `update_datetime`.
#[derive(Debug)]
pub struct ProviderBase {
    /// The records.
    pub sequence: DataSequence,
    /// `update_datetime`: when the provider last updated its data (set by the provider or
    /// by the REST import, `None` before).
    pub update_datetime: Option<DateTime>,
}

impl ProviderBase {
    /// The state of a provider with this id and record class, without records.
    #[must_use]
    pub fn new(provider_id: &str, class: RecordClass) -> Self {
        Self {
            sequence: DataSequence::new(class, provider_id),
            update_datetime: None,
        }
    }
}

/// `DataProvider`: a provider of records. `C` is what the provider reads besides its
/// records (configuration, start of the energy management, network): the caller passes it
/// to every call.
pub trait DataProvider<C: ?Sized> {
    /// `provider_id()`.
    fn provider_id(&self) -> &str;

    /// `enabled()`.
    fn enabled(&self, inputs: &C) -> bool;

    /// The records and `update_datetime`.
    fn base(&self) -> &ProviderBase;

    /// The records and `update_datetime`, to change.
    fn base_mut(&mut self) -> &mut ProviderBase;

    /// `_update_data(force_update)`: fills the records.
    ///
    /// # Errors
    ///
    /// What the provider raises.
    fn update_records(&mut self, inputs: &mut C, force_update: bool) -> Result<()>;

    /// `update_data(force_enable, force_update)`: nothing for a disabled provider unless
    /// `force_enable`, else [`DataProvider::update_records`]. (`PredictionProvider`
    /// deletes the records before `keep_datetime` first: its `update_records` can do
    /// that as its first step.)
    ///
    /// # Errors
    ///
    /// What [`DataProvider::update_records`] returns.
    fn update_data(
        &mut self,
        inputs: &mut C,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        if !force_enable && !self.enabled(inputs) {
            return Ok(());
        }
        self.update_records(inputs, force_update)
    }

    /// The records.
    fn sequence(&self) -> &DataSequence {
        &self.base().sequence
    }

    /// The records, to change.
    fn sequence_mut(&mut self) -> &mut DataSequence {
        &mut self.base_mut().sequence
    }

    /// `db_namespace()`: the provider id.
    fn db_namespace(&self) -> &str {
        self.provider_id()
    }
}

/// The `enabled()` of a [`Provider`].
pub type EnabledFn<C> = Box<dyn Fn(&C) -> bool + Send + Sync>;

/// The `_update_data(force_update)` of a [`Provider`].
pub type UpdateFn<C> = Box<dyn FnMut(&mut ProviderBase, &mut C, bool) -> Result<()> + Send>;

/// A [`DataProvider`] made of an id, a record class and two functions: `enabled` and
/// `update` (`_update_data`).
pub struct Provider<C: ?Sized> {
    id: String,
    base: ProviderBase,
    enabled: EnabledFn<C>,
    update: UpdateFn<C>,
}

impl<C: ?Sized> std::fmt::Debug for Provider<C> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Provider({})", self.id)
    }
}

impl<C: ?Sized> Provider<C> {
    /// A provider without records.
    #[must_use]
    pub fn new(
        provider_id: &str,
        class: RecordClass,
        enabled: impl Fn(&C) -> bool + Send + Sync + 'static,
        update: impl FnMut(&mut ProviderBase, &mut C, bool) -> Result<()> + Send + 'static,
    ) -> Self {
        Self {
            id: provider_id.to_owned(),
            base: ProviderBase::new(provider_id, class),
            enabled: Box::new(enabled),
            update: Box::new(update),
        }
    }

    /// The provider with these records (a sequence with a store, loaded records).
    #[must_use]
    pub fn with_sequence(mut self, sequence: DataSequence) -> Self {
        self.base.sequence = sequence;
        self
    }
}

impl<C: ?Sized> DataProvider<C> for Provider<C> {
    fn provider_id(&self) -> &str {
        &self.id
    }

    fn enabled(&self, inputs: &C) -> bool {
        (self.enabled)(inputs)
    }

    fn base(&self) -> &ProviderBase {
        &self.base
    }

    fn base_mut(&mut self) -> &mut ProviderBase {
        &mut self.base
    }

    fn update_records(&mut self, inputs: &mut C, force_update: bool) -> Result<()> {
        (self.update)(&mut self.base, inputs, force_update)
    }
}
