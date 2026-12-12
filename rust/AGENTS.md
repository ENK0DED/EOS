# Working on the Rust re-implementation

The Rust code under `rust/` re-implements the Python code under `src/akkudoktoreos`
with the same inputs, outputs and behavior. The Python code is the **reference** and is
never edited. Read these before porting anything:

- `rust/PORTING.md`: Python, numpy and numba semantics that differ from the obvious
  Rust translation, and the Rust form to use. Add a rule when you find a new one, in
  a section named after your package, with the golden case that proves it.
- `parity/README.md`: the golden case format and how to write a recording target.

## Reference

- Commit `4b3ac88911852e6dea6b5954b720609c171d1bb5`, Python 3.13 with the libraries of
  `uv.lock`.
- Platform: x86-64, glibc, AVX2 (the machine the golden cases are recorded on). Results
  on other platforms are not a goal yet.
- Parity is bit-identical. Only four parts may compare within 1e-9 relative, each
  comparison naming its tolerance: the gradient-boosting price forecast, the
  Holt-Winters fallback, the thermal model fitting and the pvlib PV model
  (`eos_parity::Exempt`; `Tolerance::approved(part)` is that bound, relative only, also
  around 0). A tolerance only compares the cases of its part: their names start with
  `gbm/`, `holtwinters/`, `thermallearning/` or `pvlib/` (`Exempt::case_prefix`), so
  the target of such a part records into that folder, and every other case is
  bit-identical. If you believe another part cannot be bit-identical, or that one of
  the four needs more than 1e-9, stop and report it with the evidence; do not add a
  part or widen a tolerance (`Tolerance::wider`) on your own.

## Commands

Python runs in an environment outside the workspace. Never use, create or delete a
`.venv` in the workspace, and never let `uv` sync (several checkouts share the
environment):

```bash
export UV_PROJECT_ENVIRONMENT="$HOME/.cache/eos-venv"
uv run --frozen --no-sync python -m parity.record --list
uv run --frozen --no-sync python -m parity.record <target>
uv run --frozen --no-sync python -m parity.record --check all
uv run --frozen --no-sync pytest parity -p no:cacheprovider
cd rust && cargo test && cargo clippy --all-targets && cargo fmt --check
```

`akkudoktoreos` is imported from the main checkout (`/srv/dev/projects/ha/EOS/src`),
which is the same reference code. The recorder verifies that on every run: the import
location must be a git checkout whose files below `src/`, `tests/` and `uv.lock` are
those of the reference commit, every library must have its locked version, and every
module a target loaded must be a file of the reference, of a locked library with the
bytes that were installed, of the standard library or of `parity/`
(`parity/README.md`). So a helper module of a target lives in `parity/`, and nothing in
the shared environment is edited. It starts itself again with a fixed environment, so
variables of your shell do not reach a recording. Third-party sources (numpy, scipy, pvlib,
scikit-learn, statsmodels, pendulum, pydantic) are in
`$HOME/.cache/eos-venv/lib/python3.13/site-packages`.

## A work package

1. Read the Python source of the package in full. Port what it does, not what it
   looks like it should do: no optimizations, no simplifications, no fixes. A bug in
   the reference is ported and noted in your report.
2. Record golden cases with a target in `parity/targets/`: labelled calls that hit
   every branch, sweeps (`Case.sweep`) over random full-mantissa inputs (hand-made
   values such as `0.95` let most porting errors through), every dataclass once with
   its defaults, and inputs where the order of the work shows. Pin seeds. Initialize
   every array you pass (`np.zeros`, never `np.empty`). Keep files small: arrays and
   `shared`, not thousands of labelled calls. A case names its function: one part of
   its name (between the `/`) is the simple name of the function without leading
   underscores, or starts with it and `_` (`models/inverter/ac_charge_factor`,
   `.../ac_charge_factor_each`, `gbm/binning/find_thresholds` for `_find_thresholds`).
3. Port into a crate `rust/crates/eos-<name>`, one Rust module per Python module, with
   doc comments that name the Python source (`path:function`).
4. Replay the golden cases in Rust tests, bit for bit. `Report::finish` fails unless
   every call of every loaded case was compared in full (result or exception, and
   every changed argument) by comparisons that passed; a sweep is replayed over
   `call.sweep_count()` elements; every case file is named by a test as a string
   literal.
5. Break your port on purpose in a few ways (swapped operands, a reversed loop, a
   dropped branch, a changed default) and check that a case fails. A change no case
   notices means a case is missing.

Done means: every public function of the Python package has golden cases, they pass,
`--check all` reports that the files match, and `cargo test`, `cargo clippy
--all-targets` and `cargo fmt --check` are clean.

## Rules

- The Rust tests trust the golden files: the loader checks their form (format, the
  reference commit, one text per value, aliases that exist in the call), not their
  content. `python -m parity.record --check all` proves the content by recording
  again. Run it before you rely on files you did not record yourself, and never edit
  a file below `parity/golden` by hand.
- Every comparison of a call counts, added to the report or not: do not try a
  comparison and fall back to another one (`if call.compare_result(..).is_err()`), a
  failed comparison fails `Report::finish`. `report.add(Ok(()))` is no comparison.
- `Call::compare_result_entry` is for a dict that your *target* assembled (one entry
  per quantity of a sweep): it sees neither the order of the keys nor a key too many.
  A dict that the function of the reference itself returns is compared whole with
  `Call::compare_result`.
- An array is compared with its memory layout and its read-only mark. If the
  reference returns or changes an array that is not a writeable C-order array (a
  transposed array, a view, `np.broadcast_to`), the Rust result states that
  (`Array::with_layout`, `Array::read_only`) or the test takes it from the record with
  `Array::as_recorded` and says why; record it in `rust/PORTING.md` for callers that
  reduce such an array.
- A call with aliases (`Call::aliases`: before and after the call, paths as lists of
  parts, overlapping arrays with their byte offsets) is replayed with the same
  structure: the same object where the reference had one object, views at the same
  offsets where it had views.
- Edit only `rust/` and `parity/`. Follow the workspace lints; `unsafe` only in a crate
  that binds a C library, with the reason in its `Cargo.toml`.
- Few dependencies. Numeric code is ported by hand, because a library computes
  different bits.
- Errors of the reference are part of its behavior: an error enum whose `Display` is the
  Python message and that implements `eos_numeric::PyException` (the class name). The
  replay compares class and message (`Call::compare_outcome`). The message of a
  `ZeroDivisionError` depends on the operation and on whether the code is compiled:
  take the error from the helper of `eos_numeric::py` or `eos_numeric::njit` that
  matches the source line (`rust/PORTING.md`).
- Commit your work on the branch of your checkout with a Conventional Commits message
  (`ai/skills/commit-messages/SKILL.md`) ending with
  `Assisted-by: <tool> (<model id>)`. Do not push, merge or switch branches.
- Large temporary files (extra cargo target folders, copies of a checkout) go to
  `/var/tmp/eos-<package>/`, never to `/tmp`: on this machine `/tmp` is a small RAM disk
  with a quota, and filling it breaks every other session. Delete them when you are done.
- One cargo build at a time per agent, with limited jobs and memory: `export
  CARGO_BUILD_JOBS=4`, and run cargo under `ulimit -v 12000000`. Other sessions build
  on this machine at the same time.
- After a deliberate change (step 5 of a work package, a change back to see a test
  fail), restore the file with a fresh modification time: `git checkout -- <file> &&
  touch <file>`, or write the file again. cargo decides by modification times what to
  build again; a restored file with its old time keeps the build of the changed one,
  and the next `cargo test` tests the broken code.
- A test never allocates by the size it checks. A test of a limit (a shape that is too
  large, a count beyond a bound, a length that overflows) states the size as a number
  and hands over little data; it does not build the array of that size.
- A target that needs a module of `tests/` imports it as `tests.<module>` from the
  checkout of the reference (`reference.source_checkout()` on `sys.path`), so that the
  recorder checks where it came from.
- Do not start subagents. `sleep` is blocked in the shell.

## Report

What exists (paths), the commands and their final output, which functions are covered
and which are not, every deviation from your brief, every bug or oddity of the
reference you ported, and what threatens bit-identical results in packages that build
on yours.
