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

uv run --frozen python -m parity.record --list          # the targets
uv run --frozen python -m parity.record models_inverter # record one target
uv run --frozen python -m parity.record all             # record all targets
uv run --frozen python -m parity.record --check all     # record again, compare, write nothing

uv run --frozen pytest parity -p no:cacheprovider       # tests of the format library

cd rust && cargo test                                   # replay all cases in Rust
```

`--check` exits with 1 and names the first differing value if a recording does not
reproduce the files. Run it after every change of a target and before trusting the
files on another machine.

## The reference

Cases are only valid for one state of the Python code. `reference.py` names it: the
commit (`COMMIT`), the Python version and the versions of numpy, numba, llvmlite, scipy
and pydantic. The recorder refuses to run if `src/`, `tests/` or `uv.lock` differ from
that commit or an installed library has another version. To move the reference, change
`reference.py` and record all targets again; the diff of `golden/` then shows every
result that changed.

The recorder writes nothing below `src/` or `tests/`: no bytecode, and the numba cache
goes to `NUMBA_CACHE_DIR` (default `~/.cache/eos-numba-parity`).

### What is pinned

The recorder starts itself again with a fixed environment and writes it into every case
(`pinned`):

| Setting | Why |
|---|---|
| `TZ=UTC` | local time of the process; targets that use dates name their zone themselves |
| `PYTHONHASHSEED=0` | order of sets |
| `NUMBA_NUM_THREADS=1`, `OMP_NUM_THREADS=1`, `OPENBLAS_NUM_THREADS=1`, `MKL_NUM_THREADS=1` | one thread, one order of summation |

All other `NUMBA_*` variables are removed, because they change the compiled code
(`NUMBA_DISABLE_JIT`, `NUMBA_OPT`, `NUMBA_CPU_NAME`). Random inputs come from
`np.random.default_rng(SEED)` with a seed constant in the target.

Not pinned, but written into the case (`reference.platform`): operating system, CPU
architecture and libc. Results of `exp`, `log`, `pow`, `sin`, `cos`, `tanh` and of numpy
loops that use SIMD depend on them, see `rust/PORTING.md`.

## A case file

One file holds the calls of **one function**: `golden/<package>/<case>.json`, named
`<package>/<case>` (for example `models/inverter/ac_charge_factor`).

```json
{
 "format": "eos-golden/1",
 "case": "models/inverter/ac_charge_factor",
 "function": "akkudoktoreos.devices.models.inverter:ac_charge_factor",
 "description": "Charge levels and battery charge powers that hit every branch: ...",
 "reference": {
  "commit": "4b3ac88911852e6dea6b5954b720609c171d1bb5",
  "python": "3.13.13",
  "libraries": {"numpy": "2.4.6", "numba": "0.68.1", "llvmlite": "0.50.0", "scipy": "1.17.1", "pydantic": "2.14.4"},
  "platform": {"system": "Linux", "machine": "x86_64", "libc": "glibc 2.43"}
 },
 "pinned": {"TZ": "UTC", "PYTHONHASHSEED": "0", "NUMBA_NUM_THREADS": "1", "...": "..."},
 "shared": {
  "s0": {"$nd": {"dtype": "<f8", "shape": [9, 8], "zlib": "eNpjYACCjs0O..."}}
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
| `format` | `eos-golden/1`. A reader rejects other values. |
| `case` | Name of the case, equal to the path below `golden/` without `.json`. |
| `function` | `module:qualified name` of the recorded function. |
| `description` | What the calls cover, for the reader. |
| `reference` | Commit, exact Python and library versions, platform of the recording. |
| `pinned` | Environment of the recording, see above. |
| `shared` | Optional. Values that occur more than once, see `$shared`. |
| `calls` | The calls, in recording order. |

A call:

| Key | Content |
|---|---|
| `label` | Name of the call, unique in the case. Failure messages show it. |
| `args` | The arguments **before** the call, by parameter name. Positional, keyword and default arguments look the same. |
| `result` | The return value. Missing if the call raised. A function without return value has `null`. |
| `raises` | `{"type": "ZeroDivisionError", "message": "division by zero"}` if the call raised. An exception is an outcome like any other and must be reproduced. |
| `after` | Only the arguments the call changed (output arrays), with their value after the call. |

### Values

A value is plain JSON (`null`, `true`, `false`, integers, strings, lists, objects with
string keys), except where JSON is not exact. Those values are objects with one reserved
key:

| Tag | Value |
|---|---|
| `{"$f64": "<16 hex digits>", "repr": "<decimal>"}` | A float: the bit pattern of its IEEE 754 double, most significant byte first. Holds NaN, ±inf and -0.0. `repr` is Python's `repr` for the reader. The bits count; the Rust reader checks that `repr` belongs to them. |
| `{"$nd": {"dtype": "<f8", "shape": [2, 3], "b64": "..."}}` | A numpy array: its raw little-endian bytes in C order, base64. Arrays of 256 bytes or more hold `"zlib"` (base64 of a zlib stream of the same bytes) instead of `"b64"` when that is smaller. Element types: `\|b1 \|i1 \|u1 <i2 <u2 <i4 <u4 <i8 <u8 <f4 <f8`. A 0-dimensional array has shape `[]`. |
| `{"$bytes": "..."}` | Bytes, base64. |
| `{"$shared": "s0"}` | The value `shared.s0` of the case. The writer moves an array or bytes value there when it occurs at least twice in the case (packed inverter fields in every call, for example). A reader replaces the reference by the value. |

Rules of the encoding:

- Every Python `float` and `np.float64` is a `$f64`, also where a decimal would be
  exact. A JSON number is always an integer and must fit 64 bits signed. This keeps
  `1` and `1.0` apart. numpy integer scalars are JSON integers; a numpy scalar of
  another float type (`np.float32`) is a 0-dimensional `$nd`, which keeps its type.
- `bool` is `true`/`false`, never a number.
- Tuples and lists are JSON lists. The distinction is lost on purpose.
- Dataclasses are objects of their fields. A key may not be one of the tags.
- NaN keeps its bit pattern in the file, but a comparison accepts any NaN for a NaN
  (sign and payload of a NaN depend on the operation that produced it).
- Other types (pydantic models, enums, datetimes, sets) are rejected. Convert them in
  the target in a way the Rust test can follow, and say so in the case description.

### Layout

The text is fixed, so that recording twice gives the same bytes and diffs stay small:
ASCII, one space of indentation, keys in a fixed order, a tagged value or a list of
plain numbers and strings on one line, a newline at the end. zlib uses level 9. If a
later zlib version packs differently, `--check` reports "same content, other bytes" as
a note, not as a failure.

Keep cases small: a case of many calls with the same large array stores it once
(`shared`), and many similar calls belong into one call with arrays (see `*_each` below).
The 52 cases of work package 0 take 1.2 MB.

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
calls the function, and records the result or the exception and the arguments that
changed.

What a set of cases needs to prove a port:

1. **Every branch**, with labelled calls: each `if`, each early return, each raised
   exception, the special values the code tests for (0, negative, NaN, inf, empty
   arrays, one element).
2. **Rough numbers.** Hand-made inputs like `0.95` and `5000.0` give the same bits for
   many wrong ports: for another order of the operations, for a fused multiply-add, for
   `a / b * c` instead of `a * c / b`. Add inputs with full mantissas from a seeded
   generator, enough of them that every term varies.
3. **Sweeps as arrays.** Thousands of labelled calls make a file large. Wrap the
   function in the target in a loop that takes and returns arrays (`ac_charge_factor_each`
   in `targets/modelsinverter.py`) and record one call. The `function` of such a case names
   the wrapper; the Rust test repeats the loop.
4. **A sensitivity check.** Change the Rust port on purpose (swap two operands, use
   `mul_add`, drop a branch) and see that a case fails. A change no case notices shows a
   gap in the cases or an expression where the change makes no difference; find out
   which. The inverter cases were completed this way.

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

- Access is typed and strict: `as_f64` fails on an integer, `as_i64` on a float,
  `to_ndarray_f64` on an array of another element type.
- `compare_result` compares bit for bit, `compare_outcome` also accepts a recorded
  exception, `compare_after` compares an argument the call changed.
- `compare_result_close` takes a named `Tolerance` for the few places where bit identity
  is not possible. Each use needs a reason in the test.
- `Report::finish` fails the test with all mismatches of the case: label, path into the
  value, array index, both values as decimals and as bits, and their distance in ulp.
- The cases are read from `parity/golden` of the repository, or from `EOS_GOLDEN_DIR`.
