//! Small core modules of Akkudoktor-EOS, ported from `src/akkudoktoreos`:
//!
//! - [`version`]: `core/version.py`, the hash of the package files, the version date and
//!   the version string, with the file tree, the environment, the package metadata and
//!   `git` as inputs.
//! - [`fnmatch`], [`pathlib`], [`pytext`]: the parts of Python's `fnmatch`, `pathlib`,
//!   `posixpath.realpath` and `os.fsdecode` that `version.py` relies on.
//!
//! Errors are [`eos_time::error::PyError`]: the class and the text of the exception of
//! the reference. Golden cases: `parity/golden/core`, recorded by `parity/targets/core*.py`.
//! `rust/PORTING.md` (section `eos-core`) has the rules.

pub mod fnmatch;
pub mod gridinterpolator;
pub mod logging;
pub mod logread;
pub mod loguru;
pub mod pathlib;
pub mod pytext;
pub mod version;
