# Porting rules: Python, numpy and numba to Rust

The Rust code must return the bits of the Python reference. Most float arithmetic
translates one to one: `+ - * /`, comparisons and `sqrt` are the same IEEE 754
operations in both languages. This file lists what does **not** translate one to one,
with the Rust form to use. Each rule was checked against the reference (commit
`4b3ac889`, Python 3.13, numpy 2.4.6, numba 0.68.1, x86-64, glibc 2.43); the golden
case that proves it is named in the last column and lives in `parity/golden/numeric/`.

`cargo clippy` rejects the Rust methods marked **(denied)** in every crate
(`rust/clippy.toml`).

## First: which code are you porting?

The same Python text has three meanings. Find out which one applies before porting a
line.

| The code runs | How to tell | Semantics |
|---|---|---|
| compiled by numba | inside a function with `@njit` (`devices/models/jit.py`), or called from one | "njit" below |
| as Python on `float` and `int` | plain Python outside `@njit` | "Python" below |
| as numpy on arrays and numpy scalars | `np.` functions, array operators, and **the elements of an array** (`a[i]` is `np.float64`, not `float`) | "numpy" below |

The three differ in division by zero, `sum`, `max`/`min`, `int()` and `**`. A compiled
function run as plain Python (`.py_func`, `NUMBA_DISABLE_JIT`) follows the Python or
numpy rules instead: only the compiled behaviour is the reference.

## Scalars

| Python | Do not write | Rust form | Why | Case |
|---|---|---|---|---|
| `min(a, b)`, `max(a, b)` (Python and njit) | `a.min(b)`, `a.max(b)` (denied) | `py::min(a, b)`, `py::max(a, b)`, arguments in the order of the source | Python returns `a` unless `b` is smaller (greater). With a NaN the result is `a`, whichever of the two the NaN is; of `0.0` and `-0.0` it is `a`. Rust's methods ignore NaN and order. `max(x, 0.0)` and `max(0.0, x)` differ for NaN and `-0.0`. With three or more arguments fold from the left. | `njit_min_max`, `python_min_max` |
| `a / b` (Python and njit) | `a / b` where `b` can be 0 | `py::true_div(a, b)?` | Raises `ZeroDivisionError` for a divisor of `±0.0`, also in compiled code. The error must travel up to where Python handles it. Where the source rules 0 out right before (`x / y if y > 0 else ...`), plain `/` is the same. | `njit_true_div`, `python_true_div` |
| `a / b` (numpy scalars and arrays) | `py::true_div` | `a / b` | numpy gives `inf` or NaN and a warning, no exception. | `numpy_true_div` |
| `a // b`, `a % b` of ints | `/`, `%`, `div_euclid`, `rem_euclid` (denied) | `py::floor_div_int`, `py::modulo_int` | Python rounds the quotient down and the remainder has the sign of the divisor. Rust truncates; the Euclid methods differ for negative divisors. Zero divisor raises. | `*_floor_div_mod_int` |
| `a // b`, `a % b` of floats, `divmod` | `(a / b).floor()`, `%`, `rem_euclid` (denied) | `py::floor_div`, `py::modulo` | Python computes both from `fmod`, so `a // b` is not `floor(a / b)` when the division rounds (`1.0 // 0.1` is `9.0`). Zero divisor raises. Used in `optimization/planner.py:128`, `devices/appliancescheduling.py:93`. | `*_floor_div_mod_float` |
| `int(x)` (Python) | `x as i64` | `py::int(x)` (`None` where Python raises or needs more than 64 bits) | Truncates towards zero. Python raises for NaN and infinity; `as` returns 0 or saturates. | `python_int` |
| `int(x)` (njit) | `x as i64` | `py::njit_int(x)` | Compiled code does not raise: NaN, infinity and values outside 64 bits give `i64::MIN` on x86-64 (the result of the processor instruction; another value on aarch64). | `njit_int` |
| `round(x)` | `x.round()` (denied) | `py::round(x)` | Halves go to the even neighbour (`round(2.5)` is 2); the result is an int. | `python_round` |
| `round(x, n)` | `(x * 10^n).round() / 10^n` | `py::round_digits(x, n)` | Python rounds the exact decimal expansion of the float. Used with 3, 6 and 10 digits (`optimization/search/settings.py:77`). | `python_round_digits` |
| `x ** y` of Python floats | `x.powf(y)`, `x.powi(n)` (both denied), `x * x` | `py::pow(x, y)` | It is `pow()` of the C library, also for `2` and `0.5`: `x ** 2` is not `x * x` for about 1 value in 1000. Rust's optimizer turns `powf(2.0)` into `x * x` and `powf(0.5)` into `sqrt`, so the bits would depend on the build profile. Python raises on overflow and for `0.0 ** -1`. Not used in compiled code today; `prediction/pvakkuadaptresponse.py:285`. | `python_pow`, `python_pow_raises` |
| `x ** 2`, `x ** 0.5`, `x ** -1` of numpy arrays | `py::pow` | `x * x`, `x.sqrt()`, `1.0 / x` | numpy has own loops for these exponents. Other exponents are `pow()`. | `numpy_pow` |
| `a * b + c` | `a.mul_add(b, c)` (denied) | `a * b + c` | Neither Python nor numba (without `fastmath`, as `jit.py` compiles) fuses the two operations. | inverter cases |
| `if x:` on a float, `not x` | | `x != 0.0`, `x == 0.0` | NaN is true, `-0.0` is false. | |
| `a < b < c` | | `a < b && b < c` | | |
| `not (a > b)` | `a <= b` | `!(a > b)` | They differ when one side is NaN. Keep the comparison and the negation of the source; do not simplify, swap sides or merge branches. | inverter cases |
| `x != x`, `math.isnan`, `np.isnan` | | `x.is_nan()` | | |
| `abs(x)`, `-x`, `math.sqrt`, `math.isinf`, `math.floor`, `math.ceil` | | `x.abs()`, `-x`, `x.sqrt()`, `x.is_infinite()`, `x.floor()`, `x.ceil()` | Exact in both. In compiled code `math.sqrt(-1.0)` is NaN; in Python it raises. | `libm/sqrt` |

## Sums and other reductions

The order of a float sum decides its last bits, and the reference uses four orders.

| Python | Rust form | Order | Case |
|---|---|---|---|
| `np.sum(a)`, `a.sum()`, `np.mean(a)` of one dimension, **outside** compiled code | `np::sum`, `np::mean` | Pairwise: eight running sums up to 128 values, above that halves. Starts at `0.0`, so the sum of `[-0.0]` is `0.0`. `np.mean` is the sum divided by the length (`objective.py:436`). | `numpy_sum`, `numpy_mean` |
| `a.sum(axis=-1)` of two dimensions in C order | `np::sum_axis1` | Pairwise in each row (`objective.py:1090`). | `numpy_sum_axis` |
| `a.sum(axis=0)` of two dimensions in C order | `np::sum_axis0` | Row by row from the first one, each column from left to right (`kernel/simulate.py:253`). With one column: pairwise. An array in Fortran order (a transposed one) gives other bits: check the layout in the source. | `numpy_sum_axis` |
| `a.sum()`, `np.sum(a)` **inside** compiled code; a `for` loop with `+=` | `njit::sum`, or the loop | Left to right from `0.0`. numba's sum is not numpy's. | `njit_array_sum` |
| `sum(iterable)` of Python floats | `py::sum` | Left to right with a correction term (Neumaier, since Python 3.12): `sum([0.1] * 10)` is `1.0` (`optimization/terminalvalue.py:207`). | `python_sum` |
| `sum(a)` over an array or over numpy scalars | `njit::sum` | Left to right, no correction. Which of the two a call site uses depends on the type of its items: find out in the reference (`terminalvalue.py:218`). | `python_sum_numpy_scalars` |
| `values.iter().sum()` in Rust | avoid for floats | Left to right from `-0.0`: differs from all of the above for no values and for `[-0.0]`. | |
| `a.max()`, `a.min()` inside compiled code | `njit::max`, `njit::min` | NaN if there is one, else the **first** of equal values (`objective.py:523`). | `njit_array_max_min` |
| `a.max()`, `np.max(a)`, `np.min(a)` outside compiled code | `np::max`, `np::min` | NaN if there is one, else the **last** of zeros of different sign. | `numpy_max_min` |
| `np.maximum(a, b)`, `np.minimum(a, b)` | `np::maximum`, `np::minimum` | NaN if either is NaN. Of zeros of different sign: `b`, the opposite of Python's `max`. | `numpy_maximum_minimum` |

The sign of a zero that `np.max`, `np.maximum` and their counterparts return is not
defined by numpy; it is what the vector instructions of the processor return. The cases
were recorded with AVX2. It is the least certain entry of this file, see "Platform".

## numpy functions

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `np.interp(x, xp, fp)` | `np::interp` | Finds the largest `j` with `xp[j] <= x` and returns `fp[j]` exactly at a knot, else `slope * (x - xp[j]) + fp[j]` with `slope = (fp[j+1] - fp[j]) / (xp[j+1] - xp[j])`. Constant outside the points. A NaN result is computed again from the other end. With one point the result is `fp[0]` even for a NaN `x`. Repeated `xp`: the last value counts at the point. | `numpy_interp` |
| `np.clip(x, lo, hi)` | `np::clip`, not `x.clamp(lo, hi)` (denied) | `lo` if `x < lo`, then `hi` if the result is `> hi`. NaN stays NaN, a NaN bound gives NaN, `-0.0` is kept, reversed bounds give `hi` (`clamp` panics). | `numpy_clip`, `numpy_clip_scalar` |
| `np.linspace(a, b, n)` | `np::linspace` | `i * step + a` with `step = (b - a) / (n - 1)`, and the last value is `b` itself. Not `a + i * step` accumulated, and the formula can miss `b` by an ulp. | `numpy_linspace` |
| `np.argsort(a, kind="stable")`, `kind="mergesort"`, also in compiled code | `np::argsort_stable` | Equal values keep their order, zeros of both signs are equal, NaN last (`objective.py:452`, `search/warmstart.py:148`). Never `total_cmp`: it orders `-0.0` before `0.0`. An argsort without `kind` is not stable; none is used today. | `numpy_argsort_stable`, `njit_argsort_mergesort` |

Probed on the reference, but without Rust form and golden case yet. Add both in
`eos-numeric` with the first port that needs one:

- `np.searchsorted(a, x, side="right")`: the first index whose value is greater than
  `x`; `side="left"`: the first that is not less. A NaN `x` gives `len(a)`:
  `partition_point(|v| v <= x)` would give 0.
- `np.argmin`, `np.argmax`: the first occurrence. With a NaN: the index of the first
  NaN. Zeros of both signs are equal.
- `np.unique`: sorted, NaNs merged into one at the end. Of `0.0` and `-0.0` one
  survives, and which one belongs to numpy's sort.
- `np.median`: the middle value or `(a + b) / 2` of the two middle values, computed as a
  mean: the median of `[-0.0]` is `0.0`. NaN if there is one.
- `np.rint`: halves to even, keeps the sign of zero (`round_ties_even`).

## Integers

- Python ints do not overflow, Rust's do (panic in a debug build, wrap in a release
  build). In compiled code an `int64` wraps silently, and `abs(i64::MIN)` is `i64::MIN`.
  Use `i64` for ints of the reference and plain operators: the planning values (slots,
  indices, counts, seconds) are far from the limit, and a panic then shows a bug. Use
  `wrapping_*` only where the reference demonstrably wraps.
- numba types a mixed `min(int, float)` or `int + float` as float. Convert with
  `as f64` where the source mixes them.
- `bool` counts as 0 and 1 in Python arithmetic (`sum(flag for ...)`).
- Negative indices count from the end in Python. `NdArray` and slices take `usize`:
  translate `a[-1]` to `a[len - 1]` at the place, and check where an index can become
  negative by a subtraction. In compiled code an index outside the array is **not
  checked** (no `boundscheck`): it reads other memory. If the reference relies on an
  index being in range, Rust panics where Python returned garbage; that is a bug of the
  reference to report, not to port.

## Arrays: shape, copies and views

- `NdArray<T>` is dense and row-major (C order), like the arrays the kernels get through
  `np.ascontiguousarray`. Index with `a[[row, column]]`.
- **Basic slices are views**: `row = a[i]`, `a[:, j]`, `a[2:5]` share the memory of `a`,
  and writing through them changes `a`. In Rust take a slice of `as_slice()` /
  `as_mut_slice()` for a row; for a column index the elements.
- **Index arrays and masks copy**: `a[mask]`, `a[indices]`, `a[cut].sum(axis=0)`
  (`search/actions.py:185`). So do `a.copy()`, `np.array(a)` and arithmetic (`a + b`).
  `np.asarray(a)` and `np.ascontiguousarray(a)` copy only if type or layout must change.
- **`x += y` on an array changes it in place**, and with it every view and every caller
  that holds the array. `x = x + y` makes a new array. Port the difference: `&mut` for
  the first, a new `Vec` for the second.
- Functions that fill an argument (`out`) are ported with `&mut [f64]`. Record the
  argument before and after (`after` of the golden case, see `appliance_load_wh`).
- Broadcasting (`values[:, None] - levels[None, :]`, `array * scalar`) becomes explicit
  loops. Keep the element order of the result (row-major) and the operand order of each
  element operation. Reductions over a broadcast result follow the rules above.
- `np.zeros`, `np.empty`, `np.full`: `NdArray::filled`. `np.empty` holds old memory in
  Python; the reference must write every element before reading it.
- Element types: a `float32` or `int32` array computes in that type. All arrays of the
  kernels are `float64`, `int64` and `bool`; check with `dtype` where an array comes from
  pandas or JSON.

## Math functions and the platform

| Function | In compiled code of `src/` | Rust | Bit-identical to the reference on this machine |
|---|---|---|---|
| `sqrt` | yes (`math.sqrt`, the only one) | `f64::sqrt` | yes, and on every platform (IEEE 754) |
| `exp`, `log`, `sin`, `cos`, `tanh`, `pow` | no; in plain Python and numpy code (`math.exp` in `devices/models/thermal.py:309`, `math.log` in the heat pump, `np.exp`/`np.sin`/`np.cos` in the predictions) | `f64::exp`, `ln`, `sin`, `cos`, `tanh`, `py::pow` | yes for numba and for `math` (2048 points each, `parity/golden/libm`) |
| `np.tanh` | no | none | **no**: numpy's own vector code differs from the C library in 396 of 2048 points by 1 ulp |

- Rust's `f64` methods call the C library of the platform, like CPython and numba. They
  agree with the reference only while both use the same library: glibc 2.43 here.
  Another glibc version, musl (Alpine, static builds) or macOS can differ in the last
  bit of everything but `sqrt`. The kernels are safe, the code around them is not.
- numpy chooses loops by processor (SSE, AVX2, AVX512, NEON). For `exp`, `log`, `sin`,
  `cos` and `power` it matched the C library on this AVX2 machine; on AVX512 it uses
  other code. Record the predictions' cases on the machine type that is the reference
  and name it in the case (`reference.platform`).
- In compiled code, the math functions do not raise: `exp(1000.0)` is `inf`, `log(-1.0)`
  NaN, `pow(0.0, -1.0)` `inf`. `math.` functions in plain Python raise `OverflowError` or
  `ValueError` there.
- Neither the reference (`njit` without `fastmath`) nor rustc fuses, reorders or
  vectorizes float operations in a way that changes results, at any optimization level.
  Keep it that way: no `mul_add`, no fast-math intrinsics (`fadd_fast`, the `algebraic_*`
  methods).

## Random numbers

`np.random.default_rng(seed)` with `standard_normal` (`optimization/search/warmstart.py:126`)
is the only generator in the planning code. It is not ported yet. A port needs numpy's
`SeedSequence` (the seed is hashed, not used as state), the PCG64 generator and numpy's
ziggurat for the normal distribution with its tables; other crates' normal
distributions give other numbers. The ziggurat calls `log1p` and `exp` of the C library
for some draws (as numpy's `distributions.c` reads; not checked here), so the platform
note above applies. Record the stream itself as a golden case first, then the code
that uses it.

## Order of evaluation

- Keep every expression as written: operand order, parentheses, and intermediate
  variables. `a * b / c`, `a * (b / c)` and `a / c * b` differ in the last bit, and so do
  `a + b + c` and `a + (b + c)`. Rust evaluates `a + b + c` from the left like Python.
- Do not replace a division by a multiplication with the reciprocal: `x / 3.0` is not
  `x * (1.0 / 3.0)`. (Only powers of two are safe: `x / 2.0` is `x * 0.5`.)
- Do not hoist, merge or reorder terms "for clarity". Refactor only between whole
  statements.
- Dicts keep insertion order. A set of strings has another order in every Python process
  (the recorder pins `PYTHONHASHSEED=0`), and the order of a set of ints or floats follows
  their hashes. Where the reference iterates a set, check that the order cannot reach a
  result (`search/actions.py:64` sorts the set first, which is the safe pattern).

## Proving a port

1. Record golden cases for every function (`parity/README.md`): each branch, rough
   numbers with full mantissas, sweeps as arrays.
2. Replay bit for bit with `eos-parity`. A tolerance needs a reason in the test.
3. Break the port on purpose (swap operands, `mul_add`, drop a branch) and see a case
   fail. Smooth inputs like `0.95` and `5000.0` hide most rounding differences.

## Gradient boosting (`eos-gbm`)

scikit-learn 1.9.1's `HistGradientBoostingRegressor` as
`prediction/elecpriceresidualloadcore.py` uses it. Each rule names the golden case that
fails without it. The cases are replayed bit for bit, with the rule of
`parity/README.md` for NaN: a NaN is compared as NaN without its sign and payload. Two
recorded NaN thresholds, of fits with infinite feature values
(`gbm/binning/find_binning_thresholds`, "infinite values, many", and
`gbm/regressor/branches`, "infinite feature values"), have another sign bit in the port.

- **Parameters before data.** `fit` checks its parameters first
  (`sklearn/base.py:_fit_context` calls `_validate_params`), in the alphabetical order of
  their Python names, and raises `InvalidParameterError` (a subclass of `ValueError` and
  `TypeError`) for the first one outside its range, even if the data is invalid as well. The
  float ranges reject NaN and infinity. The message ends with Python's `repr` of the value
  (`-1e-05`, `-0.0001`, `-9999999999999998.0`, `-1e+16`): Rust's `{}` and `{:e}` do not
  write it (`gbm/regressor/branches`, "learning_rate …", "all five invalid: …",
  "max_iter 0 and no rows").

- **Float32 gradients, float64 sums.** The gradient of a sample is `(raw - y) as f32`; the
  histograms add these in float64, in the order of the samples of the node (a split keeps
  that order in both children). Such a sum is exact while its terms span fewer than
  `29 - log2(count)` binary orders of magnitude, which hides a wrong order in most data:
  only `gbm/regressor/branches`, "gradient sums round: …", notices a reversed order, a
  left-to-right sum at the root, or the wrong child taking the difference of histograms.
- **Three kinds of sum at one node.** The root takes its gradient sum from the 256 bins of
  the histogram of feature 0 with numpy's pairwise sum (`np::sum`); the scans of a split
  add bin after bin from the left (and from the right, if the feature has missing
  values); the gradient sum of the right child of a split is `node - left`, also when
  the scan from the right found the split. The hessian sum is the number of samples
  (constant hessian of 1).
- **The larger child is a difference.** The histograms of the child with fewer samples
  are built from its samples, those of the other one are `parent - sibling`; with equal
  sizes the right child is built ("gradient sums round: children of equal size").
- **Ties.** A gain replaces the best one only if it is greater (`>`): the first bin, the
  scan from the left before the one from the right, and the first feature win
  ("ties of gains …"). Nodes wait for their split in Python's `heapq` with
  `__lt__ = gain >`; which of several nodes of equal gain is split before the limit of
  leaves ends the tree is the order of `heapq`'s `_siftdown` and `_siftup`, ported
  literally ("nodes of equal gain at the limit of N leaves"). A binary heap of another
  library gives other trees.
- **`np.percentile(method="averaged_inverted_cdf")`.** The position is `n * q - 1` with
  `q = percentile / 100`, and its neighbours are found with `floor`. A whole position
  gives numpy's `_lerp` with weight 0.5, which is `b - (b - a) * 0.5` and not
  `(a + b) / 2`; the two forms agree for neighbours of similar size, that is for nearly
  all sorted data (`gbm/binning/find_binning_thresholds`, "510 values of 255
  magnitudes: whole positions", tells them apart). Any other position gives
  `b - (b - a) * 0`: the next value `b`, unless the difference overflows to infinity,
  then NaN ("one infinite value: a NaN threshold stays first"). Midpoints of at most 255
  distinct values are `(a + b) / 2`, not `a / 2 + b / 2` (`gbm/regressor/branches`,
  "midpoint of two values: …"), and the binary search of the bins takes the lower middle
  `left + (right - left - 1) / 2`, which matters next to a NaN threshold ("binary search
  over a NaN threshold").
- **Legacy `RandomState`.** `np.random.RandomState(seed)` is MT19937 seeded by Knuth's
  linear generator; `randint` and `choice(replace=True)` mask 32-bit draws for a range of
  at most 32 bits and reject those above the limit, a larger range takes 64-bit draws
  (two 32-bit draws, the first one high); a range of one value draws nothing
  (`gbm/random/choice`, `choice_above_2_63`). Every fit draws two seeds from
  `RandomState(random_state)` below `2^32 - 1` (`gbm/random/random_seed`; the four last
  seeds draw `2^32 - 1` first, which is rejected); the first one seeds the draw of
  200 000 rows with replacement for the thresholds, which changes the result only for
  more than 200 000 rows (`gbm/binning/bin_mapper`, "200 001 rows: a sample";
  `gbm/regressor/random_state`), the second one the feature subsampling, which the
  reference does not use. This is not `np.random.default_rng`.
- **Signed zeros.** The values of leaves keep the sign of zero (`-0.0 / n`), and the
  baseline is added to `0.0` first, so that a prediction of `-0.0 + -0.0` is `0.0`
  (`gbm/regressor/branches`, "sign of zero: 0.0 + baseline in predict"). A threshold of
  a column of negative zeros is `-0.0` ("thresholds of negative zero"). The sign of a
  threshold that is zero comes from numpy's unstable sort when a column holds `0.0` and
  `-0.0` and is not reproduced; it compares the same, and no prediction depends on it.
  The golden cases hold zeros of one sign per column.
- **Column names.** The model keeps none. The reference fits on a data frame, and
  scikit-learn rejects a frame to predict whose column names differ from the fitted ones
  or come in another order. The port checks the number of columns only: the caller must
  build the columns in the same order for `fit` and `predict`.
- **Not ported yet: joblib.** The reference saves the fitted monthly Stage A models with
  `joblib.dump` and loads them with `joblib.load`
  (`prediction/elecpriceresidualloadengine.py`). That belongs to a later package.
- **Threads.** The reference gives the same bits with 1, 2, 3, 4, 8 and 16 OpenMP
  threads (checked on fits with and without monotonic constraints): features are
  summed in parallel, each on its own histogram, and the samples of a node are split in
  chunks that are joined in order.
- **Only `+ - * /`, `floor` and comparisons.** All are exact IEEE 754 operations; no
  function of the C library that rounds is called, so the platform note above does not
  apply to this crate.
