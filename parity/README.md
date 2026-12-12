# Parity: golden cases of the Python reference

The Rust re-implementation in `rust/` must return the same results as the Python code
in `src/`, bit for bit. This folder holds the proof material:

- **golden cases** in `golden/`: the exact inputs and outputs of calls of Python
  functions, recorded from the reference,
- the **recorder** that writes them (`record.py`, `targets/`),
- the **format library** (`codec.py`, `case.py`, `reference.py`) and its tests.

The Rust side replays the cases with the crate `rust/crates/eos-parity`.

## Commands

Run everything from the repository root, with the Python environment outside the
workspace (see `ai/skills/python-environment/SKILL.md`):

```bash
export UV_PROJECT_ENVIRONMENT="$HOME/.cache/eos-venv"

uv run --frozen --no-sync python -m parity.record --list          # the targets
uv run --frozen --no-sync python -m parity.record models_inverter # record one target
uv run --frozen --no-sync python -m parity.record all             # record all targets
uv run --frozen --no-sync python -m parity.record --check all     # record again, compare, write nothing

uv run --frozen --no-sync pytest parity -p no:cacheprovider       # tests of the recorder

cd rust && cargo test                                   # replay all cases in Rust
```

`--no-sync` is required: several checkouts share the environment, and a sync from one of
them would install its copy of `akkudoktoreos` for all.

`--check` exits with 1 and names the first differing value if a recording does not
reproduce the files. Run it after every change of a target and before trusting the
files on another machine. A target that records no case is an error.

## The reference

Cases are only valid for one state of the Python code and of its libraries.
`reference.py` names it: the commit (`COMMIT`) and the Python version; the libraries
are those of `uv.lock` at that commit. Before it records, the recorder checks
(`reference.check`):

- **The imported sources.** What counts is where Python imports `akkudoktoreos` from,
  not the checkout the recorder runs in: the shared environment holds the package of
  one checkout (the main one), and the recorder of every git worktree imports it from
  there. The import location must be `src/akkudoktoreos` of a git checkout in which
  `src/`, `tests/` and `uv.lock` equal the reference commit, with no changed, staged or
  untracked file below them. Anything else is refused: a copy on `PYTHONPATH`, another
  commit, a checkout with local changes. After a target ran, every loaded module of
  `akkudoktoreos` and `tests` is checked the same way (`reference.check_loaded`).
- **Every library.** All packages that `uv.lock` installs for running `akkudoktor-eos`
  on this platform (about 100) must be installed in exactly the locked version.
- **Python** `3.13` and **numpy's instruction sets** (`reference.SIMD`: `X86_V2`,
  `X86_V3`, an x86-64 processor with AVX2). `np.max`, `np.tanh` and other vector loops
  give other bits with other sets, also on the same machine with
  `NPY_DISABLE_CPU_FEATURES`.

To move the reference, change `reference.py` and record all targets again; the diff of
`golden/` then shows every result that changed.

The recorder writes nothing below `src/` or `tests/`: no bytecode, and the numba cache
goes to `NUMBA_CACHE_DIR` (default `~/.cache/eos-numba-parity`).

### What is pinned

The recorder starts itself again with an environment that holds **only** the following,
and writes the fixed settings into every case (`pinned`):

| Setting | Why |
|---|---|
| `TZ=UTC` | local time of the process; targets that use dates name their zone themselves |
| `LC_ALL=C.UTF-8` | no locale of the caller |
| `PYTHONHASHSEED=0` | order of sets |
| `NUMBA_NUM_THREADS=1`, `OMP_NUM_THREADS=1`, `OPENBLAS_NUM_THREADS=1`, `MKL_NUM_THREADS=1` | one thread, one order of summation |
| `KMP_DUPLICATE_LIB_OK=True`, `KMP_INIT_AT_FORK=FALSE` | scikit-learn sets them when it is imported; pinned so that the environment is the same before and after |
| `HOME`, `PATH`, `TMPDIR` of the caller, `NUMBA_CACHE_DIR`, `PYTHONDONTWRITEBYTECODE=1` | needed to run; they do not reach a result |

Every other variable of the caller is dropped: `NUMBA_*` and `NPY_*` change the
compiled code and numpy's loops, `PYTHONPATH` the imported sources, `LD_PRELOAD` and
`GLIBC_TUNABLES` the math library, `EOS_*` the configuration. Dropping is not trusted:
after the restart, and again after each target, the recorder validates what is in
effect (`record.check_pinned`): the environment, the time zone of the process, hash
randomization, `-O`, and numba's settings (`DISABLE_JIT`, `NUMBA_NUM_THREADS`, `OPT`,
`CPU_NAME`, `CPU_FEATURES`, `BOUNDSCHECK`, `FASTMATH`). A caller that sets the internal
mark `EOS_PARITY_PINNED=1` itself to skip the restart is caught there.

Random inputs come from `np.random.default_rng(SEED)` with a seed constant in the
target.

Not pinned, but checked and written into the case (`reference.platform`): operating
system, CPU architecture, libc and numpy's instruction sets (`simd`). Results of `exp`,
`log`, `pow`, `sin`, `cos`, `tanh` and of numpy loops that use SIMD depend on them, see
`rust/PORTING.md`.

## A case file

One file holds the calls of **one function**: `golden/<package>/<case>.json`, named
`<package>/<case>` (for example `models/inverter/ac_charge_factor`).

```json
{
 "format": "eos-golden/2",
 "case": "models/inverter/ac_charge_factor",
 "function": "akkudoktoreos.devices.models.inverter:ac_charge_factor",
 "description": "Charge levels and battery charge powers that hit every branch: ...",
 "reference": {
  "commit": "4b3ac88911852e6dea6b5954b720609c171d1bb5",
  "python": "3.13.13",
  "lock": "b750c26e1ba5fd7ab392e78519477d354098644ce37b704e5aa9f6e103c3526d",
  "libraries": {"numpy": "2.4.6", "numba": "0.68.1", "llvmlite": "0.50.0", "...": "..."},
  "platform": {"system": "Linux", "machine": "x86_64", "libc": "glibc 2.43", "simd": ["X86_V2", "X86_V3"]}
 },
 "pinned": {"TZ": "UTC", "PYTHONHASHSEED": "0", "NUMBA_NUM_THREADS": "1", "...": "..."},
 "shared": {
  "s0": {"$nd": {"dtype": "<f8", "shape": [10, 8], "zlib": "eNpjYACCjs0O..."}}
 },
 "calls": [
  {
   "label": "inverter 0, 0.0 W, level -0.5",
   "args": {
    "fields": {"$shared": "s0"},
    "max_charge_w": {"$f64": "0000000000000000", "repr": "0.0"},
    "inverter": 0,
    "factor": {"$f64": "bfe0000000000000", "repr": "-0.5"}
   },
   "result": {"$f64": "0000000000000000", "repr": "0.0"}
  }
 ]
}
```

| Key | Content |
|---|---|
| `format` | `eos-golden/2`. A reader rejects other values. |
| `case` | Name of the case, equal to the path below `golden/` without `.json`. The readers check that a file holds the case of its path. |
| `function` | `module:qualified name` of the recorded function. One part of the case name (between `/`) is the simple name of the function, or starts with it and `_` (`ac_charge_factor`, `ac_charge_factor_each`). Recorder and readers enforce it, so a file cannot stand in for the case of another function. |
| `description` | What the calls cover, for the reader. |
| `reference` | Commit, exact Python version, the SHA-256 of `uv.lock` (`lock`, it stands for every library version), the versions of twelve main libraries for the reader, and the platform of the recording with numpy's instruction sets. |
| `pinned` | Environment of the recording, see above. |
| `shared` | Optional. Values that occur more than once, see `$shared`. |
| `calls` | The calls, in recording order. |

A call:

| Key | Content |
|---|---|
| `label` | Name of the call, unique in the case. Failure messages show it. |
| `sweep` | Only for a sweep (`Case.sweep`): `{"count": 240, "args": ["x"]}`. The function was applied once per element of the named arguments; each of them and each array of the result has `count` elements (at least 1). Recorder and readers check the lengths, so a sweep cannot shrink unseen. |
| `args` | The arguments **before** the call, by parameter name, in the order of the parameters. Positional, keyword and default arguments look the same. |
| `result` | The return value. Missing if the call raised. A function without return value has `null`. |
| `raises` | `{"type": "ZeroDivisionError", "message": "float division by zero"}` if the call raised. An exception is an outcome like any other and must be reproduced: the replay compares class **and message**. |
| `after` | Only the arguments the call changed (output arrays), with their value after the call. "Changed" is strict: another type (`[1]` to `[True]`), another order of the keys of a dict, another sign of a zero or another memory layout count, although Python takes them as equal. |
| `aliases` | Only if arguments or results were one object or shared memory: `[{"kind": "same", "paths": ["args.a", "args.out"]}, {"kind": "overlap", "paths": ["args.table", "result"]}]`. `same`: the paths are one mutable Python object (array, list, dict, dataclass). `overlap`: different arrays over the same memory (views). Equal values say nothing about that, and a function that writes behaves differently. Paths look like `args.name`, `args.name[0]`, `args.name.field`, `result`, `result.key`. |

### Values

A value is plain JSON (`null`, `true`, `false`, integers, strings, lists, objects with
string keys), except where JSON is not exact. Those values are objects with one reserved
key:

| Tag | Value |
|---|---|
| `{"$f64": "<16 hex digits>", "repr": "<decimal>"}` | A **Python** `float`: the bit pattern of its IEEE 754 double, most significant byte first. Holds NaN, ±inf and -0.0. `repr` is Python's `repr` for the reader. The bits count; the Rust reader checks that `repr` belongs to them. |
| `{"$np": {"dtype": "<f8", "b64": "..."}, "repr": "<text>"}` | A **numpy scalar** (`np.float64`, `np.int64`, `np.bool_`, `np.float32`, ...): its element type and its little-endian bytes. Never a `$f64` or a JSON number: `np.float64(x) ** 2`, `round(x, 2)` and `sum` differ from the same operations on a Python float. |
| `{"$nd": {"dtype": "<f8", "shape": [2, 3], "b64": "..."}}` | A numpy array: its raw little-endian bytes **in the order of the indices** (C order), base64. Arrays of 256 bytes or more hold `"zlib"` (base64 of a zlib stream of the same bytes) instead of `"b64"` when that is smaller. Element types: `\|b1 \|i1 \|u1 <i2 <u2 <i4 <u4 <i8 <u8 <f4 <f8`. A 0-dimensional array has shape `[]`. The memory layout of the reference is `"order"`: missing for C order (also one dimension and everything numpy takes as both orders), `"F"` for Fortran order, `"strided"` with `"strides": [16]` (bytes between neighbours per dimension) for a view that is neither, e.g. `a[::2]` or a column. |
| `{"$bytes": "..."}` | `bytes`, base64. |
| `{"$shared": "s0"}` | The value `shared.s0` of the case. The writer moves an array or bytes value there when it occurs at least twice in the case (packed inverter fields in every call, for example). A reader replaces the reference by the value. It only saves space and says **nothing** about identity: two equal copies share an entry, one object in two places is an `aliases` group. |

Rules of the encoding:

- Every Python `float` is a `$f64`, also where a decimal would be exact. A JSON number
  is always a Python `int` and must fit 64 bits signed. This keeps `1` and `1.0` apart.
  Every numpy scalar is a `$np`, whatever its type.
- Types are taken exactly: a subclass of `int`, `float` or `str` (an `IntEnum`, a
  `StrEnum`) is rejected, not recorded as its base type.
- `bool` is `true`/`false`, never a number.
- Tuples and lists are JSON lists. The distinction is lost on purpose.
- Dicts and dataclasses are objects, their entries in the order of the dict or of the
  fields. The order is compared. A key may not be one of the tags, and a key occurs
  once (the Rust reader rejects a repeated key).
- NaN keeps its bit pattern in the file, but a comparison accepts any NaN for a NaN
  (sign and payload of a NaN depend on the operation that produced it).
- Rejected, with an error that names the value: other types (pydantic models, enums,
  datetimes, sets, `bytearray`, complex numbers), arrays of other element types or in
  big-endian byte order, bool arrays that hold other bytes than 0 and 1 (a view over
  raw memory), and strings that are not valid Unicode (a lone surrogate). Convert such
  a value in the target in a way the Rust test can follow, and say so in the case
  description.

### Layout

The text is fixed, so that recording twice gives the same bytes and diffs stay small:
ASCII, one space of indentation, keys in a fixed order, a tagged value or a list of
plain numbers and strings on one line, a newline at the end. zlib uses level 9. If a
later zlib version packs differently, `--check` reports "same content, other bytes" as
a note, not as a failure.

Keep cases small: a case of many calls with the same large array stores it once
(`shared`), and many similar calls belong into one sweep (see below).
The 76 cases of work package 0 take 1.5 MB.

## Writing a target

A target is a module in `targets/` with `record() -> list[Case]`, registered in
`targets/__init__.py`. It owns one folder below `golden/`; recording replaces the folder.
The filename linter has no rule for `parity/`; the files follow the rules of
`src/akkudoktoreos/` (lower case letters and digits: `modelsinverter.py`) and of
`tests/` (`test_codec.py`).

```python
from akkudoktoreos.devices.models import inverter as inv
from parity.case import Case


def record() -> list[Case]:
    case = Case(
        "models/inverter/ac_charge_factor",
        inv.ac_charge_factor,
        "Charge levels and battery charge powers that hit every branch: ...",
    )
    case.call("inverter 0, no limit", fields, 0.0, 0, 0.5)
    return [case]
```

`Case.call` binds the arguments to the parameter names, encodes them before the call,
calls the function, and records the result or the exception, the arguments that
changed and the aliases. An `AttributeError`, `ImportError` or `NameError` that the
target's own code raises is a mistake in the target and stops the recording; raised by
the reference or a library it is recorded like any other exception. `Case.sweep(label, ("x",), ...)` does the same for a function
that takes arrays and applies the reference once per element of the named arguments.

Rules a target must keep:

- **The case names the function** (see `function` above); `Case` raises otherwise.
- **Initialize every array you pass**, output buffers too: `np.zeros` or `np.full`,
  never `np.empty`. The arguments are recorded before the call, and `np.empty` would
  record whatever the memory held, different on every run.
- **Pass an output buffer filled with a value the function would not write** where it
  matters that the function overwrites or adds (`np.full(n, 0.25)` in the appliance
  case).
- **Do not build one argument from another** unless the function is called like that:
  the same array twice, or a view of another argument, is recorded as an alias, and the
  Rust replay has to reproduce it.

What a set of cases needs to prove a port:

1. **Every branch**, with labelled calls: each `if`, each early return, each raised
   exception, the special values the code tests for (0, negative, NaN, inf, empty
   arrays, one element).
2. **Rough numbers.** Hand-made inputs like `0.95` and `5000.0` give the same bits for
   many wrong ports: for another order of the operations, for a fused multiply-add, for
   `a / b * c` instead of `a * c / b`. Add inputs with full mantissas from a seeded
   generator, enough of them that every term varies.
3. **Sweeps.** Thousands of labelled calls make a file large. Wrap the function in the
   target in a loop that takes and returns arrays (`ac_charge_factor_each` in
   `targets/modelsinverter.py`) and record it with `Case.sweep`. The `function` of such a
   case names the wrapper; the Rust test repeats the loop over `call.sweep_count()`
   elements.
4. **Defaults.** For every dataclass, one call with an object built from its required
   arguments only (`InverterParams(max_power_w=100.0)`), so that a wrong default of the
   port shows.
5. **Order.** Inputs for which the order of the work decides the bits: sums of values
   of very different size (the appliance cycle `1.0, 1.0, 1e16` with runs one slot
   apart gives another last slot when the starts are walked backwards), accumulation
   into a buffer that is not empty, indices out of range at both ends.
6. **A sensitivity check.** Change the Rust port on purpose (swap two operands, reverse
   a loop, use `mul_add`, drop a branch, change a default) and see that a case fails. A
   change no case notices shows a gap in the cases or an expression where the change
   makes no difference; find out which. The inverter and appliance cases were completed
   this way.

Wrappers and helper functions of a target are part of the proof: keep them trivial.

## Replaying in Rust

```rust
use eos_parity::{Case, Error, Report};

#[test]
fn ac_charge_factor() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/ac_charge_factor")?.calls {
        let fields = call.arg("fields")?.to_ndarray_f64()?;
        let actual = inverter::ac_charge_factor(
            &fields,
            call.arg("max_charge_w")?.as_f64()?,
            call.arg("inverter")?.as_usize()?,
            call.arg("factor")?.as_f64()?,
        );
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}
```

- Access is typed and strict: `as_f64` fails on an integer and on a numpy scalar
  (`as_np_f64`), `as_i64` on a float, `to_ndarray_f64` on an array of another element
  type and on an array that the reference did not have in C order (`Array::layout`,
  `Array::in_c_order`).
- `call.args()` and a dict (`Value::Map`) keep the order of the file.
- `compare_result` compares bit for bit, key order included. `compare_result_entry`
  compares one entry of a result that is a dict. `compare_outcome` takes a `Result`
  whose error stands for the exception (`PyException`: class and message, both
  compared; `eos_numeric` has the errors of the built-in operations, `Exception::new`
  makes one by name). `compare_after` compares an argument the call changed.
- A sweep is replayed over `call.sweep_count()?` elements.
- A call with `aliases` fails its comparisons until the test has read
  `call.aliases()`.
- `compare_result_close` takes the `Tolerance` of one of the four parts that are exempt
  from bit identity (`Tolerance::approved(Exempt::PvlibPvModel)`, 1e-9 relative, no
  absolute bound). A smaller bound is `Tolerance::tighter`; a larger one needs
  `Tolerance::wider` with the reason and the approval, which every report shows.
- `Report::finish` fails the test with all mismatches of the case: label, path into the
  value, array index, both values as decimals and as bits, and their distance in ulp.
  It also fails if a call of a case the test loaded was not compared in full: the
  result (as a whole or entry by entry) or the exception, and every changed argument.
  `call.skip(reason)` and `call.skip_result_entry(key, reason)` tick off what a port
  cannot compare; `Case::inspect` loads a case without this accounting.
- Every case file must be named, as a string literal, by a test of some crate
  (`rust/crates/eos-parity/tests/coverage.rs`).
- The cases are read from `parity/golden` of the repository, or from `EOS_GOLDEN_DIR`.
