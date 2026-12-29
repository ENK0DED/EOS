# Parity: golden cases of the Python reference

The Rust re-implementation in `rust/` must return the same results as the Python code
in `src/`, bit for bit. This folder holds the proof material:

- **golden cases** in `golden/`: the exact inputs and outputs of calls of Python
  functions, recorded from the reference,
- the **recorder** that writes them (`record.py`, `targets/`),
- the **format library** (`codec.py`, `case.py`, `reference.py`) and its tests,
- the **REST cases** in `rest/`: what the server answers to sequences of HTTP requests,
  with their own recorder, format and replay client (section "REST cases").

The Rust side replays the cases with the crate `rust/crates/eos-parity`.

## Commands

Run everything from the repository root, with the Python environment outside the
workspace (see `ai/skills/python-environment/SKILL.md`):

```bash
export UV_PROJECT_ENVIRONMENT="$HOME/.cache/eos-venv-d7ec2cbe"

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

**`--check` is what proves the files.** The Rust tests trust them: the Rust loader
checks that a file is a case as the recorder writes it (format, reference commit, one
text per value), not that its values are what the reference returns. A file edited by
hand in a consistent way passes the Rust tests and fails `--check`: the sweep of
`libm/sqrt` cut from 2048 to 5 elements, in its argument, its result and its count
(measured). Not cut to none: a sweep has at least one element for both sides.

## The reference

Cases are only valid for one state of the Python code and of its libraries.
`reference.py` names it: the commit (`COMMIT`), the Python version and the platform; the
libraries are those of `uv.lock` at that commit. Before it records, the recorder checks
(`reference.check`):

- **The imported sources.** What counts is where Python imports `akkudoktoreos` from,
  not the checkout the recorder runs in: the shared environment holds the package of
  one checkout (the main one), and the recorder of every git worktree imports it from
  there. The import location must be `src/akkudoktoreos` of a git checkout in which
  `src/`, `tests/` and `uv.lock` equal the reference commit. The files on disk are
  compared with the commit itself (`git ls-tree` against `git hash-object` of the bytes
  of each file), so git's index plays no part: a file marked `assume-unchanged` or
  `skip-worktree` is read like any other, and a change that is only staged does not
  count, because Python reads the files. A changed or missing file is refused, and so
  is a file that the commit does not hold, unless git ignores it (`__pycache__`). Also
  refused: a copy on `PYTHONPATH`, another commit.
- **Every library.** All packages that `uv.lock` installs for running `akkudoktor-eos`
  on this platform (about 100) must be installed in exactly the locked version.
- **Python** `3.13` and the **platform**: system `Linux`, machine `x86_64`, C library
  `glibc 2.43` (`reference.SYSTEM`, `MACHINE`, `LIBC`). The version of the C library is
  compared like that of a Python library: `exp`, `log`, `pow`, `sin`, `cos` and `tanh`
  are its code, and a recording with another version would fail `--check` in the `libm`
  cases without saying why.
- **numpy's instruction sets** (`reference.SIMD`: `X86_V2`, `X86_V3`, an x86-64
  processor with AVX2). `np.max`, `np.tanh` and other vector loops give other bits with
  other sets, also on the same machine with `NPY_DISABLE_CPU_FEATURES`.

After each target ran, the recorder looks at what was loaded
(`reference.check_loaded`). Every module with a file must be one of:

- a file of `akkudoktoreos` or `tests` that the reference commit holds, in a checkout
  that passes the check above,
- a file of a distribution that `uv.lock` holds in its version, listed with a hash in
  the `RECORD` of that distribution. All files of each such distribution are compared
  with their hashes, loaded or not, so extension modules and the libraries they link
  (OpenBLAS, LLVM) are covered. The distribution is the one whose `RECORD` lists the
  path of the loaded file: a library that is installed a second time in another folder
  of the path is judged by the version and the hashes of that installation, not by
  those of the locked one. Development tools count as libraries here: numba imports
  `coverage` and `colorama` where it finds them,
- a file of the standard library,
- a file of the recorder (`parity/`).

A module of the first two kinds whose cached bytecode is an unchecked hash-based file
(PEP 552) is refused: Python runs such a file without looking at the source.

"What was loaded" is two things. The modules that `sys.modules` holds at that moment,
which is a snapshot: a module that was removed again is not in it. And, from the first
target on, the origins of the code that Python ran as a module
(`reference.watch_executed`, an audit hook for `exec`), also when a loader never
entered the module in `sys.modules` (`importlib.util.module_from_spec` with
`loader.exec_module`). The hook takes the origin from the code that runs and resolves
it at that moment (a relative name against the current folder). At the check such an
origin is judged like a loaded module if it is a file, and **refused** if it is not: a
file that was removed after it ran and a module inside an archive (`zipimport`) cannot
be compared with anything. A name in angle brackets (`<string>`, `<frozen os>`,
numba's `<dynamic>`) is that of code without a file and is not noted, so the hook does
not see text that a target compiles itself (`exec(open(path).read())`), and it sees no
extension module. A target must not load code in a way that leaves no module in
`sys.modules`, see the rules for targets.

The checks cost 1.5 s of the 17 s of `--check all` on the reference machine (0.13 s
before the targets, 0.13 to 0.38 s after each of the six targets): the first one after
a target hashes the files of the libraries it loaded (9366 files, 488 MiB in all), the
later ones only look at size and time of change of files that were compared.

**The checks catch accidents, not forgery.** They are there for a forgotten local
change, the wrong checkout, an upgraded library, stale bytecode, a library file edited
in place while debugging. They do not stand against someone who wants to pass them.
Not checked:

- the bytes of the interpreter, of the standard library and of system libraries other
  than the version of the C library,
- bytecode files that Python compares with their source by time and size: a source
  changed within the same second to the same size is not seen (Python has the same
  blind spot),
- whether a file is executable, and data files a target reads from outside `src/` and
  `tests/`,
- a `RECORD` that was edited together with its file, and `reference.py` itself,
- code that ran without leaving a module in `sys.modules` and without an origin of its
  own: text that was compiled and run with `exec` or `eval` under a generated name
  (`<string>`), an extension module that was loaded and removed again, and any module
  that was run and removed before the first target,
- a file that was run without being kept and then replaced by another file of the same
  name: the bytes at the check are judged, not those that ran.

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
randomization, `-O`, numba's settings (`DISABLE_JIT`, `NUMBA_NUM_THREADS`, `OPT`,
`CPU_NAME`, `CPU_FEATURES`, `BOUNDSCHECK`, `FASTMATH`), and numpy's buffer size (8192
elements, `np.getbufsize()`) and error handling (`np.geterr()`). A sum that converts its
input adds in chunks of the buffer size (`rust/PORTING.md`), so a target that calls
`np.setbufsize` or `np.seterr` and does not restore the setting fails the recording. A
caller that sets the internal mark `EOS_PARITY_PINNED=1` itself to skip the restart is
caught there.

Random inputs come from `np.random.default_rng(SEED)` with a seed constant in the
target.

Not pinned, but compared with the reference platform (see above) and written into the
case (`reference.platform`): operating system, CPU architecture, C library and numpy's
instruction sets (`simd`). Results of `exp`, `log`, `pow`, `sin`, `cos`, `tanh` and of
numpy loops that use SIMD depend on them, see `rust/PORTING.md`.

## A case file

One file holds the calls of **one function**: `golden/<package>/<case>.json`, named
`<package>/<case>` (for example `models/inverter/ac_charge_factor`).

```json
{
 "format": "eos-golden/3",
 "case": "models/inverter/ac_charge_factor",
 "function": "akkudoktoreos.devices.models.inverter:ac_charge_factor",
 "description": "Charge levels and battery charge powers that hit every branch: ...",
 "reference": {
  "commit": "d7ec2cbeddcde44327d22a8e899880f965bcbf5c",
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
| `format` | `eos-golden/3`. A reader rejects other values. |
| `case` | Name of the case, equal to the path below `golden/` without `.json`. The readers check that a file holds the case of its path. |
| `function` | `module:qualified name` of the recorded function. One part of the case name (between `/`) is the simple name of the function, or starts with it and `_` (`ac_charge_factor`, `ac_charge_factor_each`). Recorder and readers enforce it, so a file cannot stand in for the case of another function. |
| `description` | What the calls cover, for the reader. |
| `causes` | Optional, only `true` (`Case(..., causes=True)`). Each `raises` also holds the chain of `raise ... from cause`, and the replay compares every level. A target asks for causes where the cause is part of what callers of the reference see: where EOS code raises `from` and a caller reads `__cause__`, or where the port models the chain itself (`datetimeutil`: `to_time` raises `ValueError: Failed to finalize time object` from the `InvalidTimezone` of pendulum). A target does not ask where the chain is the inside of a library (pandas, statsmodels, scipy re-raising its own errors): the port would have to rebuild library internals no caller sees. Without `causes`, an exception is class and message, and the cause of a Rust error is not compared. |
| `reference` | Commit, exact Python version, the SHA-256 of `uv.lock` (`lock`, it stands for every library version), the versions of twelve main libraries for the reader, and the platform of the recording with numpy's instruction sets. The Rust reader rejects a case of another commit than the reference commit (`eos_parity::REFERENCE_COMMIT`, which a test keeps equal to `reference.COMMIT`) and one without libraries or pinned settings. |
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
| `raises` | `{"type": "ZeroDivisionError", "message": "float division by zero"}` if the call raised. An exception is an outcome like any other and must be reproduced: the replay compares class **and message**. In a case with `"causes": true`, an exception raised `from` another one also has `"cause"`, the same entry for its `__cause__` (and so on down the chain); the replay compares every level. An exception without a cause, or with only an implicit `__context__`, has no `cause` entry. Of a `TypingError` of numba only the class is compared, an explicit exemption from "the same message": its text is the report of a failed compilation, with numba's internal signatures, every candidate it tried and paths of the installation and of the sources. For `table_entry` of a two-dimensional array it starts `Failed in nopython mode pipeline (step: nopython frontend)`, `No implementation of function Function(<built-in function getitem>) found for signature:`, `>>> getitem(array(float64, 2d, C), Tuple(int64, int64, Literal[int](0)))` and ends, 50 lines later, in paths below `site-packages/numba`; the port says `tables has 2 dimensions, the compiled reference is written for 3`. So the recorder writes a fixed message (`parity.case.TYPING_MESSAGE`), and a replay compares the class and that nothing was written or converted before. |
| `after` | Only the arguments the call changed (output arrays), with their value after the call. "Changed" is strict: another type (`[1]` to `[True]`), another order of the keys of a dict, another sign of a zero or another memory layout count, although Python takes them as equal. |
| `aliases` | Only if arguments or results were one object or shared memory, see below. |

### Aliases

Equal values say nothing about identity, and a function that writes behaves differently
when two of its arguments are one array. So a call records which of its mutable values
(arrays, lists, dicts, dataclasses that are not frozen) were one object or shared
memory:

```json
"aliases": {
 "before": [
  {"kind": "same", "paths": [["args", "a"], ["args", "parts", 0]]},
  {"kind": "overlap", "members": [
   {"path": ["args", "x"], "offset": 0},
   {"path": ["args", "y"], "offset": 8}
  ]}
 ],
 "after": [
  {"kind": "same", "paths": [["args", "a"], ["args", "parts", 0], ["result"]]}
 ]
}
```

- `before` holds the groups of the arguments as the function got them. `after` holds
  the groups of the arguments and the result after the call, and is only written if
  they differ from `before`: a call can put one argument into another (`a[0] = b`), and
  its result can be an argument or a view of one. The key `aliases` is missing if both
  are empty.
- A **path** is a list: `args` and the name of an argument, or `result`, then names
  (keys of a dict, fields of a dataclass) and positions (in a list or tuple). A list,
  so that the key `"a.b"` of a dict is not the key `b` of a dict `a`.
- `same`: the paths are one Python object.
- `overlap`: different arrays that are connected by shared elements (views of one
  array), in the order of the arguments, the result last. `offset` is the distance in
  bytes of the first element of the array (index 0 in every dimension) from the lowest
  address of the group. The element with the index `i` is at
  `offset + sum(i[d] * strides[d])`, and every array of a case has its shape and its
  strides (`order`), so the offsets say exactly which elements of two members are the
  same memory: `f(x[:-1], x[1:])` has the offsets 0 and 8, `f(x[1:], x[:-1])` 8 and 0.
  The members of a group need not overlap in pairs: of `x[:2]`, `x[1:4]` and `x[3:]`
  (offsets 0, 8, 24) the first and the last share nothing.
- Both readers (the Rust loader and `codec.loads`) check the groups against the values
  of the call, and reject what the recorder cannot have written:
  - a path that does not exist in the call (before the call there is no result), a
    group of fewer than two paths or with a path twice;
  - a `same` group whose paths lead to no mutable value, or to values that cannot be
    one object. What the values are counts, not how the file writes them (the order of
    the entries of a tagged value, a `repr`, `b64` or `zlib`, `$shared`): types, the
    order of the keys of a dict, element type, shape, layout and read-only mark of an
    array, and every bit. One object has one bit pattern, so `[nan]` and `[-nan]` are
    refused here, although a comparison of results takes any NaN for a NaN;
  - an `overlap` member that is no array or has no elements, and offsets that do not
    count from the lowest address of their group;
  - offsets under which not all members can be aligned (the recorder refuses unaligned
    arrays). The address of the group is not in the file, so the offsets are compared
    with each other: every member lies a multiple of its element size away from a
    member with the largest elements. A `uint8` view may start one byte before a
    float64 array (offsets 0 and 1), an int16 array may not;
  - members that hold different bytes at an address that both occupy: one place in
    memory has one value, whichever array it is read through;
  - an `overlap` group that is not connected: by shape, strides and offset every member
    must share at least one byte with another one, and all must hang together that
    way. Arrays that only lie in the same range of addresses (`x[::2]` and `x[1::2]`
    alone) are no group.
- The groups of `before` are checked twice if there is no `after`: against the
  arguments before the call, and, because they are then the groups after it, against
  the changed arguments and the result. A `before` group whose path the call removed
  (`a.clear()`), whose values the call made different, or whose arrays hold different
  bytes at a shared place after the call needs its `after`.

### Values

A value is plain JSON (`null`, `true`, `false`, integers, strings, lists, objects with
string keys), except where JSON is not exact. Those values are objects with one reserved
key:

| Tag | Value |
|---|---|
| `{"$f64": "<16 hex digits>", "repr": "<decimal>"}` | A **Python** `float`: the bit pattern of its IEEE 754 double, most significant byte first. Holds NaN, ±inf and -0.0. `repr` is Python's `repr` for the reader. The bits count; the Rust reader checks that `repr` belongs to them. |
| `{"$np": {"dtype": "<f8", "b64": "..."}, "repr": "<text>"}` | A **numpy scalar** (`np.float64`, `np.int64`, `np.bool_`, `np.float32`, ...): its element type and its little-endian bytes. Never a `$f64` or a JSON number: `np.float64(x) ** 2`, `round(x, 2)` and `sum` differ from the same operations on a Python float. `repr` is the `repr` of the Python value it converts to (`value.item()`); the Rust reader checks that it belongs to the bytes. |
| `{"$nd": {"dtype": "<f8", "shape": [2, 3], "b64": "..."}}` | A numpy array: its raw little-endian bytes **in the order of the indices** (C order), base64. Arrays of 256 bytes or more hold `"zlib"` (base64 of a zlib stream of the same bytes) instead of `"b64"` when that is smaller. Element types: `\|b1 \|i1 \|u1 <i2 <u2 <i4 <u4 <i8 <u8 <f4 <f8`. A 0-dimensional array has shape `[]`. The memory layout of the reference is `"order"`: missing for C order (also one dimension, an array without elements and everything else numpy takes as both orders; missing, not `null`), `"F"` for Fortran order, `"strided"` with `"strides": [16]` (bytes between neighbours per dimension) for a view that is neither, e.g. `a[::2]` or a column. Each layout has this one text: both readers reject `"F"` for an array that is C order as well, strides that are C or Fortran order, strides of a dimension longer than 1 that are no multiple of the element size (unaligned memory, which the recorder refuses), and strides under which two elements with different values are one place in memory (a stride of 0, as `np.broadcast_to` gives it). The strides of an array without `"strides"` are not in the file: see "Strides" below. `"writeable": false` is written for an array the reference could not write to (`flags.writeable`), and never as `true`. The bytes stand once: an array with both `"b64"` and `"zlib"` is rejected by both readers. |
| `{"$bytes": "..."}` | `bytes`, base64. |
| `{"$shared": "s0"}` | The value `shared.s0` of the case. The writer moves an array or bytes value there when it occurs at least twice in the case (packed inverter fields in every call, for example). A reader replaces the reference by the value. An entry of `shared` holds no `$shared` itself, also not inside a list or a dict: both readers refuse such a table before they follow a reference, so a reference is followed once and a chain is no other storage of the same content. It only saves space and says **nothing** about identity: two equal copies share an entry, one object in two places is an `aliases` group. |

A tagged value holds its tag and the entries of this table, the inner object of `$nd`
and `$np` those shown (`dtype`, `shape`, `order`, `strides`, `writeable`, `b64`,
`zlib`; `dtype`, `b64`). Both readers reject any other entry, and `--check` does so
before it compares: its comparison ignores how an array is stored (`b64` or `zlib`,
`shared` or in place) and nothing else.

Strides. For an array with `"order": "strided"` the strides are numpy's own. For C and
Fortran order they follow from shape and element size, and the readers compute them
(`Array::strides` in Rust, `codec.array_strides`): the stride of a dimension is the
size of an element times the lengths of the dimensions after it (C) or before it
(Fortran), and an array without elements has zeros. numpy's own strides can be others
where no element is reached by them: `a[:0]` of a 2 x 3 float array has `(24, 8)` in
numpy and `[0, 0]` here, `a[:, None, :]` has `(24, 0, 8)` in numpy and `[24, 24, 8]`
here. Which elements two arrays share is the same with both. A port that reads the
stride of a dimension of the length 0 or 1 cannot take it from a case.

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
  once: both readers reject a file with a repeated key (Python's `json` would keep the
  last value without a word).
- NaN keeps its bit pattern in the file, but a comparison accepts any NaN for a NaN
  (sign and payload of a NaN depend on the operation that produced it).
- Rejected, with an error that names the value: other types (pydantic models, enums,
  datetimes, sets, `bytearray`, complex numbers), arrays of other element types, bool
  arrays that hold other bytes than 0 and 1 (a view over raw memory), and strings that
  are not valid Unicode (a lone surrogate). Convert such a value in the target in a way
  the Rust test can follow, and say so in the case description.
- Rejected because numpy computes with them in another way than with a plain array of
  the same elements, which a case could not show: an array of a **subclass** of
  `ndarray` (a masked array, `np.matrix`, a record array: the mask or the class would
  be lost), an array whose memory is **not aligned** (`flags.aligned` false, e.g.
  `np.frombuffer` at an odd offset) and an array that is **not in native byte order**.
  numpy copies the last two through its buffer of 8192 elements, which changes sums
  (`rust/PORTING.md`). The reference builds none of them.

### Layout

The text is fixed, so that recording twice gives the same bytes and diffs stay small:
ASCII, one space of indentation, keys in a fixed order, a tagged value or a list of
plain numbers and strings on one line, a newline at the end. zlib uses level 9. If a
later zlib version packs differently, `--check` reports "same content, other bytes" as
a note, not as a failure.

Keep cases small: a case of many calls with the same large array stores it once
(`shared`), and many similar calls belong into one sweep (see below).
The 115 cases of the six targets take 7.3 MB.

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
- **Load code with `import` only**, and leave `sys.modules` alone. No
  `importlib.util.module_from_spec` with `exec_module`, no `runpy`, no `exec` or `eval`
  of text read from a file, no removing of a module after use: the recorder judges the
  modules it finds in `sys.modules`, and what is not there it sees only in part.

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

## Generated data files

Some answers of the reference are tables rather than functions: the Unicode properties
that Python's `float(str)` and `repr(str)` use (decimal digits, white space, printable
characters) belong to the Unicode database of the Python version, not to the one of a
Rust crate. A script in this folder asks the reference interpreter and writes them as a
Rust file; it has a `--check` mode like the recorder, which `test_unicodetables.py` runs:

```bash
uv run --frozen --no-sync python -m parity.unicodetables          # writes rust/crates/eos-pvlib/src/pystr/tables.rs
uv run --frozen --no-sync python -m parity.unicodetables --check  # compares, writes nothing
```

A golden case still proves the Rust functions that read the table
(`pvlib/python/float_digest`, `pvlib/python/repr_digest`).

`eos-time` carries tables of its own, written by a script of the crate from the
reference interpreter and the installed `tzdata` package: the Unicode properties and
case mappings of Python's `str` (`src/unicode_tables.rs`) and the index of the bundled
zone files (`src/tzdata_index.rs`). The golden case `datetimeutil/reference_table`
compares every code point of the tables with Python's.

```bash
uv run --frozen --no-sync python rust/crates/eos-time/tools/generate.py          # writes both files
uv run --frozen --no-sync python rust/crates/eos-time/tools/generate.py --check  # compares, writes nothing
```

`eos-timewindow` carries the wide day names of every locale file of the installed Babel
(`src/babel_tables.rs`), written by its own script; `test_timewindowtables.py` runs its
`--check`:

```bash
uv run --frozen --no-sync python rust/crates/eos-timewindow/tools/generate.py          # writes the file
uv run --frozen --no-sync python rust/crates/eos-timewindow/tools/generate.py --check  # compares, writes nothing
```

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
- `compare_result` compares bit for bit, key order included. `compare_outcome` takes a
  `Result` whose error stands for the exception (`PyException`: class and message, both
  compared; `eos_numeric` has the errors of the built-in operations, `Exception::new`
  makes one by name). `compare_after` compares an argument the call changed.
- `compare_result_entry` compares one entry of a result that is a dict. It is for a
  dict that a *target* assembled (one entry per quantity of a sweep): it does not see
  the order of the keys or a key the Rust result has in addition. A dict that the
  function of the reference itself returns is compared whole with `compare_result`.
- An array is compared with its memory layout and its read-only mark: a recorded array
  in Fortran order, a strided view or a read-only array does not equal the same
  elements in a writeable C-order array. The actual array states both
  (`Array::with_layout`, `Array::read_only`), or the test takes them from the record
  with `Array::as_recorded` and says why the port has no layout of its own. No result
  and no changed argument of the present cases is such an array.
- A sweep is replayed over `call.sweep_count()?` elements.
- A call with `aliases` fails its comparisons until the test has read
  `call.aliases()`: the groups `before` and `after` the call, as `Alias::Same` with its
  paths and `Alias::Overlap` with the path and the offset of each member.
- `compare_result_close` and `compare_outcome_close` take a named `Tolerance`
  (`Tolerance::approved(Exempt::PvlibPvModel)`, 1e-9 relative, no absolute bound).
  Signed zeros remain distinct and exceptions compare exactly. The case name must
  start with `Exempt::case_prefix`. The local and adaptive PV, presence and thermal
  reference comparisons further restrict the eligible cases and fields in
  `eos-parity/src/compare.rs`. For example, a calibrated PV frame may differ slightly
  in power while its times and snow coverage must match exactly. A smaller bound is
  `Tolerance::tighter`; a larger one needs `Tolerance::wider` with the reason and the
  approval. Every mismatch shows them, and the first comparison of a test that uses a
  wider tolerance writes a line to the standard error stream also when it passes
  (cargo shows it for a failed test, and with `cargo test -- --nocapture`).
- `Report::finish` fails the test with all mismatches of the case: label, path into the
  value, array index, both values as decimals and as bits, and their distance in ulp.
  It also fails if a call of a case the test loaded was not compared in full: the
  result (as a whole or entry by entry) or the exception, and every changed argument.
  `call.skip(reason)` and `call.skip_result_entry(key, reason)` tick off what a port
  cannot compare; `Case::inspect` loads a case without this accounting.
- What a test has to prove is kept for its thread, not in the `Report` value: only a
  comparison that passed ticks its part of a call off; a comparison that failed fails
  `finish` also when the test dropped its outcome (`let _ = call.compare_result(..)`);
  `finish` fails if no call was compared with its recorded values (`report.add(Ok(()))`
  is no comparison); and dropping a report without `finish` takes nothing away, also
  when a panic drops it (a test can catch a panic and go on). A test that ends with a
  panic leaves what it owed with its thread. `cargo test` of the pinned toolchain runs
  every test on a thread of its own, also with `--test-threads=1`, so no other test
  sees it; a runner that puts several tests on one thread fails the next one for it.
- The calls belong to the recording that was loaded, the text of the file. A test
  replays one recording of a case: `Case::load` and `Case::load_file` refuse a file
  with another content under the name of a case that the thread has loaded since its
  last `finish`; the same file again shares what was compared. A call of a case that
  was only inspected, or of a case that a `finish` has judged, ticks nothing off.
- The thread is the one that loaded the case. A comparison on another thread counts
  for it, and one that failed fails the `finish` of both threads. A case that one
  thread loads and only another one finishes is not judged: load on the thread that
  calls `finish`.
- Every failure of `finish` names the number of comparisons with recorded values that
  were made and the number of outcomes that were added to the report: in the line of
  the mismatches if there are any, else in the first line (a call that was left out,
  a test that compared nothing). They do not add up: an added outcome can be one of
  those comparisons or not.
- Every case file must be named, as a string literal, by a test of some crate
  (`rust/crates/eos-parity/tests/coverage.rs`).
- The cases are read from `parity/golden` of the repository, or from `EOS_GOLDEN_DIR`.

## REST cases

`rest/` holds what the Python server (`akkudoktoreos.server.eos:app`) answers to
sequences of HTTP requests, and a client that replays them against any server on a port.
It is a sibling of the function cases, not a target of `parity.record`: a REST case is a
sequence of exchanges with one server that keeps state between them, not a list of
independent calls, and the files below `golden/` must each be named by a Rust test,
which a server under test is not.

```bash
export UV_PROJECT_ENVIRONMENT="$HOME/.cache/eos-venv-d7ec2cbe"

uv run --frozen --no-sync python -m parity.rest.record --list          # the cases
uv run --frozen --no-sync python -m parity.rest.record all             # record (or names, groups a-f)
uv run --frozen --no-sync python -m parity.rest.record --check all     # record again, compare

# Replay every case, one fresh server per case (here the Python server on a port):
uv run --frozen --no-sync python -m parity.rest.replay 'http://127.0.0.1:{port}' all \
    --launch 'python -m parity.rest.serve --port {port}'
```

For the Rust server pass `--wattwerk` to `parity.rest.replay`. This selects the
native database provider list in configuration responses and the native OpenAPI
schema, including Models and household appearance. Eligible JSON reads of at
least 4 KiB also expect `Vary: Accept-Encoding` with the original body bytes.
The replay keeps the original Python REST
fixtures and checks byte equality after those specific changes. Without this
flag the comparison still uses the original Python contract. Rebuild the
embedded schema with `python -m parity.rest.wattwerk`, then regenerate the
dashboard schema as described in `web/README.md`. The `config_eos` Python
recorder exercises the original validators with SQLite and NoDB registered.

`--check --keep DIR` writes the cases that differ into `DIR`. `--launch` takes any
command with `{port}`; the client sets the variables of the set-up contract below for
it. Without `--launch` the client replays one case against a server started by hand:
`--prepare ROOT CASE` writes the root of the case (a new or empty folder) and prints the
variables, then `python -m parity.rest.replay http://127.0.0.1:8503 CASE --root ROOT`.
Both resolve `ROOT` to an absolute path without symlinks, which the printed variables
hold. In this mode the files of the start are compared, those of the end are not: the
client does not end the server.

### Recording

Each case is recorded in a fresh child process (the server keeps its state in
singletons), with the pinned environment of `parity.record`, through the ASGI app
(Starlette's `TestClient`, no port, redirects not followed). `rest/harness.py` pins, for
the recorder and for `parity.rest.serve` alike:

- the root folder: `EOS_DIR` and `EOS_CONFIG_DIR` are one new, empty folder; the
  working folder is the root, and the user's configuration and data folders (where the
  reference looks for a configuration when the root has none) do not exist,
- the clock: `pendulum.DateTime.now`, the parsers of pendulum and dateutil (missing date
  parts, the year of two-digit years), `pandas.Timestamp.now` and the `time.time` of the
  residual-load price engine are the instant of the case, by the pinning of the
  datetimeutil target (`parity.targets.datetimeutil.frozen_process`) plus pandas and
  `time.time`; zone data comes from the package `tzdata` only; the planner's
  `time.perf_counter` stands still (durations 0.0, no time limit reached),
- random ids: `uuid4` of plan instructions and of absences is
  `parity_uuid(kind, n)`; `random` and the names of temporary files are seeded,
- no periodic jobs: the retention manager of the lifespan does not start; a case that
  wants them steps them with the control (below),
- no network: `requests` is answered from the fixtures of the case (by method and URL
  without the query, `tests/testdata` holds the provider answers), any other request
  of `requests`, socket connection (`socket.connect`) or name lookup
  (`getaddrinfo`) fails and fails the recording; a UDP connection fails without
  counting (the server finds its own address that way), and other socket calls
  (`sendto` without a connection) are not intercepted: the cases do not reach them,
- restart starts no new process; its answer names the process id of the stand-in,
  4243 (`PINNED_PID + 1`).

These pins make a frozen test server, not an ordinary start: an ordinary server reads
the real clock, runs its periodic jobs from the start and draws random ids. Its tick
compares the monotonic time since the last run of each job with the job's interval and
starts the due jobs as concurrent tasks
(`src/akkudoktoreos/server/retentionmanager.py:97`–`110`, `373`–`397`): on a host booted
less than an interval ago a job is not yet due. A case that needs the periodic jobs or a
later instant asks for them with the control (below), which runs them in a fixed,
deterministic way instead.

In the recorder only, the process id is 4242, and shutdown and restart do not end the
process. Their handlers schedule the shutdown task and answer at once; the recorder
waits for that task (`harness.Pins.wait_for_shutdown`, at most 10 s) before it takes an
exchange with `ends_server` as recorded. No other state the recorder reads after a
request is set by background work: the threads of the residual load price engine and of
the notification after an optimization run only with a provider or a `notify_url` that no
case configures. Before every request the configuration backups (`EOS.config.<id>`) get the
instant of the case as their modification time: `GET /v1/config/backup` answers it.

The cases are in `rest/cases.py`, in the groups of the brief: (a) most operations once
on the default configuration plus the documentation routes, routing errors and wire
formats (51 of the 75 operations have their success there, `PUT /v1/measurement/value`
in `a/wire`; all 75 have one in some case), (b)
validation errors of every operation with a body or parameters, (c) the configuration
life cycle with the file on disk, (d) measurement and prediction data in every offered
form and their error branches, (e) optimization runs end to end, configured from
stored data and over time, (f) the legacy endpoints. `rest/test_rest.py`
checks that every operation of the recorded `/openapi.json` has a successful exchange and
that recording twice gives the same bytes.

### A case file

`rest/golden/<group>/<name>.json`, format `eos-rest/1` (`rest/format.py`), ASCII, one
space of indentation:

- `case`, `description`, `reference` and `pinned` as in the function cases,
- `setup`: `now` (the instant), `environment` (further variables of the server), `files`
  (written into the root before the start, paths relative to it), `fixtures` (answers
  to outgoing requests: `method`, `url`, `status`, `headers`, `body`, or `error`),
  `watch` (glob patterns of the files below the root that are compared),
- `startup`: every watched file after the start (a file of the set-up that the start
  left unchanged too) and the outgoing requests of the start; `shutdown`: the watched
  files that the end changed or removed. `a/docs` watches no file, `a/profile` and
  `b/presence_profile` only `profile/*`; all other cases the configuration
  (`EOS.config.json`, `EOS.config.*`),
- `exchanges`, each with `label`; `request`: `method`, `target` (path and query as
  sent), `headers` (in order, as sent), `body`; `response`: `status`, `headers` (as the
  application set them: not `date`, `server`, `connection`, `keep-alive`,
  `transfer-encoding`), `body`; `files`: the watched files the request changed (bytes) or
  removed (`null`); `outgoing`; `exclude`; `ends_server` (restart, shutdown).

Bytes are `{"text": ...}` (UTF-8 up to 64 KiB) or `{"zlib", "size", "sha256"}`. The root
folder, resolved (no symlink), is written as `@EOS_PARITY_ROOT@`. The placeholder stands
for the root in each spelling a server sends: as is, and escaped as in a JSON string with
and without `\u` escapes (a root with `"`, `\`, control or non-ASCII characters). The
replay compares answers and files in placeholder space: it puts the placeholder for every
spelling of its own root into what the server sent; an answer recorded as JSON must still
parse as JSON. In addition every string (and key) of a JSON answer or file that was
recorded with the placeholder is compared decoded, with the actual root put in: a root
spelled with escapes JSON does not read as that root (a raw `\n` of `/srv/back\new`) fails
even where the bytes would parse. A placeholder in what a server sends (body, header
value, watched file) is always a difference: it names no folder. The
folder of the installed package is written as `@EOS_PARITY_PACKAGE@` and never replaced:
the one answer that names it excludes it, on the recorded side only. The placeholders are also used in header values.
The entity tag of a configuration value has a random key, so it is written as
`@EOS_PARITY_ETAG_1@`, `..._2@` and so on, in the order in which the server first sent
each one: equal numbers are equal tags. An `If-Match` header of a request names a tag the
same way.
A recorded `content-length` is the length of the body as stored, with the placeholders:
the real length depends on the length of the root, so on where the recording runs. The
recorder checks the real header against the real body, the replay the same of the server
under test (a HEAD answer keeps the length it was sent with: no route that answers HEAD
names the root).

No byte of a case depends on where it is recorded: the recorder takes over only `HOME`,
`PATH` and `TMPDIR` of its caller (`parity.record.KEPT`) and `NUMBA_CACHE_DIR` (or
its default below `HOME`; it holds compiled code, no result), starts from the repository
root whatever the current folder, records each case in a process of its own whatever
`--jobs`, and the files of a root are compared in sorted order. `rest/test_rest.py`
records one case of each group under two temporary folders of different length, from
another folder, with one job, with another `HOME` and with the `TZ`, `LANG`, `LC_ALL`,
`USER`, `PYTHONHASHSEED`, `OPENBLAS_NUM_THREADS` and `EOS_*` of another shell, and
compares the bytes.

`exclude` lists regular expressions on a body that are replaced on both sides before the
comparison, each with its reason. A rule may add `check`:
`"absolute-path"` requires the value, decoded as JSON string content, to be an absolute
path without NUL. The cases exclude two things only: the process id that health,
restart and shutdown answer, and the installation folder of the package in front of
`/data/profile/battery` in the answer for an unknown profile (the kind and the suffix
are compared).

### The set-up contract

A server under test starts with these variables and, of the client's own environment,
only `PATH`, `HOME`, `TMPDIR` and `NUMBA_CACHE_DIR` (`replay.PROCESS_VARIABLES`): an
`EOS_*` or `EOS_PARITY_FIXTURES` of the calling shell never reaches it.
`parity.rest.serve` passes the `EOS_*` variables of its caller on, so start it by hand
only from a clean environment (`env -i PATH="$PATH" HOME="$HOME" <variables> ...`).

| Variable | Meaning |
|---|---|
| `EOS_DIR`, `EOS_CONFIG_DIR` | The root folder of the case: data, output and configuration. |
| `EOS_PARITY_NOW` | The frozen wall clock, ISO 8601 with offset (`2026-09-16T08:20:30.123456+00:00`). |
| `EOS_PARITY_FIXTURES` | Optional. A JSON file with the list of fixtures: the only answers outgoing HTTP requests get; any other outgoing request fails as without a network. |
| `setup.environment` | Further variables of the case (`EOS_GENERAL__LATITUDE=45.5`), with `@EOS_PARITY_ROOT@` replaced. |
| `EOS_PARITY_CONTROL` | `1` in the `setup.environment` of a case that uses the control: the server offers the two routes below, before all of its own. |

The control is test-only; a server must not offer it without the variable.

- `PUT /__parity/clock` with the JSON body `{"now": "<ISO 8601 instant with offset>"}`
  (`application/json`) moves every frozen wall clock to that instant, where it stays. It
  answers 200 with `{"now": <the value>}` written anew as compact JSON, so only a request
  in that form, as the case sends it, comes back byte for byte. dateutil's parser keeps
  the year of the start. Backups keep the case instant as their modification time.
- `POST /__parity/step`, with an empty body, runs each enabled job of the retention
  manager once: in the order of registration, one after the other, each finished before
  the next. It is a deterministic stand-in for the periodic jobs, not the real first
  tick (above): every job runs, however little time has passed. The jobs, with the
  setting of their interval: `autosave_config` (`general.config_save_interval_sec`),
  `cache_clear` (`cache.cleanup_interval`), `save_measurements` and `save_predictions`
  (`database.autosave_interval_sec`), `compact_eos_database`
  (`database.compaction_interval_sec`), `manage_energy` (`ems.interval`). A job whose
  interval setting is `null` is skipped, and so is the supervision of EOSdash
  (`supervise_eosdash`, not part of the cases). A failing job is logged and the others
  run. It answers 200 with `{"ran": ["autosave_config", ...]}`, the names of the jobs
  run in order, a failed job as `"<name>: failed"`.

What a server under test must do besides, as the Python server under
`parity.rest.serve` does:

- The root is an absolute path, also the folder of data and output; the client
  compares the files in it while the server runs, so every write of a request is on
  disk before its answer ends. Only after a request that ends the server (restart,
  shutdown) it compares once, when the process has ended: with the files recorded for
  that request together with those of the shutdown, which count for a file in both. A
  server may therefore save before or after that answer.
- It listens only once its start (the lifespan: the configuration file, a migration)
  is done: the client compares the start files as soon as the port accepts. The port
  is the one the client chose; it may lie outside the range EOS accepts in its
  settings, which keep 8503.
- The process the client started is the server and ends on `SIGTERM` and after a shutdown
  (exit status 0, or by the signal), and after a restart by itself with status 0.
- The clock: the process runs with `TZ=UTC`; answers in the configured zone
  (`general.timezone`, from the location) come from the settings, not the process.
- Ids: per process, a counter for each kind starts at 1: `plan-instruction` and
  `absence`. The n-th id is the UUID of the first 16 bytes of the SHA-256 of the ASCII
  text `eos-parity/<kind>/<n>`, with the version (4) and variant bits of RFC 4122 set.
  A plan instruction id is `<resource>@<uuid>` (`bat1@9b0b0027-5d4a-4c6b-a0a5-f5ffb4b05a88`
  is the first), an absence id the first 12 hex digits of the UUID (`8915dcd5efb9`),
  in answers and in validation errors alike. The seed `20261216` of Python's `random`
  and of temporary names shows in no answer.
- The version: `general.version` is the version string of the reference package,
  `0.4.2.dev2612280362093933` in the cases; only after a configuration file that is
  no JSON (`c/unreadable`) is it `null`.
- Fixtures: an entry with `"error": "connection"` fails the request as without a
  network; an entry answers every request with its method and URL (it is not used up);
  `body` is a UTF-8 string sent as is.

The base URL of the replay is `http://host:port`; its scheme and any path are ignored.

The server must hold the pins above: no periodic jobs between requests, no
configuration from outside the root, deterministic ids as the cases show, a restart that
leaves no second server behind. It answers the version string of the reference
(`general.version`, above). The client sends the recorded
`host` header (`localhost:8503`, and `evil.example` in the one exchange of `a/docs`
about an untrusted host) whatever the port, and the configuration keeps the
default `server.port` 8503: the port the server listens on shows in no answer.

### Replaying

Per case the client takes a free port and a new root (below `TMPDIR`), writes the files
of the case, starts the server, waits until the port accepts connections and compares
the files the server wrote at its start. Every request goes out as recorded: method,
target, headers in their order, body bytes, on a new connection. An answer must have the
recorded status, the recorded headers (names without case, order free, each header as
often as recorded, transport headers ignored), a `content-length` that is the length of
its body, and the recorded body after the exclusions; the watched files must change as
recorded. An excluded part must still have its form (each rule names it `value`: the
process id a positive JSON integer, the installation folder an absolute path without NUL), and one
rule must give the same value in every answer of a case. At the end the client sends
`SIGTERM` (unless the last request ended the server) and compares the files written at
the end. A server that a restart ended must exit with status 0; one ended by a shutdown or
`SIGTERM` with 0 or by the signal (`-15`, or `143` through a shell). A server that ended before the
end, or with another status, fails the case; a failed case ends with the number of
requests attempted (a request counts once the client tried to send it, also when no
server was listening). Outgoing requests are not compared: a server on a port does not report
them.
