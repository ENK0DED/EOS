//! The model helpers of `akkudoktoreos/core/pydantic.py` and four small modules next to
//! it, ported by hand on `eos-pydantic`.
//!
//! Reference: Akkudoktor-EOS on Python 3.13.13 with pydantic 2.14.4. Every function names
//! the Python function it reproduces; `rust/PORTING.md` (section `eos-coremodel`) lists the
//! rules, the golden case that proves each and what is left out.
//!
//! - [`pydantic`][]: `deep_merge`, `merge_models`, `PydanticModelNestedValueMixin`,
//!   `PydanticBaseModel` and `set_private_attr` / `get_private_attr` / `del_private_attr`.
//! - [`hint`][]: the type hints the mixin walks, as Python holds them.
//! - [`pyjson`][]: Python's `json.dumps` and `json.loads`, which the base model's JSON uses.
//! - [`pyhash`][]: Python's `hash(tuple)` over item hashes, for tuples holding a model.
//! - [`pysort`][]: Python's `list.sort`, with which `json.dumps(sort_keys=True)` orders keys.
//! - [`owned`][]: the values the crate owns, taken apart without recursion.
//! - [`types`][]: `core/types.py`.
//! - [`decorators`][]: `core/decorators.py`.
//! - [`stringutil`][]: `utils/stringutil.py`.
//! - [`utils`][]: `utils/utils.py` (`NumpyEncoder`).
//! - [`error`][]: the exceptions of the reference.

pub mod decorators;
pub mod error;
pub mod hint;
pub mod owned;
pub mod pydantic;
pub mod pyhash;
pub mod pyjson;
pub mod pysort;
pub mod stringutil;
pub mod types;
pub mod utils;

pub mod persistence;
