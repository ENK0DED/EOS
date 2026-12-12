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
  Holt-Winters fallback, the thermal model fitting and the pvlib PV model. If you
  believe another part cannot be bit-identical, stop and report it with the evidence;
  do not add a tolerance on your own.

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
which is the same reference code. Third-party sources (numpy, scipy, pvlib,
scikit-learn, statsmodels, pendulum, pydantic) are in
`$HOME/.cache/eos-venv/lib/python3.13/site-packages`.

## A work package

1. Read the Python source of the package in full. Port what it does, not what it
   looks like it should do: no optimizations, no simplifications, no fixes. A bug in
   the reference is ported and noted in your report.
2. Record golden cases with a target in `parity/targets/`: labelled calls that hit
   every branch, and sweeps over random full-mantissa inputs (hand-made values such as
   `0.95` let most porting errors through). Pin seeds. Keep files small: arrays and
   `shared`, not thousands of labelled calls.
3. Port into a crate `rust/crates/eos-<name>`, one Rust module per Python module, with
   doc comments that name the Python source (`path:function`).
4. Replay the golden cases in Rust tests, bit for bit.
5. Break your port on purpose in a few ways (swapped operands, a dropped branch) and
   check that a case fails. A change no case notices means a case is missing.

Done means: every public function of the Python package has golden cases, they pass,
`--check all` reports that the files match, and `cargo test`, `cargo clippy
--all-targets` and `cargo fmt --check` are clean.

## Rules

- Edit only `rust/` and `parity/`. Follow the workspace lints; `unsafe` only in a crate
  that binds a C library, with the reason in its `Cargo.toml`.
- Few dependencies. Numeric code is ported by hand, because a library computes
  different bits.
- Errors of the reference are part of its behavior: keep the exception type and the
  message text reachable (an error enum whose `Display` is the Python message).
- Commit your work on the branch of your checkout with a Conventional Commits message
  (`ai/skills/commit-messages/SKILL.md`) ending with
  `Assisted-by: <tool> (<model id>)`. Do not push, merge or switch branches.
- Do not start subagents. `sleep` is blocked in the shell.

## Report

What exists (paths), the commands and their final output, which functions are covered
and which are not, every deviation from your brief, every bug or oddity of the
reference you ported, and what threatens bit-identical results in packages that build
on yours.
