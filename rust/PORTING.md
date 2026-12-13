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

The three differ in division (results for large ints, and the message of every
`ZeroDivisionError`, `divmod` included), `sum`, `max`/`min`, `int()`, `round()`,
`math.floor`/`ceil`, `**` and `np.clip`. A compiled function run as plain Python (`.py_func`,
`NUMBA_DISABLE_JIT`) follows the Python or numpy rules instead: only the compiled
behaviour is the reference.

The helpers are sorted the same way: `eos_numeric::py` (Python), `eos_numeric::njit`
(compiled code), `eos_numeric::np` (numpy) and `eos_numeric::math` (the `math` module
of Python, with its exceptions).

An exception is part of the behaviour: a golden case records its class **and its
message**, and the replay compares both. The errors of the helpers carry the message
of the operation (`PyException`), so return the error of the helper that matches the
runtime of the source line.

## Scalars

| Python | Do not write | Rust form | Why | Case |
|---|---|---|---|---|
| `min(a, b)`, `max(a, b)` (Python and njit) | `a.min(b)`, `a.max(b)` (denied) | `py::min(a, b)`, `py::max(a, b)`, arguments in the order of the source | Python returns `a` unless `b` is smaller (greater). With a NaN the result is `a`, whichever of the two the NaN is; of `0.0` and `-0.0` it is `a`. Rust's methods ignore NaN and order. `max(x, 0.0)` and `max(0.0, x)` differ for NaN and `-0.0`. With three or more arguments fold from the left. | `njit_min_max`, `python_min_max` |
| `a / b` of Python floats | `a / b` where `b` can be 0 | `py::true_div(a, b)?` | Raises `ZeroDivisionError("float division by zero")` for a divisor of `±0.0`. The error must travel up to where Python handles it. Where the source rules 0 out right before (`x / y if y > 0 else ...`), plain `/` is the same. | `python_true_div`, `python_zero_division` |
| `a / b` of floats (njit) | `py::true_div` | `njit::true_div(a, b)?` | Same results, but the message is `division by zero`. | `njit_true_div`, `njit_zero_division` |
| `a / b` of ints | `a as f64 / b as f64` for Python | `py::true_div_int(a, b)?`, `njit::true_div_int(a, b)?` | Python rounds the exact quotient once: `9007199254740993 / 3` is `3002399751580331.0`. Compiled code divides the two ints as floats: `3002399751580330.5`. The same below 2^53. Both raise `division by zero`. | `python_zero_division`, `njit_zero_division` |
| `a / b` (numpy scalars and arrays) | `py::true_div` | `a / b` | numpy gives `inf` or NaN and a warning, no exception. | `numpy_true_div` |
| `a // b`, `a % b` of ints | `/`, `%`, `div_euclid`, `rem_euclid` (denied) | `py::floor_div_int`, `py::modulo_int`; njit: `njit::floor_div_int`, `njit::modulo_int` | Python rounds the quotient down and the remainder has the sign of the divisor. Rust truncates; the Euclid methods differ for negative divisors. A zero divisor raises: Python `integer division or modulo by zero` (`//`) and `integer modulo by zero` (`%`), compiled code `integer division by zero` and `integer modulo by zero`. `(-2**63) // -1` is `2**63` in Python (`py::floor_div_int` panics: no `i64` holds it) and **0** in compiled code. | `*_floor_div_mod_int`, `*_zero_division` |
| `a // b`, `a % b` of floats | `(a / b).floor()`, `%`, `rem_euclid` (denied) | `py::floor_div`, `py::modulo`; njit: `njit::floor_div`, `njit::modulo` | Both are computed from `fmod`, so `a // b` is not `floor(a / b)` when the division rounds (`1.0 // 0.1` is `9.0`). A zero divisor raises: Python `float floor division by zero` and `float modulo by zero`, compiled code `division by zero` and `modulo by zero`. Used in `optimization/planner.py:128`, `devices/appliancescheduling.py:93`. | `*_floor_div_mod_float`, `*_zero_division` |
| `divmod(a, b)` | `(py::floor_div(a, b)?, py::modulo(a, b)?)` | `py::divmod`, `py::divmod_int`; njit: `njit::divmod`, `njit::divmod_int` | The results of `//` and `%`, but a zero divisor has **messages of its own**: Python `float divmod()` for floats and `integer division or modulo by zero` for ints, compiled code `modulo by zero` for floats and `integer divmod by zero` for ints. `divmod(-2**63, -1)` is `(0, 0)` in compiled code. numpy scalars do not raise. With **two NaN operands** the helpers return another NaN than compiled code, see below the table. Used in plain Python: `utils/datetimeutil.py:1154`, `optimization/solution.py:192`, `prediction/elecpriceresidualloadcore.py:278`. | `python_divmod`, `njit_divmod` |
| `int(x)` (Python) | `x as i64` | `py::int(x)` (`None` where Python raises or needs more than 64 bits) | Truncates towards zero. Python raises for NaN and infinity; `as` returns 0 or saturates. | `python_int` |
| `int(x)` (njit) | `x as i64` | `njit::int(x)` (also `py::njit_int`) | Compiled code does not raise: NaN, infinity and values outside 64 bits give `i64::MIN` on x86-64 (the result of the processor instruction; another value on aarch64). | `njit_int` |
| `round(x)` | `x.round()` (denied) | `py::round(x)` (`None` where Python raises); njit: `njit::round(x)` | Halves go to the even neighbour (`round(2.5)` is 2); the result is an int. Compiled code returns `i64::MIN` for NaN, infinity and values outside 64 bits. | `python_round`, `njit_round` |
| `round(x, n)` of a Python float | `(x * 10^n).round() / 10^n` | `py::round_ndigits(x, n)?`; `py::round_digits(x, n)` for `n >= 0` | Python rounds the exact decimal expansion of the float: `round(2.675, 2)` is `2.67`. Any `n`: above 323 digits the value itself, below -308 a zero with the sign of `x`, negative `n` rounds to tens (`OverflowError("rounded value too large to represent")` if that exceeds the largest float). Used with 3, 6 and 10 digits (`optimization/search/settings.py:77`). | `python_round_digits`, `python_round_raises` |
| `round(x, n)` (njit) | `py::round_digits` | `njit::round_digits(x, n)` | Compiled code scales by `10^n`, rounds to the nearest int (halves to even) and scales back: `round(2.675, 2)` is `2.68`. Above 22 digits it scales in two steps; a scaled value that overflows returns `x`. The digit count `-2**63` raises `OverflowError("")` for a finite `x`; `round_digits` panics there, see "Exponents and digit counts at the limits". | `njit_round_digits` |
| `np.round(a, n)`, `a.round(n)`, `round(np.float64, n)` | `py::round_digits` | `np::round_digits(x, n)` | numpy also scales, rounds and scales back (`2.68`), with its own power of ten: exact up to `10^8`, a product of tens above. `n = 0` is `rint`. A scaled value that overflows gives NaN or infinity, not `x`. A digit count outside 32 bits raises `OverflowError`; `round_digits` panics with numpy's message, see "Exponents and digit counts at the limits". | `numpy_round_digits` |
| `x ** y` of Python floats | `x.powf(y)`, `x.powi(n)` (both denied), `x * x` | `py::pow_checked(x, y)?`; `py::pow(x, y)` where Python cannot raise | It is `pow()` of the C library, also for `2` and `0.5`: `x ** 2` is not `x * x` for about 1 value in 1000. Rust's optimizer turns `powf(2.0)` into `x * x` and `powf(0.5)` into `sqrt`, so the bits would depend on the build profile. Python raises `OverflowError` when a finite base gives infinity and `ZeroDivisionError("0.0 cannot be raised to a negative power")` for `0.0 ** -1` (but `0.0 ** -inf` is `inf`). A negative base with a fractional exponent is a complex number: `pow_checked` panics. `prediction/pvakkuadaptresponse.py:285`. | `python_pow`, `python_pow_raises` |
| `x ** y` of a numpy **scalar** (`a[i] ** 2`) | `x * x` | `py::pow(x, y)` | Like Python's `**` (`np.float64(96694.61021355557) ** 2` is `9349847644.351444`), without exceptions: overflow gives infinity and a warning. | `numpy_power_forms` |
| `a ** y`, `np.power(a, y)` where the exponent reaches numpy's loop **as a constant** | `py::pow` | `np::power(x, y)` | numpy has own loops for the exponents `2` (`x * x`: `9349847644.351446` for the value above), `0.5` (`sqrt`), `-1` (`1 / x`), `1` and `0`. Other exponents are `pow()`. Which exponents count as a constant: see "Which loop of `np.power` and `np.clip` runs" below. | `numpy_pow`, `numpy_power_forms`, `numpy_power_broadcast` |
| `np.power(a, b)` where the exponents reach the loop **as an array** | `np::power` | `py::pow(x, y)` per element | No own loops: `pow()` also where every exponent is 2. | `numpy_power_forms`, `numpy_power_broadcast` |
| `x ** n` (njit) with an int exponent | `py::pow` | `njit::pow_int(x, n)?` | Products by squaring, not `pow()`: `x ** 2` is `x * x`, `x ** 3` is `x * (x * x)`. A negative exponent divides `1.0` by the product and **raises** `ZeroDivisionError("division by zero")` if the product is 0 (`0.0 ** -1`, `1e-200 ** -2`). Above an exponent of 65536 it is `pow()`. The exponent `-2**63` raises `OverflowError("")` for every base; `pow_int` panics there, see "Exponents and digit counts at the limits". | `njit_pow_int`, `njit_pow_literals`, `njit_pow_raises` |
| `x ** y`, `math.pow(x, y)`, `np.power(x, y)` (njit) with a float exponent | `py::pow` for a constant exponent | `njit::pow_const(x, y)` if the compiler knows the exponent, else `py::pow(x, y)` | `pow()` without exceptions (`0.0 ** -1.0` is `inf`). For an exponent that the compiler knows (a constant at the operator, a module constant) it replaces **five** calls: `x ** 2.0` is `x * x`, `x ** 0.5` is the square root, `x ** -1.0` is `1.0 / x`, `x ** 1.0` is `x` itself (a signalling NaN stays one, where `pow()` makes it quiet), and `x ** 0.0` is `1.0` for every `x` (also a signalling NaN, where `pow()` returns NaN). Every other constant exponent is `pow()`, see "What the compiler does to `pow`". | `njit_pow_float_literals`, `njit_pow_float_literals_replaced`, `njit_pow_bits`, `njit_pow_one_then`, `libm/pow` |
| `c ** y`, `math.pow(c, y)`, `np.power(c, y)` (njit) with a float base the compiler knows | `py::pow` | `njit::pow_const_base(c, y)` | `1.0 ** y` is `1.0` (also for a signalling NaN), and a power of two from `2**-62` to `2**62` is `exp2(y * n)` of the C library: `2.0 ** y`, `4.0 ** y`, `0.5 ** y`. `0.5 ** y` is written as `exp2(-y)`, which turns the sign of a NaN around. Other bases are `pow()`: `10.0`, `e`, `3.0`, and `2**63`. | `njit_pow_float_bases`, `njit_pow_bits` |
| `a if a < b else b` (njit and Python) | `py::min(a, b)`, `a.min(b)` | `if a < b { a } else { b }` | The expression returns its **second** operand for equal values and when the comparison is unordered: `b` of zeros of different sign, `b` if either is NaN. `min(a, b)` returns `a` there. Keep the expression as written (`optimization/kernel/core.py:213`, `:457`, `:534`); the `min` with four arguments at `core.py:581` is the left fold of the first row. | `njit_select_smaller` |
| `a * b + c` | `a.mul_add(b, c)` (denied) | `a * b + c` | Neither Python nor numba (without `fastmath`, as `jit.py` compiles) fuses the two operations. | inverter cases |
| `if x:` on a float, `not x` | | `x != 0.0`, `x == 0.0` | NaN is true, `-0.0` is false. | |
| `a < b < c` | | `a < b && b < c` | | |
| `not (a > b)` | `a <= b` | `!(a > b)` | They differ when one side is NaN. Keep the comparison and the negation of the source; do not simplify, swap sides or merge branches. | inverter cases |
| `x != x`, `math.isnan`, `np.isnan` | | `x.is_nan()` | | |
| `abs(x)`, `-x`, `math.isinf`, `np.floor`, `np.ceil` | | `x.abs()`, `-x`, `x.is_infinite()`, `x.floor()`, `x.ceil()` | Exact in both, the result is a float. | |
| `math.floor(x)`, `math.ceil(x)` | `x.floor()` | `py::floor(x)?`, `py::ceil(x)?`; njit: `njit::floor(x)`, `njit::ceil(x)` | The result is an **int** (`math.floor(-0.0)` is `0`). Python raises `ValueError("cannot convert float NaN to integer")` and `OverflowError("cannot convert float infinity to integer")`; compiled code returns `i64::MIN` there and outside 64 bits. | `python_floor_ceil`, `python_floor_ceil_raises`, `njit_floor_ceil` |
| `math.sqrt`, `math.exp`, `math.log`, `math.sin`, `math.cos`, `math.tanh`, `math.pow` in plain Python | `x.sqrt()`, `x.exp()`, ... where the argument is not checked | `eos_numeric::math::sqrt(x)?`, ... | Python raises `ValueError("math domain error")` (`sqrt(-1.0)`, `log(0.0)`, `sin(inf)`) and `OverflowError("math range error")` (`exp(1000.0)`). In compiled code they do not raise: plain `x.sqrt()`, `x.exp()`. | `libm/*` (`math`, `math_error`) |

**The NaN of `divmod` with two NaN operands.** Sign and payload of a NaN are outside
the comparison of a golden case (`parity/README.md`), so no case shows this, and
`njit::divmod` is not made to follow it. Measured for 49 pairs of seven NaNs (both
signs, quiet and signalling, with payloads; signalling ones come back quiet):

- Python returns the NaN of `a` as quotient and as remainder, and so do `py::divmod`
  and `njit::divmod`.
- Compiled code returns the NaN of `a` as quotient and, as remainder, the NaN with the
  larger payload, the positive one if the payloads are equal (the choice of the x87
  remainder instruction). `divmod(-nan, nan)` is `(-nan, nan)` there and `(-nan, -nan)`
  in Python; 21 of the 49 pairs differ.

With one NaN operand the two agree. A port of compiled code that reads the sign or the
payload of such a remainder (`math.copysign(1.0, r)`, the bits) needs a golden case of
its own on those bits (`njit_pow_bits` is the pattern) and that choice of the
remainder.

**What the compiler does to `pow`.** numba compiles `**` with a float exponent,
`math.pow` and `np.power` of scalars to the same `pow` call, and LLVM replaces that call
where it knows one operand. Measured with numba 0.68.1 on a million inputs per form
(random bit patterns, wide and narrow magnitudes, subnormals, values near 1, infinities,
quiet and signalling NaNs), compared with `pow()` of glibc 2.43:

| Form | Compiled code computes | Inputs of a million where it is not `pow()` |
|---|---|---|
| `x ** 2.0` | `x * x` | 678 |
| `x ** 0.5` | `sqrt(x)`, with `inf` for `-inf` and `0.0` for `-0.0` | 450 |
| `x ** -1.0` | `1.0 / x` | 770 |
| `x ** 0.0`, `x ** -0.0` | `1.0` | the signalling NaNs |
| `x ** 1.0` | `x` | the signalling NaNs, which stay signalling (`pow()` returns them quiet). Every other input is equal, a NaN counted as equal to a NaN |
| `x ** c` for `c` in `-0.5`, `-2.0`, `1.5`, `2.5`, `3.0`, `-3.0`, `4.0`, `8.0`, `16.0`, `0.25`, `0.75`, `1 / 3` | `pow()` | 0 |
| `1.0 ** y` | `1.0` | the signalling NaNs |
| `(2**n) ** y` for `n` from -62 to 62 without 0 (`2.0`, `4.0`, `8.0`, `0.5`, `0.25`, ...) | `exp2(y * n)` of the C library; written as `exp2(y)` for `2.0` and as `exp2(-y)` for `0.5` | 856 for `2.0`, 674 for `4.0`, 76 630 for `8.0`, 877 for `0.5`, 651 for `0.25` |
| `c ** y` for `c` in `10.0`, `e`, `3.0`, `100.0`, `0.1`, `0.0`, `-2.0`, `2**63`, `2**-63`, `2**64` | `pow()` | 0 |
| `2.0 ** float(n)` of an int `n` | exact in every form | 0 |

The same holds for a module constant in place of the literal, and for `math.pow` and
`np.power` in place of `**`. An exponent or base in a variable that the compiler cannot
see through is `pow()`: `py::pow`. Whether it can see through is not visible in the
source (a default argument, a value of a closure): record a case of the function.
`njit::pow_const` and `njit::pow_const_base` compute the table; the golden cases hold
inputs searched for each replaced form (`njit_pow_float_literals` for squares and
roots, `njit_pow_float_literals_replaced` for the reciprocal and the signalling NaNs,
`njit_pow_float_bases` for the bases).

The counts of the table take a NaN for equal to every other NaN, like the comparison of
a golden case does. Two forms differ from `pow()` in **which** NaN they return, and one
of them changes a result that is not a NaN:

- `x ** 1.0` returns a signalling NaN as it is. `(x ** 1.0) ** y` with `y` in a variable
  hands it to `pow()`, and `pow()` of a signalling NaN and `0.0` is NaN, where that of a
  quiet NaN is `1.0` (`njit_pow_one_then`).
- `0.5 ** y` is `exp2(-y)`: for a NaN exponent the result has the other sign
  (`0.5 ** nan` is `0xfff8000000000000`). The other 122 replaced bases are a product
  with `n` (read in the compiler's output for every `n` from -64 to 64), which keeps the
  sign.

`njit_pow_bits` records the bits of the eight exponents and twelve bases of the other
cases for six NaNs (both signs, quiet and signalling, with a payload) as uint64, which
the comparison does not take for equal.

The compiled functions of the reference (`devices/models`, `optimization/kernel`,
`optimization/objective.py`, `optimization/search/dpkernel.py`,
`optimization/tailvalue.py`, `optimization/terminalvalue.py`) contain no `**`, no
`pow` and no `np.power` today: the rule waits for the first one. Outside compiled code
the reference has `2.0 ** array` (`prediction/presence.py:300`), which is `pow()` per
element in numpy and not `exp2` (0 of 200 000 exponents differ from `pow()`, 216 from
`exp2`), and `array ** 2` (`prediction/pvakkuadaptresponse.py:41`), which is `x * x`.

**Exponents and digit counts at the limits.** No call site of the reference passes an
int exponent or a digit count in a variable: there is no `**` in compiled code, every
`round(x, n)` has a literal `n` (1, 2, 3, 4, 6, 10), and `np.round` is not called. So
the helpers keep their signatures, and what Python raises at the limits is a panic:

| Python | Reference | Rust |
|---|---|---|
| `x ** n` (njit), `n = -2**63` | `OverflowError("")` for every `x` | `njit::pow_int` panics |
| `round(x, n)` (njit), `n = -2**63` | `OverflowError("")` for a finite `x`; `x` itself for NaN and infinity | `njit::round_digits` panics, and returns `x` for NaN and infinity |
| `np.round(x, n)`, `n > 2**31 - 1` | `OverflowError("signed integer is greater than maximum")` | `np::round_digits` panics with that message |
| `np.round(x, n)`, `n < -2**31` | `OverflowError("signed integer is less than minimum")` | `np::round_digits` panics with that message |
| `np.round(x, n)`, `n = 2**31 - 1` or `-2**31` | NaN (after seconds of computing) | NaN |

A port whose source passes such a value in a variable must return the exception: add a
checked form with an error type that implements `PyException`, and record the case.

**Which loop of `np.power` and `np.clip` runs.** Both functions have a fast loop for a
constant second operand (the exponent; both bounds of `np.clip`) and a general loop.
Which one runs depends on how the operand reaches the loop after broadcasting, not on
whether it is "a scalar or an array" in the source. Measured for one dimension:

| The exponent, or each bound, is | Loop |
|---|---|
| a Python float or int, a numpy scalar (`np.float64(2.0)`), an array without a dimension (`np.array(2.0)`) | constant: `np::power`, `np::clip` (also if the first operand is a scalar itself: `np.power(np.float64(x), 2.0)`, `np.clip(-0.0, 0.0, 1.0)`) |
| an array of one element next to a first operand of **more than one** (`np.power(np.array([x, x]), np.array([2.0]))`) | constant |
| a view that repeats one value (`np.broadcast_to(np.array([2.0]), a.shape)`) | constant |
| an array of the length of the first operand (`np.full(a.shape, 2.0)`) | general: `py::pow`, `np::clip_arrays` |
| an array of one element next to a first operand of **one** element (`np.power(np.array([x]), np.array([2.0]))`) | general |
| longer than the first operand, which is broadcast (`np.power(np.array([x]), np.array([2.0, 2.0]))`) | general |

For `np.clip` **both** bounds must be constant: `np.clip(a, 0.0, np.ones(n))` and
`np.clip(a, np.zeros(n), 1.0)` take the general loop (`[-0.0, -0.0]` clipped at `0.0`
gives `[0.0, 0.0]`), and so does `np.clip(a, 0.0, None)`, which is `np.maximum`. The
operator `**` of a numpy **scalar** is never numpy's loop (row above).

With two dimensions and an operand that is broadcast along one axis (a column `(r, 1)`
or a row `(1, c)` next to `(r, c)`) the loop depends on the shape, because numpy's
iterator decides by size whether it copies the operand into its buffer: a column
exponent next to `(2, 100)` takes the general loop and next to `(2, 5000)` the constant
one; column bounds of `np.clip` take the constant loop next to `(2, 3)` and the general
one next to `(3, 2)`. There is no rule to port: record a case with the shapes of the
call site. The reference never calls `np.power`, and its `np.clip` calls take both
loops: check the type of each bound at the call site. Python numbers and array elements
(`optimization/tailvalue.py:569`, numpy scalars) are constants; `np.clip(heat, 0.0,
unit.heat_limit_w)` in `devices/models/thermal.py:600` and
`optimization/search/heatplan.py:327` has an array as upper bound, so it is the general
loop: a `-0.0` becomes `0.0` there.

## Sums and other reductions

The order of a float sum decides its last bits, and the reference uses four orders.

| Python | Rust form | Order | Case |
|---|---|---|---|
| `np.sum(a)`, `a.sum()`, `np.mean(a)` of one dimension, **outside** compiled code | `np::sum`, `np::mean` | Pairwise: eight running sums up to 128 values, above that halves. Starts at `0.0`, so the sum of `[-0.0]` is `0.0`. `np.mean` is the sum divided by the length (`objective.py:436`). Also for a view of one dimension with a step, and for an array of more dimensions that is contiguous (its memory as one dimension). | `numpy_sum`, `numpy_mean` |
| `a.sum()`, `a.mean()` **without an axis** of a float64 array of several dimensions in any other layout: Fortran order, a view with a step (`a[::2]`, `a[:, ::2]`), its transpose, `np.broadcast_to` | `np::sum_nd(&values, &strides)`, `np::mean_nd` (the elements in the order of the index and `a.strides`); not `np::sum` of the elements in the order of the index | numpy walks the **memory**, not the index: the axis with the smallest stride innermost, and axes that one stride walks joined into one (`a[:, ::2]` of 3 x 10000: after 5000 columns, 16 bytes apart, the stride arrives at the next row). The stride of an axis of one element is not read. **One stride left:** `np::sum` of the elements in memory order. For a view in C order that is the order of the index and the sum of a copy; for Fortran order it is another order and another sum. **Several strides left** (a gap between the rows, a transposed view of such, a broadcast row): with rows of up to 4096 values (the innermost axis that is left) numpy copies whole rows into its buffer of 8192 values and adds chunk by chunk; with longer rows it adds row by row. Both differ from the sum of a copy in the last bits. No elements: `0.0`, and the mean is NaN. | `numpy_sum_nd` |
| `a.sum(axis=-1)` of two dimensions in C order | `np::sum_axis1` | Pairwise in each row (`objective.py:1090`). | `numpy_sum_axis` |
| `a.sum(axis=0)` of two dimensions in C order | `np::sum_axis0` | Row by row from the first one, each column from left to right (`kernel/simulate.py:253`). With one column: pairwise. An array in Fortran order (a transposed one) gives other bits: check the layout in the source. | `numpy_sum_axis` |
| `a.sum(dtype=np.float64)`, `np.add.reduce(a, dtype=np.float64)` of a `float32` or int array; `np.mean(a)` of an int array | `np::sum_converted`, `np::mean_converted` (pass the values converted to `f64`) | In chunks of 8192 values (`np.getbufsize()`): each chunk pairwise like `np::sum`, the chunks from left to right from `0.0`. Up to 8192 values the same as `np::sum`. One dimension (also a view with a step), or several dimensions that are contiguous: all values in memory order. | `numpy_sum_converted`, `numpy_mean_converted` |
| the same **without an axis** of several dimensions that are **not contiguous** (a view with a step, its transpose, `np.broadcast_to`) | `np::sum_converted_nd(&values, &strides)`, `np::mean_converted_nd` (the converted elements in the order of the index and `a.strides`); not `np::sum_converted` of the elements | A chunk ends where a row or a block of rows ends: every second row of an array of 4095 columns is added in chunks of 8190 values, not of 8192. `np.zeros((6, 4095), np.float32)[::2]` with `2**60`, `-2**60` and `1` at the places 4276, 4506 and 4600 sums to `1.0`; its copy sums to `0.0`. | `numpy_sum_converted_nd` |
| the same with `axis=1` and `axis=0` of two dimensions in C order | `np::sum_axis1_converted`, `np::sum_axis0_converted` | Axis 1: each row in chunks that start again in every row. Axis 0: row by row like `np::sum_axis0` (the conversion changes nothing), but one column in chunks. | `numpy_sum_axis_converted` |
| `a.sum()`, `np.sum(a)` **inside** compiled code; a `for` loop with `+=` | `njit::sum`, or the loop | Left to right from `0.0`. numba's sum is not numpy's. | `njit_array_sum` |
| `sum(iterable)` of Python floats | `py::sum` | Left to right with a correction term (Neumaier, since Python 3.12): `sum([0.1] * 10)` is `1.0` (`optimization/terminalvalue.py:207`). | `python_sum` |
| `sum(a)` over an array or over numpy scalars | `njit::sum` | Left to right, no correction. Which of the two a call site uses depends on the type of its items: find out in the reference (`terminalvalue.py:218`). | `python_sum_numpy_scalars` |
| `values.iter().sum()` in Rust | avoid for floats | Left to right from `-0.0`: differs from all of the above for no values and for `[-0.0]`. | |
| `a.max()`, `a.min()` inside compiled code | `njit::max`, `njit::min` | NaN if there is one, else the **first** of equal values (`objective.py:523`). | `njit_array_max_min` |
| `a.max()`, `np.max(a)`, `np.min(a)` outside compiled code, values next to each other in memory | `np::max`, `np::min` | NaN if there is one. Else the value is the largest, but of zeros of different sign the one that numpy's vector code ends with, which depends on the **position** of the zeros, see below. | `numpy_max_min`, `numpy_max_min_prefixes` |
| the same of a view with a step (`a[::2].max()`) or of a column (`table[:, j].max()`) | `np::max_strided`, `np::min_strided` | Another loop of numpy with another result for the same values. | `numpy_max_min_strided` |
| `a.max(axis=1)`, `a.max(axis=0)`, `a.max()` of two dimensions in C order | `np::max_axis1`, `np::max_axis0`, `np::max(a.as_slice())` (and `min`) | Axis 1: each row like one dimension. Axis 0: the rows folded with `np.maximum` from the first one; with one column like one dimension. No axis: all values in memory order like one dimension. An array in Fortran order reduces like its transpose with the other axis. | `numpy_max_min_axis` |
| `np.maximum(a, b)`, `np.minimum(a, b)` | `np::maximum`, `np::minimum` | NaN if either is NaN. Of zeros of different sign: `b`, the opposite of Python's `max`. | `numpy_maximum_minimum` |

**How `np.max` picks a zero.** numpy does not define which of `0.0` and `-0.0` is the
maximum; the result is what its vector code computes
(`numpy/_core/src/umath/loops_minmax.dispatch.c.src` of numpy 2.4.6, here with AVX2:
four float64 per vector). With `op(a, b)` = `a` if `a` is NaN or `a > b`, else `b`
(which is `np.maximum`; `<` for the minimum):

- Values next to each other: four running results start as the first value. Blocks of
  32 values are eight vectors `v0..v7` that are combined as
  `op(op(op(v0, v1), op(v2, v3)), op(op(v4, v5), op(v6, v7)))` and then with the running
  results; after them single vectors of four values. The four results are reduced as
  `(r0 with r2) with (r1 with r3)`, and the remaining values follow one by one.
- With a step (a view, a column): one result starts as the first value; groups of
  eight values go into eight running results that are combined in pairs
  `((0, 1), (2, 3)), ((4, 5), (6, 7))`; the remaining values follow one by one.

So `np.max([0.0, -0.0])` is `-0.0`, and the same values at other positions or in a view
give the other zero. `np::max`, `np::min` and their `_strided` forms compute exactly
this; the cases hold every length from 1 to 200 with zeros of both signs and NaN at
random positions. The lane count belongs to the instruction set: a machine without
AVX2 (two per vector) or with AVX512 (eight) returns other zeros. The recorder writes
numpy's instruction sets into `reference.platform.simd` and refuses to record with
others.

**Sums through numpy's buffer.** `np::sum` is for float64 values in aligned memory and
native byte order, which numpy sums pairwise as a whole. Where it has to convert or
copy the input on the way, it reads it through a buffer of `np.getbufsize()` = 8192
elements and calls the pairwise loop once per chunk. Measured on the reference with
lengths around 8192 and its multiples (`a = np.zeros(9000); a[[5085, 7710, 8943]] =
[1e16, -1e16, 1.0]`: `a.sum()` is `0.0`, `a.astype(np.float32).sum(dtype=np.float64)`
is `1.0`):

| Input | Order |
|---|---|
| `float32` and `int64` with `dtype=np.float64`: `sum`, `np.sum`, `np.add.reduce`, `np.mean(a, dtype=np.float64)`; `np.mean` of an `int64` array | chunks of 8192, each pairwise, added from left to right from `0.0`: `np::sum_converted` |
| float64 in another byte order (`a.astype(">f8")`), or in unaligned memory (`np.frombuffer` with an odd offset) | the same chunks. A golden case cannot hold such an array (`parity/README.md`): convert it in the target and say so |
| two dimensions in C order, `axis=1` | per row, the chunks start again in every row: `np::sum_axis1_converted` |
| two dimensions in C order, `axis=0` | several columns: row by row for every column, as without a conversion. One column: chunks. `np::sum_axis0_converted` |
| several dimensions, no axis, one stride walks the memory: contiguous (C or Fortran order), or a step that arrives at the next row (`np.zeros((5, 6000))[:, ::2]`: 3000 columns, 16 bytes apart, rows 48000 bytes apart) | all values **in memory order** in chunks of 8192 (for Fortran order that is not the order of the index): `np::sum_converted` of the memory, or `np::sum_converted_nd` with the strides |
| several dimensions, no axis, several strides left after axes that one stride walks are joined (a gap between rows or columns, a transposed view of such, `np.broadcast_to`) | in the order of the memory, the chunks end with a row or a block of rows: `np::sum_converted_nd` with the strides |
| `where=mask` of float64 | each run of `True` pairwise, the runs from left to right; a run is not cut at 8192 |
| `where=mask` with a conversion | the runs, cut at every multiple of 8192 of the index |
| `cumsum` | from left to right, with and without a conversion |
| a view of **one** dimension with a step (`a[::2]`) of aligned float64 | pairwise as a whole: `np::sum` |
| a view of several dimensions with a step of aligned float64, no axis | first the axes that one stride walks are joined. One stride left (`a[:, ::2]` of 3 x 10000, strides 80000 and 16): pairwise as a whole, like one dimension. Several left (`a[::2]`), with rows of up to 4096 values (the innermost axis that is left): copied through the buffer in chunks of whole rows (three rows of 4095 values: chunks of 8190 and 4095). Longer rows: row by row. `np::sum_nd` with the strides |

Sums of exact values (bools, small ints, the `uint8` masks below) are the same in every
order, so they cannot show the chunks; neither did `float16` (its sums are exact in
float64 for all but extreme arrays): the rule is measured for `float32` and `int64`.
There is no Rust form for `where=` (the reference passes it to `np.divide` only): add
one with a golden case when a port needs it. The recorder refuses to record if
`np.getbufsize()` is not 8192 or `np.geterr()` is not numpy's default, before and after
every target.

**The ports are for plain, aligned arrays in native byte order.** Every rule of this
document about arrays is measured on such arrays, and a golden case can hold no other:
the recorder refuses an array whose memory is not aligned (`flags.aligned` false:
`np.frombuffer` at an odd offset, a field of a packed record), one in another byte
order, and an object of a subclass of `ndarray` (a masked array, `np.matrix`, a record
array). numpy treats the first two like an input it has to convert: it copies them
through its buffer, so `sum()` adds in chunks of 8192 (`np.ndarray((9000,), "f8",
bytearray(72001), 1)` with the values above sums to `1.0`, the aligned copy to `0.0`).
A subclass computes with its own methods (a masked sum leaves elements out). The
reference builds none of them: no `frombuffer`, `memmap`, `byteswap`, `np.ma` or
`np.matrix` in `src/akkudoktoreos`. If a port meets one (data from a file or a socket),
convert it in the target the way the reference code does before it computes
(`np.asarray`, `np.ascontiguousarray`, `astype`) and record what comes out.

## numpy functions

| Python | Do not write | Rust form | What to know | Case |
|---|---|---|---|---|
| `np.interp(x, xp, fp)` | | `np::interp` | Finds the largest `j` with `xp[j] <= x` and returns `fp[j]` exactly at a knot, else `slope * (x - xp[j]) + fp[j]` with `slope = (fp[j+1] - fp[j]) / (xp[j+1] - xp[j])`. Constant outside the points. A NaN result is computed again from the other end. With one point the result is `fp[0]` even for a NaN `x`. Repeated `xp`: the last value counts at the point. | `numpy_interp` |
| `np.interp(x, xp, fp)` where the points can be what numpy does not check (unsorted, repeated, NaN), where `x` is an array of such points, or where numpy's `ValueError` must be returned | `np::interp` (written for increasing points; it panics without points and for another number of values) | `np::interp_array` for an array `x`, `np::try_interp` for one number | A port of numpy's `arr_interp` with its own search for the interval (`binary_search_with_guess`), not a lookup of "the largest `j` with `xp[j] <= x`". For ascending points without NaN the two are the same: `fp[j]` exactly at a knot, else `slope * (x - xp[j]) + fp[j]` with `slope = (fp[j+1] - fp[j]) / (xp[j+1] - xp[j])`, constant outside the points, a NaN result computed again from the other end, with one point `fp[0]` even for a NaN `x`, and of repeated `xp` the last value. numpy checks neither the order nor NaN. Of the constructors of the reference, `StorageParams` checks neither for its efficiency curves, and `ThermalParams` refuses operating heats that descend (`[2, 1]`: `Operating points must ascend in heat and be nonnegative.`, `thermal.py:207`) but takes a NaN, which no comparison refuses (`[NaN, 1]` passes). For such points the result is what numpy's comparisons give in their order. Up to 4 points it searches from the left; from 5 points on it starts at the interval of the `x` before, so an array must be interpolated in one call and not value by value. The `ValueError`s are `array of sample points is empty` (looked at first, also with values) and `fp and xp are not of the same length.` (`np::InterpError`). | `numpy_interp`, `numpy_interp_any_points` ("unsorted efficiency curve of seven points": 101 values in one call differ from a call per value; with the four points of "unsorted efficiency curve" they do not), `models/storage/dense_curve` "seven points ..." |
| `np.clip(x, lo, hi)` where **both** bounds reach numpy's loop as constants, outside compiled code | `x.clamp(lo, hi)` (denied) | `np::clip` | `lo` if `x < lo`, then `hi` if the result is `> hi`. NaN stays NaN, a NaN bound gives NaN, `-0.0` is kept, reversed bounds give `hi` (`clamp` panics). Which bounds count as constants: "Which loop of `np.power` and `np.clip` runs" above. | `numpy_clip`, `numpy_clip_scalar`, `numpy_clip_broadcast` |
| `np.clip(x, lo, hi)` where a bound reaches the loop as an **array** | `np::clip` | `np::clip_arrays` per element | `np.minimum(np.maximum(x, lo), hi)`: of zeros of different sign the bound wins (`np.clip(np.array([-0.0, -0.0]), np.zeros(2), np.ones(2))` is `[0.0, 0.0]`, with constant bounds `[-0.0, -0.0]`). | `numpy_clip_arrays`, `numpy_clip_broadcast` |
| `np.clip(x, lo, hi)` **inside** compiled code | `np::clip` | `njit::clip` | `min(max(x, lo), hi)` with the builtins of compiled code: a NaN bound is skipped (`np.clip([2.0], nan, 1.0)` is `[1.0]`, numpy gives `[nan]`). | `njit_clip` |
| `np.searchsorted(a, x, side="left")`, `side="right")`, also in compiled code | `partition_point(\|v\| v < x)` | `np::searchsorted_left`, `np::searchsorted_right` | Left: the first index whose value is not less than `x`; right: the first that is greater. A NaN sorts **after** every number, so `np.searchsorted([1.0, nan], nan)` is 1 (left) and 2 (right), not `len(a)` or 0. | `numpy_searchsorted`, `njit_searchsorted` |
| `np.linspace(a, b, n)` of two floats | | `np::linspace` | `i * step + a` with `step = (b - a) / (n - 1)`, and the last value is `b` itself. Not `a + i * step` accumulated, and the formula can miss `b` by an ulp. If the step is 0 (equal ends, or `b - a` so small that the division underflows) numpy computes `i / (n - 1) * (b - a) + a` instead: `np.linspace(0.0, 5e-324, 4)` is `[0, 0, 5e-324, 5e-324]`. The three call sites pass floats (`devices/models/storage.py:65`, `optimization/search/moves.py:203`, `optimization/tailvalue.py:428`). | `numpy_linspace` |
| `np.linspace(a, b, n)` with **arrays of one dimension** as ends | `np::linspace` per column | `np::linspace_arrays` | The columns share the decision: if the step of **any** column is 0, every column is computed as `i / (n - 1) * (b - a) + a`. `np.linspace([0.0, 0.0], [10.0, 5e-324], 4)[1, 0]` is `0x1.aaaaaaaaaaaaap+1`, the call with floats gives `0x1.aaaaaaaaaaaabp+1`. The ends have the same length, or one of them has one element and is the end of every column (numpy broadcasts it). Other lengths raise `ValueError` in numpy; `linspace_arrays` panics with its message, which names the length of the stop first and ends with a space: `operands could not be broadcast together with shapes (3,) (2,) ` for two starts and three stops. Ends of more dimensions are not ported. | `numpy_linspace_arrays` |
| `np.argsort(a, kind="stable")`, `kind="mergesort"`, also in compiled code | | `np::argsort_stable` | Equal values keep their order, zeros of both signs are equal, NaN last (`objective.py:452`, `search/warmstart.py:148`). Never `total_cmp`: it orders `-0.0` before `0.0`. An argsort without `kind` is not stable: next row. | `numpy_argsort_stable`, `njit_argsort_mergesort` |
| `np.argsort(a)` without `kind` (`"quicksort"`), also inside pandas `sort_index` and `sort_values` | `np::argsort_stable` | `npsort::argsort_i64`, `npsort::argsort_f64`, `npsort::argsort_by` | Not stable; equal values end where numpy's sort for the dtype leaves them. int64 and float64: x86-simd-sort for AVX2 (numpy's `X86_V3` target, the processor of the reference): an array in order keeps its positions, else quicksort with the median of four samples, bitonic networks of four lanes for up to 256 values, `std::sort` of libstdc++ past `2 log2(n)` levels (nine in ten equal values reach it), and `std::sort` with NaN last for an array with NaN. A processor with AVX-512 runs other networks of eight lanes and gives another order (not ported). datetime64, timedelta64 and bool: numpy's introsort (`aquicksort_`, median of three, insertion sort up to 16, heap sort past `2 log2(n)`); object (and pandas' `str`): the same with Python's `<` (`npy_aquicksort`): Python ints exactly, also past `2**53` and against floats; a numpy float, or a numpy int against a float, as float64 (`Scalar::number_cmp`; `series_sort_values` "object int(9007199254740993), int(9007199254740992), int(9007199254740992)"). | `numpy_argsort` (McIlroy's adversarial inputs reach both heap sorts) |
| `np.partition(a, kth)` with two or more kth, also inside `np.median`, `np.nanmedian`, `np.quantile` and `np.percentile` | a sort, or `select_nth_unstable` | `np::partition` | numpy's introselect (`selection.cpp`): the kth are made positive, sorted and partitioned one after the other with a shared stack of pivots. Which of two equal values that differ in bits (`0.0`, `-0.0`) ends at a kth follows its swaps, so a median or quantile of zeros of both signs can be `-0.0` where a sort gives `0.0`. One kth goes to the SIMD quickselect of x86-simd-sort and is not ported (`PartitionError::OneKth`); median and quantile always pass two or more, as they add `-1`. | `numpy_partition` |
| `np.add.reduceat(a, indices)`, also inside a pandas groupby `sum` or `mean` of sorted groups without NaN | `np::sum` per segment | `np::add_reduceat` | Each segment starts from its first value and adds the pairwise sum of the others (`*out += pairwise_sum(rest)`): `[-0.0, -0.0]` gives `-0.0` where `np.sum` gives `0.0`, and the blocks of eight start one value later. A segment that does not end after its start is its first value; an index outside the values raises `IndexError`. | `numpy_add_reduceat` |
| `ufunc.reduce(a, axis)` of a two-dimensional float64 array for `add`, `maximum`, `minimum`, `fmax`, `fmin` (`a.sum(axis)`, `a.max(axis)`), also inside pandas row reductions of a DataFrame | `np::sum_axis0` of the C copy | `np::reduce_axis` | numpy walks the axis with the smaller stride innermost (an axis of one element is dropped; of equal strides the last). A zero stride (a view of `np.broadcast_to`) decides nothing: then axis 1 is the inner one. Reduced there, each result is a one-dimensional reduction: pairwise for `add`; for the others the vector code if the values are next to each other in memory, else eight running results (`np::max_strided`), where `fmax` and `fmin` keep `a` of two zeros of different sign inside a lane and take `b` when the lanes, the first value and the rest are combined. Reduced in the outer axis, the rows are combined one after the other, `add` from `0.0`, of zeros of different sign `fmax` and `fmin` as `np::fmax_arrays` gives at that place. The same values in C order, in Fortran order or as a transposed view give other bits. An empty reduced axis gives `0.0` for `add` and `AxisReduceError::NoIdentity` for the others, also where no result is kept (shape `(0, 0)`). Not ported: `add` along an inner reduced axis of more than 8192 values with more than one result (`AxisReduceError::LongInnerAxis`), which numpy may add in chunks of its buffer. | `numpy_reduce_axis` |

Inside compiled code numba has its own `np.interp` and `np.searchsorted`. Both gave the
results of numpy on 4,000 random calls each, with ascending, unordered and NaN points (1
to 11 points, 20 values of `x`), so they need no second Rust form. The ported modules call
`np.interp` only outside compiled code (`devices/models/storage.py:66`,
`devices/models/thermal.py:307`) and `np.searchsorted` nowhere.

Probed on the reference, but without Rust form and golden case yet. Add both in
`eos-numeric` with the first port that needs one:

- `np.argmin`, `np.argmax`: the first occurrence. With a NaN: the index of the first
  NaN. Zeros of both signs are equal.
- `np.unique`: sorted, NaNs merged into one at the end. Of `0.0` and `-0.0` one
  survives, and which one belongs to numpy's sort (ported for float64 on `X86_V3` in
  `eos-devsettings`, `numpysort`, see the device settings).
- `np.median`: the middle value or `(a + b) / 2` of the two middle values, computed as a
  mean: the median of `[-0.0]` is `0.0`. NaN if there is one.
- `np.rint`: halves to even, keeps the sign of zero (`round_ties_even`).

## Integers

- Python ints do not overflow, Rust's do (panic in a debug build, wrap in a release
  build). In compiled code an `int64` wraps silently, `abs(i64::MIN)` is `i64::MIN`, and
  `i64::MIN // -1` and `i64::MIN % -1` are 0 (`njit::floor_div_int`, `njit_floor_div_mod_int`).
  Use `i64` for ints of the reference and plain operators: the planning values (slots,
  indices, counts, seconds) are far from the limit, and a panic then shows a bug. Use
  `wrapping_*` only where the reference demonstrably wraps.
- numba types a mixed `min(int, float)` or `int + float` as float. Convert with
  `as f64` where the source mixes them.
- `bool` counts as 0 and 1 in Python arithmetic (`sum(flag for ...)`).
- Negative indices count from the end in Python. `NdArray` and slices take `usize`:
  translate `a[-1]` to `a[len - 1]` at the place, and check where an index can become
  negative by a subtraction. In compiled code an index outside the array is **not
  checked** (no `boundscheck`): numba adds the length of the axis once to a negative
  index and reads at the flat offset, whatever lies there. Where an input the Rust types
  can express leads to such an index, read with `eos_numeric::unchecked`, which computes
  the same offset: inside the memory of the array the value there is the result, as in
  the reference, and outside it the access is an error to hand on
  (`eos_models::Error::Undefined`). A port never panics on its input. See "Failures"
  below.
- **An index that compiled code computes** (`count - 1`) is not the index a caller
  passes. numba subtracts without a wrap, so LLVM decides "negative" by `count < 1`: for
  a count of `i64::MIN` the index counts from the end although the difference wraps to
  `i64::MAX`. Use `unchecked::Predecessor(count)` for `count - 1` where the count comes
  from an array or from `int()` of a float (`thermal.py:base_electric_w`: the last column
  of the row; case `models/thermal/base_electric_w` "count -2**63, ..."). Sums and
  differences of indices that cannot leave 64 bits (`point - 1` in a loop from 1,
  `position + 1`, `start + offset` below a length) stay plain.
- **`range(start, stop)` in compiled code** takes `stop - start` positions, wrapping in
  64 bits: `range(1, i64::MIN)` takes 2^63 - 1 positions, where Python takes none (a
  loop over it ends where its body returns or leaves the arrays, long before its last
  position). The positions wrap too: `range(i64::MAX, i64::MIN + 1)` takes `i64::MAX`
  and then `i64::MIN`. Use
  `njit::range` where the stop comes from an array or from `int()` of a float: the count
  of operating points (`thermal.py:base_electric_w`) and the number of curve points that
  `inverter.py:dc_to_ac_efficiency_at` makes of a field (a NaN there, like the float
  -2^63 itself, walks the curve until the load fraction is not above a point; every other
  negative number takes no position). Cases `numeric/njit_range`,
  `models/inverter/dc_to_ac_efficiency_at` "nan points, ...".
- **`eos_numeric::unchecked` reads elements of 8 bytes and of 1 byte** (`f64`, `i64`,
  `bool`: the trait `unchecked::Element`). The address rule is proven for these sizes
  only, and another element type does not compile.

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
  loops. Keep the operand order of each element operation. The **memory layout** of the
  result follows the operands and is not always row-major: operands in C order give C
  order (`values[:, None] - levels[None, :]`), but an array in Fortran order plus a
  column, a row or a scalar gives a result in Fortran order (`(2, 3)` in Fortran order
  plus `(2, 1)` has the strides `(8, 16)`), and so does `np.clip` of it. Fortran order
  with an array in C order of the same shape gives C order. A reduction over the result
  follows its layout ("Memory layout" below), so find out the layout of the operands.
- `np.zeros`, `np.empty`, `np.full`: `NdArray::filled` where the shape comes from arrays
  that exist, and `NdArray::try_filled` (numpy), `try_filled_signed` (numpy, a dimension
  the reference computes and that can be negative) or `try_filled_compiled` (numba)
  where a dimension comes from an argument. They return what the reference raises
  (measured, numpy 2.4.6 and numba 0.68.1):
  - numpy: more than 64 dimensions are `ValueError("maximum supported dimension for an
    ndarray is currently 64, found 65")`, before any length is looked at
    (`CreateError::Rank`, case `numeric/numpy_zeros_rank`). A dimension outside 64 bits
    with a sign is `ValueError("Maximum allowed
    dimension exceeded")`, whatever the other dimensions are. Then the dimensions in
    their order: a negative one is `negative dimensions are not allowed`, and the
    product of the others (those of 0 left out) times the element size above
    `i64::MAX` is `array is too big; ...`: `(0, 2**60)` floats are too big, `(0, 2**60
    - 1)` exist.
  - numba: the product of all dimensions and of the element size above `i64::MAX` is
    the same `array is too big; ...`, but a dimension of 0 does not end the check:
    `(2**58, 9, 0)` exists, `(2**60 - 1, 9, 0)` is too big.
  - Two kinds of array follow from that. What Python passes to the reference is an
    array numpy can build: `NdArray::from_vec`, `filled` and `try_filled` refuse every
    other shape. An array made inside compiled code (`try_filled_compiled`), a part of
    one and the result of arithmetic on such parts (`NdArray::from_vec_compiled`) can
    have a shape numpy has none of, always without elements: `(1, 1, 1, 0, 2**60)`, and
    its part `(0, 2**60)` (case `models/inverter/interpolate_curve_points_compiled`).
    Code that takes an `NdArray` must not assume numpy's limits for it.
  - Above 2^35 bytes the result is `Error::Undefined`: Python raises `MemoryError` or
    not by its machine. So it is where this machine does not reserve the memory, which
    can happen at or below the bound too.
  `np.empty` holds old memory in Python; the reference must write every element before
  reading it.
- **Sizes and memory.** Only an error that follows from a size alone is part of parity
  and is reproduced: "Maximum allowed dimension exceeded", "array is too big", a
  `MemoryError` for a size no address space holds. An allocation that fails for a size
  the address space can hold is outside parity: Rust ends the process, Python raises
  `MemoryError`. A port may go further where a caller depends on it, and says so (the
  Holt-Winters forecast: "Out of memory" in the section of `eos-holtwinters`). A test
  of such a limit never allocates by the size it checks (`rust/AGENTS.md`). The device
  models and the kernel go further as well: a size above 2^35 bytes, or one this
  machine does not reserve, is `eos_models::Error::Undefined` there (the bullet above
  and "Device models and simulation kernel").
- **A number assigned to a part of an array fills it.** Where compiled code assigns a
  number to `a[i, j]` of an array with more dimensions, numba compiles the assignment
  for that array too and writes the number to every element of the part; where it
  compares such a part with a number, the result is an array whose truth value is that
  of its element, or numpy's `ValueError` for none or several. Only where the reference
  does nothing else with the array: `series`, `device` and `totals` of
  `core.py:run_plan` and `run_batch`, `s_available` and the PV charge permissions of a
  batch (`unchecked::Leading`, `LeadingMut`). Two more groups take other numbers of
  dimensions: the curves of `inverter.py:interpolate_curve_points`, whose result is then
  an array (`curve_y` of three or more dimensions; `curve_x` of more than three if
  `curve_y` has at least as many, because every `return` must have one type; a point of
  such a `curve_x` is compared in an `if` and needs one element; case
  `models/inverter/interpolate_curve_points` "load fractions of ..."), and an array a
  function hands on or leaves alone without indexing it (the dynamics of
  `thermal.py:heat_share`). Every other array a compiled function indexes needs its exact
  number of dimensions.
- Element types: the arrays of the kernels are `float64`, `int64`, `bool` and the
  `uint8` masks of the search; check with
  `dtype` where an array comes from pandas or JSON. A narrower array does **not** always
  compute in its type (`numpy_int32_types`, `numpy_int32_add_int`, `numpy_float32_types`,
  `numpy_uint8_types`):
  - `int32`: `+`, `*` and `//` with an int32 array or a Python int stay int32 and wrap
    around (`wrapping_add`); a Python int outside int32 raises
    `OverflowError("Python integer 2147483648 out of bounds for int32")`. `sum` and
    `cumsum` are int64, `mean` and `/` are float64, a product with a Python float is
    float64 and with an `np.int64` int64.
  - `float32`: a product with a Python float stays float32 (also for a float32 scalar);
    with an `np.float64` scalar or a float64 array it is float64.
  - `uint8`: the validity masks of `optimization/search/actions.py` (lines 393 and 479,
    `np.ones(..., dtype=np.uint8)`). `+` and `*` with itself or with a Python int **from
    0 to 255** stay uint8 and wrap around (`200 + 100` is `44`). A Python int outside
    that range does not wrap: `a + (-1)` and `a * 256` raise
    `OverflowError("Python integer -1 out of bounds for uint8")` (`... 256 out of bounds
    ...`), so `wrapping_add(operand as u8)` is wrong for it (it would give `199` and
    `200` for `[200]`). `sum()` and `cumsum()` are **uint64**
    (`table.valid.sum()` in `search/moves.py:201`), `mean()` is float64
    (`numpy_uint8_types`). Use `u64` for the sums, not `i64`: the numpy scalar of a
    golden case has the type.
- **Memory layout.** numpy reduces an array in the order of its memory, so the same
  values give other bits in Fortran order (a transposed array, `np.asfortranarray`) or
  in a view with a step (`a[::2]`, a column). A golden case records the layout of every
  array (`Array::layout`), and the typed readers of `eos-parity` refuse an array that is
  not in C order until the replay says how it treats the layout (`Array::in_c_order`).
  Rule: Fortran order reduces like the transpose in C order with the other axis; a view
  with a step uses `np::max_strided` / `np::min_strided`. The sum of a view of one
  dimension with a step is still pairwise (`np::sum`). The sum without an axis of
  several dimensions depends on the strides in two ways that are not the same thing:
  the **order** of the elements is that of the memory (the index order for a view in C
  order, another one for Fortran order), and the **chunks** are those of one dimension
  only where one stride walks the whole array after numpy has joined the axes it can
  (`a[:, ::2]` of an even number of columns is such an array, `a[::2]` is not). Pass
  the strides to `np::sum_nd` and `np::sum_converted_nd` (`Array::strides` of a golden
  case), which follow the order and the chunks of numpy for every layout.
- **Read-only arrays.** `np.broadcast_to`, a view of `bytes` and an array with
  `flags.writeable = False` cannot be written to. What a function that tries does
  depends on where it runs: in plain Python the assignment raises
  `ValueError("assignment destination is read-only")` when it is reached; a function
  compiled by numba is not compiled for such an argument at all, the **call** raises
  `numba.core.errors.TypingError` (no `setitem` for a `readonly array`) before any line
  of it ran, also if the assignment would not have been reached (measured for
  `a = np.broadcast_to(np.array([1.0]), 3)` and for `flags.writeable = False`, with
  `a[0] = 1.0`). `eos-numeric` has no helper for the assignment: a port returns the
  error of its runtime. A golden case records the mark (`Array::is_read_only`), for
  arguments and for results.
- **One array under two names.** If a function gets the same array twice (`f(a, a)`,
  `out` that is also an input) or two views of one array, a write through one changes
  the other. A golden case records that (`aliases`): which values are one object
  (`Alias::Same`), and for views of one array where each starts in the shared memory
  (`Alias::Overlap` with the byte offset of each member, so `f(x[:-1], x[1:])` and
  `f(x[1:], x[:-1])` are different records). It records the groups before the call and
  after it: a call can put one argument into another (`a[0] = b`) or return one of
  them. The replay must read `Call::aliases` and give the Rust function the same
  structure.

## Math functions and the platform

| Function | In compiled code of `src/` | Rust | Bit-identical to the reference on this machine |
|---|---|---|---|
| `sqrt` | yes (`math.sqrt`, the only one) | `f64::sqrt` | yes, and on every platform (IEEE 754) |
| `exp`, `log`, `sin`, `cos`, `tanh`, `pow` | no; in plain Python and numpy code (`math.exp` in `devices/models/thermal.py:309`, `math.log` in the heat pump, `np.exp`/`np.sin`/`np.cos` in the predictions) | `f64::exp`, `ln`, `sin`, `cos`, `tanh`, `py::pow` | yes for numba and for `math` (2048 points each, `parity/golden/libm`) |
| `np.tanh` of an array | no (not used in `src/` at all) | none | **no**: numpy's own vector code differs from the C library in 396 of 2048 points, in 388 by 1 ulp and in 8 by 2 ulp (e.g. `x = -0.4144973003494421`). A port needs numpy's algorithm, not `f64::tanh` |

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
  `ValueError` there: use `eos_numeric::math`, whose errors carry the messages. The
  `libm` cases hold for every point whether and what `math` raises (`math_error`).
- Neither the reference (`njit` without `fastmath`) nor rustc fuses, reorders or
  vectorizes float operations in a way that changes results, at any optimization level.
  Keep it that way: no `mul_add`, no fast-math intrinsics (`fadd_fast`, the `algebraic_*`
  methods).

## Random numbers

`np.random.default_rng(seed)` with `standard_normal` (`optimization/search/warmstart.py:126`)
is the only generator the planning code itself draws from. It is ported in the crate
`eos-random` (numpy's `SeedSequence`, PCG64 and ziggurat; other crates' generators and
normal distributions give other numbers). The rules are in "Random numbers: eos-random"
below.

## Order of evaluation

- Keep every expression as written: operand order, parentheses, and intermediate
  variables. `a * b / c`, `a * (b / c)` and `a / c * b` differ in the last bit, and so do
  `a + b + c` and `a + (b + c)`. Rust evaluates `a + b + c` from the left like Python.
- Do not replace a division by a multiplication with the reciprocal: `x / 3.0` is not
  `x * (1.0 / 3.0)`. (Only powers of two are safe: `x / 2.0` is `x * 0.5`.)
- Do not hoist, merge or reorder terms "for clarity". Refactor only between whole
  statements.
- Dicts keep insertion order, and the order is part of the result (iteration, JSON of a
  response): `eos_parity::Map` keeps it and the comparison fails for another order. Use
  a `Vec` of pairs or an order-keeping map, not `HashMap` or `BTreeMap`, where the
  reference iterates a dict. A set of strings has another order in every Python process
  (the recorder pins `PYTHONHASHSEED=0`), and the order of a set of ints or floats follows
  their hashes. Where the reference iterates a set, check that the order cannot reach a
  result (`search/actions.py:64` sorts the set first, which is the safe pattern).

## Proving a port

1. Record golden cases for every function (`parity/README.md`): each branch, rough
   numbers with full mantissas, sweeps (`Case.sweep`), the defaults of every dataclass
   (an object built with its required arguments only), and inputs where the order of
   the work shows (see the appliance case: three runs one slot apart with energies
   `1.0, 1.0, 1e16`).
2. Replay bit for bit with `eos-parity`. `Report::finish` fails unless every call of
   every loaded case was compared in full by comparisons that passed: the result or
   the exception (class and message), and every argument the call changed. A
   comparison that failed fails the test whether or not its outcome was added to the
   report. A sweep is replayed over `call.sweep_count()` elements. Every case file
   must be named by a test (`eos-parity/tests/coverage.rs`).
3. An array result is compared with its memory layout and its read-only mark, not
   only element by element: a port that returns the elements of a transposed array or
   of a view in C order says so (`Array::as_recorded`), because a caller that reduces
   the result gets other bits (see "Memory layout" above).
4. Only the four exempt parts (`rust/AGENTS.md`) compare within a tolerance:
   `Tolerance::approved(Exempt::...)` is 1e-9 relative, without an absolute bound, and
   only for the cases of its part (`gbm/`, `holtwinters/`, `thermallearning/`,
   `pvlib/`).
5. Break the port on purpose (swap operands, reverse a loop, `mul_add`, drop a branch,
   change a default) and see a case fail. Smooth inputs like `0.95` and `5000.0` hide
   most rounding differences. Restore a changed file with a fresh modification time
   (`git checkout -- <file> && touch <file>`, or write it again): cargo builds by
   modification times, and a file restored with its old time keeps the broken build.

## Random numbers: eos-random

The cases live in `parity/golden/random/` (target `random`, `parity/targets/numpyrandom.py`).
`vehicle_rule_plan` (`optimization/search/warmstart.py:126`) is the only place where the
planning code itself draws random numbers, and `standard_normal` the only method it calls.
One library it calls has a generator of its own, see HiGHS below.

| Python | Do not write | Rust form | Why | Case |
|---|---|---|---|---|
| `np.random.default_rng(seed)`, `seed` an int | a crate's PCG or `seed_from_u64` | `eos_random::default_rng(seed)` | `SeedSequence` hashes the seed into a pool of four 32-bit words, `PCG64` (not `PCG64DXSM`) takes 128-bit state and stream from it. The seeds of the search are `range(random_starts)`, 0 to 3. A seed over 128 bits: `SeedSequence::new(words)` and `Generator::new`. | `seeding`, `random_raw` |
| `rng.standard_normal(n)` | `rand_distr::StandardNormal`, Box-Muller, Marsaglia | `Generator::standard_normal(n)` | numpy's ziggurat of 256 boxes with the tables of `ziggurat_constants.h` (`eos_random::ziggurat`, found byte for byte in the reference's `_generator` module). Each draw takes one or more raw outputs; calls continue the stream, `standard_normal(0)` takes none. | `standard_normal`, `standard_normal_sequence` |
| the tail and the wedges of the ziggurat | `(1.0 - u).ln()`, `mul_add` | `(-u).ln_1p()`, `f64::exp`, `a * u + b` | numpy calls `log1p` (tail, about 1 draw in 4000) and `exp` (wedges, about 1 draw in 70) of glibc; its compiled random module has no FMA instruction. Both functions agree with glibc 2.43 here: 4101 `log1p` and 4096 `exp` points. | `standard_normal_tail`, `log1p_each`, `exp_each` |
| `rng = np.random.default_rng(seed)` once per `vehicle_rule_plan` call | one generator for all starts | a new `default_rng(seed)` per call | Each start has its own generator. The rule start (`noise=0.0`) makes one and draws nothing (`if noise`). In a call with noise, each vehicle draws `standard_normal(slots)` in vehicle order once it passes the first check (a target or value steps, and a positive charge rate), **before** the check of `need_wh`, `per_slot_wh` and the slots: a vehicle skipped there has still taken its draws. | `vehicle_rule_plan_rng_calls` |
| a draw on a boundary of the ziggurat | `rabs <= k[i]`, the uniform double as `f32` | `rabs < KI_DOUBLE[idx]`, `next_double()` as `f64` | A stream of a seed reaches such a draw only after billions of outputs, so these cases start from a state: `Pcg64::from_state(state, inc)`, numpy's `bit_generator.state = ...`. | `standard_normal_from_state` |

- The case `vehicle_rule_plan_rng_calls` proves the generator, not the port of
  `vehicle_rule_plan`: the test of `eos-random` reads the calls from the case. The port of
  the search has to replay it from the problem (same calls in the same order, the recorded
  `vehicle_charge`). Two of its problems tell the order of draw and skip apart: vehicle 1
  without an active target draws nothing, vehicle 1 plugged in in no slot draws and is
  skipped.
- **HiGHS.** The heat plan (`optimization/search/heatplan.py:301`) solves a linear program
  with `scipy.optimize.linprog`, whose solver HiGHS has its own random generator (option
  `random_seed`, default 0; scipy sets no other value, read from the bundled HiGHS:
  `Highs().getOptionValue("random_seed")` is 0). The solver uses it inside the simplex
  method, and a different seed can end in another vertex of the same cost, so in another
  heat schedule. This generator is not numpy's and not part of `eos-random`: a port of the
  solver (`eos-linprog`) has to keep seed 0 and the solver's own generator.

- `np.random.default_rng()` without a seed, `random.uniform` and `secrets.choice` are not
  reproducible and have no port: `prediction/pvforecastakkudoktor.py:234` adds up to
  0.001 degree to the latitude of the request URL (against a cache of the server; the
  forecast then comes from the server), and `devices/settings/devicebasesettings.py:26`
  makes default device ids.
- `uuid.uuid4()` is not reproducible either, and it reaches outputs: `core/emplan.py:864`
  gives an instruction of an energy management plan (`BaseInstruction`) made with a
  `resource_id` and without an `id` the id `f"{resource_id}@{uuid4}"`, `thermal/thermalabsences.py:139` gives an absence the id
  `uuid4().hex[:12]`, and `core/pydantic.py:694` a private `_uuid` per model object. A
  port makes ids of the same form (version 4 UUID, lower case, with or without hyphens as
  there); a golden case of such an output compares the id by its form, not its value.
- `random_state=0` of the gradient boosting (`prediction/elecpriceresidualloadcore.py:79`)
  seeds a `RandomState` (MT19937) that scikit-learn uses only for early stopping
  (switched off), feature subsampling (off) and the binning of more than 200 000 rows. The
  monthly models train on the hourly rows since `SMARD_START` (2024-01-01,
  `elecpriceresidualloaddata.py:29`), about 26 000 in 2026, and the price curve on eight
  weeks: the generator does not reach the forecast before about 2046, when the monthly
  training passes 200 000 rows.

## Gradient boosting (`eos-gbm`)

scikit-learn 1.9.1's `HistGradientBoostingRegressor` as
`prediction/elecpriceresidualloadcore.py` uses it. Each rule names the golden case that
fails without it. The cases are replayed bit for bit, with the rule of
`parity/README.md` for NaN: a NaN is compared as NaN without its sign and payload. Two
recorded NaN thresholds, of fits with infinite feature values
(`gbm/binning/find_binning_thresholds`, "infinite values, many", and
`gbm/regressor/fit_predict/branches`, "infinite feature values"), have another sign bit in the port.

- **Parameters before data.** `fit` checks its parameters first
  (`sklearn/base.py:_fit_context` calls `_validate_params`), in the alphabetical order of
  their Python names, and raises `InvalidParameterError` (a subclass of `ValueError` and
  `TypeError`) for the first one outside its range, even if the data is invalid as well. The
  float ranges reject NaN and infinity. The message ends with Python's `repr` of the value
  (`-1e-05`, `-0.0001`, `-9999999999999998.0`, `-1e+16`): Rust's `{}` and `{:e}` do not
  write it (`gbm/regressor/fit_predict/branches`, "learning_rate …", "all five invalid: …",
  "max_iter 0 and no rows"). Their digits differ too, for about one float in 4 000: where
  two shortest strings are equally near the float, Python takes the even last digit
  (`repr(1000000000000000.25)` is `1000000000000000.2`) and Rust the larger one. Take the
  number of digits from `{:e}`, write the float again with that precision (Rust rounds the
  exact value, halves to even) and keep the result if it reads back as the same float
  ("learning_rate -1000000000000000.2", "learning_rate -0.5000076293945312",
  "learning_rate -6.151199340820312e-05"). This holds for every port that writes a float
  as Python does.

- **Float32 gradients, float64 sums.** The gradient of a sample is `(raw - y) as f32`; the
  histograms add these in float64, in the order of the samples of the node (a split keeps
  that order in both children). Such a sum is exact while its terms span fewer than
  `29 - log2(count)` binary orders of magnitude, which hides a wrong order in most data:
  only `gbm/regressor/fit_predict/branches`, "gradient sums round: …", notices a reversed order, a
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
  distinct values are `(a + b) / 2`, not `a / 2 + b / 2` (`gbm/regressor/fit_predict/branches`,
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
  more than 200 000 rows (`gbm/binning/bin_mapper_fit_transform`, "200 001 rows: a sample";
  `gbm/regressor/fit_predict_seeded/random_state`), the second one the feature subsampling, which the
  reference does not use. This is not `np.random.default_rng`.
- **Signed zeros.** The values of leaves keep the sign of zero (`-0.0 / n`), and the
  baseline is added to `0.0` first, so that a prediction of `-0.0 + -0.0` is `0.0`
  (`gbm/regressor/fit_predict/branches`, "sign of zero: 0.0 + baseline in predict"). A threshold of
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

## eos-linprog: `scipy.optimize.linprog` and HiGHS

`optimization/search/heatplan.py:plan_heat` solves a linear program with
`scipy.optimize.linprog(method="highs")`. The crate `eos-linprog` returns the bits of
that call. Checked against scipy 1.17.1 (HiGHS 1.12.0, commit `4f96ee8` of
`scipy/highs`), x86-64, GCC 15.2.0, glibc 2.43; the golden cases live in
`parity/golden/linprog/`.

| Python | Do not write | Rust form | Why | Case |
|---|---|---|---|---|
| `linprog(cost, A_ub=..., b_ub=..., A_eq=..., b_eq=..., bounds=..., method="highs", options=...)` | another LP solver, a newer HiGHS, a HiGHS crate from crates.io | `eos_linprog::linprog(&Problem, &Options)` | A degenerate program has many optimal solutions, and which vertex a simplex returns depends on every pivot. Only the solver code of the reference, compiled the same way, takes the same pivots. `x`, `fun`, `slack`, `con`, the four marginals, `status`, `message`, `nit` and `crossover_nit` are equal bit for bit. | `solve_heatplan`, `solve_other`, `solve_variants`, `highs_version` |
| the build of HiGHS | `-ffast-math`, FMA, x87, flags from `CFLAGS`, `CPPFLAGS`, `CXXFLAGS` or a compiler wrapper | the build of `eos-linprog/build.rs`, unchanged | With fused multiply-add all 24 recorded heat plans differ, from 1 unit in the last place to more than 1,000 in `x`; with `-mfpmath=387` they differ too. `-O0`, `-O2` and `-march=native` without contraction gave the same bits. The build passes `-ffp-contract=off` and fails if the command line `cc` runs, or a probe program that `cc` compiles to an object like every source of HiGHS and that then runs, shows contraction, fast math, x87 arithmetic, excess precision (`FLT_EVAL_METHOD` in compiled code) or another configuration than `HConfig.h` of the reference (`HIGHSINT64`, a 64 bit `HighsInt`), whichever variable or wrapper brought it. A wrapper that changes the flags by the name of the file is outside the check. GCC and clang 21 pass. See `eos-linprog/vendor/README.md`. | `solve_heatplan`, `solve_other`, `solve_variants`; the build itself |
| the floating point environment of the process | linking with `-ffast-math` or `-Ofast`, changing the rounding mode or the MXCSR | IEEE 754 defaults in every binary that links the crate; `LinprogError::FloatEnvironment` (`RuntimeError`) otherwise | `-ffast-math` at link time adds `crtfastmath.o`, which flushes subnormals to zero in every thread: `fun` and marginals of 1e-310 become 0. Another rounding mode keeps subnormals but rounds inexact results differently (`1 - 0.1`). The solver thread checks flush-to-zero, denormals-are-zero and the rounding before every solve and refuses to solve in another environment; it also computes the result (the residuals), as the reference runs the whole call in its one-worker executor, so the environment of the calling thread does not matter. | `solve_other` "subnormal …", `linprog::tests::float_mode` |
| a program larger than the 32 bit sizes of HiGHS | passing it on | `LinprogError::TooLarge` (`RuntimeError`), after the `ValueError`s of scipy and before any buffer of the program | HiGHS computes sizes from rows `R`, columns `C` and entries `E` in 32 bits: `R + 6400`, `C + 6400`, `4 C` (`HVectorBase::setup`), the buffers of the factor up to `4 (E' + R)` (`basis_matrix_limit_size` counts the columns of one length as a whole, so it reaches `E' + R` when the columns have equal length) and the ticks `60 B + 80 R`, `120 B + 80 R` of a true basis (`HFactor.cpp`), with `B = min(E', R²) + R` and `E' = E + 10 min(R, C)` the entries after presolve's fill. Above `i32::MAX` that is signed overflow, undefined behaviour, in the reference too, which raises nothing. The crate computes them in 128 bits and refuses a program where one exceeds `i32::MAX`. Every program with at most 536,870,911 columns and `E + 12 R <= 17,895,697` passes (the recorded heat plans have at most 556 rows and 1,206 entries); a refused program is one where scipy's behaviour is undefined at the largest counts HiGHS can reach, so programs whose real basis or fill stays below these bounds are refused too, as are programs above 536,870,911 columns without rows. Not checked: the sizes that depend on the fill of the LU factors (`HFactor.cpp:118, 453, 1444, 1499`); no program of at most 5,981 rows reaches them. A single dimension above `i32::MAX` would fail in scipy's binding with a `TypeError` of pybind11 (read, not run). | `sparse::tests`, `linprog::tests::a_program_too_large_is_refused_before_a_buffer_is_built` |
| `sparse.csr_matrix((data, (row, column)), shape=...)` (`heatplan.py:_Rows.matrix`) | a matrix type of a crate, a hash map of entries | `CsrMatrix::from_entries(&[Entry], rows, columns)` | scipy sorts each row by column, adds entries of the same position in the order of the input and keeps zeros it was given or that a sum produced. The order of the input decides only the bits of such sums, so the port of `_Rows` needs the same rows, columns and values, and the same order only where a position repeats. A row with more than 16 entries and a repeated position is refused (`SparseError::UnsupportedDuplicates`): `std::sort` does not keep the order there. The heat plan has at most 5 entries per row. | `csr_from_entries`, `highs_input` |
| a row or column index outside the shape | a panic, an index error | `SparseError`, whose text is scipy's `ValueError` | The row is checked before the column, the upper limit before the negative one. | `csr_from_entries` |
| the rows of the program | reordering rows or variables, merging equal rows | keep the order of the reference | HiGHS gets `A_ub` above `A_eq` in one matrix by columns, with the row limits `(-inf, b_ub)` and `(b_eq, b_eq)`. Another order of rows or variables is another program for the simplex, with other pivots. | `highs_input` |
| `bounds=np.column_stack([lower, upper])` with NaN | rejecting NaN | pass it on | A NaN lower bound is `-inf` and a NaN upper bound `inf` for scipy. `plan_heat` checks the cost and the right-hand sides for finite values, not the bounds. | `solve_other` "NaN bounds mean no bound" |
| `options={"time_limit": max(time_limit_s, 1e-3)}` | a deadline around the call | `Options { time_limit: Some(seconds) }` | The limit goes to HiGHS, which checks its own clock between iterations: status 1, no `x`. Whether a solve reaches the limit depends on the speed of the machine, so a result under a limit that can be reached is not reproducible, in Python either. Limits of 0 and 1 ns are recorded: their outcome follows from where HiGHS looks at its clock, not from the speed of the machine. 1 ns is over at the first look, before presolve, unless the matrix has no entries (then HiGHS solves without looking); 0 skips that first look (HiGHS tests `time_limit > 0` there), so presolve runs to its own first look unless it removes the whole program first. With `c=[1]`, bounds `[[0, inf]]` and no rows both give status 0; with the row `-x <= -1`, 0 gives status 0 and 1 ns status 1. A negative limit is refused by scipy with a warning and the solve runs without limit; NaN is accepted. | `highs_options`, `solve_other` "time limit of …" |
| `result.status`, `result.message` | own texts | `OptimizeResult::status`, `::message` | The text is scipy's text followed by `(HiGHS Status n: …)`. Status 4 also comes from scipy's own check of the solution against the tolerance `sqrt(1e-9) * 10`, with its message. | `status_message`, `check_result` |
| `_check_result(x, …, bounds, …)` with bounds that do not broadcast against `x` | a panic | `check_result` returns `Err(BroadcastError)`, numpy's `ValueError` `operands could not be broadcast together with shapes (2,) (3,) ` (with the closing space) | numpy compares the bounds only after the early returns for no solution and for NaNs, so those return a status. `linprog` passes one pair per variable and never gets it. | `check_result` |
| an exception of `linprog` (`except Exception` in `plan_heat`, which logs the class and the text) | a panic | `LinprogError`, with `python_type()` and the text as `Display` | `ValueError` for wrong shapes and non-finite values of cost, matrices and right-hand sides. | `solve_other` "ValueError: …" |
| `_SOLVER_THREAD.submit(linprog, ...).result()` | calling HiGHS from the thread that asks | `eos_linprog::linprog` from any thread | The crate hands every solve to one thread that never ends, as the reference does. The crash the reference names did not show on Linux x86-64 without that thread, in Rust or in scipy; it is kept for other platforms. A panic of the Rust code of a solve is caught on that thread and returned as `LinprogError::SolvePanicked`; the thread serves the next solve, as a Python executor survives an exception of a job. That needs `panic = "unwind"`: under `panic = "abort"` the panic ends the process. A failed start of the thread is tried again on the next call. | `tests/stress.rs`, `tests/exit_while_solving.rs`, `worker::tests` |
| `result.slack`, `result.ineqlin.residual` (and `con`, `eqlin.residual`) | expecting two arrays | `OptimizeResult::slack` and `ineqlin.residual`, two equal vectors | In scipy each pair is one array (`_linprog_highs`): writing to one changes the other. The port returns copies with the same bits; `plan_heat` reads `status`, `message` and `x` and writes nothing, so no caller of the reference tells them apart. A port that writes to one of them must write to both. | `solve_heatplan`, `solve_other` (`aliases`) |

Not a rule but checked: the number of threads of HiGHS does not change a result (the
scheduler starts half as many threads as the machine has cores; with the option
`threads` at 1, 2 and 4 every recorded solve of the reference was the same).

Changes to the crate that no test can tell apart, and why:

- Dropping `simplex_strategy = kSimplexStrategyDual` from the shim: dual is the default of
  this HiGHS (`HighsOptions.h`), so the effective options stay the same.
- Returning optimal after an error of `passOptions`: scipy's options are fixed and the one
  option of the caller, `time_limit`, is checked before; no value reaches `passOptions`
  that it refuses (NaN is accepted, a negative limit is not passed).
- Returning optimal after an error of `run`: no program is known for which `run` returns
  an error with scipy's options.
- Reading the solution for model status 9 (unbounded or infeasible): with scipy's options
  (`allow_unbounded_or_infeasible` off) HiGHS decides between infeasible and unbounded;
  five programs built for status 9 all gave status 8.
- An unstable sort in `CsrMatrix::sum_duplicates`: rows with a repeated column are refused
  above 16 entries, and Rust's unstable sort sorts short slices by insertion, which is
  stable: in 2,000,000 random rows of 1 to 16 entries with repeated columns it gave the
  order of the stable sort every time (rows of 21 to 40 entries differed in 39 %).
- Building the text of an exception with an allocation in the handler of the shim: the
  allocation would have to fail, which a test cannot cause in the handler alone.
- The wait for four threads inside `linprog` in `tests/exit_while_solving.rs`: without it
  the test passes too; its output says how many threads were inside.

## Holt-Winters fallback (`eos-holtwinters`)

The path `priceabc.py:_predict_ets` runs through statsmodels, pandas, scipy's L-BFGS-B
and OpenBLAS. The golden cases `holtwinters/*` replay bit for bit, without a tolerance.
What the port had to copy, each with the golden case that proves it:

- **BLAS and LAPACK are OpenBLAS kernels chosen for the CPU** (here: Haswell, one
  thread). They do not sum in order: `ddot` keeps 16 running sums and fuses the
  multiplications in whole blocks of 16 but not in the rest; `daxpy`, `dgemv`, `dpotrf`
  and `dtrtrs` each have their own pattern. numpy's `a @ b` and `np.dot` of two vectors
  are `ddot`, matrix times vector is `dgemv`. Use `eos_holtwinters::openblas` and do not
  write the loop yourself; a size that module refuses (it panics) has not been checked
  against OpenBLAS. Cases: `holtwinters/openblas/*`.
- **`dnrm2` computes in the 80-bit registers of the x87 unit**, four sums by position,
  the root rounded to 64 bits and then to a double. Doubles give another last bit. Case:
  `holtwinters/openblas/dnrm2`.
- **`dtrtrs` looks for a zero on the diagonal with `damin` and `idamin`**, SSE2 kernels in
  which a NaN wins or loses by its position. A matrix with a NaN on the diagonal is
  reported singular or solved accordingly. Case: `holtwinters/openblas/dtrtrs`.
- **The contract is OpenBLAS with one thread, a stated deviation.** OpenBLAS splits
  `ddot` over threads above 10000 values (`kernel/x86_64/ddot.c`), so with the default
  thread count the Python result depends on the number of cores: the dot product of
  10001 ones, the first two replaced by `1e16` and `-1e16`, with ones is 8749 with one
  thread and 9945 with 22. A history of 10001 values
  (`default_rng(42).standard_normal(10001) * 0.0001`, period 168, 3 hours) gives the first
  forecast `3ec2f866b85b4915` with one thread and in Rust, `3ec2f866b9610896` with 22
  threads. Up to 10000 values both agree. The port computes as one thread does; the
  recorder pins `OPENBLAS_NUM_THREADS=1`. Cases: `holtwinters/openblas/ddot`, call
  "10001 and 10000 values, cancelling", and `holtwinters/priceabc/predict_ets`, call
  "10001 values, period 168".
- **The OpenBLAS routines take what the fit passes and say what they leave out.**
  `dgemv_transposed` takes a sign, not a factor: for other factors the kernel fuses the
  last scaled sum and returns early for 0, which is not ported. Every routine takes
  contiguous slices: with other strides `ddot` and `daxpy` of OpenBLAS round
  differently, `dgemv` with a strided `y` and `dnrm2` do not. `dpotrf` scales a row with
  the kernel that writes zeros for a factor of 0, not with the public `dscal`, so an
  infinite diagonal gives zeros in the rest of its row, even where the row is infinite or
  NaN. The factorization goes on and stops only at a later pivot that is not positive:
  `[[inf, 1], [0, 2]]` gives `inf, 0, sqrt(2)` and `info` 0, `[[inf, inf], [0, 0]]` gives
  `inf, 0, 0` and `info` 2. Cases:
  `holtwinters/openblas/dgemv`, `dscal`, `dpotrf`.
- **Read the machine code of a compiled extension, not only its source.** In scipy's
  `_lbfgsb` module `pow(x, 2.0)` is `x * x`, nothing is fused, and `fmax` and `fmin` are
  calls into glibc 2.43 (a quiet NaN loses; a signalling NaN on either side gives a
  quiet NaN, that of `x + y`; of two equal values the second is returned), for which the
  compiler swapped the arguments of 17 of the 30 calls of the source (nested calls
  counted one by one; listed in `lbfgsb.rs`). The swap decides the sign of a zero. Cases:
  `holtwinters/scipy/minimize_lbfgsb`, calls "zeros of both signs ...", and
  `holtwinters/scipy/setulb_script`, which drives the C code with chosen answers into
  the paths no fit reaches (NaN in `fmin`, a signalling NaN, tied breakpoints, the clip
  of the subspace step, each projection of `subsm` at a bound that is a zero, a line
  search started with wrong input). The last one is reachable without NaN: a subspace
  step that ends a rounding error outside a bound starts the line search with wrong
  input, and `dcsrch` goes on with the state of the line search before. scipy's driver
  never gets there (its finite-difference gradient raises at that point first, see
  below); a caller of `setulb` that answers there does (call "line search reset, finite
  answers").
- **scipy clips the start with arrays of bounds**, numpy's loop `MIN(MAX(x, lo), hi)`
  that returns the bound for an equal value: a start of `-0.0` with a lower bound of 0
  becomes `+0.0`, while `np.clip` with scalar bounds keeps `-0.0`. **NaN bounds are no
  bounds** (`new_bounds_to_old` keeps only a bound that compares beyond the infinity),
  one pair of bounds holds for every variable, and the checks run in scipy's order
  (`maxls` and the kinds of bounds after the first evaluations, crossed bounds and
  their number before). Cases: `holtwinters/scipy/minimize_lbfgsb`,
  `holtwinters/scipy/minimize_evaluations` (the evaluations before each error).
- **`minimize` takes variables fixed by equal bounds out of the problem** before
  L-BFGS-B sees it (`lb == ub`, so `-0.0` and `0.0` or two equal infinities too). If all
  are fixed (also: bounds and no variables), it evaluates once at the lower bounds and
  returns a result without `jac`, `nit` and `status`, before any check of
  `_minimize_lbfgsb`. Otherwise the free variables are minimized, the function and the
  callback get the fixed values at their places, `jac` is NaN there. Case:
  `holtwinters/scipy/minimize_lbfgsb`, calls "all fixed, ..." and "some fixed, ...".
- **The horizon follows statsmodels' index rule.** For `steps` hours, `end = nobs +
  steps - 1`: below `-nobs` it is a `KeyError` (the end matches no location), below
  `nobs` a `ValueError` ("Prediction must have `end` after `start`."). The ints are
  Python's: no overflow, numpy's "Maximum allowed dimension exceeded" above `2**63 - 1`
  elements, "array is too big" above `2**63 - 1` bytes, then a `MemoryError` with
  numpy's size text. Case: `holtwinters/priceabc/predict_ets`.
- **Out of memory, the port fails where the reference fails.** Every array of
  `_predict` whose size depends on the history or the horizon is allocated fallibly, in
  the reference's order and kept as long as there, also those the port does not need
  (the trend `b`, `phi_h` of `int64`), and the memory of the list of numpy scalars the
  reference builds is reserved (Python's `MemoryError` without a message). An infallible
  `Vec` aborts the process instead. Test: `tests/memory_limit.rs` (limits of the address
  space in a child process, the outcomes measured with Python). Two things are not
  modelled, because memory is no input of the port: a second forecast on one fitted
  result finds the arrays of the first still alive in the reference (EOS forecasts once
  per fit), and the buffers of the fit itself are allocated infallibly (their sizes
  follow the history, which is in memory already). The general rule is in "Sizes and
  memory" above.
- **`minimize::OptimizeResult` holds a part of scipy's result**: `x`, `fun`, `jac`,
  `nfev`, `nit`, `status`, `message`, `success`. scipy's result also has `njev`,
  `hess_inv` and, with every variable fixed, `nhev`; the port does not count or build
  them, and the recorded cases compare the fields above.
- **More than 10 corrections (`maxcor`) are not ported**: the triangular solve of
  OpenBLAS is ported for that many rows, and the fit uses 10. The port returns
  `NotPorted::Maxcor` after the first evaluations; scipy minimizes there, or raises
  "Maximum allowed dimension exceeded" when numpy cannot create the work array.
- **scipy hands `f` to the L-BFGS-B code by value.** After a failed line search the C
  code restores `x`, `f` and the gradient, but `f` does not come back: `result.fun` is
  the value of the last trial point, not of `result.x`. Cases: the calls that end
  "ABNORMAL" in `holtwinters/scipy/minimize_lbfgsb` and `holtwinters/priceabc/fit_trace`.
- **scipy's L-BFGS-B can raise in the middle of a run with bounds**: a subspace step can
  end a rounding error outside a bound, and the finite-difference gradient then raises
  ``ValueError("`x0` violates bound constraints.")``. Case:
  `holtwinters/scipy/minimize_lbfgsb`, call "step that ends outside a bound".
- **The finite-difference gradient divides by the step that was taken**,
  `(x + h) - x`, not by `h`, and turns the step around at a bound. Case:
  `holtwinters/scipy/gradient`.
- **`Series.rolling(n).mean()` of pandas is not the mean of each window.** It keeps one
  sum, adds and removes values with Kahan compensation, turns infinity into NaN, and
  repairs the result where all values of a window are equal or have one sign. Use
  `eos_holtwinters::rolling::rolling_mean`. Case: `holtwinters/pandas/rolling_mean`.
- **`np.nanmean(a.T, axis=1)` of a transposed array adds in order**, element after
  element, not in pairs (the pairwise sum is for contiguous data). Case:
  `holtwinters/initialization/initialization_heuristic`.
- **A result of `np.linalg.pinv` or another LAPACK driver that only depends on
  constants is recorded and kept as a constant** (`initialization::TREND_DESIGN_PINV`),
  instead of porting the SVD. Case: `holtwinters/openblas/trend_design_pinv`.

## pvlib

Rules found while porting pvlib 0.16.1 and its call sites (`eos-pvlib`). The golden
cases named are in `parity/golden/pvlib/`.

- **Powers.** `x ** y` of a numpy array or a pandas Series with one exponent for every
  element has own loops for five exponents: 2 is the product `x * x`, 0.5 is `sqrt`,
  -1 is `1 / x`, 1 is `x` and 0 is 1 (`npmath::power_array`). Every other exponent
  (3, 4, -2, 1.5, ...) is `pow` of the C library, and so is an exponent array that is
  not one broadcast value. `x ** y` of a Python float or a numpy scalar is `pow` for
  every exponent, 2, 0.5 and -1 included (`npmath::power_scalar`); for a Python float
  only where the result is a real number and Python raises nothing (`0.0 ** -1` raises
  `ZeroDivisionError`, `1e300 ** 2` `OverflowError`, `(-1.0) ** 0.5` is complex, where
  `power_scalar` gives infinity, infinity and NaN as a numpy scalar does). The own
  loops and `pow` differ in the last bit for about 1 value in 1200 (2) and 1 in 1000
  (0.5, -1), so a sweep of a few hundred values does not notice the wrong form. Look
  at each `**` in the path the reference takes and decide from the type of the
  operand, not from the function: with a scalar latitude or tilt, terms of an array
  function are scalars. The ported formulas use the exponents 0.5 and -1 of arrays
  nowhere today. Proved by `pvlib/npmath/numpy_power`, `numpy_power_scalars` and
  `python_power_floats` (calls with values where the forms differ, the values of the
  review and edges) and by the large sweeps `pvlib/sweep/*`.
- **`npmath` and `eos_numeric`.** `npmath::power_array` states the rule of
  `eos_numeric::np::power` and `npmath::power_scalar` that of `eos_numeric::py::pow`;
  both were written before `eos_numeric` had them and are proved by the pvlib cases
  above. `npmath::fmax_at`, `fmin_at`, `fmax_scalar` and `fmin_scalar` (`np.fmax`,
  `np.fmin`) have no counterpart there: `np::max` and `np::min` are reductions, and
  `np::maximum` and `np::minimum` return NaN for a NaN and `b` of zeros of different
  sign, which the cases `pvlib/npmath/numpy_broadcast_zero_ties` and
  `numpy_scalars_zero_ties` also show. `np.fmax` and `np.fmin` give `a` there, except
  at the positions of an array that `npmath::Element` selects (complete groups of four,
  and the third element of a remainder of three), where they give `b`.
- **Large sweeps as digests.** Where an error shows for one input in a thousand, record
  a sweep of tens of thousands of rows as SHA-256 of the result arrays, with inputs both
  sides generate (`_stream` of `parity/targets/pvlibmodel.py`, `stream` of the tests of
  `eos-pvlib`): the file stays small. Keep the small sweeps with full arrays next to
  it, they say where a difference is.
- **numpy math functions.** `sin`, `cos`, `tan`, `arcsin`, `arccos`, `arctan`,
  `arctan2`, `exp`, `log`, `log1p`, `expm1`, `sqrt` and `power` (outside its own loops)
  of numpy 2.4.6 return the bits of glibc on the reference machine, for arrays and for
  scalars, on the ranges the PV model uses: `pvlib/npmath/numpy_unary`,
  `numpy_unary_scalars`, `numpy_binary`. This is a property of the platform (see "Math
  functions and the platform"), not of numpy.
- `np.radians(x)` is `x * (pi / 180)` and `np.degrees(x)` is `x * (180 / pi)`, each with
  the constant computed first; use `npmath::radians` and `npmath::degrees`
  (`pvlib/npmath/numpy_unary`).
- `np.sign(-0.0)` is `0.0`, `np.sign(nan)` is NaN (`pvlib/npmath/numpy_unary`, call `sign 0`).
- `np.fmax` and `np.fmin` return the other operand for a NaN, `np.maximum` and
  `np.minimum` return NaN (`pvlib/npmath/numpy_binary`).
- `%` of numpy floats is `np.remainder`: the result has the sign of the divisor, and a
  zero result too (`-0.0 % 360` is `0.0`, `x % -360` can be `-0.0`):
  `pvlib/npmath/numpy_binary`, calls `remainder 360` and `remainder edges`.
- **Masks are factors.** numpy code often multiplies by a boolean array instead of
  branching (`refraction * switch`): where the masked-out term is NaN or infinite the
  product is NaN, not 0. Port the multiplication, not an `if`
  (`pvlib/solarposition/get_solarposition`, call `Berlin, temperature with NaN`).
  `np.where(condition, a, b)` on the other hand selects, and NaN in the branch not
  taken does not reach the result.
- `Series.clip(lower=0)` and `np.maximum(x, 0)` keep NaN; `Series.fillna(0)` comes
  first where the reference wants zeros (`pvlib/eos/plane_power_and_poa`, calls
  `weather with NaN, ...`).
- `np.around` rounds halves to the even neighbour: `f64::round_ties_even`
  (`pvlib/tools/degrees_to_index_each`).
- **Times.** pandas holds a time stamp as a whole number of ticks since 1970 in the unit
  of the index: `us` for an index that pandas 3 builds from strings or `datetime` objects
  (the weather frames of the reference), `ns` for one built from nanoseconds. Shifts
  (`index - pd.Timedelta(minutes=7.5)`, `- interval / 2`) are integer additions, and the
  day of the year, the month and the leap year come from the integer time stamp converted
  to UTC (`_pandas_to_doy`, `_interpolate_turbidity` and the monthly look-up call
  `tz_convert("UTC")`). Only the solar position turns the index into float seconds:
  `_datetime_to_unixtime` divides `(index - epoch) / pd.Timedelta("1s")`, both in the
  finer of `us` and the unit of the index, as floats: `ns as f64 / 1e9` for an index of
  nanoseconds, `us as f64 / 1e6` for one of seconds, milliseconds or microseconds; the
  two differ for about one time stamp in four with a fraction of a second. So the port
  takes a `times::DatetimeIndex` (nanoseconds and unit), shifts the integers and converts
  where pvlib does. Shifting or flooring the float seconds instead moves a time stamp by
  an ulp near 2^30 s and across midnight in its last nanosecond (`pvlib/tools/
  calendar_of_time_stamps`, `pvlib/eos/forecast_geometry_of_time_stamps`,
  `physical_geometry_of_time_stamps`, `solar_basis_angles_of_time_stamps`). A shift of
  an index of nanoseconds whose sum does not fit int64 or lands on `NaT` raises the
  `OverflowError` "Overflow in int64 addition" of pandas (`TimeError::Overflow`, the
  edge calls of the three `*_of_time_stamps` cases). The port holds every unit in
  nanoseconds, so a time stamp of a coarser unit beyond the nanoseconds of 64 bits, the
  ticks `-(2**63 - 1)` to `2**63 - 1` ns since 1970 UTC (1677-09-21T00:12:43.145224193Z
  to 2262-04-11T23:47:16.854775807Z), which pandas holds in its own ticks, is
  `TimeError::OutOfRange`: a documented limit. So is a duration of more than 153722867
  minutes either way (`Timedelta::minutes`), which pandas holds in microseconds.
- **A scalar is not an array of one value.** `ModelChain` passes the air temperature as
  a Series into the solar position, so refraction is computed per time step; a call
  without weather uses 12 °C (`pvlib/modelchain/run_model` against
  `pvlib/location/location_get_solarposition`).
- **`read_csv` is a port of the C parser of pandas, not a CSV reader.** Its tokenizer
  counts lines its own way (a quoted line break does not count, so "line 7" of an error
  is not the 7th line), skips lines of blanks, treats a lone `\r` as a line end, removes
  a byte order mark at the start of each 256 KiB block while no line has ended, and loses
  the blanks of a line of blanks that a block boundary cuts. Types come per column and
  per chunk of `buffer_lines` rows: int64 (blanks and a sign allowed), on overflow uint64
  or Python ints, else float64 (correctly rounded, except for a plus sign with blanks,
  which takes a fallback that is not), else bool (`true` and `false` in any case), else
  text; a missing value makes int64 float64 and bool object. The transpose then gives all
  products of a file one dtype (int64 and float64 make float64, any other mix object), so
  a rating can be the int `27500` or the float `250.0`, and `reindex` in
  `_update_cec_database` changes it again (`sam::Dtype`). A file without columns besides
  the names gives products of dtype float64. Numbers of any length are correctly rounded
  (`decimal::correctly_rounded`; `fast_float` stops counting an exponent at
  `0x10000000`). The index is converted a second time (`_agg_index` calls
  `_infer_types`): names that the parser left as text after an int overflow become ints
  or floats, and pvlib's `.str` raises its `AttributeError` for them as for every index
  of numbers or truth values. Where an unsigned int meets a missing value or a negative
  int (the uint64 conflict), the texts stay as they are and are names, `NA` as the text
  `NA`: `NA`, `9223372036854775808` and `-1` give the products `NA`,
  `9223372036854775808` and `_1`. An int of that index from `2**1024 - 2**970` on in
  magnitude, which `float()` rounds to an infinity, raises `OverflowError` "int too
  large to convert to float" in the second conversion; an index that the header does not
  name is not converted again. pvlib turns `ADRCoefficients` into lists of floats and
  raises for a value that is not text (`AttributeError`), a word that `float()` refuses
  (`ValueError`) and for lists in a frame of dtype str (`ValueError` "assignment
  destination is read-only" where `ADRCoefficients` is the only parameter and the first
  list is empty or holds only NaN, `TypeError` otherwise). Files that the port does not
  hold are refused with `SamError::Unsupported` and are meant to give no other table:
  NaN product names, ints beyond signed 64 bits that stay ints, chunks of different
  types, a parameter name twice, the lists of `ADRCoefficients` in a frame of dtype
  object, NUL. The exceptions of pandas and pvlib come before these refusals, except for
  chunks of different types and NUL: they stop the port while it reads the file, before
  pvlib's steps, so they are also returned for files where pandas or pvlib raise later
  (`pvlib/pvsystem/parse_raw_sam_df*`, `pvlib/pvsystem/retrieve_sam`,
  `pvlib/eos/cec_database`). The second review found texts that gave another table; the
  recorded texts and the random ones below show none now, which is not a proof for every
  text. Random texts check this beyond the recorded ones: `parse_raw_sam_df_more_texts`
  of `golden_sam.rs` (12031 texts each of the salts 743, 9917 and 34057 without a
  difference).
- **Arithmetic keeps the Python type.** `_get_model_power` multiplies numpy scalars or
  Python objects depending on the dtype of the product: int64 wraps, bool is `and`, an
  int times a text repeats it, a text times a float is a `TypeError`;
  `_find_closest_model` subtracts and compares Python ints exactly
  (`pvlib/eos/get_model_power`, `pvlib/eos/find_closest_model`).
- **Strings.** The message of a `KeyError` is the `repr` of the key: `pystr::repr`,
  `repr(str)` of Python 3.13 in full (the quotes it chooses, `\\`, `\n`, `\r`, `\t`,
  `\xNN`, `\uNNNN`, `\UNNNNNNNN` for every character `str.isprintable()` refuses: a zero
  width space in a name is `\u200b`, a no-break space `\xa0`). `float(str)` reads Unicode
  decimal digits of every script and strips Unicode white space at both ends:
  `pystr::float` (`float("４１０")` is 410.0). Both read tables that
  `parity/unicodetables.py` generates from the reference interpreter, not the Unicode
  version of a Rust crate (`pvlib/python/*`, `pvlib/eos/get_model`, call `unknown
  inverter` of `pvlib/eos/calculate_pvlib_power`).
- `%g` in a message of pvlib needs C formatting: `tools::format_g`
  (`pvlib/tools/degrees_to_index_errors`).
- **Vectorized solvers run per element.** `scipy.optimize.elementwise.find_minimum`
  iterates all elements together but each stops with its own status and iteration
  count; port the loop for one element (`chandrupatla::find_minimum`). Its tolerances
  are `sqrt(eps)` for the relative tolerance of `x` (`xrtol`) and the smallest normal
  float for the other three (`xatol`, `fatol`, `frtol`), and the bracket
  pvlib passes for a module without light is `(-1, 0, 0)`, which the solver accepts
  (`pvlib/scipy/find_minimum_of`, `pvlib/singlediode/find_maximum_power`).
- **Data files of a library are inputs.** pvlib reads altitude and turbidity from HDF5
  tables. The port takes the bytes of the grid cell as arguments and decodes them
  (`location::lookup_altitude`, `clearsky::lookup_linke_turbidity`); the golden cases
  carry the bytes (`pvlib/location/lookup_altitude`, `pvlib/clearsky/lookup_linke_turbidity`).

## Device models and simulation kernel

Rules found while porting `devices/models/storage.py`, `devices/models/thermal.py` and
`optimization/kernel/`. The cases are named with their folder under `parity/golden/`.

### Failures

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `ZeroDivisionError` in compiled code | `njit::true_div(a, b)?`, which becomes `eos_models::Error::ZeroDivision(ZeroDivisionError::Division)` | The message is `division by zero`. | `kernel/core/run_plan` "stalled: the battery discharges from slot 2 on" |
| `ZeroDivisionError` of Python floats outside compiled code | `py::true_div(a, b)?`, which becomes `eos_models::Error::ZeroDivision(ZeroDivisionError::FloatDivision)` | The message is `float division by zero`: another text for the same exception type. Which one a call gives depends on where the division runs. Only a division of two Python floats raises: with a numpy scalar on either side the result is numpy's (`inf` or NaN and a warning), and what follows fails in another way or not at all. A step of `np.float64(0)` W raises `OverflowError: cannot convert float infinity to integer` where the float `0.0` raises `ZeroDivisionError`. The port takes the Python float: find out which type the reference has at the division (the settings deliver floats). | `kernel/problem/kernel_arrays` "stepless", `models/storage/levels_with_steps` "step 0.0 W fails" |
| A compiled function fails after it wrote to its arguments | write through `&mut`, return `Err`, do not undo | The arrays keep everything written before the failing statement: the slots before the failing one, and of the failing slot what its statements before the failure wrote (the state at the start of the slot, and the state of charge of the batteries that were charged or discharged already). A batch keeps the plans before the failing one. A caller that catches the error sees them. | `kernel/core/run_plan` "stalled: ...", `kernel/core/run_batch` "stalled: the second plan fails" |
| `math.exp(x)` in plain Python | `x.exp()`, then `Error::Overflow("math range error")` if the result is infinite and `x` is finite | Python raises `OverflowError`, Rust returns `inf`. | `models/thermal/defrost_at` "negative rate: exp overflows", "negative rate: exp just overflows" |
| numpy raises while the reference builds arrays | the message as a `ValueError` | The texts are behavior too: `could not broadcast input array from shape (2,) into shape (101,)` (an assignment of another length; length 1 broadcasts), `negative dimensions are not allowed` (`np.zeros` with a negative count), `Maximum allowed dimension exceeded` and `array is too big; ...` (a dimension from an argument, see "Arrays"). The range of a dimension is checked before its sign: a start slot of 2^63 + 25 on 24 slots is no dimension, 2^63 + 24 a negative one. | `kernel/problem/kernel_arrays` "tables", `kernel/simulate/simulate_thermal` "heated: a start behind the horizon", `kernel/simulate/simulate_thermal_from`, `models/storage/pack_storages_slots`, `models/storage/pack_discharge_floors_slots`, `models/appliance/pack_appliances_slots`, `kernel/problem/idle_cycles` |
| An index in compiled code | `eos_numeric::unchecked::{Unchecked, UncheckedMut}`: `array.get((i, j))?`, `array.set(i, value)?` with signed or unsigned positions | No index is checked. A negative signed index gets the length of its axis added once, then the element at the flat offset (row-major, 64 bit wrapping) is read or written. So `-1` is the last element, `-102` in a table of 101 the last element of the table before, and the int of a NaN, of an infinity or of a float beyond 64 bits (`i64::MIN` on x86-64) the first element of the next table. Inside the memory of the array that value is the result, as in the reference. Outside it Python reads what the process holds there (often 0.0, then a `ZeroDivisionError`) or corrupts its heap: the port returns `Error::Undefined` with the array, the index and the shape. | `models/storage/discharge` "storage 1, table index -1" to "table index -101", `kernel/selfconsumption/expected_direct_power_w` "an axis of one value", `kernel/simulate/simulate` scenarios `spill...`, `kernel/core/run_batch` "totals of three columns and four rows"; outside the memory: `rust/crates/eos-kernel/tests/undefined.rs` |
| An index or a shape in plain Python and numpy code | the exception as `eos_models::Error::Index` or `Error::Value` with numpy's text | numpy checks and broadcasts: `index 3 is out of bounds for axis 0 with size 1`, `tuple index out of range` (a Python tuple), `operands could not be broadcast together with shapes (3,) () (2,) ` (one entry per operand, `()` for a scalar, and a blank at the end), `could not broadcast input array from shape (3,) into shape (2,)`, `all the input array dimensions except for the concatenation axis must match exactly, ...`. An array of length 1 is repeated instead. For every argument of a public function ask what Python does with another length, and record it. | `models/thermal/unsupported_heat`, `models/thermal/heat_range_w`, `models/thermal/clip_heat_plan` "two slots: three values", `kernel/simulate/simulate_thermal` "heated: a start state without entries", `kernel/simulate/started` |
| numba refuses the types of a call | `eos_models::Error::Typing`, `Error::Overflow("int too big to convert")`: first the dimensions of every array the function indexes (`Unchecked::of`), then `compiled_ints` | A compiled function is compiled for the number of dimensions of its arrays and for 64 bit signed ints. An array of another number of dimensions raises numba's `TypingError` when the function is called, after the Python code before the call has run and before any int is converted, also when the function would do nothing (a batch without plans). It is raised only for an array that the function or one it calls indexes: `heat_share` takes dynamics of any number of dimensions. **The text of a `TypingError` is exempt from the comparison**: it is the report of a failed compilation, with numba's internal signatures, the candidates it tried and the paths of its installation and of the sources (for `table_entry` of a two-dimensional array it starts `Failed in nopython mode pipeline (step: nopython frontend)`, `No implementation of function Function(<built-in function getitem>) found for signature:`, `>>> getitem(array(float64, 2d, C), Tuple(int64, int64, Literal[int](0)))` and goes on for 50 lines that end in paths below `site-packages/numba`). The port reproduces the class and the moment (before any int is converted and before the function runs) with a text of its own (`tables has 2 dimensions, the compiled reference is written for 3`); the recorder writes the class with a fixed text (`parity.case.TYPING_MESSAGE`) and the replay compares the class. An int from 2^63 on raises `OverflowError: int too big to convert` once the function is compiled for signed ints, which every regular call before has done; this is what the port compares with. (In a fresh process a first call with 2^63 compiles the function for unsigned ints and returns a value: 1.0 for `table_entry` on ones, 0.0 for `base_electric_w` without heat.) | `models/storage/table_entry_storage`, `models/thermal/base_electric_w_slot`, `models/inverter/ac_charge_factor_inverter`, `models/thermal/heat_share` "one point: ...", `kernel/core/run_plan_given`, `kernel/core/run_batch_given` "bare: no plan, storage tables of one dimension"; `kernel/simulate/simulate_thermal` "heated: a heat plan of three dimensions, a start state without entries" (the error before the call) |
| The result does not follow from the source and the input | `eos_models::Error::Undefined(text)` | Not an exception of the reference. Three inputs, and no other, are reported so: compiled code reads or writes outside the memory of an array (above); several charge rates of which one is NaN (the order of a Python set with a NaN follows from the addresses of its floats; a single NaN rate is defined); and an array of more than 2^35 bytes (32 GiB), or one this machine does not reserve (which can be at or below that bound), where the reference ends for lack of memory in a way that depends on its machine: the multiples of a charge power step, and every array whose size comes from an argument. An exception that every order of the rates raises comes first: with the rates NaN and 1, a step of 0 W is `ZeroDivisionError`, a NaN step `ValueError("cannot convert float NaN to integer")` and a step of 1e-320 W `OverflowError`; with the rates NaN, 0.5 and 1 at 1 W, a step of 2^-65 W is `ValueError("Maximum allowed size exceeded")` of `np.arange` from either positive rate to the other; and so is an exception of a later storage of the same call. The text names the input and the reason. Everything else an input can do is ported, however odd. | `rust/crates/eos-kernel/tests/undefined.rs`, `rust/crates/eos-models/tests/golden_storage.rs` "levels_that_python_does_not_define_are_errors", "arrays_of_more_memory_than_the_bound_are_undefined"; the exceptions that come first: `models/storage/levels_with_steps` "a NaN and one positive rate, step 0" to "a NaN, a finite and an infinite rate, an infinite step", `models/storage/levels_with_steps` "rates NaN, 0.5 and 1, ...", `models/storage/pack_storages` "several rates with a NaN, then ...", `kernel/problem/kernel_arrays` "nanstep", "nantable", "nanrange" |

### Numbers and shapes in messages

Messages of the reference hold numbers: `f"{value}"`, `f"{value!r}"`, `f"{heat:.1f}"`,
`f"{array.shape}"`. Use `eos_numeric::pyfmt`, never `{}` or `{:?}` of Rust.

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `repr(x)`, `str(x)`, `f"{x}"` of a float | `pyfmt::float_repr(x)` | Python switches to an exponent below `1e-4` and from `1e16` on (`1e+16`, `1e-05`). Rust's `Display` (`{}`) never does (`10000000000000000`, `0.00001`); its `Debug` (`{:?}`) switches at the same two places but writes `1e16` and `1e-5`. `nan`, `inf`, `-inf`, `-0.0` as Python writes them. | `pyfmt/float_repr_each` "special values", "powers of ten" |
| the digits of `repr(x)` | `pyfmt::float_repr(x)` | Both languages write the shortest digits that give the float back. Where two such texts exist, Python takes the one nearest to the exact value of the float (a half goes to the even digit) and Rust's formatter does not always: `1004307895972510.2` in Python, `...510.3` in Rust. 5 of the 1200 values of "random magnitudes" differ. | `pyfmt/float_repr_each` "ties of the last digit: ...", "random magnitudes" |
| `f"{x:.1f}"` and other fixed decimals | `pyfmt::float_fixed(x, decimals)` | Rounds the exact value of the float, like Rust's `{:.1}`; large values are written out in full (`1.5e300` has 301 digits). | `pyfmt/float_fixed_each` |
| `f"{a.shape}"`, `str(tuple)` | `pyfmt::shape_repr(&shape)` | `(3,)` with its comma, `()`, `(2, 48)`. | `pyfmt/shape_text` |

### numpy

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `np.array_equal(a, b)` | compare the shapes, then every element with `==` | Arrays of other shapes are not equal (no broadcast), a NaN equals nothing (two plans with the same NaN differ), `0.0` equals `-0.0`. Do not compare bits. | `kernel/simulate/shared_thermal_load` "heated: two plans with the same NaN", "heated: heat 0.0 and -0.0", "heated: heat of another shape" |

### What the port does differently

Each of these is a decision, not an oversight. None changes a float of a result.

- **Results are owned copies.** The reference hands out arrays of its caller: the
  `import_price_per_wh` and `feed_in_tariff_per_wh` of a `SimulationResult` are views of
  the arrays of the problem, `shared_thermal_load` returns the load array of the problem
  itself (without thermal devices or without plans), the device arrays of a result are
  views of one array, and `kernel_arrays()` returns the dict the problem keeps. A write
  to one of them changes the problem or the other results. In Rust these are values of
  their own or shared references that cannot be written. Checked on `4b3ac889`: no code
  in `src/akkudoktoreos` writes to an array of a simulation result, of
  `shared_thermal_load`, of `kernel_arrays()` or of a `PlanningProblem` after it was
  built (every in-place write, every name bound to such an array and every function that
  writes to a parameter was followed; the price arrays of a result are only read with
  `tolist()` in `server/rest/optimizecompat.py:384` and `:426`). A new caller that writes
  to one needs this decision again.
- **A problem cannot be changed, and a failed kernel setup is kept.** The frozen
  dataclass of the reference still lets its arrays be written, and `kernel_arrays()`
  builds the kernel arrays again on every call after a failure, so a write to an array
  inside the problem can turn a failure into a result. `PlanningProblem::kernel_arrays`
  keeps the error and returns it on every call. For an unchanged problem both fail the
  same way every time (`kernel/problem/kernel_arrays` "stepless", "tables").
- **Floats are Python floats.** Every `f64` of a parameter stands for a Python `float`.
  A numpy scalar in its place behaves differently in a division by zero (see
  "Failures"), and the port does not model it.
- **Indices and slots are unsigned.** Python counts a negative index from the end
  where it indexes with it: `heat_range_w(-1)` is the range of the last slot. Where it
  checks the slot it refuses a negative one: `simulate(start_slot=-1)` raises
  `ValueError("start_slot -1 is outside of 0 ... 1.")` on a problem of one slot. No
  caller in `src/akkudoktoreos`
  passes a negative slot or index to a function of the ported modules: the slots come
  from `range(...)`, from `max(..., 0)` or from the first changed slot of a plan
  (`optimization/solution.py:542`, `optimization/objective.py:424`,
  `optimization/search/search.py:480`, `optimization/search/warmstart.py:208`,
  `optimization/search/dpkernel.py:665`). So the public functions take `usize`. Inside
  the compiled functions the indices the reference computes are signed and keep
  Python's meaning (`eos_numeric::unchecked`).
- **Equality with a NaN.** `==` of a Rust type compares floats by value: a
  `StorageParams` with a NaN is not equal to itself. Python compares the fields of a
  dataclass as a tuple, which takes the same object for equal first, so there it is
  equal to itself and to another one that holds the same float object. The dataclasses
  of the reference with `eq=False` (`PlanningProblem`, `ThermalParams`, the results)
  compare by identity: the Rust problem and `ThermalParams` have no `==`, and that of
  the Rust results is for tests.
- **A `ThermalResult` is checked when it is built.** `ThermalResult::new` refuses arrays
  that do not belong together; the reference takes any and fails later in numpy. The
  run shares before the start (`initial_share`) are not checked, as `simulate_thermal`
  hands them on unchecked: `started` and `state_at` fail on them as in Python.
- **`Undefined` instead of the memory of the process.** See "Failures".

### Data of the reference

The load table of `selfconsumption.load_table()` is a pickle of a scipy object. The
kernel compiles in a file of plain numbers instead
(`rust/crates/eos-kernel/data/load_table.bin`), written and checked by
`python -m parity.loadtable [--check]`. The case `kernel/selfconsumption/load_table`
proves that Rust reads the bits of the reference. When the data of the reference
changes, write the file again and record the case again.

### What golden cases of a simulation need

Found by breaking the port on purpose: each of these changes passed all cases built
from realistic problems.

- **A regrouped subtraction passes most realistic cases.** `a - b - c` and
  `a - (b + c)` differ when the sum `b + c` rounds: for `a = b = 1` and `c = 2^-53` the
  first is `-2^-53` and the second `+0.0`. On the states of charge and energies of a
  realistic problem the two often agree, and a sum over the slots can hide one unit in
  the last place. The cases that showed the grouping have slots of 0.3 h, devices that
  lose more than half of the energy, and values that cross a power of two (scenario
  `uneven`; `models/thermal/comfort_hours` "rooms just below 16 degrees, bands just
  above, a heavy second tier"; `kernel/simulate/simulate` "uneven: batteries only export,
  PV is not stored"). The same holds for a regrouped product: `w * slot_h * scale *
  factor` against `w * slot_h * (scale * factor)` shows with a rated power of 0.1 W and
  a first slot fraction of 0.1 (`kernel/simulate/simulate` "accap: the AC limit scales
  the charge power, then the fraction of the plan").
- **A tolerance is behavior at three places.** `x <= limit * (1.0 + 1e-9)` needs a value
  within the window and one just outside: the two exclude every tolerance below the
  distance of the first and from the distance of the second on, and none between them,
  so put both close to the limit of the window. Whether the comparison is `<=` or `<`
  shows only with a value exactly on the limit, which needs a case of its own. Rounding
  alone stays some 1e-14 from a limit; craft the inputs (`kernel/core/discharge_to_ac`
  "... a request 4e-13 above what is delivered" and "4e-12"; `kernel/core/shave_peak`
  "an excess 4e-13 ..." and "4e-12"; scenario `flat`, whose nearly flat efficiency
  curves put the solved energy on both sides of that window; on the limit: scenarios
  `shave`, `exportlimit`, `ratesempty` and `rateshalf`,
  `models/storage/levels_with_steps` "a multiple exactly 1e-9 from a level").
- **The operand order of `min` and `max` shows only with NaN and `-0.0`.** Scenario
  `hollow` has them in forecasts and plans, the one-slot scenarios `exportnan` and
  `spill...` in one place each. A NaN that reaches a state of charge (PV, load, a level
  of the plan) spoils every later slot, so replay such a problem with a reference state
  per slot (`kernel/simulate/simulate` "hollow: plan 0 with reference states"). A NaN
  price does not travel: it changes the cost or revenue of its slot and the totals.
- **One slot shows one decision.** A problem of one slot with unit numbers and one odd
  value (`parity/targets/kernelscenarios.py:_edges`) pins a comparison or an order that
  the random plans of a realistic problem pass by: the order of the appliances in a sum,
  a comparison at an exact limit, the sign of a zero.
- **Name problems and plans, do not repeat them.** A problem is recorded once
  (`kernel/problem/scenario`), its random plans once (`kernel/simulate/plans`); every
  other case names the scenario and the position of the plan, and the Rust test builds
  both from those two cases (`rust/crates/eos-kernel/tests/support/mod.rs`).

## scipy (`eos-scipy`)

Three functions of scipy 1.17.1 as the reference calls them: `scipy.linalg.expm`
(`thermal/thermallearning.py:rc2_transition`, `thermal/thermaldistribution.py`),
`scipy.optimize.least_squares` (`thermal/thermallearning.py:fit_room_model`) and
`scipy.interpolate.RegularGridInterpolator` with the reference's own module
`utils/gridinterpolator.py`. All three are replayed bit for bit
(`parity/golden/scipy`, recorded by `parity/targets/scipypieces.py`); no case uses a
tolerance. Each rule names the golden case that fails without it.

**What the bits depend on.** scipy and numpy do their linear algebra in OpenBLAS (0.3.30
in `scipy.libs`, 0.3.31 in `numpy.libs`), which picks its kernels by the processor at run
time and splits work over threads. The port repeats the **Haswell kernels** (AVX2 and
FMA: every x86-64 processor with AVX2 and without AVX-512, also Zen) **in one thread**,
as the recorder pins it (`OPENBLAS_NUM_THREADS=1`). On a processor with AVX-512 OpenBLAS
takes other kernels and numpy other loops for `exp` and `**`. So "bit for bit" means: the
bits of the reference on the machine class and with the thread count of the recorder.

**The contract is one OpenBLAS thread**, as for the other ports. The reference does not
pin the thread count, and Python with the default thread count of a machine gives other
last bits for the reference's own matrices: with several threads `dgetrs` gives each
thread some of the right hand sides, and from 12 rows on the results differ. Measured in
the review on an i9-13900K (Haswell kernels, 22 threads by default): of 78 matrices of
`step_distribution` for buffered water (12 x 12), 41 changed at 16 threads and 24 at 4.
The example in the golden cases (`scipy/linalg/expm_each_one_thread`): the building and
the buffered water distribution of `tests/test_thermaldistribution.py`, all five nodes
at 20 °C, 1723.4 W, 6 °C outside, 900 s. `expm[9, 0]` is `0x1.d2bb6487099afp+1` in one
thread and in the port, and `0x1.d2bb6487099aep+1` at 22 threads, which moves
`buffer_to_water_energy_j` of `step_distribution` from `183561.1075118184` to
`183561.10751181695`. The recorder checks both one-thread values when it records. A
comparison of the port with a running Python is only valid with
`OPENBLAS_NUM_THREADS=1`. In the same review the smaller matrices of the reference did
not change with the thread count, and neither did fits of four parameters up to 150001
residuals; `np.dot` of two vectors did from 10001 elements on.

### BLAS and LAPACK (`openblas`, `lapack`)

- **The kernels fuse, the Fortran does not.** A multiply-add is fused (`fma`) exactly
  where the assembly of the kernel has a `vfmadd`, and the LAPACK routines compiled from
  Fortran (`dgetf2`'s frame, `dgebd2`, `dlarfg`, `dbdsqr`, `dlasv2`, `dlartg`) have none.
  The functions name the kernel file. A helper `fma` is private to `openblas.rs`; the
  workspace forbids `f64::mul_add` everywhere else.
- **Each kernel has its own order of summation**, and often a second one for the last
  rows or columns: `ddot` (16 elements in four fused vectors, the rest unfused),
  `dgemv('N')` (columns in fours, then a pair, then one; rows in fours with unfused
  tails), `dgemv('T')` (four fused lanes for four columns, two unfused ones for a pair,
  fused tails), `dgemm` (the last column of an odd count keeps four sums),
  `daxpy`/`dger` (fused up to a multiple of 16 rows). The shapes of `scipy/openblas/*`
  are those the callers reach, not all: `dgemm` square up to 32, 40 random shapes up to
  32 and ten tall ones up to 1030 x 4; `dgemv('N')` 4 to 32 rows with 1 to 12 columns, 1
  to 3 rows with 1 to 13 columns, 20 taller ones up to 79 rows and 25 columns, and five
  of 2048 to 4100 rows; `dgemv('T')` 1 to 21 rows with 1 to 9 columns, 40 taller ones up
  to 70 rows and two of more than 2048 rows; `dger` 1 to 40 rows with 1, 2 and 5 columns;
  `dgetrf` 1 to 32; `dgetrs` 2 to 32 rows with 2 to 40 right hand sides. The fits and
  decompositions of the cases above them reach the same kernels with other shapes.
- **`dgemv` returns for `alpha == 0`** after the caller's multiplication by `beta`: `y`
  stays as it is, also where the matrix holds NaN or an infinity
  (`scipy/openblas/dgemv`, `dgemv_t`, `dgemv_strided`: "alpha of zero over NaN and
  infinity", first `dgemv(0, [[inf]], [1], beta=1, y=[1])`, which is `[1]`).
- **The blocks of 2048 rows of `dgemv('N')` do not show in one thread**: the kernel
  writes each block straight into `y` and computes each row on its own
  (`scipy/openblas/dgemv`, "2048 rows and more", up to 4100 rows).
- **`idamax` with NaN is the instructions of the kernel** (`iamax_sse2.S`). The maximum
  is kept in four pairs with `maxpd`, which returns the new element unless the kept one
  is larger: a NaN that comes in replaces the kept value, and the next element of that
  half of the pair replaces the NaN. The search then compares eight elements at once
  with `cmpeqpd` (never true for NaN) and single ones with `comisd` (true if either
  side is NaN). From nine elements on the kernel reads aligned pairs, so the result also
  depends on whether the column starts on a multiple of 16 bytes. A Python model of this
  agreed with `scipy.linalg.blas.idamax` on 200000 random vectors with NaN at both
  alignments. `dgetrf` takes the alignment of each column from a matrix that starts on
  16 bytes, as numpy allocates and `scipy.linalg.lapack.dgetrf` passes it
  (`scipy/openblas/dgetrf`, "NaN": `[[1, 0, 0], [NaN, 1, 0], [3, 0, 1]]` has the pivot
  rows 1, 1, 2, and 189 more matrices of 1 to 32 rows). A pivot that is NaN is neither
  exchanged nor divided by. `expm` factors the second matrix of its array `Am`, `n * n`
  doubles after the start, and the port passes that offset; no result of `expm` shows it,
  because a NaN in the factors makes every element of the result NaN (measured on 4000
  matrices of 9 to 32 rows), apart from the zeros `expm` writes into the other triangle
  of a triangular matrix (the identity of 9 rows with NaN at [0, 1]: all 81 elements of
  the factors are NaN, the 36 below the diagonal of the result are zeros).
  **The public `dgetrf` assumes that start for every matrix** and has no parameter for
  another: scipy's `dgetrf` copies its argument into an array numpy aligns, and so do
  all callers in EOS. A view 8 bytes after a multiple of 16 that `overwrite_a=True`
  passes on (`np.zeros(82)[1:].reshape((9, 9), order='F')`) gives other pivots in
  OpenBLAS: the identity of 9 rows with the first column `[2, 3, 2, 4, 4, 2, 4, NaN, 2]`
  has the pivot rows `[3, 1, 2, 4, 6, 5, 6, 7, 8]` (from 0) aligned and in the port,
  `[0, 1, 2, 3, 4, 5, 6, 7, 8]` on that view (`tests/limits.rs` holds the first).
- **`dgemv('N')` with a strided `x` has no kernel for a pair of columns**: after the
  groups of four each column goes alone. `dlarf` applies a reflector from the right this
  way (the reflector is a row of the matrix), so the singular value decomposition of a
  matrix of 7 columns or more needs it (`scipy/openblas/dgemv_strided`,
  `scipy/linalg/svd_each_random`).
- **`dnrm2` computes in the 80-bit registers of the x87**: the squares are added with a
  mantissa of 64 bits in four sums, and the root is rounded to a double once. A sum of
  squares in doubles gives other last bits. The port has a small soft float for it
  (`Extended` in `openblas.rs`; `scipy/openblas/dnrm2`, whose sweep "the rounding of the
  sums of 64 bits" holds the rare cases: a carry into the next power of two, and a sum
  that lies above the middle of two numbers only by a bit that was shifted out).
- **`dgesdd` for at most 25 columns** (`jobz='S'`, as `scipy.linalg.svd(a,
  full_matrices=False)` calls it): with `m >= int(11 n / 6)` a QR factorization first
  (path 3 of the Fortran), else the bidiagonalization of the matrix itself (path 5),
  both unblocked. `dbdsdc` then calls `dlasdq`: the QR iteration `dbdsqr`, **whose
  result `dlasdq` sorts into ascending order, and `dbdsdc` back into descending order**,
  both with a selection sort and strict comparisons. Without the two sorts the vectors
  of equal singular values come in another order (`scipy/linalg/svd_each_special`:
  matrices of rank one, of ones, with orthonormal columns). Above 25 columns `dbdsdc`
  divides and conquers, which is not ported: `svd` returns a typed error.
- **numpy's `a.dot(x)` is `dgemv` on the memory of the array**: for a C ordered `a` the
  transposed kernel, for `a.T` the plain one. Vectors do not reach `dgemv`
  (`cblas_matrixproduct`): a vector of one element is a scalar, so two of them give the
  plain product (`-0.0 * 1.0` stays `-0.0`, where `ddot` starts its sum at `+0.0`), and a
  column times one element is `daxpy` into zeros (`-0.0` becomes `+0.0`; a multiplier of
  0 returns the zeros untouched, also for NaN and infinity in the column; fused up to a
  multiple of 16 rows). A matrix of one row times a longer vector is `ddot`
  (`scipy/openblas/dot_matrix_vector`; `scipy/optimize/least_squares_one_residual`,
  whose gradient `J.T.dot(f)` of one residual is such a product: with a residual of 0 and
  a Jacobian of NaN the fit of two parameters or more succeeds with a gradient of zeros,
  `daxpy` with a multiplier of 0; with one parameter it is the plain product, NaN, and
  `svd` raises `ValueError: array must not contain infs or NaNs` in both;
  `scipy/optimize/intersect_trust_region` and `solve_lsq_trust_region` for `np.dot` of
  two vectors of one element). scipy's `svd` returns Fortran ordered arrays, and
  the finite-difference Jacobian of `least_squares` is one too (the transposed view of an
  array of differences), so `J.T.dot(f)` and `U.T.dot(f)` take the transposed kernel and
  `np.sum(J**2, axis=0)` is numpy's pairwise sum of each column.
- **Limits, by a typed error, never a panic:** what scipy computes and the port does not
  is an error with the class name `NotImplementedError` and a message "Not ported: ...
  scipy computes there." that names the limit: matrices that are not diagonal above 32
  rows in `expm`, where a diagonal one takes scipy's shortcut and is computed, and every
  matrix above 32 rows in `pick_pade_structure`, which has no shortcut
  (`LinAlgError::TooLarge`); above 32 columns in `dgemm`, `dgetrf` and `dgetrs`
  (`NotPorted`; OpenBLAS blocks `dgemm` and `dgetrs` there and factors recursively from
  34 columns on, so `dgetrf` of 33 columns is a limit of the port only), `dgetrs` with
  one right hand side (`NotPorted`), a singular value decomposition of more columns than
  rows, of more than 25 columns (`SvdError::ShapeNotPorted`) or of a stack of matrices
  (`SvdError::StackNotPorted`; a stack without matrices raises scipy's `ValueError`,
  `SvdError::ZeroSizeBatch`), `pick_pade_structure` of anything but one square matrix
  of two rows or more (`LinAlgError::NoPadeStructure`; scipy's `expm` never asks for it
  there). The checks of scipy come first, with its exceptions. `tests/limits.rs` holds
  each of them: no golden case can, the reference returns a result there. `dgemv('N')`
  has no limit, and a NaN in a pivot column is computed, see above.

### `expm`

- **Padé order 3, 5, 7, 9 or 13 with scaling and squaring** as
  `scipy/linalg/_matfuncs_expm.c` chooses them (`pick_pade_structure`, recorded as its
  own cases `scipy/linalg/pick_pade_structure_*`), on the transposed data: scipy copies
  the C ordered matrix and passes it to Fortran routines.
- **The backward error can reject an order the norm accepts.** For a matrix far from
  normal the estimates `d4` to `d10` are small while the powers of `|A|` are not:
  `c * [[1, 1], [-1, -1]]` (its square is zero) goes through all five orders as `c`
  grows, and through up to 19 squarings that only the last correction adds
  (`scipy/linalg/pick_pade_structure_backward_error`). `d10` is the norm of `A^10` alone,
  computed into the memory that held `A^8` (the last four matrices of that case).
- **Order 13 adds to working memory.** The last product of the numerator of order 13 in
  `pade_UV_calc_d` is a `dgemm` with `beta = 1` on `Am[3]`, which still holds `A^6`; the
  port passes the same `beta` (`scipy/linalg/expm_each_dense`).
- **A ratio of norms equal to the largest one of an order takes the next order**: scipy
  compares with `<`. Four matrices that are zero apart from their first superdiagonal
  meet the four thresholds in every bit and take the orders 5, 7, 9 and 13 without
  scaling (`scipy/linalg/pick_pade_structure_thresholds`, `expm_each_thresholds`; the
  test asserts the orders).
- **A singular denominator is no error.** scipy overwrites the `info` of `dgetrf` (a zero
  pivot) with that of `dgetrs`, which is 0, and returns the infinities and NaN of the
  division: `2**54 * [[1, 1], [-1, -1]]` has order 9, no scaling and a second pivot of
  exactly zero and gives `[[inf, inf], [-inf, -inf]]`; with `2**55` every element is NaN
  (`scipy/linalg/expm_each_singular`, `pick_pade_structure_singular`; the recorder checks
  the zero pivot). The matrices of `scipy/linalg/expm_each_extreme` overflow to infinity
  and NaN without a pivot of zero. NaN and infinite input give no error either
  (`scipy/linalg/expm_each_nonfinite`).
- **Diagonal and triangular matrices take their own paths**: `exp` of the diagonal; exact
  zeros in the other triangle and, if scaled, the diagonal and first off-diagonal
  recomputed after each squaring (`scipy/linalg/expm_each_triangular`,
  `expm_each_diagonal`).

### `least_squares`

- **It has to be bit for bit.** The Jacobian is a forward difference with a step of
  `1.5e-8`, so one last bit of a parameter changes its entries by about `1e-7` of their
  size. Measured on 24 fits of `fit_room_model`: adding one last bit to the singular
  values of scipy's own decomposition moved `fit.x` by `5e-8` to `5.6e-4` of its size
  (median `4e-6`) and `nfev` in 3 fits. A port that is only accurate cannot keep the
  bound of `1e-9` of `Exempt::ThermalModelFitting`; this one needs no tolerance.
- **The residual function is called in scipy's order**: at the start, once per column of
  each Jacobian, once per tried step. `VectorFunction` keeps the last point and spares a
  call for a point that is equal to it (`==` on each value, so not for NaN): after many
  shrunken steps the tried point no longer moves and `nfev` counts calls that never
  happen (`scipy/optimize/least_squares_nonfinite`, "NaN at every step until the default
  max_nfev": `nfev` 300, 275 calls). The golden cases give the function as the recorded
  sequence of its evaluations, and the replay fails on the first point that differs in a
  bit.
- **The start is evaluated before it is checked.** Residuals that are not finite at `x0`
  raise only after the first Jacobian was computed. A Jacobian that is not finite raises
  from `scipy.linalg.svd` (`ValueError: array must not contain infs or NaNs`); a tried
  step with residuals that are not finite shrinks the trust region
  (`least_squares_nonfinite`).
- **Two costs of one point.** With a loss, the cost at the start is
  `0.5 * sum(rho * f_scale**2)`, the cost of a tried step `0.5 * f_scale**2 * sum(rho)`.
  The two differ in the last bit; the port keeps both forms
  (`least_squares_loss_and_scale`).
- **`**` is three functions**: `x ** 2` and `x ** 0.5` of an array are a product and a
  root, `t ** -0.5`, `t ** -1.5` and `denom ** 3` are `pow` of the C library, and `**` of
  a numpy or Python scalar (`Delta ** 2`, `(alpha_lower * alpha_upper) ** 0.5`,
  `f_scale ** 2`) is `pow` for every exponent.
- **`gtol` replaces a status.** After a step that satisfied `ftol` or `xtol`, scipy still
  computes the Jacobian, and a small gradient then ends with status 1
  (`least_squares_termination`).
- **The differencing checks the point it is given.** `approx_derivative` raises
  ``ValueError("`x0` violates bound constraints.")`` for a point outside of its bounds,
  after the residuals of that point and before the first column. The start can be
  outside: `make_strictly_feasible` moves a start on a bound to the middle
  `0.5 * (lb + ub)` when the bounds are too near for a relative step, and that sum
  overflows for bounds near the largest float
  (`scipy/optimize/least_squares_tight_bounds`, with the number of evaluations).
- **`f_scale ** 2` of a Python float raises.** For a loss, `least_squares` computes the
  cost of the start after the first Jacobian, only to print it:
  `OverflowError("(34, 'Numerical result out of range')")` for an `f_scale` from about
  `1.34e154` on, where the squares of numpy in the iterations would give infinity
  (`scipy/optimize/least_squares_f_scale`).
- **The number of residuals may change from call to call**, and numpy decides what
  happens (`scipy/optimize/least_squares_residual_counts`, 44 patterns with their
  evaluation counts). In a Jacobian the residuals of a column are subtracted from those
  of the base point as they come: one residual broadcasts against many, two other
  numbers raise at once (`operands could not be broadcast together with shapes (3,)
  (2,) `, with the space at the end); the differences are stored after all columns, and
  one that is longer than the base raises then (`could not broadcast input array from
  shape (2,) into shape (1,)`). A tried step with another number is accepted by the
  linear loss; `soft_l1` takes one residual for all and raises for other numbers. After
  such a step the Jacobian has the new number of rows, and the fit can end with a
  result of that shape; else the next iteration stores it into the arrays of the first
  number (one row is repeated, other numbers raise), and `soft_l1` raises for one
  residual (`non-broadcastable output operand with shape (1,) ...`).
- **Comparisons that hold with equality** are golden cases of their own: the helpers of
  `scipy.optimize._lsq` are recorded directly (`scipy/optimize/select_step`,
  `solve_lsq_trust_region`, `intersect_trust_region`, `minimize_quadratic_1d`,
  `update_tr_radius`, `check_termination`, `find_active_constraints`,
  `make_strictly_feasible`, `scale_for_robust_loss_function`, replayed by
  `tests/private/optimize.rs` as unit tests of the private functions), and
  `scipy/optimize/least_squares_ties` holds fits with a step of exactly 0.95 of the
  radius and ratios of exactly 0.25 and 0.75. Five comparisons give the same result
  with and without equality; a comment at each says why.
- **What a recorded trace proves, and what not.** The replay fails unless the port asks
  exactly the recorded points, in order and all of them, whether the fit ends with a
  result or an exception. It cannot show a wrong residual function, a wrong order or
  preparation of the data before the optimizer, or anything about points the reference
  never asked. The port of `fit_room_model` therefore needs a test of the whole fit with
  its own residual function, next to these traces.
- **Not ported, by a typed error:** a problem without any finite bound or without
  parameters (scipy runs `trf_no_bounds`) and more than 25 parameters are
  `LeastSquaresError::{NoBounds, NoParameters, TooManyParameters}` with the class name
  `NotImplementedError` and a message "Not ported: ... scipy computes there.", returned
  after scipy's checks of the arguments and before the first evaluation
  (`tests/limits.rs`). Not offered at all: the methods `dogbox` and `lm`, the losses
  other than `linear` and `soft_l1`, `jac="3-point"`, `"cs"` or a callable,
  `tr_solver="lsmr"`.

### `RegularGridInterpolator` and `utils/gridinterpolator.py`

- **Both backends, with two differences.** The numpy backend of the reference and
  scipy's compiled `evaluate_linear_2d` add the four corners in the same order, 00, 01,
  10, 11, without fusing, then put the fill value at points outside of the grid and then
  NaN where a coordinate is NaN. They differ in the sign of zero: scipy starts its sum
  at `+0.0`, so where all four terms are `-0.0` it returns `+0.0` and numpy `-0.0`. On
  the unit square with values of `-0.0` and the fill value -1, the points (0.25, 0.25),
  (1, 1), (2, 2) and (NaN, 2) give `-0, -0, -1, NaN` with numpy and `+0, +0, -1, NaN`
  with scipy (`scipy/gridinterpolator/switchable_grid_interpolator_points`, the last two
  sweeps). And they differ in the shape for one flat pair `[x, y]`: the numpy backend
  returns an array without dimensions, scipy one of length one, and scipy reads longer
  flat arrays as pairs where numpy raises
  (`scipy/gridinterpolator/switchable_grid_interpolator_shapes`).
- **`RegularGridInterpolator` limits, by a typed error:** values of more than two
  dimensions (scipy interpolates each element of the other dimensions) and an axis
  without points (scipy accepts the grid and then reads outside of its arrays, so there
  is nothing to reproduce) are `RegularGridInterpolatorError::ValueDimensionsNotPorted`
  and `AxisWithoutPoints`, class name `NotImplementedError`, after scipy's own checks
  (`tests/limits.rs`).
- **The pickle of the table is read without Python.** `load_grid_interpolator` is
  CPython 3.13's C unpickler for the binary protocols with `find_class` of the reference,
  and the checks of numpy 2.4 for `_reconstruct`, `numpy.dtype`, `ndarray.__setstate__`
  and `dtype.__setstate__`: what the reference reads, it reads with the same values, and
  what the reference rejects, it rejects with the same exception class and message
  (`scipy/gridinterpolator/load_grid_interpolator_*`).
- **scipy pickles the values as the caller passed them.** `RegularGridInterpolator`
  converts integers to float64 but keeps every inexact dtype, so real dumps hold values
  of `float16`, `float32`, `longdouble`, `complex64`, `complex128` and `clongdouble`, in
  both byte orders and both memory orders, and the fill value as the caller's object.
  Measured on such dumps (`load_grid_interpolator_dtypes`, `load_grid_interpolator_fills`,
  `switchable_grid_interpolator_table_fills`): `np.asarray(values, dtype=float)` takes
  the real part of a complex number (numpy warns and goes on), rounds an x87 long double
  to the nearest double (ties to even; a pattern without the integer bit is NaN, the
  exponent 0 gives zero with the sign), and a fill value may be an integer of `-2**63` to
  `2**64 - 1`, an array of one number of the shape `()` or `(1,)`, or a list or tuple of
  one such number, float or array of the shape `()` (both backends store it like the
  number). A dtype with
  metadata (`np.dtype('f8', metadata={'unit': 'W'})`) is pickled with a state of version
  4 whose ninth item is the dict; it is read and does not change the values.
- **The loader returns arrays in C order.** The reference keeps the memory order of the
  pickle: the values of a column-major dump stay in Fortran order, and the axes of a
  grid that is a column-major matrix are strided views of its rows. The port holds the
  same elements at the same indices in owned C-order arrays; the replays of
  `load_grid_interpolator` take the layout from the record (`layouts_as_recorded` in
  `tests/common/mod.rs`), so they compare the elements, not the layout.
- **A native array shares its dtype object.** `ndarray.__setstate__` swaps the bytes of
  a big-endian array at once, but an array in the byte order of the machine keeps the
  dtype object of the pickle, and a later `BUILD` on that dtype changes how its bytes
  are read (`load_grid_interpolator_states`, "the dtype of the values turned around
  after the array").
- **The reads are those of `io.BytesIO`.** The unpickler keeps the bytes of its last
  read, reads a frame whole and rewinds, and drops the rest of its buffer when an
  argument needs more than it holds (`load_grid_interpolator_opcodes`). The recorder
  passes a `BytesIO`. The reference opens the table by its path, where Python prefetches
  through `peek`: for a pickle whose argument crosses the end of a frame (no pickler
  writes one) the two readers of Python differ. `load_grid_interpolator` is the first;
  `load_grid_interpolator_file` reads a file and refuses by two rules of the requested
  count against the bytes available: an argument or line the buffer holds only in part,
  and a count of at least 131072 bytes beyond the end of the file, also for the bytes of
  `BINBYTES8` and `BYTEARRAY8` (see the eos-core section, "A table read from a path").
- **The memo of a pickle is a map, and `MEMOIZE` counts.** The C unpickler gives
  `MEMOIZE` the number of memoized objects as its index, not the index after the largest
  one (`load_grid_interpolator_rejected`, "MEMOIZE after an index further on"). It keeps
  the memo as a list up to the largest index and raises `MemoryError` where the memory
  does not suffice for an index near `2**31`, which depends on the machine; the port
  keeps a map and reads such a pickle.
- **Not ported:** `configured_grid_interpolator_backend` (the caller passes the backend),
  and scipy's path for values that are not writeable.
- **What the loader does not read is a typed error, not an exception of the reference:**
  `PickleError::Unsupported` (class name `NotImplementedError`, "Not ported: ...").
  Python goes on in each of these, mostly into another exception: the opcodes of the
  text protocols apart from `GLOBAL` and `PERSID`, `READONLY_BUFFER`; calls and states
  of other forms than numpy writes (a dtype that is no number, a dtype state whose
  metadata is not a dict, which `__setstate__` keeps and numpy pickles again but
  `np.dtype(..., metadata=...)` does not take, a `BUILD` on other objects, a state that
  would change numpy's own dtype singleton); `SETITEM` on a bytearray or an array and `APPEND` to a
  bytearray (`SETITEM` on a list, and the index conversion before the `TypeError` of a
  string, bytes, a tuple, a set or a dtype, are ported); an array that never got a state
  but has elements (numpy leaves its memory uninitialised); a method that is neither a
  string nor an integer (Python formats a float, bytes or a list into its message); a
  fill value outside the set above (a sequence of one array of one dimension raises
  when a point lies outside; a sequence of several items is assigned to the points
  outside the grid and raises unless there are as many; for other objects the
  two backends of the reference differ or raise); values from lists whose items are
  arrays or strings (`[np.arange(4.)] * 3` and `[['1', '2', '3', '4']] * 3` load in
  Python); lists nested deeper than a table or with rows of several lengths; a list that
  names its rows so often that the table has more elements than the pickle has bytes (as
  many as it has bytes load); a grid that is a string of two characters (numpy parses
  each one), a dict or a set of several items. `tests/loader_limits.rs` holds them.
- **A lone surrogate in the text of an error** (a method `chr(0xd810)`, the names of
  `STACK_GLOBAL`), which Python keeps, cannot be held by a Rust string: the port writes
  it as its escape, `\ud810` (`tests/loader_limits.rs`, "a lone surrogate").
- **Memory.** The loader's values live in one arena and are named by index, so a
  container that holds itself is freed with the arena (`tests/loader_memory.rs`), and
  the memory is linear in the length of the pickle: arrays stay slices of the input
  until the loader converts the two axes and the table, and a string that is the data of
  many array states is encoded to Latin-1 once (256 arrays over one string of 65536
  characters, 76 kB, took 16 MiB with a copy for each; `tests/loader_memory.rs` checks
  the peak). An allocation that fails in
  Python for a size the address space can hold (`MemoryError`) is outside parity: a
  length beyond the data is `pickle data was truncated` here, and the memo index near
  `2**31` above loads.

## eos-time (dates, durations, time zones)

`crates/eos-time` ports `utils/datetimeutil.py` with the parts of pendulum 3.3.0,
python-dateutil 2.9.0, CPython 3.13 `datetime`/`zoneinfo`/`time`/`re`/`str.format` and
tzfpy 2.1.2 that it calls, and the date, time and duration operations EOS callers use.
No date library is used (`chrono`, `jiff` and `time` normalize gaps and folds, parse and
format differently, and carry their own zone data). The golden cases in
`parity/golden/datetimeutil/` name the rules below in brackets; where a rule has no case,
the bullet says how it was checked.

- Zone data: Python's `zoneinfo` (and pendulum's `Timezone`, a subclass) reads
  `TZPATH` first (`PYTHONTZPATH`, else the build default, `reference_table`) and only
  then the package `tzdata`. `tzdb::TzSource::System` does the same; `TzSource::Bundled`
  is `tzdata` 2026.3 (IANA 2026c) compiled into the crate (`data/tzdata.bin`,
  `tools/generate.py`), which is what the cases use (`zoneinfo.reset_tzpath(to=[])`).
  The `System` route has no golden case (its answers depend on the host); unit tests in
  `tzdb.rs` check key validation and the directory walk on folders they build. The
  warning Python gives for a relative path in `PYTHONTZPATH` is not ported; the path is
  dropped as in Python.
- Process state (`context::Context`, see `context.rs`): pendulum's local zone and its
  detection (`TZ`, `/etc/timezone`, `/etc/localtime`, ...), the C library's zone (`TZ`,
  `TZDIR`, read by naive `timestamp()`, `time.localtime()` and dateutil), the values
  Python fixes at import (`time.tzname`, dateutil's parser year), the clock and the zone
  data. Contexts made with `Context::same_process` share them like one Python process.
  The recorder models a process per call: `ctx.tz` is applied with `time.tzset()`,
  `ctx.start` fixes dateutil's year and the four fields `time` sets at import
  (`timezone`, `altzone`, `daylight`, `tzname`, from January and July of that year, as
  CPython's `init_timezone`; Cairo had no DST in 2020, `*_process` "Africa/Cairo"), `TZ`
  and `TZDIR` are restored after the call, `ctx.step` advances the clock at every read
  and the call records how often it read it (`to_datetime_process`, `to_time_process`,
  `to_duration_process`). `to_datetime("12:00")` reads the clock once per format it
  tries (11 times), like `pendulum.from_format`. `TZ=UTC` is applied too unless the
  recording process already is a UTC process, and a setup that fails restores the
  process (`parity/test_datetimeutil.py`).
- Limits of the bundled C library zone (`CSource::Bundled`, `clib.rs`), which knows the
  directories of the package only from its zone keys and opens no files:
  - A `TZ` name longer than the system allows for a path: with `TZDIR` the
    `tzdata/zoneinfo` folder and `TZ` "./" repeated 2050 times followed by
    "Europe/Berlin" (4113 bytes), glibc cannot open the file and `time.localtime(1704067200)`
    is 2024-01-01 00:00 with an empty zone name and offset 0 in Python; the bundled
    lookup normalizes the name and gives 01:00 CET, offset 3600.
  - A directory that exists only in the installed package: "`__pycache__`/../Europe/Berlin"
    is 01:00 CET in the reference installation (the package has a `__pycache__`
    folder) and 00:00 with an empty name in the bundled lookup. The answer of Python
    depends on what the installation holds.
  No REST or configuration route sets `TZ`; the default `CSource::System` reads the host's
  files as glibc does.
- Memory: an allocation that fails for a size the address space can hold is outside
  parity ("Sizes and memory" above). `to_duration(1, as_string="{S:024000000d}")`
  returns 24,000,000 characters in Python with about 85 MB of address space left; the
  port reserves the padded digits fallibly but then copies them into vectors it does not
  reserve fallibly (`pyformat.rs`, the layout of the field, case conversion and the
  output), so under that limit the process ends with "memory allocation of 96000016
  bytes failed" (SIGABRT). Widths near `2**63` raise `MemoryError` as in Python.
- A local zone pendulum reads with `Timezone.from_file` (`TZ` a file path, or
  `/etc/localtime` a plain file without a name in `/etc/timezone`) is a zone without key
  (`Zone::key` is `None`): its offsets work, `repr` is `Timezone('None')`, a file that is
  no zone is skipped as pendulum suppresses its `ValueError` (`*_process` "from_file"
  calls, unit test `local_zone_from_file`). Its `str()` holds the address of a Python
  object and is refused (see the list at the end).
- Not modelled: the identity of zone objects after `Timezone.clear_cache()` (the port
  keeps one zone per key, as a process that never clears the cache).
- The one deliberate difference: where pendulum's `next` or `previous` never returns, the
  port raises `Kind::DoesNotReturn`. Pacific/Apia skips 2011-12-30, and a day before
  2011-12-31 00:00 is 2011-12-31 00:00 again, so `start_of("week")` loops for ever in
  pendulum for 2011-12-31 and for 2011-12-30 with fold 1 (measured with a time limit of
  10 s). The port stops at the first step that gives the same wall time, fold and zone,
  as every later step gives it again; no time limit is involved (unit test
  `previous_day_that_never_comes`).
- Classes decide branches: `datetimeutil` imports the pydantic subclasses of
  `DateTime`, `Date` and `Duration`, so a plain pendulum `DateTime` takes the
  `datetime.datetime` branch and a pendulum `Duration` loses its years and months in
  `to_duration` (`to_datetime`, `to_duration`). `DtClass`, `DateClass`, `TimeClass` and
  `DurClass` carry the class, and a standard-library value has only the standard
  library's methods (`AttributeError` for `add`, `diff`, `to_*_string`, ...).
- A pendulum value goes through pendulum's own `__add__` and `replace` (which call
  `create` again, fold 1 by default) where a plain one uses the standard library's
  (fold 0): `Timezone.convert` of a naive pendulum value in a gap returns fold 1
  (`to_datetime` "pendulum naive, in Europe/Berlin").
- `Interval.__new__` swaps start and end for `absolute`, `__init__` gets the original
  order and sets `invert` from it (`datetime_method` "max diff").
- `a - b` of two date-times (`DateTime::minus_datetime`, `pendulum_operand`): two
  standard-library values give a `timedelta`. Otherwise pendulum's `__sub__` (or
  `b.__rsub__(a)` for a standard-library `a`) converts the operand that is not an
  instance of the class of the other one: a naive one with `pendulum.naive` (class
  pendulum, fold 1), an aware one with `instance` of that class, which keeps the fold
  and the class: a nonexistent local time moves backward at fold 0 and forward at fold
  1 (Berlin 2024-03-31: pydantic 03:45 minus pendulum 02:45 converts the right operand
  to 01:45+01:00 at fold 0, 3600 s, and to 03:45+02:00 at fold 1, 0 s). A
  pydantic-extra-types value is an instance of pendulum's `DateTime`, so a pydantic
  operand of a pendulum left side stays as it is, and a pendulum operand of a pydantic
  left side is converted
  (`datetime_method` "mixed *": every pair of the classes across the Berlin gap and
  fold, the Kiritimati day skip and naive values, with `minus`, `diff`, `==`, `<`).
  Only `__sub__` and `__rsub__` test the class in pendulum 3.3.0: `diff` is `Interval`
  of both values as they are, `__add__`/`__radd__` test for a `timedelta` only,
  `instance` creates the class it is called on, comparisons are the standard
  library's; `Date.__sub__` and `Time.__sub__`/`__rsub__` convert a standard-library
  operand to their class (`operation`). pydantic-extra-types 2.11 tests only
  `isinstance` in its validators.
- `datetime.replace` (Argument Clinic `int`) raises "Python int too large to convert to C
  int" for every value outside the C `int` range (`to_duration` "3000000000 hours"); the
  constructor (`PyArg` "i") raises "signed integer is greater than maximum"
  (`to_time` "tuple (2**40,)"), or "Python int too large to convert to C long" beyond
  64 bits. It converts each argument in full before it reads the next one: `Time(2**63 - 1,
  2**100)` is "greater than maximum", `Time(12, 30, 2**100)` "C long" (unit test
  `time_fields_convert_in_order`).
- Ints beyond 64 bits are `Input::BigInt` (`Input::int` picks it): `to_datetime`,
  `to_time`, `datetime.time`, the int zones, `to_timezone`, `to_duration` and the
  tolerance of `compare_datetimes` answer as Python does (unit tests
  `ints_beyond_64_bits`, `wide_duration_components`, measured with 2**63, -2**63-1,
  2**100 and -2**100). The golden codec carries 64-bit ints only (`parity/codec.py`
  raises for wider ones), so these are unit tests and not golden calls.
- An int zone beyond 64 bits stays whole (`TzArg::BigHours`, `fixed_timezone`):
  `FixedTimezone.__init__` names the zone with `abs(offset) / 60` before it builds the
  `timedelta`, so from `60 * (2**1024 - 2**970)` seconds on (hours times 3600) Python
  raises "integer division result too large for a float", below "Python int too large
  to convert to C int" (unit test `huge_int_zones_divide_before_the_timedelta`).
- `_signature["microseconds"]` is `microseconds + milliseconds * 1000`, one Python int:
  `milliseconds=10**16` gives 10**19. The port keeps it whole beyond 64 bits
  (`Duration::signature_microseconds`), because `add_duration` chooses between elapsed
  time and the calendar by the days, weeks, months and years *before* it carries the
  microseconds into seconds, minutes, hours and days: splitting them into days first
  turns `2024-03-30 12:00 Europe/Berlin + duration(milliseconds=10**16,
  seconds=-10**13 + 86400)` from 2024-03-31 13:00 +02:00 (elapsed) into 12:00 (calendar),
  and a carry into 64-bit seconds rejected `Duration(milliseconds=10**16,
  seconds=2**63 - 1, minutes=-153723033947579597)`, which is -13 seconds
  (`datetime_method` "... plus milliseconds 10**16 seconds ...", also with float
  seconds).
- Operations (`operations.rs`, `operation`): `+`, `-`, `==`, `<` and `hash` of dates,
  `+`, `-` and `<` of times, `*` of durations and intervals with ints and floats (Python
  raises `TypeError: unsupported operand type(s) for *: 'Duration' and 'Duration'` for
  another duration; `mul` takes a number only), `/` with ints, floats and other
  durations (`truediv_duration`), `//` with ints and other durations (Python raises `TypeError:
  unsupported operand type(s) for //: 'Duration' and 'float'` for a float; `floordiv`
  takes no float), `Time.__hash__` (`eos_hash_key`, `time_method` "hash"), `add`,
  `subtract`, `replace`, `diff`, `weekday`,
  `isoweekday`, `toordinal`, `strftime` (CPython's `wrap_strftime` and glibc 2.43's
  `strftime` in the C locale), the `to_*_string` methods of dates and date-times and the
  `in_*` methods of durations and intervals.
- `Duration + Duration` (`Duration::plus`, `operation` "duration ... plus ..."): two
  `timedelta`s add exactly; otherwise pendulum's `__add__` is
  `self.__class__(seconds=self.total_seconds() + other.total_seconds())`, a sum of
  floats that loses a microsecond next to 10**8 days (`duration pendulum 10**8 days 1 us
  plus itself`, while the `timedelta` keeps it) and normalizes years and months into
  weeks and days. The class is the left side's, the right side's for a `timedelta` on the
  left (Python calls the subclass's `__radd__ = __add__` first), and an `Interval` on
  either side of `__add__` it runs becomes `as_duration()`, a pendulum `Duration`;
  beyond 999999999 days the `OverflowError` of `timedelta`.
- Regexes: Python's `\d`, `\s`, `$` and IGNORECASE differ from the `regex` crate's; build
  patterns with `pyre` (`parse_time_string`). String predicates, case mappings and
  `int()`/`float()` of strings follow Python's Unicode tables in `pystr`
  (`reference_table` compares every code point, also the IGNORECASE matches of every
  cased character).
- Locations: tzfpy 2.1.2 is `tzf_rs::DefaultFinder` (tzf-rs 2.1.4, tzf-dist 0.0.2026-f,
  geometry-rs 0.5.1, pinned with `=`); the same code on the same data
  (`location_sweep`).
- Exception causes: `PyError::cause` is `__cause__` (`raise ... from e`), recorded by the
  recorder as `raises.cause` and compared by the golden replay. The reference sets it in
  `Time._validate`, `to_time` ("Invalid timezone", "Failed to finalize time object",
  "Invalid time value ... of type"), `to_timezone` ("Error determining timezone for
  location") and dateutil's `_parse` (`ParserError` from `_build_naive`), `_to_decimal`
  and `_parse_numeric_token`. The last two never reach a caller (`_parse` turns the error
  into `ParserError: Unknown string format` without a cause). An implicit `__context__`
  is not recorded. The cases of `datetimeutil` ask for causes (`Case(..., causes=True)`,
  `"causes": true`); `PyError` implements `eos_numeric::PyException` with `cause()`, and
  `Call::compare_outcome` compares the class, the message and the cause at every level.
- A missing method is a value in the `operation` case: the harness takes an
  `AttributeError` raised in the code of a target for a mistake of the target, and the
  lookup of a method a value does not have (`to_time_string` of a stdlib `datetime`,
  `add` of a `date`, `in_years` of a pendulum `Duration`) fails in the target's
  `getattr`. The recorder writes it as `{"kind": "no_attribute", "message": ...}`, and the
  replay turns the `AttributeError` of the port for the looked-up name into the same
  value (`lookup` in `tests/golden_datetimeutil.rs`).
- Logging is not ported yet; it is decided with the port of the logging setup. These
  calls of `datetimeutil.py` write a line in the reference:
  - ERROR, the message of the `ValueError` raised right after it: `to_datetime`
    "Unsupported date input type"; `to_duration` "Expected tuple/list length 4, got
    {n}", "Input string exceeds maximum allowed length", "Invalid time string format",
    "Unsupported time unit", "Unsupported input type", "Cannot express a non-positive
    duration ... as a pandas frequency string" and "Unsupported as_string value".
  - TRACE: `to_time`, one line per failed parser ("Custom parser failed", "Pendulum
    parser failed", "ISO time parser failed", "Full datetime parser failed");
    `to_datetime`, the format that matched ("Str Fmt converted", "Pendulum Fmt
    converted"), each format that failed, "does not match any Pendulum formats", "does
    not match timestamp format" and the zone conversion ("Timezone adapted to");
    `to_duration` "Invalid Pendulum time string format".
- `NotImplementedError`, raised where the port stops instead of returning what Python
  returns. Each row names the input, what Python does, and whether a host, the
  configuration or the REST API reaches it (from reading the callers in `src/`, the
  prediction series REST path, the `TimeWindow` validator and the forecast formatters).

  | Input | Python | Reached by |
  |---|---|---|
  | A `Duration` whose `_days`, years or months exceed 64 bits, from arithmetic or direct construction: `Duration(years=2, days=-730) * 2**62`, `pendulum.duration(years=7 * 10**16, weeks=-365 * 10**16)` | Years 2**63 with a zero `timedelta`; `total_seconds()` 0.0 and `_days` -25550000000000001456 | No route from the configuration or REST to calendar arguments of this size |
  | A `_signature` beyond 64 bits: `a + d` for `d = to_duration((2**100, -24 * 2**100, 0, 0))` (refused at the addition; `a - d` works) | `a + d` is `a` | Only code passing such ints; strings and the golden codec carry 64 bits |
  | `strftime` `%s`, and `%Z` with a flag, width or modifier where glibc gets a `tm_isdst` of 0 or 1: an aware date-time whose `dst()` is not `None` (an aware date-time whose `dst()` is `None`, such as one in `datetime.UTC`, and a time give -1, and the empty zone of glibc's wide build is ported: `%EZ` is "" on both sides) | UTC: naive 0001-01-01 `%s` is "-62135596800"; Berlin 9999-12-31 23:59:59.999999 `%EZ` is "UTC" | No: EOS calls `strftime` with fixed directives only (`%Y-%m-%d` in `weatheropenmeteo.py`, `pvforecastakkudoktorlocal.py`; `%Y-%m` in `elecpriceresidualload.py`, `elecpriceresidualloadengine.py`; `%Y-%m-%dT%H:%M:%SZ`, `%y%m%d%H` in `core/version.py`) |
  | `pendulum.parse("12:00/14:00", tz=None)` | `AttributeError: 'Time' object has no attribute 'year'` (an explicit `None` differs from no `tz`) | No: `datetimeutil.py` passes a zone at 818, 827, 837 and 1061, and pendulum's default at 1291 |
  | `str.format` (the `as_string` of `to_duration`) with `S=55296`: `{S.bit_length}`, `__doc__` and `__text_signature__` of a method, lookups through `None` or objects whose lookup is not ported, `{S:c}` | The method text holds an address; `__doc__` begins "Number of bits necessary", `__text_signature__` is "($self, /)", `{S.__module__.__class__}` is "<class 'NoneType'>", `{S.__class__.__mro__[1].__name__}` is "object", `c` gives the lone surrogate U+D800 (a Rust `String` cannot hold it) | No: the templates are set by code (`core/dataabc.py` passes "pandas") |
  | `str()` of a zone read with `Timezone.from_file`, and `str()` and `repr()` of a `Time` holding it: `str(to_time("12:00"))` with `TZ=/usr/share/zoneinfo/Europe/Berlin` (the `repr()` of the zone itself is `Timezone('None')` and ported, `Tz::repr`) | "12:00:00.000000 Timezone.from_file(<_io.BytesIO object at 0x7dc4de9b1bc0>)": the address changes per process | **Yes**: a host with `TZ` a file path, or only a plain `/etc/localtime`, serializes a `Time` in the local zone this way |
  | The C library zone with `CSource::Bundled` and a relative `TZ` that leaves the package, e.g. `TZ=../../x` | glibc reads `TZDIR/../../x` from the host, else parses the text as a POSIX rule | Only a custom bundled context; the default `CSource::System` reads the host's files. Other relative names, missing files and absolute names follow glibc (unit test `bundled_relative_names`) |
  | A `TZ` rule whose month lies outside glibc's table of month starts (`__mon_yday`, read as one flat table; the bytes around it in `libc.so.6` are 0 before and 21696 after it): `ABC1DEF,M0.1.0,M10.1.0` in a non-leap year, `ABC1DEF,M14.1.0,M10.1.0` in a leap year, `ABC1DEF,M3.2.0,M` (rule cut off) in a non-leap year | `time.localtime(1672531200)` is 2022-12-31 23:00 ABC (UTC-1, no DST), `localtime(1704067200)` 2023-12-31 23:00 ABC, and 2023-01-01 00:00 DEF (DST) for the cut-off rule: what glibc reads outside its table | A host whose `TZ` holds such a rule; no REST or configuration route sets `TZ` |
  | TZif files zic never writes: abbreviations without NUL, a footer with a DST name and no rule, transitions out of order (only searches that fail on them are refused), abbreviations that are not UTF-8 | In isolated processes: AAAABBB for a missing NUL, ('ABC', 'DEF') with DST in June for the ruleless footer, AAA and +3600 for an unsorted fixture; the process died with SIGSEGV for invalid UTF-8 | A broken or hand-made zone file on the host; no zic output or REST input |
  | An I/O error without an errno (one `std::io` makes itself) | No Python counterpart is known | None known |

  `OSError`s of every errno follow CPython's table of subclasses and glibc's `strerror`
  text (`pystr::os_error`, unit test `os_errors_like_python`).

## The objective (`eos-objective`)

Rules found while porting `optimization/objective.py`, `terminalvalue.py`,
`tailvalue.py`, the records of `solutionmodel.py`, `reserve.py` and `fullcharge.py`.
The cases are named with their folder under `parity/golden/`; the setups (problem and
settings) are those of `parity/targets/objectivescenarios.py`.

### Time windows of the reserve and the full charge

`reserve.py:default_reserve_time_windows`, `reserve_window_mask`, `reserve_window_percent`
and the five functions of `fullcharge.py` take `eos-time` date-times and `eos-timewindow`
windows; they return the exceptions of the date-time arithmetic (`eos_timewindow::Error`,
`eos_time::error::PyError`). The cases are recorded by the target `objective_reserve` with
the descriptors of the `datetimeutil` and `timewindow` targets.

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `TimeWindow.model_validate({"start_time": "06:00", "duration": "16 hours"})` | `time_validate` of the string, then `TimeWindow::new` with the duration string | pydantic validates the string with `datetimeutil.Time`'s validator, which makes an aware time in pendulum's local zone; the window drops the zone, so every local zone gives 06:00. | `objective/reserve/default_reserve_time_windows` (UTC, Berlin, New York) |
| `slot0_datetime.add(seconds=slot * slot_seconds)` | `Num::Int` product for an int slot length (`grid.interval_seconds` is an int), `Num::Float` for a float | A product beyond 64 bits is a Python int that `add` refuses: `OverflowError("Python int too large to convert to C int")`, also for a negative one. A float product is `float(slot) * slot_seconds`. The int and the float form give the same date-time for every integral product (both raise beyond the range of `timedelta`): replacing the int product by its float changed no case. | `objective/reserve/reserve_window_mask` "product beyond 64 bits", "negative product beyond 64 bits", "product far out", "float product far out", "float slot of an int value" |
| `getattr(window, "value", None)`, `float(own) if own is not None else reserve_percent` | the trait `ReserveWindow` (`None` for `TimeWindow`, the value of `ValueTimeWindow`) | The first window that contains the slot decides; a window value of `-0.0` is kept, infinity too; a value window without a value takes the reserve. | `objective/reserve/reserve_window_percent` "zeros and infinity, ...", "mixed" |
| a `datetime.datetime` as slot origin or `now` | `AttributeError("'datetime.datetime' object has no attribute 'add'")` | Only when a slot is evaluated: an empty range returns `[]`. Python looks `add` up before it evaluates `slot * slot_seconds`, so the `AttributeError` comes before the `OverflowError` of a product beyond 64 bits (`datetimes::add_slot`). | `reserve_window_mask` "stdlib origin", "stdlib origin, no slot", "stdlib origin, product beyond 64 bits"; `reserve_window_percent` "stdlib origin, product beyond 64 bits"; `objective/reserve/enforced_full_charge_deadline` "stdlib now" |
| `value is not None and isinstance(value, (int, float)) and math.isfinite(value)` (`full_charge_deadline`) | `SampleValue` with the Python type of the value, `SampleValue::Int` a `BigInt` | A bool is an int and counts (`True` is 100 %); `_valid_samples` excludes it (`not isinstance(value, bool)`). A string, a list or `None` is no sample. `math.isfinite` converts an int to a float: from 2**1024 on (after rounding) it raises `OverflowError("int too large to convert to float")`, before the time of the sample is compared with `now`; `float(value)` of `_valid_samples` gives the nearest float of a smaller int (2**70 is 1.1805916207174113e21). | `objective/reserve/full_charge_deadline` "mixed, ...", "bool false", "int 2**70", "int 2**1100 after now", ...; `objective/reserve/valid_samples` "mixed", "int 2**70", "int -2**1100"; `completion_counter_deadline` "ints beyond 64 bits", "an int of 2**1100"; `full_charge_hold_start` "an int of 2**70", ... |
| `value * 100 >= detect_percentage - 1e-9` of an int sample | the exact comparison of the int product with the float (`BigInt::cmp_f64`) | An int product is not converted to a float: 90071992547409930 * 100 is below the float 9007199254740993024, its float product is not. | `full_charge_deadline` "large int below a huge threshold", "int 2**70", "int -2**70" |
| `max(full, key=timestamp)`, `min(...)` | the first of equal timestamps | The same instant in another zone is another result. | `full_charge_deadline` "same instants, full", "same instants, none full" |
| `reference + timedelta(days=interval_days)` | the standard library's addition for a `datetime.datetime` (wall clock), pendulum's `add(seconds=delta.total_seconds())` for its classes (the instant) | Over the fall DST change of Berlin a stdlib value gains 25 h, a pendulum one 24 h. `timedelta(days=...)` raises before the samples are read (`full_charge_deadline`) or only with a valid sample (`completion_counter_deadline`): NaN `ValueError("cannot convert float NaN to integer")`, infinity `OverflowError`, `1e9` days `OverflowError("days=1000000000; must have magnitude <= 999999999")`. | `full_charge_deadline` "stdlib over the fall DST change", "nan interval", "huge interval"; `completion_counter_deadline` "no reading, nan interval" |
| `sorted(valid, key=timestamp)` (`_valid_samples`) | a stable sort | Equal times keep their order; an int value becomes `float(value)` (2**53 + 1 is 2**53). | `valid_samples` "equal times", "unsorted" |
| `value > previous` (`completion_counter_deadline`), `value * 100 < detect - 1e-9` (`full_charge_hold_start`), `deadline.timestamp() < earliest.timestamp()` | the same strict comparisons | An equal reading is no increase; a value exactly at the threshold is full; a deadline exactly 24 h ahead is kept. | `completion_counter_deadline` "increases"; `full_charge_hold_start` "exactly at the threshold"; `enforced_full_charge_deadline` "equal" |

Checked by deliberate changes: the first of equal maxima and minima, the value of a value
window, the exact int comparison, bools in `_valid_samples`, `>=` for an increase, `<=` at
the hold threshold and at the lead time, the pendulum addition for a stdlib value, and the
bool of `full_charge_deadline` each failed a case named above. The float product for an int
slot length is equivalent (see the table).

### Python semantics

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `{rate: capacity for rate in rates}` of float keys (`_export_capacity_by_rate_wh`) | a list of pairs in the order of the dict: a key equal to an earlier one replaces its value and keeps its place and its key | Equal levels are one entry (`0.0` and `-0.0` too). Two NaN levels are one key only if they are the same float object; the port keeps every NaN level as an entry. Both give the same curve and trace (measured): equal levels get equal capacities, so neither a second entry nor which value is kept changes the maximum, and `tail_actions` drops NaN levels, so no action looks one up. | `objective/objective/objective_state` "house+tail: exportzero", "many+tail: exportzero", "many+tail: nanexport" (one object), "many+tail: nanexports" (two) |
| `capacities.get(rate, 0.0)` for every action (`build_tail_value_curve`) | look the rate up for every action, export or not | A key `0.0` gives its capacity to the actions that do not export (their rate is `0.0`). An empty dict, which `Objective` passes for every problem without direct marketing, still adds the fifth column of the action table, all zeros: the rated limit of every action is 0. `None` leaves the table at four columns. | `objective/tailvalue/build_tail_value_curve` "market", "market, no capacities"; `objective/objective/curve` "house+tail: lookahead" (an action table of five columns) |
| `TerminalValueSettings.mode`, a `Literal["FIXED", "AUTO"]` nothing checks | `String`, compared with `== "AUTO"` | Every other text, `"auto"` too, acts as `"FIXED"`. | `objective/objective/objective_state` "house: mode" |
| `base_window + (estimate if estimate is not None else 0.0)` | add element by element with numpy's broadcast (lengths equal, or one of them 1), `+ 0.0` without an estimate | An estimate of one value is added to every slot. Other lengths are `ValueError("operands could not be broadcast together with shapes (n,) (m,) ")`, with the space at the end. `+ 0.0` turns a load of `-0.0` into `0.0`, as numpy's addition does: the tail load of "many+signedtail" starts with `-0.0` and its trace holds `0.0`. | `objective/objective/objective_state` "house+tail: estimates" (one value), "many+tail: fullestimates" (equal lengths), "many+tail: badestimates" (24 and 2), "many+signedtail: lookahead" (`-0.0`, no estimate) |
| `np.median` of the positive tariffs | sort, then the middle value, or `np::mean` of the two middle values | The mean of the two middle values rounds. | `objective/terminalvalue/build_continuation_curve` "export allowed, 11 positive tariffs" (the middle value), "export allowed, 12 positive tariffs" (the mean of two), "a median that rounds" |
| `total += comfort + protection + terminal` (`evaluate`) and `total += sum(shared)` (`evaluate_batch`) | `a + b + c` from the left, and `py::sum` (compensated, as Python's `sum` of floats) | The two totals of one plan can differ in the last bit. | `objective/objective/evaluate_each` "rough: targets, all plans"; `objective/objective/evaluate_batch` "heated: thermal, idle plan" |
| `(a, b) == (c, d)` of curves and charge levels (`combine_batteries`) | compare item by item; a pair of NaN items is unknown, a pair that differs decides | Python compares the items of tuples by identity first: a NaN equals itself as one object, not as two. The first battery is compared with itself and is equal. A result that depends on it is `Undefined` (`tests/undefined.rs`). | `objective/terminalvalue/combine_batteries` "three with equal curves", "three with different curves" |
| `==` of `TerminalValueSettings` (a dataclass) | compare the fields with `==` of `f64`, the two estimates left out | Python takes an object as equal to itself before it compares the values, as for the items of tuples; the port keeps no identity and compares the values only. Settings with `fixed_price_per_wh=NaN`, `tail_charge_rates=(NaN,)` or `tail_export_rates=(NaN,)`: `s == s` is True in Python 3.13 in all three, false here; `s == dataclasses.replace(s, appliance_estimate_tail_wh=[1.0])` is False, True, True in Python (the rate tuples are the same objects in both) and false here in all three. Not changed: `==` of settings decides nothing in the objective. | none (measured with Python 3.13, not recorded) |
| `{inverter.battery_index: inverter for inverter in inverters}` | a map by battery; the last inverter of a battery counts | A battery without inverter is `KeyError` whose message is the `repr` of the key: `0`. | `objective/terminalvalue/combine_batteries` "two batteries, two inverters of battery 0 (the last counts)", "two batteries, inverter 1 missing" |
| `isinstance(reserve_percent, (int, float))` | `ReservePercent::One(float(value))` | A bool is an int: `True` is a reserve of 1 %. | `objective/reserve/reserve_targets` "an int", "a bool" |
| `max(candidates)` of `(value, position)` tuples (`tail_plan`, the alternative action) | the largest value; of equal values the last position | | `objective/tailvalue/tail_plan` "plain, -500.0 Wh" |
| accessors of `Objective` | the error of the container the reference indexes | numpy arrays give `IndexError("index 1 is out of bounds for axis 0 with size 1")` (`full_charge_target`, `full_charge_window`, `vehicle_target`, `vehicle_deadline`), tuples `IndexError("tuple index out of range")` (`reserve_miss_per_wh`, `heat_value_per_wh`, `thermal_terminal_eur`, `vehicle_value`). `reserve_wh` returns the empty array without any reserve before it indexes the batteries. | `objective/objective/full_charge_target` "house: none, battery 1", `objective/objective/reserve_miss_per_wh` "house: none, battery 1", `objective/objective/reserve_wh` "house: none, battery 1" |
| `terminal_credit_many` of states `(..., storages)` | the sum over the batteries per leading index, numpy's broadcast of the last axis | One column broadcasts to all batteries; one dimension gives a 0-d array. | `objective/objective/terminal_credit_many` "many: targets, one column", "house: fixed, one" |

### Compiled code

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `stacked[:, 0, :]` and `device[:, DV_SOC_PCT, :]` handed to `objective_parts` | a view of three dimensions with a fixed middle index (`SocRows`) | The element `[s, j]` lies at the offset of the strides of the whole array, so a read outside a row reads the next row, as in the reference. | `objective/objective/evaluate`, `objective/objective/evaluate_plans` |
| `soc_pct[storage, max(index, 0)]` for a deadline before the start of the run | read it unchecked | From the last slot the run has no slot, and the read is outside the empty array: `Undefined`. The target leaves these calls out (`reads_an_empty_run`). A bug of the reference: `evaluate` of a run from the last slot with a vehicle judged before it has no defined result. | `tests/undefined.rs` "evaluate_from_the_last_slot_..."; `objective/objective/evaluate` "many: targets, plan 2 from 24" |
| `hours[start_slot + index - 1]` (`thermal_comfort_cost`) | read it unchecked | A trajectory longer than the hours reads behind them: `Undefined`. | `objective/objective/thermal_comfort_cost` "8 slots, 5 temperatures from slot 6"; `tests/undefined.rs` |
| `interpolate` of one point at NaN | read `fp[1]` and `xp[1]` unchecked | No comparison holds and the slope reads behind the point: `Undefined`, for a longer `fp` from `xp[1]`. | `objective/terminalvalue/interpolate` "one point"; `tests/undefined.rs` |
| `value_table[slots, :] = continuation_values` (`solve_tail`) | numpy's broadcast of the values to the part `value_table[slots]`: its last dimension has their length, or they are one value | Another length is `ValueError("cannot assign slice of shape (101,) from input of shape (3,)")`, of a table of three dimensions `(101, 2)` from `(101,)`, before anything is written. numba's text has no `could not broadcast`. | `objective/tailvalue/solve_tail` "plain, a continuation of another length", "plain, a table of three dimensions" |
| the dimensions of the arrays of `evaluate_plans`, `solve_tail`, `replay_tail` | `eos_kernel::core::check_inputs` (the tail on the arrays `_step` builds) and `check_batch`, before an output is written: `evaluate_plans` checks first, `solve_tail` and `replay_tail` first take the views of their arrays (with their own rank checks) and `solve_tail` allocates its vectors of the states | numba compiles the nested kernel with the function: an array of the kernel of another number of dimensions is `TypingError` before anything runs or is written, also without plans or slots. The outputs `parts`, `value_table` and `candidates` take more dimensions (`LeadingMut`): each value is written to every element of its part. The PV charge permissions take more as in `run_batch` (`run_batch_plan`). | `objective/objective/evaluate_plans` "house: fixed, no plan, flat s_tables", "...pv trailing", "...parts width 2"; `objective/tailvalue/solve_tail` and `replay_tail` "plain, no slot, storage tables of one dimension", `replay_tail` "plain, candidates with a third dimension of 2" |
| a slot where every action is skipped (`solve_tail`) | keep `-inf` as its value, 0 as its operating and continuation part | An export action is skipped where the tariff is `<= 0`, 0.0 included; a NaN tariff is not skipped. | `objective/tailvalue/solve_tail` "market, export actions only, no positive tariff" |
| `np.empty(n)` with a negative `n` in compiled code (`held_full_charge_soc`) | `ValueError("negative dimensions not allowed")` | numba's text, without the `are` of numpy. | `objective/objective/held_full_charge_soc` "a negative count" |
| `x / y` of floats in compiled code (`break_even_unit_cost`) | `njit::true_div` | A reference efficiency of 0 behind a NaN round trip divides by zero. | `objective/objective/break_even_unit_cost` "division by zero" |
| `max(scale * price / cop, 0.0)` (`heat_value_per_wh`) | `py::max` | A negative scale gives 0, never a negative value. | `objective/objective/heat_value_per_wh` "quarter, device 0, scale -1.0" |
| `remaining >= load` (`best_uncovered_prices`) | the same comparison, the future hours in the stable order of `np.argsort(-prices, kind="stable")` | A load equal to the stored energy is covered; equal prices keep their order. | `objective/objective/best_uncovered_prices` "a load equal to the stored energy", "equal prices" |
| `soc < required - 1e-9` (reserve penalty of `objective_parts`) | the same tolerance | | `objective/objective/objective_parts` "a reserve at its tolerance" |

### What the port does differently

- **The window of `trailing_window` is a copy.** The reference returns a view of the
  values; nothing writes to either (`objective/terminalvalue/trailing_window` "fits",
  whose aliases the test checks).
- **`ValueCurve` compares its trace.** The reference excludes `trace` from `==`
  (`compare=False`); the port derives `PartialEq` over all fields.
- **The flags of `TailPlanSlot` are `f64`.** `dc_charge_allowed` and
  `discharge_allowed` are ints of the model; the port holds them in an `f64`, which is
  exact for every flag `tail_plan` makes (`int()` of a float of the action table, also
  `1e20`). An int beyond 2^53 that a caller passes directly is rounded:
  `TailPlanSlot(slot=3, action="HOLD", dc_charge_allowed=9007199254740993,
  discharge_allowed=9223372036854775807, ...)` with the other numbers 0 keeps both ints
  in Python's `model_dump`; the port holds 9007199254740992 and 9223372036854775808
  (test `a_flag_beyond_64_bits_is_written_as_text`).
- **The trace keeps no load table.** `TailTrace::inputs` takes the table of the kernel,
  which is the one the reference keeps (`load_table` of `objective.curve_fields` is
  true in every recorded curve).

## eos-timewindow (time windows of the configuration)

`crates/eos-timewindow` ports the time windows of `config/configabc.py` (lines 28-75 and
83-1280; the two `to_series` methods up to the `pd.Series` they build) on top of `eos-time`
and `eos-numeric`:
`TimeWindow`, `ValueTimeWindow`, `TimeWindowSequence`, `ValueTimeWindowSequence`,
`CycleTimeWindowSequence`, `ConfigSaveMode`, `ConfigScope`, `is_home_assistant_addon`
and `runtime_environment`. `babel.rs` ports the part of Babel 2.19.0 the model validator
reads (`Locale.parse` and `get_day_names("wide")`), with the day names of every locale
file as tables that `tools/generate.py` writes from the installed Babel (`--check`
compares). The golden cases are in `parity/golden/timewindow/`; the brackets name them.

**Interface for later ports** (`reserve.py`, `fullcharge.py`, appliance scheduling):
build windows with `TimeWindow::new(TimeWindowInit, &process_day_names)` or
`ValueTimeWindow::new(init, value, &names)` (`C_DAY_NAMES` is `calendar.day_name` of the
C locale), or as struct literals of already validated fields. The sequences are
`TimeWindowSequence<W: AsWindow>` (any window type, the replay uses windows tagged with
an index), `ValueTimeWindowSequence` and `CycleTimeWindowSequence`, each dereferencing to
the one below. Methods take `&DateTime` and `&Duration` of `eos-time` and `Option<&DateTime>`
where Python's `reference_date` may be `None` (then `pendulum.today()` of the
`eos_time::context` clock and local zone). Methods that return windows return references
into the sequence. Errors are `eos_timewindow::Error` (`PyException`): `Py(PyError)`,
`UnknownLocale` (Babel's `UnknownLocaleError`, not a `ValueError`) and `Array`
(`np.zeros`).

### Rules

- **Constructors run pydantic's order** on typed fields: `start_time`, `duration`,
  `end_time`, `day_of_week`, `date`, `month`, `locale` (then `value`), each with its
  before-validator, type validation and constraints; a `ValueError` or a failed
  constraint is kept and the next field validated, the first one is returned
  (`InitError`, whose `loc` and `Failure` give pydantic's entry: `value_error` with
  "Value error, " and the message, or `greater_than_equal`/`less_than_equal`). Any other
  exception leaves at once, earlier failures discarded: a pendulum `start_time` 08:00
  with the standard library's `timezone(+01:00)` is the `ValueError` "Invalid time
  value: 08:00:00+01:00" alone, and with `duration=float("inf")` the `OverflowError`
  "cannot convert float infinity to integer". The model validator runs only when every
  field passed [`time_window` `month_and_duration`, `month_and_day`, `value_and_month`,
  `duration_infinite`, `duration_infinite_month`, `duration_bad_and_month_0`,
  `start_offset_zone`, `start_offset_zone_then_infinite`].
- **Defaults are not validated**: `duration` without a value is `Duration(0)` of
  `pydantic_extra_types`; an explicit `None` goes through `to_duration` and fails
  ("Unsupported input type: <class 'NoneType'>") [`duration_none`, `daily`].
- **`duration`** is `to_duration(value)` (`transform_to_duration`), then rebuilt as a
  `pydantic_extra_types` `Duration`: from a `timedelta` its days, seconds and
  microseconds, from a pendulum `Duration` or `Interval` its years, months, weeks,
  remaining days, hours, minutes, remaining seconds and microseconds
  (`pydantic_duration`). `to_duration` turns a pendulum `Duration` with months and an
  `Interval` into days (428 days and no months for `years=1, months=2, days=3`), but an
  ISO string keeps its years and months (`P1Y2M3D`) [`duration_months`,
  `duration_interval_years`, `duration_iso_years`, `transform_to_duration`].
  An infinite or too large float raises `OverflowError`, which pydantic does not wrap
  [`duration_infinite`, `duration_too_large`].
- **Times** are validated by `datetimeutil.Time` (`time_validate`, every class becomes
  `eos`), then `require_naive_time` drops the zone of an aware time: the standard
  library's `replace(tzinfo=None)` keeps the fold, pendulum's sets it to 0
  [`require_naive_time` `*_fold`, `time_window` `aware_start`, `stdlib_times`]. The
  debug message the validator logs is not ported.
- **`date`** becomes the `Date` class of `pydantic_extra_types` [`date_stdlib`];
  **`month`** must be 1 to 12; **`value`** `ge=0` refuses NaN and negative values and lets
  -0.0 and infinity pass; an int value becomes a float [`month_0`, `month_13`,
  `value_*`].
- **`day_of_week`** (model validator): an int (also `True`, which pydantic makes 1) must
  be 0 to 6; a name is lowered (`str.lower`) and looked up in the lowered
  `calendar.day_name` of the process (passed in; the last of equal names wins), then, if
  `locale` is not empty, in Babel's wide day names of `locale`. The message names the
  value as given and the locale as `str()` (`'None'`, `''`) [`validate_day_of_week_with_locale`,
  `time_window` `day_*`, `process_last_duplicate`, `day_process_german`].
- **Babel's locale lookup**: `C` and `POSIX` (any case, with a `.charset`) are
  `en_US_POSIX`; `.charset` is dropped and `@modifier` kept; the language is lowered, a
  script of 4 letters title-cased (`str.title`), a territory of 2 letters upper-cased or
  of 3 digits kept, a last part of 4 characters starting with a digit or of 5 or more
  starting with a letter is the variant; anything left is "... is not a valid locale
  identifier", a language that is not letters "expected only letters, got ..." (both
  `ValueError`, so pydantic wraps them). Then the locale file, the aliases of language,
  territory, script and variant, `ZZ`/`Zzzz` dropped, and the likely subtags of the full
  identifier and of the language, each tried with fewer parts; else
  `UnknownLocaleError("unknown locale 'x'")`, which pydantic does not wrap. Each try
  (`Locale(...)`) looks up the identifier with its `@modifier` first, then without it.
  The file is found by the base name of the identifier (`en@x/de`, the modifier `x/de`,
  reads `de`) [`day_names`: every
  locale file and 70 other identifiers; `validate_day_of_week_with_locale` `babel_*`;
  `time_window` `day_locale_*`].
- **`_window_start_end`**: the start is the reference date's start of day with the clock
  of `start_time` and `fold=1` (pendulum's `replace`: a nonexistent time moves forward, a
  doubled one is the later); the end is `start + duration`, or the later of that and
  `end_time` on the same day or, if `end_time <= start_time`, the next day
  [`window_method_window_start_end`, `contains_sweep`, `nonexistent_start`,
  `end_equals_start`, `end_before_duration`].
- **`_matches_start_date`**: `date`, `day_of_week` and `month` each restrict the start
  date, and all that are set must agree: on Sunday 2025-11-02 in Toronto, that date with
  month 11 and weekday 3 is false, with weekday 6 true [`window_method_matches_start_date`,
  `contains`, `earliest_start_time` `restricted/*`].
- **`contains`** looks back `ceil(duration / 1 day) + 1` start days (at least 1) and
  takes `start <= t < end`, with `t + duration <= end` for a duration. The extra day
  matters where a skipped hour moves the start into the next day (America/Nuuk skips
  23:00-24:00 on 2024-03-30) [`window_method_contains` `shifted/*`, `contains_sweep` over
  DST days of Berlin, New York and Lord Howe].
- **Date-time classes**: a `datetime.datetime` has no `add`, `subtract` or
  `day_of_week` (`AttributeError: 'datetime.datetime' object has no attribute 'add'`),
  and its `+`, `-` are the standard library's; a pendulum or pydantic date-time uses
  pendulum's operators, and a standard-library left operand minus a pendulum one goes
  through pendulum's `__rsub__` [`window_method_*` with the reference dates 12 and 13,
  `sequence_method_to_array` `stdlib_aligned`]. The grid of `to_array` subtracts each
  pendulum step from the end: a pydantic end converts the step with its `instance`,
  which moves a step in a gap backward at fold 0 and forward at fold 1 (eos-time's
  rule above), so the grid gets other lengths [`sequence_method_*` `mixed/kiritimati`,
  `mixed/berlin/*`].
- **`earliest_start_time`, `latest_start_time`, `can_fit_duration`,
  `available_duration`**: `None` without a matching start date; `latest_start_time` is
  `None` for a duration longer than the window and for a latest start before the start;
  `available_duration` is `end - start` (an `Interval`, a `timedelta` for the standard
  library) [`window_method_*`, `today/*` with the clock].
- **Sequences**: `min`/`max` keep the first of equal values; the sum of
  `available_duration` starts from `Duration()` and adds as pendulum does
  (`seconds=a.total_seconds() + b.total_seconds()`, the class of the left operand);
  `can_fit_duration` passes `None` on to every window, which reads the clock itself
  [`sequence_method_*`]. `sort_windows_by_start_time` is a stable sort by the earliest
  start of a zero duration with windows that do not apply last [`equal_starts`,
  `restricted`]. `remove_window` and `[]` raise "pop from empty list", "pop index out of
  range" and "list index out of range" [`sequence_method_remove_window`,
  `sequence_method_getitem`]. `iter()` gives the windows in their order, equal windows
  each in its place [`sequence_method_iter` `duplicates`, `empty`].
- **`to_array`**: the boundary is checked first ("Unsupported boundary 'x'. Only
  'context' is supported."); with `align_to_interval` and a positive interval the start
  moves back by `wall_s % interval_s`, where `wall_s` includes the microseconds; the grid
  runs while `(end - current).total_seconds() > 0` with `current.add(seconds=interval_s)`
  [`sequence_method_to_array`, grid 11]. Value windows give the value of the first window
  that contains a step, 0.0 where none does, NaN for a window without a value, which
  `dropna` leaves out [`value/none_values/*`]. The values are the floats of the windows,
  bit for bit [`value/decimals/*` with 2.1, 0.1, 1/3; `to_array_sweep`, seeded values of
  full mantissas over two Berlin days]. A negative interval walks back until the
  date-times leave year 1 ("date value out of range") [grids 12 and 13; grid 14 walks past 9999].
- **`get_value_for_datetime`** returns `value or 0.0`: -0.0 and `None` give 0.0
  [`sequence_method_get_value_for_datetime` `none_values`].
- **Cycles**: `int(value)` (`Cycle`, an `i64` or the integral float beyond 64 bits, which
  the cases write as `bigint`); infinity raises `OverflowError("cannot convert float
  infinity to integer")`; `cycles_to_matrix` floors the start like `to_array`, sorts the
  distinct cycles, takes `ceil((end - start) / interval)` steps (0 for an interval of at
  most 0), `np.zeros` refuses negative steps ("negative dimensions are not allowed") and
  each row is assigned as numpy does (a length-1 row broadcasts, another length raises
  "could not broadcast input array from shape (n,) into shape (m,)"; a naive 33 µs at
  11 µs is `ceil(3.0000000000000004)` = 4 steps and rows of 3) [`num_cycles`,
  `cycle_to_array`, `cycles_to_matrix` `broadcast/naive_33us`, `mixed/berlin/*`].
  `cycle_to_array` passes "context" to `to_array` whatever its own `boundary` is
  [`cycle_to_array` `boundary/*`].
- **`serialize_duration`**: "PT0S" when `total_seconds()` is 0, else `str()`, for an
  `Interval` `<Interval [start -> end]>` [`serialize_duration`].
- **Small items**: `ConfigSaveMode(value)`/`ConfigScope(value)` raise "'x' is not a
  valid ConfigSaveMode"; `runtime_environment` takes `os.environ`, `sys.version` and
  whether `/.dockerenv` exists, splits `sys.version` at Python's white space and raises
  `IndexError` for one without a word [`config_save_mode`, `config_scope`,
  `is_home_assistant_addon`, `runtime_environment`].

### Limits

- A grid loop that does not advance (an interval of 0 seconds, or one that rounds to 0
  microseconds) over a range that is not empty never ends in Python (the list grows until
  its memory ends, or, with `dropna` and windows without values, the loop runs for ever);
  the port returns `MemoryError` at once (unit test `zero_interval_over_a_range_is_a_memory_error`).
  The values of a grid count against 2^32 (2^35 bytes of floats, the bound of
  `eos-numeric`): a grid of exactly 2^32 values passes, the `MemoryError` comes before the
  value beyond them would be appended, and a step that appends nothing (`dropna` without
  a value) is not counted. The unit tests `the_grid_limit_counts_appended_values` and
  `the_grid_limit_skips_steps_that_append_nothing` check this with a limit of 3, 4 and 0
  in place of 2^32 (`to_array_within`); `the_production_grid_limit_is_2_pow_32_values`
  asserts the production bound as a number, and no grid of 2^32 values is run. Neither has a golden
  case: the reference does not return or ends on its machine's memory.
- The fields of `eos-time`'s dates, times, date-times, durations and zones are public and
  can hold values that no Python object holds (month 13, day 0, hour 24, fold 2, a
  `datetime.timezone` offset of 24 hours or more, an `Interval` end point with such
  fields). Every public function of the crate that reads a date, time, date-time,
  duration, `Input` or window returns `NotImplementedError` for them before anything
  else: the constructors (each field, also inside the `Input` of `duration`),
  `pydantic_duration`, `transform_to_duration` and `serialize_duration` (which formatted
  an end point and indexed the zone data by month 13), the methods of `TimeWindow` (the
  arguments and the window's own times, date and duration) and the methods of the
  sequences (the arguments and every window, also where none would be read). Not
  checked: the list operations of the sequences, which read no field;
  `require_naive_time`, which returns no error; the data of a named zone, as `eos-time`
  loaded it; the numbers of a duration, ints of any size in Python too; and a pendulum
  `FixedTimezone` of any offset, which Python builds and refuses only when it is used,
  as `eos-time` does (unit tests `date_fields_outside_python_are_not_implemented`,
  `window_fields_outside_python_are_not_implemented`,
  `interval_end_points_outside_python_are_not_implemented`,
  `zones_outside_python_are_not_implemented`,
  `sequences_check_every_window_and_argument`).
- Narrowed: the invalid-type branch of the weekday validator. In Python
  `TimeWindow.model_construct(start_time=..., day_of_week=1.5)` builds a window without
  validation, and calling its model validator `validate_day_of_week_with_locale()` then
  raises `ValueError("Invalid type for day_of_week: <class 'float'>")`
  (`configabc.py:281`). `DayOfWeek` holds only an int or a str, so the port has no such
  input. No route of the project reaches it: the validator runs with `mode="after"`,
  after pydantic has typed `day_of_week` as `int`, `str` or `None`; `model_construct`
  runs no validator, and EOS calls it only with the defaults of the fields
  (`server/dash/carditems.py:66`, `core/pydantic.py:664`), where `day_of_week` is `None`.
- `babel::day_names("")` is `NotImplementedError` (Babel reads the locale of the process);
  the validator never asks for it (`if self.locale:`).
- **A locale Babel accepts only after normalizing it** (`"en_US_POSIX "`, `"az_Arab\t"`:
  a variant with white space after it, whose `strip().lower()` equals the lowered name of
  a locale file) passes `Locale(...)`; reading its day names loads the parent and then
  opens `<folder>/<identifier>.dat`, which does not exist. `babel::day_names` returns
  `Error::FileNotFound` (`FileNotFoundError`, `errno()` 2, `strerror()` "No such file or
  directory", `filename()`), naming the file in `babel::locale_data_dir()`:
  `babel/locale-data` until `babel::set_locale_data_dir` sets the installation's folder
  [`day_names`: every locale file with a space after it, and `en_US_POSIX` with a tab, a
  no-break space, a newline, a modifier, a charset and two spaces; the target writes the
  folder as `<locale-data>`].
- Not ported: the `ValidationError` that pydantic builds (`InitError` gives its first
  entry), lax conversion of raw input (strings for times, dates or values), validation on
  assignment (pydantic raises but keeps the invalid value on the instance), `model_dump`
  and the JSON schema, the field metadata and the logging of `require_naive_time`
  (`eos-timewindow-model` has the model parts), and the `pd.Series` of the two
  `to_series` methods (WAITING eos-pandas-time).
- **`to_series`** up to the Series (added for `eos-timewindow-model`):
  `TimeWindowSequence::to_series` and `ValueTimeWindowSequence::to_series` return the
  `timestamps` that the reference hands to `pd.DatetimeIndex` and the `values` it hands to
  `pd.Series`: the grid and the values of `to_array`, with an instant for each value
  (none for a step that `dropna` drops). `context_grid` is that grid with the step of a
  caller [`to_series`, the grids of `to_array` on the sequences of `sequence_method_*`, the
  value windows with and without `dropna`, a wrong boundary; the case also records the
  Series pandas builds, which the replay skips]. Giving every step a timestamp fails
  `value/none_values/0/True`.

### Checked by deliberate changes

Each change below was made alone and found by the case named; after it the file was
restored. Breaking the end of a window that ends at its start, the fold of the start,
the exclusive end, the look-back, a duration that fills the window, the class of the
sum, the place of windows that do not apply, -0.0 of `get_value_for_datetime`, NaN with
`dropna`, the order of the cycles, the last of equal day names, ISO years, the split of
`sys.version`, "PT0S", the month restriction, -0.0 as a value, Babel's title-case,
upper-case, C/POSIX, aliases, `ZZ` and likely subtags, the order of the runtime checks,
the text of an `Interval`, the stdlib `AttributeError`, the fold of pendulum times, the
microseconds of the floor and the extra look-back day each failed a case. Keeping a
non-`ValueError` of a field after an earlier `ValueError` (S13) fails
`start_offset_zone_then_infinite`; an empty iterator fails `sequence_method_iter`,
dropping the one-element broadcast of `cycles_to_matrix` or changing its message fails
`cycles_to_matrix`, refusing a boundary other than "context" in `cycle_to_array` fails
`boundary/*`, ignoring the weekday of a window with a date fails `restricted/*`, and
rounding each value of `to_array` through `f32` fails `to_array_sweep` and
`value/decimals/*`. Converting only standard-library operands of a subtraction fails
`datetime_method` `mixed *` (30 calls) and the `mixed/*` grids. One change is equivalent for every input the types
express: taking the first instead of the last remaining part as Babel's variant (with
more than one part left the identifier is refused either way).

## The time window models (`eos-timewindow-model`)

`crates/eos-timewindow-model` ports `config/configabc.py` lines 83-1280 as pydantic models
on `eos-pydantic` and `eos-pydantic-time`: `TimeWindow`, `ValueTimeWindow`,
`TimeWindowSequence`, `TimeWindowSequence[TimeWindow]` (the class `tests/test_configabc.py`
uses), `TimeWindowSequence[ValueTimeWindow]`, `ValueTimeWindowSequence` and
`CycleTimeWindowSequence` (`configabc::models()` for the C weekday names,
`Models::new(names)` for those of another `LC_TIME`). The declarations give the fields,
the defaults, the `json_schema_extra`, the before-validator `transform_to_duration`, the
after-validator `require_naive_time`, the model validator
`validate_day_of_week_with_locale` and the duration serializer, so validation from Python
and JSON values, the error texts, the dumps, equality, `model_copy` and assignment are
those of `eos-pydantic`. The methods take the instance (`WindowFields::of`,
`SequenceFields::of`, and the free functions `getitem`, `iter`, `add_window`,
`remove_window`, `clear_windows`, `sort_windows_by_start_time`, `cycle_to_array`,
`cycles_to_matrix`) and call `eos-timewindow`. Golden cases:
`parity/targets/timewindowmodel.py`, in `parity/golden/timewindow_model/` (`describe`,
`time_window/{validate, config_dump, construct, validate_day_of_week_with_locale,
require_naive_time, transform_to_duration, assign, equal, method}`,
`sequence/sequence_method`, `value_sequence/sequence_method`,
`bridge/reserve_window_percent`).

**Interface for the users.** The settings that hold these models
(`homeappliancesettings`: `time_windows: TimeWindowSequence`, `cycle_time_windows:
CycleTimeWindowSequence` and `num_cycles`; `batterysettings`: `ValueTimeWindowSequence`;
`elecpricefixed`, `elecfeefixed`, `feedintarifffixed`: `ValueTimeWindowSequence` and its
`to_series`; `optimizecompatmodels`: `TimeWindowSequence` and `CycleTimeWindowSequence`;
`server/dash/components.py`, not ported) declare the fields with these classes. The
computing ports take the plain types of `eos-timewindow`; `SequenceFields::of(instance)`
converts with one bridge per consumer:

- the reserve of `eos-objective` (`reserve_window_percent`, which reads
  `getattr(window, "value", None)`): `to_reserve_windows()`, a
  `TimeWindowSequence<ValueTimeWindow>` in which a plain window is a value window with
  `None` and an int or bool value is its float [the reviewer's sequence of a value window
  of 73 and a window gives `[None, 73.0, 20.0, ...]` with 20 %];
- windows without values (`time_windows`, the `&[TimeWindow]` of `eos-appliance`):
  `to_plain()` and its `windows`;
- the value settings (battery, fixed prices and fees): `to_plain_values()`, whose
  `sequence` is the `TimeWindowSequence<ValueTimeWindow>`;
- the cycles of `eos-appliance`: `to_plain_cycles()`; `OrderMasks::new` takes the windows
  grouped by cycle, which the caller groups by `Cycle`.

Each bridge keeps every field and the order of the windows, and returns `None` when a
window holds a field the plain types do not hold (a date-time as `start_time`, a float
weekday, an int locale; only `model_construct` makes such a window). Then the methods of
this crate give the reference's behaviour [`bridge/reserve_window_percent`: every field of
every window, and the reserve through the real `eos-objective` function;
`plain_sequences` test].

### Rules

- **Validated instances go to `eos-timewindow`.** A window whose fields are all of the
  validated types is the plain `TimeWindow`; a sequence whose items are all such windows
  (with a float or `None` `value` for the value methods) is the plain sequence, whose
  method is called [`sequence/sequence_method`, `value_sequence/sequence_method`: the
  validated sequences].
- **Foreign values of `model_construct`** (or of `model_copy(update=...)`, which runs no
  validation, or of an assignment that failed) are read as the reference reads them,
  never panicking. A window method makes the reference's attribute reads and operations in
  its order: `contains` computes the start of the day, then reads
  `duration.total_seconds()`; a foreign `start_time` or `duration` raises only once a
  start date matches; the `TypeError` of `+` names the left operand's type; a foreign end
  time raises after `start + duration` [`time_window/method` "constructed ..."]. A
  sequence method first makes the calls on the items in order and raises the first error;
  when none raises, a foreign item has answered "does not apply", and the plain sequence
  with a window that never matches in its place gives the result. The grids (`to_array`,
  `to_series`) walk the steps with `eos_timewindow::configabc::context_grid` and call the
  items at each step [`sequence/sequence_method` "text start second", "never reached", "a
  str and an int"].
- An item that is no window raises `AttributeError: '<type>' object has no attribute
  '<method>'` when it is reached; a `TimeWindow` in a value sequence raises it for
  `value` [`value_sequence/sequence_method` "a time window", "a str item"].
- **`get_value_for_datetime`** returns `window.value or 0.0`: the value itself, of any
  type (an int 3 stays 3, `"x"` stays `"x"`), `0.0` for a false one. The truth test is
  Python's: `0`, `""`, `-0.0`, a zero `timedelta` or `Duration`, and a sequence model with
  empty `windows` are false (the latter's `len(self.windows)` can raise); the day
  validator uses the same test for `locale` ["a zero duration value", "an empty sequence
  value", `validate_day_of_week_with_locale` "locale zero duration"].
- **`ValueTimeWindowSequence.to_array` and `to_series`** convert the values after the
  walk, as `np.array(result, dtype=np.float64)` does: a bool is 1.0 or 0.0, an int its
  nearest float ["constructed numbers"]. `to_array` and `to_series` follow the class of
  the instance: `TimeWindowSequence[ValueTimeWindow]` has the coverage grid, the value
  classes the value grid.
- **Cycles** are `int(value)` (`Cycle::of`): a bool is 0 or 1, a float is truncated
  toward zero (-2.5 is -2), NaN and inf raise ["constructed numbers", "a nan value", "an
  inf value"], a float beyond 64 bits is a big int. `cycle_to_array` validates the windows
  of the cycle through `TimeWindowSequence[ValueTimeWindow]`: pydantic takes the instances
  as they are but runs their model validator in place (a weekday name becomes its index on
  the instance), and a `ValueError` there is the `ValidationError` at `windows.<n>`
  ["a Monday name", "weekday 7", "two invalid days of one cycle"]. `cycles_to_matrix`
  floors the start, sorts the cycles, counts the steps, builds `np.zeros` and then the
  rows through `cycle_to_array`; no cycle gives `([], zeros((0, steps)))`, and the first
  row that fails gives its error ["matrix ..."].
- A method of a subclass on another class is the `AttributeError` of pydantic's
  `__getattr__` [`values: num_cycles`, `the base class: value morning`].
- **`validate_day_of_week_with_locale`** sets `day_of_week` through the instance's
  `__setattr__` (with `validate_assignment`), so on a `model_construct` instance it adds
  `day_of_week` to `model_fields_set` [`validate_day_of_week_with_locale` "name, day not
  in the fields set"]. A failed assignment keeps the old value when a field validator
  refuses it (`month = 13`) and the new one when the model validator does (`day_of_week =
  9` or `"xxx"`) [`assign`]. `UnknownLocaleError` and the `FileNotFoundError` of Babel
  are no `ValueError`: they leave pydantic unwrapped.
- **`transform_to_duration`** of a list or tuple checks the length first, then reads the
  components one by one as `timedelta` does (the `+` of days, then seconds, minutes,
  hours, days), with Python's error for each; a component that is a list, tuple or dict
  raises its `TypeError` without being walked, so a value nested 1,000 lists deep gives
  Python's error instead of a stack overflow [`time_window/transform_to_duration`].
  `eos_pydantic_time::value::to_input`, which walks a value without bound, gets only
  values that are no container from this crate.
- **`require_naive_time`** returns `None` as it is, drops the zone of an aware time or
  date-time (keeping fold and class), and raises the `AttributeError` of `tzinfo` for any
  other value [`time_window/require_naive_time`].
- **The duration serializer** calls `total_seconds()` on what the field holds: a
  constructed text duration dumps as `AttributeError` ["TimeWindow text duration"].
- `add_window` validates nothing; `sort_windows_by_start_time` is a stable sort that
  makes the key calls on every item first and leaves the order as it is on an error
  [`sequence/sequence_method` "sort ...", "add a str"]. A tuple of `windows` (only
  `model_construct` puts one there) gives `tuple index out of range` and the
  `AttributeError` of `append`, `clear`, `pop` and `sort` where Python looks the method up
  ["a constructed tuple", "a constructed empty tuple"].

### Not ported

- `model_validate_strings` (EOS never calls it; `eos-pydantic` has none).
- `windows` that is no list or tuple (only `model_construct` puts one there):
  `NotImplementedError`. A model instance in `windows` that is no `TimeWindow` is treated
  as any value that is no window.
- Values of a value sequence other than float, int, bool and `None` in `to_array`,
  `to_series` and the cycle methods (what numpy and `int()` make of a str), and ints
  beyond 2**53 in the cycle methods (beyond 64 bits everywhere): `NotImplementedError`.
- The `pd.Series` of `to_series` (WAITING eos-pandas-time): the methods return the
  timestamps and the values that the reference hands to pandas.
- `SettingsBaseModel` is a stand-in (`settings_base_model`) without the `config`
  property of the settings mixins (WAITING eos-commonsettings).
- Missing optional fields of a constructed instance (`date`, `day_of_week`, `month`,
  `locale`, `end_time`) are read as `None` where the reference would raise
  `AttributeError`; `model_construct` always fills them with their defaults.

### Mismatch in `eos-pydantic`

- `Union[int, str]` (`day_of_week`) dumps `True` as `true` in mode `json`, pydantic as
  `1` (plain `int` and `Optional[int]` are right). The call
  `validate_day_of_week_with_locale` "true" is skipped (WAITING eos-pydantic).

### Outside the parity bar

Inputs only Python code can build, left as they are (`/var/tmp/eos-common/BAR2.md`): an
index of `2**63` or more (the functions take `i64`) and slices of a sequence (no call site
of EOS slices one); a sequence model as an item of a sequence (Python calls its
`contains`, the port raises the `AttributeError` of a value that is no window); the list
of `windows` that `model_copy()` shares in Python (the Rust copy has its own); a model
with a NaN field equal to itself (`n == n`; validated values refuse NaN); the truth of an
enum member, which follows its value without a case. The remaining wording items of the
review (the order of validators and the field state in more detail, the appliance slices)
and the remaining take-backs were not done.

## The REST interface

The Rust server must answer HTTP requests as the Python server
(`akkudoktoreos.server.eos:app`, FastAPI 0.162.0 on Starlette 1.7.0, pydantic 2.14.4)
does: same status, same headers the application sets, same body bytes, same files
written. The proof are the REST cases in `parity/rest/golden/` (format and set-up
contract: `parity/README.md`, "REST cases"). A case is a sequence of requests to one
freshly started server; the replay client sends them to the Rust server on a port and
reports every difference:

```bash
uv run --frozen --no-sync python -m parity.rest.replay 'http://127.0.0.1:{port}' all \
    --launch '<command that starts the Rust server on {port}>'
```

The server under test reads the set-up from `EOS_DIR`, `EOS_CONFIG_DIR`,
`EOS_PARITY_NOW` (its frozen clock), `EOS_PARITY_FIXTURES` (the only answers its
outgoing HTTP requests get) and `EOS_PARITY_CONTROL` (the test-only routes that move
the clock and step the periodic jobs), runs no periodic job unless stepped and leaves
no second process behind on restart. The cases name the case of every rule below.

### Operations

Every route of the app, in the order the router tries them. "Statuses" and "Cases"
count the recorded exchanges that the router gives to the route: the first route in
this order that matches path and method. A path that matches a route only with another
method, and no later route with the method, gets Starlette's 405 ("other methods").
So a request to `/v1/config/general/latitude/` (trailing slash) belongs to the greedy
`GET /v1/config/{path:path}`, an unknown algorithm to
`.../solution/{algorithm}`, and only the paths no route serves reach the catch-all
routes `/{path:path}`. A parameter with `*` is required. Request and response models
are the names in `/openapi.json` (recorded byte for byte in `a/docs`); where the
schema names none, the response column says what the cases record (a JSON object,
list or value, `null`, an empty body, a PDF, an HTML page). The two control routes at
the end exist only in the harness and in a server under test with
`EOS_PARITY_CONTROL=1`.

| Operation | Handler | Parameters | Request body | Response (2xx) | Statuses | Cases |
|---|---|---|---|---|---|---|
| `GET /openapi.json` | openapi `fastapi/applications.py:1123` | - | - | JSON object | 200 | a/docs |
| `HEAD /openapi.json` | openapi `fastapi/applications.py:1123` | - | - | empty | 200 | a/docs |
| `GET /docs` | swagger_ui_html `fastapi/applications.py:1138` | - | - | HTML | 200 | a/docs |
| `HEAD /docs` | swagger_ui_html `fastapi/applications.py:1138` | - | - | empty | 200 | a/docs |
| `GET /docs/oauth2-redirect` | swagger_ui_redirect `fastapi/applications.py:1156` | - | - | HTML | 200 | a/docs |
| `HEAD /docs/oauth2-redirect` | swagger_ui_redirect `fastapi/applications.py:1156` | - | - | empty | 200 | a/docs |
| `GET /redoc` | redoc_html `fastapi/applications.py:1166` | - | - | HTML | 200 | a/docs |
| `HEAD /redoc` | redoc_html `fastapi/applications.py:1166` | - | - | empty | 200 | a/docs |
| `POST /v1/measurement/battery-capacity/{battery_id}` | post_battery_capacity `src/akkudoktoreos/server/rest/measurement.py:19` | battery_id* | BatteryCapacityRequest | BatteryCapacityEstimate | 200, 422 | a/measurement, b/measurement, d/battery_capacity, d/measurement_reads |
| `PUT /v1/measurement/samples` | put_samples `src/akkudoktoreos/server/rest/measurement.py:47` | - | list[MeasurementSample] | dict[str, integer] | 200, 422 | a/measurement, b/measurement, d/battery_capacity, d/household ... |
| `GET /v1/measurement/samples` | get_samples `src/akkudoktoreos/server/rest/measurement.py:59` | key*, start*, end* | - | list[MeasurementSample] | 200, 422 | a/measurement, b/measurement, d/measurement |
| `GET /v1/measurement/energy` | get_energy `src/akkudoktoreos/server/rest/measurement.py:70` | key*, start*, end*, interval_seconds | - | list[EnergyInterval] | 200, 422 | a/measurement, b/measurement, d/measurement, d/measurement_reads |
| `GET /v1/measurement/household` | get_household `src/akkudoktoreos/server/rest/measurement.py:84` | start*, end*, interval_seconds | - | dict[str, list[EnergyInterval]] | 200, 422 | a/measurement, b/measurement, d/household, d/measurement_reads |
| `GET /v1/thermal/absences` | get_absences `src/akkudoktoreos/server/rest/presence.py:51` | - | - | object | 200 | a/presence |
| `POST /v1/thermal/absences` | post_absence `src/akkudoktoreos/server/rest/presence.py:57` | - | AbsenceInput | object | 200, 422 | a/presence, b/presence_profile |
| `POST /v1/thermal/absences/back` | post_back `src/akkudoktoreos/server/rest/presence.py:67` | - | - | object | 200 | a/presence |
| `PUT /v1/thermal/absences/{ident}` | put_absence `src/akkudoktoreos/server/rest/presence.py:74` | ident* | AbsenceInput | object | 200, 422 | a/presence, b/presence_profile |
| `DELETE /v1/thermal/absences/{ident}` | delete_absence `src/akkudoktoreos/server/rest/presence.py:84` | ident* | - | object | 200, 404 | a/presence, b/presence_profile |
| `GET /v1/profile` | get_profile_kinds `src/akkudoktoreos/server/rest/profile.py:64` | - | - | list[string] | 200 | a/profile |
| `GET /v1/profile/{kind}` | get_profiles `src/akkudoktoreos/server/rest/profile.py:70` | kind* | - | list[ProfileEntry] | 200, 404 | a/profile, b/presence_profile |
| `GET /v1/profile/{kind}/schema` | get_profile_schema `src/akkudoktoreos/server/rest/profile.py:77` | kind* | - | object | 200, 404 | a/profile, b/presence_profile |
| `GET /v1/profile/{kind}/{name}` | get_profile `src/akkudoktoreos/server/rest/profile.py:83` | kind*, name* | - | object | 200, 404, 422 | a/profile, b/presence_profile |
| `PUT /v1/profile/{kind}/{name}` | put_profile `src/akkudoktoreos/server/rest/profile.py:96` | kind*, name* | object | object | 200, 422 | a/profile, b/presence_profile |
| `DELETE /v1/profile/{kind}/{name}` | delete_profile `src/akkudoktoreos/server/rest/profile.py:122` | kind*, name* | - | ProfileEntry \| null | 200, 404, 409, 422 | a/profile, b/presence_profile |
| `GET /v1/prediction/pv-adaptive/status` | status `src/akkudoktoreos/server/rest/pvakkuadaptrest.py:25` | - | - | object | 200 | a/pvadaptive, d/measurement_reads |
| `PUT /v1/prediction/pv-adaptive/samples` | samples `src/akkudoktoreos/server/rest/pvakkuadaptrest.py:40` | - | list[MeasurementSample] | dict[str, integer] | 200, 422 | a/pvadaptive, b/prediction, d/measurement_reads |
| `GET /v1/prediction/pv-adaptive/comparisons` | comparisons `src/akkudoktoreos/server/rest/pvakkuadaptrest.py:64` | days, limit, since_ms | - | list[object] | 200, 422 | a/pvadaptive, b/prediction, d/measurement_reads |
| `GET /v1/prediction/pv-adaptive/latest` | latest `src/akkudoktoreos/server/rest/pvakkuadaptrest.py:87` | - | - | list[object] | 200 | a/pvadaptive, d/measurement_reads |
| `POST /v1/admin/cache/clear` | fastapi_admin_cache_clear_post `src/akkudoktoreos/server/eos.py:336` | - | - | object | 200 | a/admin |
| `POST /v1/admin/cache/clear-expired` | fastapi_admin_cache_clear_expired_post `src/akkudoktoreos/server/eos.py:353` | - | - | object | 200 | a/admin |
| `POST /v1/admin/cache/save` | fastapi_admin_cache_save_post `src/akkudoktoreos/server/eos.py:372` | - | - | object | 200 | a/admin |
| `POST /v1/admin/cache/load` | fastapi_admin_cache_load_post `src/akkudoktoreos/server/eos.py:386` | - | - | object | 200 | a/admin |
| `GET /v1/admin/cache` | fastapi_admin_cache_get `src/akkudoktoreos/server/eos.py:400` | - | - | object | 200 | a/admin |
| `GET /v1/admin/database/stats` | fastapi_admin_database_stats_get `src/akkudoktoreos/server/eos.py:416` | - | - | object | 200 | a/admin, d/measurement |
| `POST /v1/admin/database/save` | fastapi_admin_database_save_post `src/akkudoktoreos/server/eos.py:435` | - | - | object | 200 | a/admin, d/measurement, d/prediction |
| `POST /v1/admin/database/vacuum` | fastapi_admin_database_vacuum_post `src/akkudoktoreos/server/eos.py:454` | - | - | object | 200 | a/admin |
| `POST /v1/admin/server/restart` | fastapi_admin_server_restart_post `src/akkudoktoreos/server/eos.py:477` | - | - | object | 200 | a/admin_restart |
| `POST /v1/admin/server/shutdown` | fastapi_admin_server_shutdown_post `src/akkudoktoreos/server/eos.py:534` | - | - | object | 200 | a/admin_shutdown |
| `GET /v1/health` | fastapi_health_get `src/akkudoktoreos/server/eos.py:555` | - | - | JSON object | 200 | a/health, e/compatibility, e/configured, e/run ... |
| other methods on `/v1/health` | Starlette's 405 | - | - | - | 405 | a/docs |
| `POST /v1/config/reset` | fastapi_config_reset_post `src/akkudoktoreos/server/eos.py:603` | - | - | ConfigEOS | 200 | a/config, c/environment, c/first_step, c/lifecycle ... |
| `GET /v1/config/backup` | fastapi_config_backup_get `src/akkudoktoreos/server/eos.py:614` | - | - | dict[str, object] | 200 | a/config, c/first_step, c/first_step_file, c/lifecycle ... |
| `PUT /v1/config/revert` | fastapi_config_revert_put `src/akkudoktoreos/server/eos.py:624` | backup_id* | - | ConfigEOS | 200, 422, 500 | a/config, b/config, c/migration |
| `PUT /v1/config/file` | fastapi_config_file_put `src/akkudoktoreos/server/eos.py:637` | - | - | ConfigEOS | 200 | a/config, c/environment, c/first_step, c/lifecycle ... |
| `GET /v1/config` | fastapi_config_get `src/akkudoktoreos/server/eos.py:650` | - | - | ConfigEOS | 200 | a/config, c/first_step, c/lifecycle, c/migration ... |
| `PUT /v1/config` | fastapi_config_put `src/akkudoktoreos/server/eos.py:671` | - | SettingsEOS | ConfigEOS | 200, 422 | a/config, b/config, c/first_step, c/lifecycle ... |
| `PUT /v1/config/{path:path}` | fastapi_config_put_key `src/akkudoktoreos/server/eos.py:711` | path* | any \| null (optional) | ConfigEOS | 200, 400, 422 | a/config, a/wire, b/config, c/environment ... |
| `GET /v1/config/{path:path}` | fastapi_config_get_key `src/akkudoktoreos/server/eos.py:746` | path* | - | JSON object or JSON value | 200, 400, 404 | a/config, a/wire, b/config, c/environment ... |
| `GET /v1/logging/log` | fastapi_logging_get_log `src/akkudoktoreos/server/eos.py:778` | limit, level, contains, regex, from_time, to_time, tail | - | JSON list | 200, 400, 422, 500 | a/logging, a/logging_file, b/config |
| `GET /v1/resource/status` | fastapi_devices_status_get `src/akkudoktoreos/server/eos.py:831` | resource_id*, actuator_id | - | JSON object | 200, 404, 422 | a/resource, a/wire, b/resource, d/measurement_reads ... |
| `PUT /v1/resource/status` | fastapi_devices_status_put `src/akkudoktoreos/server/eos.py:850` | resource_id*, actuator_id | any | JSON object | 200, 422 | a/resource, a/wire, b/resource, d/measurement_reads |
| `GET /v1/measurement/keys` | fastapi_measurement_keys_get `src/akkudoktoreos/server/eos.py:875` | - | - | list[string] | 200 | a/measurement, d/measurement |
| `GET /v1/measurement/series` | fastapi_measurement_series_get `src/akkudoktoreos/server/eos.py:881` | key*, start_datetime, end_datetime, interval, fill_method, resample_method, dropna, boundary, align_to_interval, processing | - | PydanticDateTimeSeries | 200, 404, 422 | a/measurement, a/wire, b/measurement, d/measurement ... |
| `PUT /v1/measurement/value` | fastapi_measurement_value_put `src/akkudoktoreos/server/eos.py:1039` | datetime*, key*, value* | - | PydanticDateTimeSeries | 200, 400, 404, 422 | a/measurement, a/wire, b/measurement, d/measurement ... |
| `PUT /v1/measurement/series` | fastapi_measurement_series_put `src/akkudoktoreos/server/eos.py:1095` | key* | PydanticDateTimeSeries | PydanticDateTimeSeries | 200, 404, 422 | a/measurement, b/measurement, d/measurement, d/measurement_reads |
| `PUT /v1/measurement/dataframe` | fastapi_measurement_dataframe_put `src/akkudoktoreos/server/eos.py:1129` | - | PydanticDateTimeDataFrame | null | 200, 400, 422 | a/measurement, b/measurement, d/measurement, d/measurement_reads |
| `PUT /v1/measurement/data` | fastapi_measurement_data_put `src/akkudoktoreos/server/eos.py:1160` | - | PydanticDateTimeData | null | 200, 422 | a/measurement, b/measurement, d/measurement |
| `DELETE /v1/measurement/range` | fastapi_measurement_range_delete `src/akkudoktoreos/server/eos.py:1191` | key*, start_datetime, end_datetime | - | PydanticDateTimeSeries | 200, 400, 404, 422 | a/measurement, b/measurement, d/measurement, d/measurement_reads |
| `GET /v1/prediction/providers` | fastapi_prediction_providers_get `src/akkudoktoreos/server/eos.py:1250` | enabled | - | list[string] | 200, 422 | a/prediction, b/prediction, d/prediction, d/update |
| `GET /v1/prediction/keys` | fastapi_prediction_keys_get `src/akkudoktoreos/server/eos.py:1270` | - | - | list[string] | 200 | a/prediction, d/prediction, d/prediction_reads, d/update ... |
| `GET /v1/prediction/series` | fastapi_prediction_series_get `src/akkudoktoreos/server/eos.py:1276` | key*, start_datetime, end_datetime, interval, fill_method, resample_method, dropna, boundary, align_to_interval, processing | - | PydanticDateTimeSeries | 200, 400, 404, 422 | a/prediction, b/prediction, d/prediction, d/prediction_reads ... |
| `GET /v1/prediction/dataframe` | fastapi_prediction_dataframe_get `src/akkudoktoreos/server/eos.py:1474` | keys*, start_datetime, end_datetime, interval, fill_method, resample_method, dropna, boundary, align_to_interval | - | PydanticDateTimeDataFrame | 200, 400, 404, 422, 500 | a/prediction, b/prediction, d/prediction, d/prediction_reads |
| `GET /v1/prediction/list` | fastapi_prediction_list_get `src/akkudoktoreos/server/eos.py:1595` | key*, start_datetime, end_datetime, interval, fill_method, resample_method, dropna, boundary, align_to_interval | - | list[any] | 200, 400, 404, 422 | a/prediction, b/prediction, d/prediction, d/prediction_reads ... |
| `PUT /v1/prediction/import/{provider_id}` | fastapi_prediction_import_provider `src/akkudoktoreos/server/eos.py:1760` | provider_id*, force_enable | PydanticDateTimeDataFrame \| PydanticDateTimeData \| object \| null (optional) | empty | 200, 400, 404, 422, 500 | a/prediction, b/prediction, d/prediction, d/prediction_reads ... |
| `POST /v1/prediction/update` | fastapi_prediction_update `src/akkudoktoreos/server/eos.py:1816` | force_update, force_enable | - | empty | 200, 422 | a/prediction, b/prediction, d/update |
| `POST /v1/prediction/update/{provider_id}` | fastapi_prediction_update_provider `src/akkudoktoreos/server/eos.py:1838` | provider_id*, force_update, force_enable | - | empty | 200, 404, 422 | a/prediction, b/prediction, d/update, d/update_pv |
| `DELETE /v1/prediction/range` | fastapi_prediction_range_delete `src/akkudoktoreos/server/eos.py:1871` | key*, start_datetime, end_datetime | - | PydanticDateTimeSeries | 200, 400, 404, 422 | a/prediction, b/prediction, d/prediction, d/prediction_reads |
| `GET /v1/prediction/pvforecast/pvlib/modules` | fastapi_prediction_pvforecast_modules_get `src/akkudoktoreos/server/eos.py:1930` | - | - | list[string] | 200 | a/prediction |
| `GET /v1/prediction/pvforecast/pvlib/inverters` | fastapi_prediction_pvforecast_inverters_get `src/akkudoktoreos/server/eos.py:1936` | - | - | list[string] | 200 | a/prediction |
| `GET /v1/energy-management/optimization/solution` | fastapi_energy_management_optimization_solution_get `src/akkudoktoreos/server/eos.py:1942` | - | - | OptimizationSolution | 200, 404 | a/energy_management, e/compatibility, e/configured, e/run ... |
| `GET /v1/energy-management/optimization/solution/OHMRAKEL42` | fastapi_energy_management_optimization_solution_algorithm_get `src/akkudoktoreos/server/eos.py:1960` | - | - | Ohmrakel42Solution | 200, 404 | a/energy_management, e/compatibility, e/configured, e/run ... |
| `GET /v1/energy-management/optimization/solution/GENETIC` | fastapi_energy_management_optimization_solution_genetic_get `src/akkudoktoreos/server/eos.py:1985` | - | - | ConfigOptimizationResponse | 200, 404, 409 | a/energy_management, e/compatibility, e/configured, e/run ... |
| `GET /v1/energy-management/optimization/solution/GENETIC0` | fastapi_energy_management_optimization_solution_genetic0_get `src/akkudoktoreos/server/eos.py:1999` | - | - | Genetic0Solution | 200, 404, 409 | a/energy_management, e/compatibility, e/configured, e/run ... |
| `GET /v1/energy-management/optimization/solution/{algorithm}` | fastapi_energy_management_optimization_solution_unknown_get `src/akkudoktoreos/server/eos.py:2022` | - | - | - | 422 | a/docs |
| `GET /v1/energy-management/optimization/solution/GENETIC/pdf` | fastapi_energy_management_optimization_solution_genetic_pdf_get `src/akkudoktoreos/server/eos.py:2028` | - | - | PDF | 200, 404 | a/energy_management, e/compatibility, e/configured, e/run ... |
| `GET /v1/energy-management/plan` | fastapi_energy_management_plan_get `src/akkudoktoreos/server/eos.py:2055` | - | - | EnergyManagementPlan | 200, 404 | a/energy_management, e/compatibility, e/configured, e/run ... |
| `GET /v1/energy-management/thermal-plan` | fastapi_energy_management_thermal_plan_get `src/akkudoktoreos/server/eos.py:2073` | - | - | list[ThermalPlan] | 200, 404 | a/energy_management, e/compatibility, e/configured, e/run ... |
| `POST /v1/energy-management/run` | fastapi_energy_management_run_post `src/akkudoktoreos/server/eos.py:2094` | - | EnergyManagementRunRequest (optional) | EnergyManagementPlan | 200, 422 | a/energy_management, b/energy_management, e/compatibility, e/configured ... |
| `GET /strompreis` | fastapi_strompreis `src/akkudoktoreos/server/eos.py:2130` | - | - | list[number] | 200, 500 | a/legacy, f/strompreis |
| `POST /gesamtlast` | fastapi_gesamtlast `src/akkudoktoreos/server/eos.py:2182` | - | GesamtlastRequest | list[number] | 200, 400, 404, 422 | a/legacy, b/legacy, f/load |
| `GET /gesamtlast_simple` | fastapi_gesamtlast_simple `src/akkudoktoreos/server/eos.py:2269` | year_energy* | - | list[number] | 200, 422 | a/legacy, b/legacy, f/load |
| `GET /pvforecast` | fastapi_pvforecast `src/akkudoktoreos/server/eos.py:2339` | - | - | ForecastResponse | 200, 500 | a/legacy, f/pvforecast |
| `POST /v1/optimize` | fastapi_optimize_config `src/akkudoktoreos/server/eos.py:2407` | - | ConfigOptimizationRequest (optional) | ConfigOptimizationResponse | 200, 422, 503 | a/optimize, b/energy_management, e/compatibility |
| `POST /optimize` | fastapi_optimize `src/akkudoktoreos/server/eos.py:2474` | start_hour, ngen | HourlyOptimizationRequest | HourlyOptimizationResponse | 200, 422 | a/optimize, b/energy_management, e/sequence, f/optimize |
| `GET /visualization_results.pdf` | get_pdf `src/akkudoktoreos/server/eos.py:2509` | - | - | PDF | 200, 404 | a/optimize, e/sequence, f/optimize |
| `GET /site-map` | site_map `src/akkudoktoreos/server/eos.py:2538` | - | - | - | 307 | a/docs |
| `DELETE /{path:path}` | redirect_delete `src/akkudoktoreos/server/eos.py:2546` | - | - | - | 404 | a/docs |
| other methods on `/{path:path}` | Starlette's 405 | - | - | - | 405 | a/docs |
| `GET /{path:path}` | redirect_get `src/akkudoktoreos/server/eos.py:2551` | - | - | - | 303, 404 | a/docs |
| `POST /{path:path}` | redirect_post `src/akkudoktoreos/server/eos.py:2556` | - | - | - | 404 | a/docs |
| `PUT /{path:path}` | redirect_put `src/akkudoktoreos/server/eos.py:2561` | - | - | - | 404 | a/docs |
| `POST /__parity/step` (control) | `parity/rest/harness.py` | - | empty | JSON object | 200 | c/first_step, c/first_step_file |
| `PUT /__parity/clock` (control) | `parity/rest/harness.py` | - | JSON | JSON object | 200 | e/sequence |

`/v1/config/{path:path}` is `/v1/config/{path}` in `/openapi.json`.
`/v1/energy-management/optimization/solution/{algorithm}`, `/site-map` and the catch-all
routes are not in `/openapi.json` (`include_in_schema=False`).

### State

What the operations read and write, by area. "Memory" is a singleton of the process;
nothing is written to disk unless the line says so.

| Area | Operations | Reads | Writes |
|---|---|---|---|
| Configuration | `/v1/config*` | the settings in memory, `EOS.config.json`, its backups `EOS.config.<YYYYMMDDHHmmss>`, `EOS_*` variables | memory; `PUT /v1/config/file` writes `EOS.config.json` (`c/lifecycle`); the automatic save job writes it too (`c/first_step`, run by the step of the control); a migration at the start writes the backup (`c/migration`); revert replaces the settings by a backup; reset (`reset_settings`) drops the changes made in memory and returns to the file, which an automatic save may have written |
| Server | health, restart, shutdown | process start time, process id, the start and the last run of energy management, the version | restart and shutdown save the state (`save_eos_state`) and end the process; restart first starts a new one |
| Cache | `/v1/admin/cache*` | the file cache in the data folder | clear, clear expired, save, load; load calls `cache_save` as well (`eos.py:394`) |
| Databases | `/v1/admin/database/*` | the measurement and prediction databases | save, vacuum |
| Logging | `GET /v1/logging/log` | `output/eos.log` (JSON lines) | nothing |
| Resources | `/v1/resource/status` | the resource registry (memory) | the status of a resource and actuator (memory); an older status replaces a newer one (`d/measurement_reads`) |
| Measurement | `/v1/measurement/*` | the measurement database, the channels of `measurement` in the settings | values, series, samples (with quality), ranges deleted; battery capacity estimates go into `devices/batteries/<id>/capacity_estimate` with `store_estimate` |
| Prediction | `/v1/prediction/*` | the providers and their data | imported data, deleted ranges; update runs the enabled providers (outgoing requests, `d/update`) |
| pvlib | modules, inverters | the CEC databases `cec_modules.pbz2`, `cec_inverters.pbz2` in the data folder | creates them from the bundled data on first use |
| PV adaptive | `/v1/prediction/pv-adaptive/*` | the adaptive PV store | samples |
| Presence | `/v1/thermal/absences*` | the absence store of the `PresenceHistory` prediction provider | absences; ids are random (`uuid4`) |
| Profiles | `/v1/profile*` | `profile/<kind>/*.json` in the data folder, the bundled profiles | `profile/<kind>/<name>.json` (`a/profile` watches them); a user profile with a packaged name overrides it until deleted |
| Energy management | `/v1/energy-management/*`, `/v1/optimize`, `/optimize`, `/visualization_results.pdf` | the last plan, solutions and report | run: predictions, optimization, plan (instruction ids random, `uuid4`); a failed run keeps the last plan and solutions (`e/sequence`) |
| Legacy | `/strompreis`, `/gesamtlast`, `/gesamtlast_simple`, `/pvforecast` | settings, predictions | they change the settings: `/strompreis` selects `ElecPriceAkkudoktor`, `/pvforecast` the Akkudoktor PV provider, `/gesamtlast` `LoadAkkudoktorAdjusted` and writes the measurement `gesamtlast_emr`, `/gesamtlast_simple` `LoadAkkudoktor` (`f/strompreis`, `f/load`) |

### Rules of the framework

| Rule | Case |
|---|---|
| Every error the application raises is a problem document, content type `application/problem+json`, keys in the order `type`, `title`, `status`, `detail`, `instance`; `instance` is the path without the query. | `b/*` |
| A request that fails validation (body, query, path) is 422 with type `/problems/validation`, title `Validation Error`, detail `Request validation failed.`: **the pydantic errors are not in the body** (only in the log). Malformed JSON, JSON of another type, a wrong or missing content type, a missing field, a wrong type, no body and `{}` give this answer for a body model. An extra field depends on the model: series of measurements, the resource status, the prediction import and `/gesamtlast` accept it with 200. | `b/presence_profile`, `b/measurement`, `b/config`, `b/resource`, `b/prediction`, `b/legacy` |
| `HTTPException` raised by a handler is a problem document with type `about:blank`, title `HTTP Error` and `str(detail)`. | `a/resource` (`Key 'resource_id=…' is not available.`), `d/battery_capacity` |
| `EOSProblem` is a problem document with its own title and type (`about:blank` by default). | `a/logging_file` (`Error on log retrieval`), `e/compatibility` (503) |
| Any other exception is 500 with type `/problems/internal-server-error`, title `Internal Server Error`, detail `An unexpected error occurred.` | `a/logging` (no log file), `a/config` (revert to a backup id that does not exist), `a/legacy` (`/strompreis` without network) |
| Errors of handlers that validate by hand carry the pydantic text, with its `errors.pydantic.dev` link and the input repr. | `b/presence_profile` (absence ending before it starts, the profile errors) |
| `GET`, `POST`, `PUT`, `DELETE` on a path that no route serves are caught by the catch-all routes: 404 with an HTML error page (`text/html; charset=utf-8`) that names the URL and links to EOSdash, also for `POST /v1/health` (the catch-all of `POST` matches after the `GET` route). A trailing slash on a fixed path is such a path (no redirect); below a greedy path parameter it is part of the parameter (`GET /v1/config/general/latitude/` answers the value). | `a/docs`, `a/wire` |
| The catch-all page for a request whose `host` is not trusted names the host and tells to set `server.eosdash_public_url`; the replay sends the recorded `host`. | `a/docs` (unknown path from untrusted host) |
| A method that the matching route does not serve and no catch-all route takes (`PATCH`, `OPTIONS`, `HEAD` on an API route) answers 405 `{"detail":"Method Not Allowed"}` as `application/json` (Starlette's handler, not a problem document) with `allow` naming the methods of the route; `HEAD` on an unknown path names `DELETE` (the first catch-all route). There is no CORS middleware. | `a/docs` |
| FastAPI routes for `GET` do not answer `HEAD`; the documentation routes of Starlette (`/openapi.json`, `/docs`, `/redoc`, `/docs/oauth2-redirect`) do, with the headers of `GET` and no body. | `a/docs` |
| `/` and `/eosdash...` redirect with 303 to EOSdash (`http://localhost:8504/...`, from the settings); the query is dropped, empty and `.` segments are dropped, an inner `..` removes the segment before it and one above the root is refused with the 404 page, as is a target with a scheme or host. `/site-map` redirects with 307 to `/docs`. | `a/docs` |
| JSON bodies are compact (`,` and `:` without spaces), non-ASCII as UTF-8 (`GET /openapi.json` in `a/docs`, the pvlib module names of `a/prediction`, the inverter schema of `a/profile`; `a/wire` sends a non-ASCII id only percent-encoded in the target). Floats are written as pydantic writes them, not as Python's `repr`: `1e-7` (`repr` gives `1e-07`), `-0.0`, `1e+20`, `0.1` (`a/wire`). No compression: `accept-encoding: gzip` gets the plain body, a gzip request body is 400 `There was an error parsing the body`, as is invalid UTF-8 under a JSON content type. `accept: text/plain` gets JSON. Every answer has `content-length`. | `a/docs`, `a/wire`, every case |
| `GET /openapi.json` is 433 959 bytes, rendered by FastAPI from the models; the Rust server serves the recorded bytes. | `a/docs` |
| The lifespan writes `EOS.config.json` with only the version if the root has none, reads the configuration of the root (migrating an old one and keeping a backup `EOS.config.<YYYYMMDDHHmmss>`) and loads the state; at the end it saves the state. A file that is no JSON gives the default configuration with `general.version` `null` and stays; the first save keeps it as `EOS.config.unreadable.<YYYYMMDDHHmmss>`. | every case (`startup`), `c/migration`, `c/unreadable` |
| The automatic save job of the retention manager (`autosave_config`) saves the configuration (automatic save mode) with what the settings hold at that moment, `logging.console_level` included; a reset afterwards returns to that file. A manual save mode from the environment keeps the file. The cases run the job with the step of the control, a deterministic run of the enabled jobs in order; the real tick starts the jobs that are due by monotonic time as concurrent tasks (`src/akkudoktoreos/server/retentionmanager.py:97`–`110`, `373`–`397`), so a server need not save right after its start. | `c/first_step`, `c/first_step_file` |
| FastAPI parses a body as JSON only under a JSON content type (`application/json`, `application/*+json`, a charset allowed; `strict_content_type`, the default of FastAPI 0.162); with another content type or none the handler gets the raw bytes, which fail the validation of a model (422, above). A JSON content type with malformed JSON is 422 as well. | `b/*`, `a/wire` (vendor type with a charset) |
| `PUT /v1/config/{path}` takes any value (`Body(None)`): no body sets the value to `null` (200); the bytes `5` as `text/plain` and `6` without a content type reach pydantic as bytes and set 5.0 and 6.0; `value=5` as a form is 400; a value of a wrong type or out of range and an unknown key are 400 `Error on update of configuration` with the pydantic text; malformed JSON is 422. An index past the end of a list is 200. | `b/config`, `c/lifecycle` |
| Setting latitude or longitude recomputes `general.timezone` (45.5 → `Europe/Zagreb`, 10.0 → `Africa/Douala`, 47.0 → `Europe/Vienna`). | `c/environment`, `c/migration`, `c/first_step` |
| `GET /v1/config/backup` answers the modification time of each backup file as `date_time` (the replay sets it to the instant of the case) and the backups in the order of the directory listing. | `c/migration` |
| `GET /v1/logging/log?tail=true&limit=n` reads the last `5 n` lines and returns the first `n` matches of them, not the last `n`. | `a/logging_file` |
| `/strompreis`, `/pvforecast`, `/gesamtlast` and `/gesamtlast_simple` change the settings (provider selection) for the rest of the process. | `f/strompreis`, `f/pvforecast`, `f/load` |
| Health, plan and solutions carry the instant of their run: `last_run_datetime` and `generated_at` are the clock at the run, `start_datetime` its start rounded down to the slot. Plan instruction ids are `<resource>@<uuid4>`, absence ids the first 12 hex digits of a `uuid4`; the harness draws them as `parity_uuid(kind, n)` (`parity/README.md`). | `e/sequence`, `e/configured`, `a/presence` |

### Not pinned by a case

The handlers and branches below have no case. A port of the handler has no proof for
them; add a case before relying on them.

- EOSdash (`server/dash/`) and the supervision of its process
  (`supervise_eosdash`, `src/akkudoktoreos/server/rest/starteosdash.py:306`): the step
  of the control skips it.
- The thermal plan with a heat source and a zone (`GET /v1/energy-management/thermal-plan`,
  `src/akkudoktoreos/server/eos.py:2073`): every case answers `[]`; a real plan needs
  a calibrated building model, 14 hours of room, outdoor and heat-pump history and an
  outdoor forecast. With it: absent occupants, blocked heat sources and vehicle
  availability in the run request (`POST /v1/energy-management/run`,
  `src/akkudoktoreos/server/eos.py:2094`).
- The 503 of `POST /v1/energy-management/run` (`src/akkudoktoreos/server/eos.py:2094`,
  no plan) and of `GET /v1/energy-management/optimization/solution`
  (`src/akkudoktoreos/server/eos.py:1942`): not reachable with the cases' settings.
- A skipped DST hour in the hourly run (`POST /optimize`,
  `src/akkudoktoreos/server/eos.py:2474`) and DST day lengths in the legacy load
  (`POST /gesamtlast`, `src/akkudoktoreos/server/eos.py:2182`).
- The configuration: a failed migration that blocks save (409) and planning, masked
  credentials written back through `PUT /v1/config`, explicit clearing of a secret,
  a secret in the environment against one in the file after a reload, a save and a
  fresh process that reads it (`src/akkudoktoreos/server/eos.py:603`–`774`,
  `src/akkudoktoreos/server/rest/secrets.py:25`); several backups with their own
  modification times, a backup with a version and a malformed one, revert and reset
  between them (`src/akkudoktoreos/server/eos.py:614`, `:624`).
- The cache and the databases with content: a store that is not empty, an enabled
  database, clear against expiry, save and load, stats, vacuum and their 400 paths
  (`src/akkudoktoreos/server/eos.py:336`–`470`).
- The files outside the watched configuration (`measurement.json`,
  `cache/cachefilestore.json`, the CEC databases, `presence-absences.json`) and a
  restart that reads them again (`src/akkudoktoreos/server/eos.py:142`–`178`,
  `:477`).
- Absences: an active and an indefinite absence, revoking a running one, overwrite by
  id, reload, an invalid period of `PUT`, the 503 of an unavailable provider
  (`src/akkudoktoreos/server/rest/presence.py:24`–`91`).
- Profiles: a profile in use (409), a damaged document, a failing save (500)
  (`src/akkudoktoreos/server/rest/profile.py:96`, `:122`).
- The legacy endpoints: a `hours` other than 48, the scaling by `year_energy`, zero
  and invalid limits, changed charges, a missing time and duplicate readings, the old
  meter read right after a failing `/gesamtlast` (deletion comes before parsing),
  a failing PV HTTP exchange of `/pvforecast`, their update and retrieval 404s
  (`src/akkudoktoreos/server/eos.py:2130`–`2404`).
- The logging with more lines than `5 × limit`, so that `tail=false` and `tail=true`
  differ (`src/akkudoktoreos/server/eos.py:778`).
- Household balances with the default interval (`d/household` succeeds only with a
  configured balance and 7200 s), PV and vehicle in the balance, discharge and
  incomplete coverage (`GET /v1/measurement/household`,
  `src/akkudoktoreos/server/rest/measurement.py:84`), a stored capacity estimate
  saved and read after a restart (`src/akkudoktoreos/server/rest/measurement.py:19`).
- The adaptive PV forecast with issued forecasts: populated status, comparisons with
  paging and latest (`src/akkudoktoreos/server/rest/pvakkuadaptrest.py:25`–`93`);
  the cases have samples but no issued forecast.
- Prediction providers other than the imports and the Akkudoktor price and PV forecast
  APIs; the outgoing requests are matched by method and URL without the query, so
  wrong coordinates or dates in a query pass (`parity/rest/harness.py`).
- Wire formats: a 10 001-item list (the 422 of `max_length`), a large upload, `Accept`
  variants other than `text/plain`, IPv6 hosts, a configured
  `server.eosdash_public_url`, `allow` of a path with several methods.
- Concurrent requests, uvicorn's handling of malformed HTTP, `X-Forwarded-*` headers,
  auto-reload, the new process of restart (not started) and the outgoing requests of
  a server on a port (recorded, not compared).
- Planning: the resource status and the last hourly PDF read after a failed run.
- `POST /v1/optimize` answering 409, and peak shaving exercised as its own case.
- Providers: `enabled=false` of `GET /v1/prediction/providers`, and an import without
  a body to a valid provider.
- Updates: `force_enable=true` on an update, a cache reuse that shows in an answer, and
  a failing update.
- Measurement reads: raw interval behaviour, an invalid resampling interval, a failing
  merge and a failing conversion told apart, a DST gap, fractional, epoch and local
  naive inputs.
- Samples and capacity: other invalid bounds of a sample read, a meter reset or a
  generation change, overlapping upserts, a correction of both original `bat1_soc`
  seeds.
- Resource status and the adaptive PV forecast: the remaining error branches, where a
  request can reach them.
- The configuration: the conversion of a historical client device configuration.
- Admin: the restart command and its environment (the stand-in starts no process).
- Absences: zone ids, and the history after an absence has ended, asked for
  explicitly.
- Profiles: a round trip of an inverter document.
- The legacy endpoints: the provider settings read back after a simple load and a PV
  forecast, with their errors and with several planes.
- The log: the default limit of 100 lines.
- Setup: a strict check of the base URL of the replay.
- Wire formats: a UTF-8 request body read back, escaping and number notation at their
  limits on both answer paths (pydantic and Starlette).
- Routing: an untrusted root, a missing dashboard port (if a request can reach it), the
  escaping of a query in a redirect.

### Behaviour of the reference worth knowing

The cases record these as the reference answers them; a port answers the same.

- A 500 where a 400 would be expected: `GET /v1/prediction/dataframe` with a malformed
  start or end (the parsing is outside its `try`, `d/prediction_reads`; the list and the
  series answer 400), a failing import
  (`"many"` as data) and an import of `null` (`d/update`), a malformed regex of the log
  (`a/logging_file`), the log without a file (`a/logging`), revert to a backup id that
  does not exist, also right after a save (`a/config`), `/strompreis` without network
  (`a/legacy`).
- An import with `force_enable=true` to a disabled provider answers 200, and the key
  is still unknown to `GET /v1/prediction/list` afterwards (404, `d/update`).
- A failing import (500) keeps the values the provider held (`d/update`). An import of
  `null` over a stored point keeps the point. `DELETE /v1/prediction/range` removes from
  the start (inclusive) to the end (exclusive) and answers the series that is left
  (`d/prediction_reads`).
- A data frame with a column of no configured key answers 200 `null` and stores the
  other columns (`d/measurement_reads`); a data frame import answers `null`.
- A failed run (422) keeps the last plan, solution and report, but moves
  `start_datetime` of health to its own start; `last_run_datetime` stays at the last
  successful run (`e/sequence`).
- `GET /v1/prediction/list` with reversed bounds is 200 `[]`; `limit=0` and
  `limit=-1` of the log return one line (`d/prediction_reads`, `a/logging_file`).
- An invalid key in a request masks its parameter errors: `b/prediction` sends
  `key=x` and gets 404 before any parameter is checked; `d/prediction_reads` checks
  the parameters with a known key.
- `POST /v1/admin/cache/load` saves the cache as well; `/strompreis`, `/pvforecast`,
  `/gesamtlast` and `/gesamtlast_simple` change the provider settings for the rest of
  the process.
- Reads depend on earlier requests of the process: the last plan, the hourly
  snapshot of `/optimize` (GENETIC0 answers it until a newer configured run,
  `e/sequence`), the provider selection of the legacy endpoints.
- `GET /v1/logging/log?tail=true&limit=n` reads the last `5 n` lines and returns the
  first `n` matches of them.
- An index past the end of a list in `PUT /v1/config/{path}` is 200 (`c/lifecycle`).
- The historical solution formats (GENETIC, GENETIC0) answer 409 for a plan with more
  than one battery (`e/configured`).

Excluded from the comparison, in the cases that answer them: the process id (health,
restart, shutdown; the restart answers the id of the new process, 4243 in the
recording), and the installation folder of the package in front of
`/data/profile/battery` in the answer for an unknown profile (any absolute path; the
rest of the folder is compared). The excluded parts are still checked for their
form and, within a case, for the same value (`parity/README.md`).

## Small core modules (`eos-core`)

Rules found while porting `core/version.py`, `core/logging.py`, `core/logabc.py` and the
parts of `utils/gridinterpolator.py` that eos-scipy leaves to its caller. The cases are
named by their folder under `parity/golden/`; the targets are
`parity/targets/corever.py`, `corelogging.py` and `coregrid.py`. Errors are
`eos_time::error::PyError`.

### Not ported

- The settings models `LoggingCommonSettings` (`core/logsettings.py`),
  `UtilsCommonSettings` (`utils/utils.py`) and `CacheCommonSettings` need eos-pydantic.
  `logging_track_config` gets the three attributes of `config_eos.logging` it reads and
  writes (`TrackedLogging`), without the validation and callbacks of the model;
  `configured_grid_interpolator_backend` gets the setting as data (`ConfiguredBackend`).
- `json.loads` and `json.dumps`. The port of eos-coremodel (`pyjson`) is built on the
  values of eos-pydantic, which this crate cannot use yet, and writes only
  `ensure_ascii=True`, where loguru writes with `ensure_ascii=False`. `read_file_log`
  reads JSON through the traits `JsonLoads` and `JsonEntry`; the serializing sink returns
  the dict loguru passes to `json.dumps` (`loguru::Serialized`), not its text.
- Of loguru: records with an exception (the `{exception}` field of `_better_exceptions`),
  messages coloured with `opt(colors=True)`, levels added with `logger.level(name, ...)`,
  formats other than the default, `extra` values other than `None`, bool, int, float and
  str, the sinks themselves (rotation, retention, the queue of `enqueue=True`).
- Of `re` in `read_file_log`: patterns outside a subset (`logread::compile_user_regex`)
  are a typed `NotImplementedError`, the invalid ones too (their `re.error` is not
  ported). So is a `$` with more pattern after it (`a$\n`, `^a$\s`, `a$[\n]`, `a$$`,
  `(a$|b)\n`): Python's `$` takes no character and the new line it matches before can be
  matched next, while `pyre` writes `$` as `(?:\n?\z)`, which takes the new line, and the
  `regex` crate has no lookahead. A `$` that ends a top-level alternative (`a$`, `a$|b`,
  `(a$)|b`) runs. Case `core/logging/read_file_log_file` "text: refused regex 'a$\n'"
  (the replay checks the refusal), "text: regex '(a$)|b'".
- `version.py`: file names that are not UTF-8 in messages, where a lone surrogate is
  written `\udcXX`; not recorded. (The `IndexError` of a package root without two
  parents is ported: `DIR_PACKAGE_ROOT.parents[1]` of `/akkudoktoreos` raises
  `IndexError("1")` in both, case `core/version/version_calculate_tree` "a package root
  without two parents".)

### Files, folders and processes

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `Path.exists()`, `is_file()`, `is_dir()` (3.13) | `pathlib::Fs::exists`, `is_file`, `is_dir` | Only `ENOENT`, `ENOTDIR`, `EBADF` and `ELOOP` mean "no"; every other error of `stat` raises with errno and file name. A name with a NUL byte is "no". | `core/version/collect_files_tree` "an unreadable folder", "a link to itself" (`ELOOP`); `core/version/hash_config_tree` "a link to itself", "a link to itself, excluded"; `core/logging/read_file_log_file` "file in a locked folder" |
| a relative path | `pathlib::Fs` hands it to the system as it is | Python passes a relative path to `stat` and `open` unchanged, so it is resolved from the working folder of the process; joined to that folder first, a legal relative path of 4084 bytes would exceed `PATH_MAX` (`ENAMETOOLONG`). `Fs::new` names the working folder of the process; tests that use relative paths change into their folder (`tests/common::in_folder`). | `core/logging/read_file_log_file` "long relative path", "long relative path, missing" |
| `PurePosixPath(...)` and sorting paths | `pathlib::PyPath` (bytes), `py_cmp` by the parts | Normalized as `_parse_path` does (`//a` keeps two slashes, `///a` one); paths sort by `str.split("/")`, compared by code points, not by bytes. `/` joined with `a` is `/a` and `//` with `a` is `//a`: a bare root takes no second slash. | `core/version/collect_files_tree` "sorting"; unit test `pathlib::tests::joins_like_python` (values of CPython 3.13) |
| `os.fsdecode` | `pytext::fsdecode` (surrogateescape) | Bytes that are not UTF-8 become lone surrogates, which a `String` cannot hold: the port keeps code points. | `core/version/collect_files_tree` "sorting" |
| `Path.rglob("*")` | `version::rglob_all` | Hidden files are found, links to folders are not followed, an error of `scandir` is ignored, but a folder that lists and cannot be entered raises `PermissionError` through `is_file`, and through `is_dir` when the folder is excluded: `is_dir()` comes before the test of the ancestors. | `core/version/collect_files_tree` "a folder that lists but does not open", "an excluded folder that lists but does not open" |
| `Path.resolve()` | `Fs::realpath` (3.13, `strict=False`) | Missing parts are kept. | `core/version/collect_files_tree` "a root through a link", "an excluded root by a link" |
| `fnmatch.fnmatch` | `fnmatch::fnmatch` on `fnmatch._translate` | The chunks of `*` are matched as Python's atomic groups do. Every ancestor of a path counts in `p.parents`, also those above the root, so a pattern can match a folder above the package. An empty range is merged away before the class is written, so `[z-a!]` is the lone `!`, which matches any character. | `core/version/is_excluded_dir_each` "fixed names and patterns" (`[z-a!]` against `x`) |
| `subprocess.run(["git", ...], capture_output=True, text=True, cwd=...)` | `version::SystemGit` | stdout and stderr are decoded as strict UTF-8 and their line ends translated; `FileNotFoundError` is caught (no git, or no package folder), every other `OSError` of the start raises: a failed change into the package folder first, naming it as `PosixPath('...')` (`NotADirectoryError`, `PermissionError`), then a failed start of the program, naming `'git'`. A NUL in an argument is the `ValueError` the reference catches, before anything starts; a decode error or a non-zero exit is caught. `Command` reports both stages with the same error, so after a failure `SystemGit` changes into the unchanged folder once more, in a child started with the empty program name (which `execve` refuses with `ENOENT` once the change succeeded), and names the folder only when that change fails with the error the start reported; else it names `'git'` (`version::StartError`). The limit that remains: these are two system calls where the child of `subprocess` makes one, so a folder changed between them can mislead the stage. | `core/version/newest_commit_or_dirty_datetime_tree` "no git", "a git that cannot run", "package root is a file", "package root not searchable", "package root missing", "a NUL in a file name" (three), "clean, invalid UTF-8", "status fails"; `core/version/newest_commit_or_dirty_datetime_long_root` "4095 bytes, a git that cannot run", "4095 bytes, a clean git" |
| `int(output)` of `git log` | `pystr::int` | Unicode digits, underscores and a sign are accepted. | same case, "clean, Unicode digits", "clean, underscores and sign" |
| `datetime.fromtimestamp(t, timezone.utc)` | `version::from_timestamp` | `2**62` raises `OSError [Errno 75]`, `2**63` `OverflowError: timestamp out of range for platform time_t`; neither is caught. | same case, "clean, 2**62", "clean, 2**63" |
| `Path.read_text()` of the version date file | `Fs::read_text`: whole file, strict UTF-8, universal newlines | `UnicodeDecodeError` and `OverflowError` propagate; `IsADirectoryError` and the other `OSError`s are caught. Its error positions count from the start of the file (one `read()`). | same case, "no git, date file not UTF-8", "no git, date file is a folder" |
| `open(..., "r").readlines()` of the log file | `logread::text_lines` | `TextIOWrapper` decodes chunks of 8192 bytes: a `UnicodeDecodeError` counts its position from the start of its chunk, with the bytes of a sequence the chunk before left open; at the end an open sequence is "unexpected end of data". CPython's incremental decoder leaves open what `Utf8Error::error_len()` calls incomplete and also `ED A0` to `ED BF` at the end of a chunk (a truncated surrogate, invalid in Rust at once): its error comes with the next chunk, at position 0 of that one. No other prefix of one to three bytes differs (all checked against `codecs.utf_8_decode`). | `core/logging/read_file_log_file` "text: error past the first chunk, shift 0..5", "text: sequence across the chunk border, shift 0..5", "text: truncated at the end"; `core/logging/read_file_log_border` "8192: eda080 split after 2", "65536: edbf at the end of the file" |
| `bytes.decode("utf-8", errors="ignore")` | `str::from_utf8` per valid chunk (`utf8_chunks`) | Each invalid sequence is dropped as a whole. | `core/logging/read_file_log_file` "tail: invalid UTF-8 is dropped" |
| `open(source, "rb")` of a str and of a `Path` | `Fs::read_file` (the name as given), `Fs::read_bytes` (a `PyPath`); `gridinterpolator::load_grid_interpolator_str`, `load_grid_interpolator_path` | `open` takes a str as it is: `"tables/1/"` with a file `tables/1` is `NotADirectoryError`, `"./missing//file"` stays so in the message, `""` is `FileNotFoundError`; a `Path` is its normalized text (`tables/1`, `missing/file`, `.`, which is `IsADirectoryError`). A NUL byte is `ValueError: embedded null byte` for both (`os.stat` says `embedded null character in path`). | `core/gridinterpolator/load_grid_interpolator_tree` "str 'tables/1/'", "Path 'tables/1/'", "str ''", "Path ''", "str 'a\x00b'" |
| `open(path, "rb")` of a folder | `IsADirectoryError` with the name | Rust opens a folder; the port checks the metadata and raises errno 21. | `core/logging/read_file_log_file` "folder, tail"; `core/gridinterpolator/configured_table_values` "folder as table" |

### Version

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `importlib.metadata.version` via the wheel folder | `version::distribution_version` | `METADATA`, then `PKG-INFO`, then the folder; missing, folder and permission errors give `None`. The first `*.dist-info` in `readdir` order counts. No `Version` header gives `None`; continuation lines and their indent stay in the value, dedented as `Message.redent` does. `header_source_parse` joins the lines first and then strips blanks, CR and LF from the start: `Version:\n  1.2.3\n` is `1.2.3`. | `core/version/version_calculate_tree` "wheel, continuation lines", "wheel, folded Version", "wheel, folded Version after blanks and CR", "wheel, shrinking indents", "wheel without Version", "wheel, unreadable METADATA" |
| `re.fullmatch` and `$` in `version()` | `pyre::full`, `pyre::match_start` | `$` also matches before a final new line: `"0.4.0\n"` is a valid version, `"0.4.0\n\n"` is not; `\d` takes every Unicode decimal digit, so does `EOS_BUILD_VERSION`. | `core/version/version_of` "'0.4.0\\n'", "'١.٢.٣'"; `core/version/module_version_accepts` |
| `hashlib.sha256` over the files | `version::hash_files` | A file listed twice is hashed twice; a missing file is skipped. | `core/version/hash_files_tree` "twice and missing" |
| `strftime("%Y-%m-%dT%H:%M:%SZ")` of year 1 | `eos_time` strftime | `%Y` is not padded: year 1 gives `1-02-03T04:05:06Z`. | `core/version/format_version_date_file_of` "year 1", "year 999" |

### Logging

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `read_file_log` filters | `logread::read_file_log` | They read the top-level keys `level`, `message` and `time`, which loguru's lines do not have (they hold `text` and `record`): with a level, a substring or a truthy parsed time bound no loguru line matches (a zero duration or interval filters nothing); a regex that matches the empty string matches them all. | `core/logging/read_file_log_file` "text: loguru lines, level filter", "... regex matching empty" |
| the filters on other shapes | `AttributeError`, `TypeError`, as `dict.get`, `str.lower` and `re.search` raise | An entry that is no dict raises `'list' object has no attribute 'get'` under a level, substring or regex filter; a message that is no str raises under `contains` and `regex`; under a time filter alone such entries are skipped (`except Exception`). | "text: non-dict, level", "text: message not a str", "text: message null, regex", "text: non-dict, time" |
| `level.upper()`, `contains.lower()` | `pystr::upper`, `pystr::lower` | `straße` lowers to itself and does not find `STRASSE`. | "text: flat, contains ß" |
| `pendulum.parse` of the times | `eos_time::parsing::parse` | Errors of the filter times become `ValueError: Invalid date/time format: <error>`; durations and intervals compare as `timedelta`, a duration with a date-time raises `TypeError: '<' not supported between instances of 'Duration' and 'DateTime'`. Both times are parsed first; then the guards test their truth, not their presence: a duration or interval whose `timedelta` is zero (`P0D`, `PT0S`, `P0Y0M`, equal end points) is false and filters nothing, so it is never compared, and with only such bounds a line without `time` is kept. | "invalid from_time", "text: durations", "text: duration against a time", "text: interval", "text: zero duration from", "text: time and a zero duration", "text: equal end points" |
| `limit` of the route (an unbounded int) | `logread::saturating_limit(&BigInt)` | Saturated to `i64`; the result cannot differ, as both checks compare it with a count of lines of one file (at most one per byte, a file holds less than `2**63` bytes): every limit from `i64::MAX` up reads everything, every limit of 0 and below behaves as 0. | `core/logging/read_file_log_wide_limit` "text: limit 9223372036854775808", "tail: limit -9223372036854775809" |
| `limit` | the same checks | Text mode stops after the match that reaches the limit, so a limit of 0 or below returns one entry; tail mode reads at most `limit * 5` whole lines from the end (none for a limit of 0): it counts a line at the `\n` before it and stops there, so no line is cut; the first line of the file counts only when the loop reaches the start. | "text: flat, limit 0", "tail: flat, limit 0", "tail: 40 lines, limit 7", "tail: the cap ends after a whole line" |
| `not line.strip()` | `pystr::strip` | `\x1c`, `\x85` and the other Python whitespace make a line blank. | "text: blank lines" |
| tail mode | `logread::tail_lines` | `\r` stays in the line: a file with only `\r` line ends is one line. | "tail: CR only" |
| loguru's default format | `loguru::format_record`, `console_line` | `{time:YYYY-MM-DD HH:mm:ss.SSS Z}` writes the offset as `+HH:MM`, with `:SS` or `:SS.ffffff` when it has seconds; the level is padded to 8; a name of `None` is written `None`; the message is not formatted (braces stay). Coloured, each field is `codes + text + "\x1b[0m"`; a level given by number has no codes but keeps the reset. | `core/logging/loguru_lines` "zone odd", "zone odder", "zone micro", "name None", "'{braces} and {0}'", "level 15" |
| `logger.log(level)` | `loguru::record_level` | A number gives `Level <no>` with the icon `" "`; a negative number and an unknown or lower-case name raise `ValueError`. | "level 15", "level -1", "level 'info'" |
| `_serialize_record` | `loguru::serialize` | `elapsed.repr` and `time.repr` are `str()` of the values (`default=str`), `seconds` and `timestamp` floats. | `core/logging/loguru_lines` (entry `serialized`) |
| `logging_track_config` | `logging::track_config_plan`, `apply_track_config` | A path is tracked when it starts with `logging` (also `loggingfoo`); an empty level takes `EOS_LOGGING__LEVEL`; a handler id of 0 is no handler and is not removed; levels outside `LOGGING_LEVELS` (case matters, `SUCCESS` too) are forced to `INFO`, and the error for the file level shows the console level; a failing removal is logged at DEBUG. The plan takes validated values: in the reference each assignment to `config_eos.logging` runs `LoggingCommonSettings.validate_level`, which the plan does not do, so the caller passes the levels and `EOS_LOGGING__LEVEL` as the model stores them. With both levels unset, `EOS_LOGGING__LEVEL=debug` gives `DEBUG` in both (pass `DEBUG`), `invalid` raises `ValidationError` on `console_level` before any handler is removed (no plan), `NONE` gives `None` (pass `None`). The cases record the plan with raw values on a stand-in of the model. | `core/logging/logging_track_config_state` "path loggingfoo", "handler ids 0", "invalid file level", "failing removals", "invalid environment" |
| `InterceptHandler.emit` | `logging::intercept_emit` | `logger.level(levelname)` raises `ValueError` for a name loguru does not know (`NOTSET`, `Level 15`, `WARN`), which `except AttributeError` does not catch, so the mapping is never used and the error escapes `emit`. `logging.currentframe()` is the frame of `emit` in Python 3.13: the depth is always 2. DEBUG and lower of `matplotlib*` loggers is dropped. | `core/logging/intercept_emit` "app 15 Level 15 via logger False", "app 20 INFO via logger True", "matplotlib 10 DEBUG via logger False" |

### Grid interpolator

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `configured_grid_interpolator_backend` | `gridinterpolator::configured_grid_interpolator_backend` | `GridInterpolatorBackend(value)` by value: only `scipy` and `numpy`; any other text (`NUMPY`, `numpy ` with a space), another type or a configuration that cannot be read gives `scipy`. | `core/gridinterpolator/configured_grid_interpolator_backend_of` |
| `load_grid_interpolator(path)` | `gridinterpolator::load_grid_interpolator_path` on eos-scipy's reader of a file (`load_grid_interpolator_file`) | The `OSError` of `open` with the path as given. The pickle reader (see eos-scipy's `pickle`) takes every opcode of CPython 3.13 but these, which are a typed `NotImplementedError` ("Not ported: the pickle opcode 0x..") where Python goes on: `READONLY_BUFFER` (0x98) of protocol 5; `BINSTRING` (0x54), `SHORT_BINSTRING` (0x55) and `OBJ` (0x6f) of protocol 1 (`55 01 78 2e` and `54 01 00 00 00 78 2e`: Python's `UnpicklingError` "File does not hold a RegularGridInterpolator."); and of protocol 0 the opcodes with a text argument or an older form apart from `GLOBAL` and `PERSID`: `FLOAT`, `INT`, `LONG`, `STRING`, `UNICODE`, `DICT`, `GET`, `INST`, `LIST`, `PUT`. Protocol 1 writes a bool as `INT` (`I01\n.`: Python's same `UnpicklingError`) and an int beyond 32 bits as `LONG`, so such pickles are refused too. On the sweep of the bundled table both backends give the same bits. | `core/gridinterpolator/configured_table_values` |

#### A table read from a path

Python's unpickler reads a file opened by its path (a `BufferedReader`) otherwise than a
`BytesIO`: it fills its buffer with `peek` where the file's buffer holds what a read
needs, skips what it used before it reads again, and so reads on across the end of a
frame; where `peek` gives less, it reads with `read(n)` and drops the rest of that
buffer, as from a `BytesIO`. The size of the file's buffer is `st_blksize` (4096 here),
so for a malformed pickle whose read crosses the end of a frame that still holds bytes
the outcome of Python itself changes with the buffer: `80 04 95 02 00 00 00 00 00 00 00
4a 01 00 00 00 2e` raises `UnpicklingError: File does not hold a RegularGridInterpolator.`
with a buffer of 4096 bytes and `EOFError: Ran out of input` with one of 2 bytes or from a
`BytesIO`; a frame of 5142 bytes changes between 4096 and 65536. The port refuses with the
typed `NotImplementedError` by two rules, each the requested count against the bytes
available (a refusal means Python's outcome may differ, not that it does for this file):
an argument (`read`) or a line (`read_line`) that the buffer holds only in part, where
the buffer is a frame that ends before it (the bytes of a bytes object, `read_into` of
`BINBYTES` and `BYTEARRAY8`, are joined across the end of a frame in both and read on);
and a count of at least `PREFETCH` (131072) bytes that is more than the file still holds,
in `read` and `read_into`, because Python allocates the count first (in
`BufferedReader.read`, or the bytes object `readinto` fills) and so raises `MemoryError`
or `OverflowError` where that fails and reads short where it succeeds (`80 05 8e`, a
length of `2**63 - 64`, then `xyz.`: `MemoryError`). `read_line` asks no count.
Everywhere else the outcome is that of `BytesIO`. Case
`core/gridinterpolator/load_grid_interpolator_tree`: the label "depends on the buffer"
marks the outcomes that change between buffers of 2, 4096, 65536 and 1048576 bytes (the
replay checks the refusal), the others are compared ("frame 1: 4a010000002e framed 1"); the
labels ending in ", str" read the first three files and those that depend on the buffer by
a path given as str, the same way.

### What the port does differently

- **The JSON step of `read_file_log` is a seam.** The replay answers `json.loads` from
  the table the recorder took of the reference's `json.loads` (each line and its value,
  `JSONDecodeError` or another exception) and compares the lines asked for with that
  table. The case files hold the line of loguru's serializing sink as text
  (`serialized_text`), which the replay skips.
- **A str with a lone surrogate.** `json.loads` turns `"\ud800x"` into a str that a Rust
  `str` cannot hold. `JsonEntry::as_str` returns `Err(LoneSurrogate)` for it: a level
  filter compares it unequal (as Python does, `level.upper()` has no surrogate); a
  `contains`, `regex` or time filter that reads it raises the typed
  `NotImplementedError` (Python lowers, searches and parses the code points). The
  recorder stores such a str as `{"code_points": [...]}`. Case
  `core/logging/read_file_log_file` "text: lone surrogate", "text: lone surrogate,
  level", "text: refused lone surrogate, contains" (the replay checks the refusal).
- **`read_file_log` returns `logread::ReadError`.** `Kind` of eos-time has no
  `RecursionError`, which `json.loads` raises for a line nested deeper than CPython's C
  recursion limit and `read_file_log` lets escape: `ReadError::Recursion` carries it,
  `ReadError::Py` every other exception. Here 2,000 nested arrays decode and 12,000
  raise. The recorder stores a chain of one-element lists at least 50 deep as
  `{"nested_lists": depth}`, as the codec, `copy` and the loader of the case files
  recurse. Case "text: 2000 nested arrays", "text: 12000 nested arrays".
- **`logging_track_config` is a plan.** `track_config_plan` returns the actions in
  their order and `apply_track_config` runs them on a `LoguruControl`; the case records
  the calls of stand-ins for loguru and the standard logging.
- **A regex of a user is checked before it runs.** Patterns of the ported subset run on
  the `regex` crate after `pyre::translate`; a pattern nested deeper than the `regex`
  crate takes is refused with the typed error (test
  `deep_regex_is_refused_without_overflow`, on a thread with 2 MiB of stack).

## pandas (`eos-pandas`)

The containers of pandas 3.1.1 (numpy 2.4.6, no bottleneck, numexpr or pyarrow) as the
reference uses them: `Series`, `DataFrame` and `Index` of float64, int64, bool, object,
str and datetime64 (as int64 counts with a unit, no zone), with the operations of group
(a) of the inventory below. Every result is compared bit for bit with its dtype, index
class, labels, index name, `freq`, series name and the type of a scalar (Python `float`
or `np.float64`): 61 golden cases in `parity/golden/pandas/` (targets `pandas_series`
47, `pandas_frame` 8, `pandas_groupby` 6 in `parity/targets/pandas*.py`, the plain forms
of pandas objects in `parity/pandascodec.py`). They record **3704 calls**, 139 of them
exceptions. **3700 are compared**: the replay skips the 4 `concat` calls of
`DatetimeIndex` that differ, after asserting that the port refuses them
(`Error::NotPorted`, see "Not ported"). No case uses a tolerance. The rules fixed after
the two reviews were each changed back and their case failed, as did eight rules of
the crate and three of `np::partition` and `np::add_reduceat` broken on purpose before.
That is no proof for the other rules: in the second review three changes of the crate
passed every case (now caught by a case each), so a rule without such a check may
still lack a case that fails without it.

**Owned values, no copy-on-write.** pandas 3 is copy-on-write: `s2 = s[mask]` or
`s.to_numpy()` may share memory with `s`, a write to one never shows in the other, and
`to_numpy()` without a dtype returns a read-only view, except of a `str` Series, whose
values become a new, writable object array. Every function of the port takes
its inputs by reference and returns new owned values, so a caller that changes a result
changes nothing else, as in pandas. The read-only flag of `to_numpy` is a property of
the Python array only: the port returns a `Vec`. pandas makes it read-only where it
makes no copy (no dtype, or float64 with `dtype=float`) and writable after a
conversion (int64 or bool to float; object and `str` to float, each value cast as
`astype(float)` casts it, Python's `float()` with `None` and a missing `str` as NaN;
`str` to object, which the port does not convert); the test marks the result as pandas
does (`series_to_numpy`, "float64 as float", "object True, '1.5', 2, None, NaN as
float"). Nothing in the port mutates in place (`inplace=True` is not ported).

**Never a panic.** The crate denies indexing, slicing, integer arithmetic that can
overflow, integer division, `unwrap`, `expect`, `panic` and lossy casts
(`src/lib.rs`); every such place uses a checked form, and a local `allow` says why it
cannot fail. Where pandas or numpy raise, the port returns that exception:
`Series.take` past the end `IndexError("indices are out-of-bounds")`, `Index.take`,
`index[i]` and `Column::take` past the end numpy's `index 3 is out of bounds for axis 0
with size 3`, `index[mask]` of another length pandas' `Boolean index has wrong length: 1
instead of 3` for a `RangeIndex` and labels of `str`, datetime64 or timedelta64 (pandas
checks extension arrays), numpy's text for other labels, `RangeIndex(0, 2, 0)`
`ValueError("Step must not be zero")`, `np.quantile` of no values `IndexError("index -1
is out of bounds for axis 0 with size 0")` (cases `series_take`, `index_take`,
`index_getitem`, `index_range`, `numpy_quantile`). `diff` and `shift` by `-2**63` or
`2**63 - 1` give NaN everywhere (`series_diff`, `series_shift`). A `RangeIndex` that
pandas computes with a stop or step past int64 (the union of `RangeIndex(-2**63,
-2**63 + 1)` and `RangeIndex(1, 2)`) is `Error::NotPorted` (unit test `a_union_of_ranges_past_int64_is_not_ported`). Crate-internal helpers
whose positions come from the same column (`take_in_range`) leave out a position past
the end; `Column::is_na` and `label_eq` of such a position are `false`.

### Reductions (`nanops`)

- **NaN is filled before numpy reduces** (`_get_values`): `sum` and `mean` fill 0,
  `max` `-inf`, `min` `+inf`, then `np.sum`/`np.max` over all positions
  (`np::sum`, pairwise from 0.0, so the sum of `[-0.0]` is `0.0`). `series_sum`
  (magnitudes `1e16, 1, -1e16`, 300 values where the order shows), `series_max`.
- **A view reduces by another loop**: numpy's `max`/`min` of values that are not next to
  each other in memory (any step but 1, negative steps included, in their order) is its
  strided loop (`np::max_strided`), whose zero of two signs can differ from the vector
  loop: a stride-2 view of `[0, 0, -1, -0, 0, -1, -0, -0, -1]` has max `-0.0`, a copy
  `0.0`. pandas reads the view unless it replaces a NaN, which it does in a copy. The
  step is `Series.stride`, carried by the codec (`"stride"`, 0 for a view of
  `np.broadcast_to`), by `iloc_slice` (the product of the steps) and by
  `DataFrame.column` (the step between two rows of its block, 8 in a transposed frame of
  8 columns). It is also kept where pandas returns a view of unchanged values, measured
  in pandas 3.1.1 on views of step 2: `dropna` and `fillna` without a missing value,
  `where` and `clip` that change nothing, `astype` to the same dtype, `take` and `iloc`
  of every position in order (not counted from the end), `reindex` to equal labels,
  `sort_index` and `sort_values` already in order, `shift(0)`, `drop_duplicates`
  without duplicates, a mask true everywhere, `ffill`, `bfill` and `interpolate` of
  int64 and bool, and `loc` of a repeated label on a monotonic increasing index (a
  slice). Each of these makes a new array (stride 1) where a value or the order changes;
  `loc` of a list, `astype` to another dtype, and `ffill`, `bfill` and `interpolate` of
  float64 always do. Every other operation of the port gives 1 (measured new arrays in
  pandas: `abs`, `isin`, `to_numeric`, `copy`, `diff`, `shift(1)`); operations the port
  lacks (`rename`, `reset_index`, `loc` slices) are not covered. The project never
  reduces a view with a step (no `copy=False`, `iloc` step or reduced column of a
  transposed frame in `src/`). `series_max`, `series_min` (views of steps 2, 3, -1,
  -2, with NaN, a broadcast value), `series_iloc`, `frame_column`, and the calls "a view
  of step 2, ..." of `series_dropna`, `series_astype`, `series_take`, `series_iloc`,
  `series_reindex`, `series_fillna`, `series_ffill`, `series_bfill`, `series_clip`,
  `series_shift`, `series_sort_index`, `series_sort_values`, `series_drop_duplicates`,
  `series_filter`, `series_interpolate`, `series_loc`.
- **Result types**: float64 `sum`, `mean`, `median`, `std`, `var`, `min`, `max` are
  `np.float64`; `count` `np.int64`; `nunique` a Python int; `all`/`any` `np.bool_`
  (object and `str`: missing values filled with `True` for `all`, `False` for `any` with
  `skipna`, then Python's truth of each value, `None` false and NaN true without it;
  `series_all`, `series_any` "object '', 'a' and None", "str None, skipna=False");
  int64 `sum`/`min`/`max` `np.int64`; bool `sum` `np.int64`, `min`/`max` `np.bool_`.
  No values at all: `mean`, `max`, `min`, `var`, `std` give the **Python** float NaN;
  `sum` gives `np.float64(0.0)` (`np.int64(0)` for int64); `min_count` not met gives
  `np.float64(nan)` for float64 and the Python float NaN for int64
  (`_maybe_null_out`). `series_sum`, `series_mean`, `series_var`, `series_std`.
- **mean of int64** converts in chunks of 8192 (`np::sum_converted`), then divides.
  `series_mean` ("int64 of 9000, magnitudes 1e16, -1e16, 1": `1/9000`; one pairwise sum
  of all values gives 0).
- **var**: `avg = sum / count`, the pairwise sum of `(avg - x) ** 2` as `x * x` with 0
  at the missing places, over `count - ddof`; NaN if `count <= ddof`. `series_var`,
  `series_std`.
- **median and quantile partition like numpy** (`np::partition`, introselect with the
  kth numpy passes: `[m-1, m, -1]` for an even median, `np.unique([0, -1, prev, next])`
  for a quantile, deduplicated before `-1` becomes `n - 1`). Which zero of two signs is
  the result follows the swaps: `[-0.0, 0.0, -0.0, -0.0, -1.0, -1.0]` has the quantile
  `-0.0` at 0.5 where a sort gives `0.0`. `series_quantile` ("zeros of both signs
  reversed"), `series_median`.
- **quantile** `linear`: virtual index `(n - 1) * q`, both neighbours the last value from
  `n - 1` on, `_lerp` as `a + d * t`, `b - d * (1 - t)` from `t >= 0.5`; int64
  neighbours subtract in int64. `ValueError("percentiles should all be in the interval
  [0, 1]")`. `series_quantile`.

### Selection, alignment, missing values

- **loc**: a missing label raises `KeyError` with `str` of the key (`5`, `'z'`), a list
  with some missing `KeyError("'[5] not in index'")`, with none
  `KeyError("\"None of [Index([5, 6], dtype='int64')] are in the [index]\"")` (the repr
  of the message, as `str(KeyError)` shows). "None of" counts every miss, a repeated one
  too (`[7, 7]` shows `Index([7, 7], ...)`), and the Index carries the name of the index
  (`name='idx'`); "not in index" lists each missing label once. Where the index repeats
  labels, `_reindex_non_unique` builds an object array: the "None of" Index has
  `dtype='object'`, `dtype='str'` for strings. A repeated label gives a Series.
  `series_loc` ("list of a missing label twice, named index", "none of the labels, the
  index repeats").
- **iloc**: `IndexError("single positional indexer is out-of-bounds")`, for a list
  `"positional indexers are out-of-bounds"`; a slice of a `RangeIndex` is the slice of
  Python's `range` (`range(5)[4:2]` is `RangeIndex(4, 2)`). `series_iloc`.
- **RangeIndex survives**: a take with one label `v` is `RangeIndex(v, v + step, step)`,
  labels of one step a `RangeIndex`, none `RangeIndex(0, 0)`; `reindex` of a
  `RangeIndex` to int labels is a `RangeIndex` where they are a range
  (`_wrap_reindex_result`). `series_iloc`, `series_reindex` ("bool with a missing
  label", "RangeIndex to a range").
- **reindex**: missing labels fill NaN, int64 becomes float64, bool and str become
  object or keep NaN; labels from a list take the index name; a repeated label raises
  `ValueError("cannot reindex on an axis with duplicate labels")`; `ffill`/`bfill` need a
  monotonic index (`ValueError("index must be monotonic increasing or decreasing")`) and
  over a **decreasing** index follow its order (`bfill` takes the next smaller label).
  Between numbers and strings a fill method raises the `TypeError` of the comparison
  pandas makes: where index and labels increase, of the label with the index
  (`'>' not supported between instances of 'str' and 'int'` for `bfill`, `'<'` for
  `ffill`), else of the index with the label (`'<' ... 'int' and 'str'`). A str Series
  whose take fills raises `TypeError("Invalid value '0' for dtype 'str'. Value should be a
  string or missing value, got 'int' instead.")` for a fill that is not a string or
  missing (`np.int64` is `'int64'`), also when every label is found but the order
  changes. `series_reindex` ("bfill of an unsorted index", "... labels to str labels
  ...", "str with the fill ...").
- **Arithmetic** between Series aligns on `Index.join(how="outer", sort=True)`
  (`setops::join_outer`); comparisons need equal labels. Both sides take the joined
  index as it is (`_reindex_indexer`; `reindex` would turn int labels on a `RangeIndex`
  into a range). An empty side gives the other, sorted; against a `RangeIndex` its int
  labels first become a `RangeIndex` where they make one (`RangeIndex._join_empty`:
  `[5, 3]` gives `RangeIndex(3, 7, 2)`, `[1, 2, 0]` stays an `Index`). Increasing labels of two `Index` give their merge with the name of the left
  (`_join_monotonic`), a `RangeIndex` with a range their `union` (the name both share),
  else the sorted union with the name of the left. Two `RangeIndex` unite to a
  `RangeIndex` where `RangeIndex._union` finds one (`RangeIndex(0, 1)` and
  `RangeIndex(2, 3)` give `RangeIndex(0, 4, 2)`; steps 2 that interleave give step 1),
  else to an `Index` (`RangeIndex(0, 2)` and `Index([2, 4])` give `Index([0, 1, 2, 4])`).
  `s + s` is one object in the reference: the replay reads the alias. `series_binary`
  ("aligned +, ...").
- **to_numeric(errors="coerce")** is `Series::to_numeric`. Numbers stay; times give
  their int64 counts. Object and `str` values go through `maybe_convert_numeric`: a
  string is read as `floatify` reads it (ASCII white space at both ends,
  `[+-]digits[.digits][e[+-]digits]`, the correctly rounded value, equal to Python's
  `float` on 20000 random strings; `inf`/`infinity` of any case and sign only as the
  whole text, so `" -inf "` is NaN while `" 1 "` is 1; `1_0`, `0x10`, other scripts'
  digits and other white space are NaN). The dtype: float64 if a value is missing, a
  float, not a number, or an int string past `[-2**63, 2**64)`, or if one past
  `2**63 - 1` meets a negative one; int64 if an int is seen (a bool counts as 1); bool
  if only bools; int64 for no values. `"-0"` is int64 0 alone and float64 `-0.0` among
  floats. A uint64 result stays `Error::NotPorted`: an int string past `2**63 - 1`
  without a negative or missing value, `'9223372036854775808'` alone already, gives
  uint64 in pandas, and the port has no uint64 column (unit test
  `to_numeric_of_a_uint64_result_is_not_ported`). EOS reaches it only with such a raw
  value in supplied weather or measurement data (`pvforecastakkudoktorlocal.py:717,763`,
  `pvakkuadapt.py:357-361`, `core/dataabc.py:1420`, `optimization/forecast.py:38`);
  no normal measurement is that large. `series_to_numeric`. Of
  the project's calls, `DataFrame.apply(pd.to_numeric)` (`prediction/pvakkuadapt.py`)
  is not ported.
- **Index.union and Index.intersection** are `setops::union(&a, &b, Sort)` and
  `setops::intersection(&a, &b)`: ranges through `RangeIndex._union`/`_intersection`,
  else the labels of `self` and those of `other` it lacks (sorted unless `sort=False`),
  or the labels of `self` that `other` holds; the name both share. Of two ranges the
  union's range path gives what the general path and `RangeIndex._shallow_copy` give on
  every recorded pair. Labels that repeat, different dtypes and `DatetimeIndex` that
  differ are `Error::NotPorted`. `index_union` (sort `None`, `False`, `True`),
  `index_intersection` (both orders).
- **where/clip** (`Block.where`): a condition that is all true returns a copy with the
  dtype; otherwise int64 holds a whole float in `[-2**63, 2**63)` and becomes float64 for
  NaN, infinity or a fraction, bool becomes object. An array or Series other keeps int64
  if every value casts to int64 and back unchanged (`np_can_hold_element`; `-2**63`
  does, `2**63` and NaN do not; a shorter Series aligns to NaN). A whole scalar float
  from `2**63` on is `Error::NotPorted`: pandas fails inside (`AssertionError` for
  `2**63`, `ValueError("Invalid integer data type 'O'.")` for `1e300`), a unit test. `clip` swaps scalar bounds with Python `min`/`max`, a NaN bound is
  none, and both bounds compare with the original values. `series_where`, `series_clip`.
- **interpolate** `linear` over positions, `time` over the int64 counts of a
  `DatetimeIndex` (`np::interp_array`); leading NaN stay. The values present are put in
  the order `np.argsort` (quicksort) gives their x values (`npsort::argsort_i64`), so of
  equal times among them `np.interp` takes the one numpy puts last: `[1, 2, NaN]` at
  `[t, t, t + 1h]` gives `[1, 2, 2]`. `series_interpolate` ("equal times, NaN after",
  "300 values on 12 times, unsorted, 3 in 10 NaN", ...).
- **astype**: `IntCastingNaNError("Cannot convert non-finite values (NA or inf) to
  integer. Replace or remove ...")` with its full text. A `str` or object Series is
  converted value by value, in order, as numpy casts its object array: Python's
  `float()` and `int()` of a string (`eos_pvlib::pystr`: Unicode digits and white space,
  underscores between digits, `inf`/`nan` for `float()`, at most 4300 digits for
  `int()`, the message with `repr`; `int()` ends the text at the first character from
  U+007F that is no digit and no space and reads it up to a NUL, so the limit of digits
  comes before the NUL: "object string 4301 zeros, NUL, n tilde to int"), `int()` of a number truncated and refused outside
  int64 (`OverflowError("Python int too large to convert to C long")`), of NaN and
  infinity and `None` with Python's errors, `bool()` by truth (`""`, zeros and `None`
  false, NaN true). A missing value of a `str` Series is NaN there: `int()` refuses it,
  `bool()` makes it true. To `str`, numbers, bools and objects are written with
  `str()` (floats as `repr`), `None` and NaN stay missing. `series_astype` ("object
  strings Python's float reads", "str ['1', None] to int", "object [inf] to int",
  "float64 to str", ...).
- **object missing values** (`None` and NaN are two values for the hash tables):
  `duplicated`, `drop_duplicates`, `nunique(dropna=False)` and `Index.duplicated` tell
  them apart. `ffill` starts from the first value and `bfill` from the last even if it
  is missing (`pad_inplace`), so object `[None, NaN]` gives `[None, None]` and
  `[NaN, NaN]`. `shift` fills object with `None`, the others with NaN, and promotes
  int64 to float64 and bool to object also without values. `series_duplicated`,
  `index_duplicated`, `series_nunique`, `series_ffill`, `series_bfill`, `series_shift`
  ("object ...", "empty int64, periods=1").
- **isin**: a bool counts as 0 or 1 against numbers (`1` is in `[True]`, `True` in
  `[1]`). `series_isin` ("ints and True", "bools and 1").
- **to_dict** keys are Python scalars (`Index.__iter__`), a repeated label keeps its first
  place and its last value; each NaN label is a float object of its own, a key of its
  own. `series_to_dict` ("NaN labels").
- **abs of bool** is the identity. `series_abs`.

### DataFrame, concat, groupby, rolling

- **Row reductions** (`axis=1`) follow the **blocks** of the frame (`DataFrame._reduce`
  of pandas 3.1.1). One block: `nanops` along the block's axis 0, except `sum` and
  `mean` of fewer than 6 rows, which reduce `df.T` (the block's array as a transposed
  view) along axis 1. Several blocks (`_reduce_axis1`): each block reduced on its own
  (`nansum`; `np.fmax.reduce`/`np.fmin.reduce`, with `skipna=False` `np.maximum`/
  `np.minimum`), the results combined block after block, then `min_count` and the mean
  count over all blocks. `nanops` fills NaN in a copy in **C order** when the array holds
  one (`_get_values`), so one NaN anywhere changes the order of the additions. numpy
  adds in the order of the memory (`np::reduce_axis`). The row `[1e16, 1, -1e16, 1, 1, 1,
  1, 1]` sums to 4.0 as one row of a dict frame (pairwise over the transposed row) and to
  5.0 as a concat of eight Series (block after block). `frame_reduce` (the frames of
  `_layout_frames`, one set of values built every way below).
- **Row mean of int64 and bool columns.** Several blocks: each converted to float64 with
  its layout (`astype`), then reduced like float64 blocks (`_reduce_axis1`). One int64
  block: `nanmean`, `values.sum(axis, dtype=float64)`, which converts each value as it
  adds, in the order of the block's own memory (a zero stride included), so the port
  reduces the block converted to float64 with its own strides like a float64 block:
  `[10**16, 1, -10**16]` gives `0.0`, `[2**53, -2**53]` `0.0`. One bool block: the
  int64 sum over the number of columns. No rows: an empty float64 Series. No magnitude
  limit remains. `frame_reduce` ("one int block, rows [1e16, 1, -1e16], 3 rows", "one
  int column broadcast to nine columns", "one Fortran block of 20 large int columns",
  "no rows, an int column", ...).
- **Blocks of a frame.** The plain form records them (`mgr_locs` and strides, see
  `parity/pandascodec.py`) and `decode` rebuilds them with
  `pd.api.internals.create_dataframe_from_blocks` and checks that pandas kept them
  (`parity/test_pandascodec.py`); the replay passes them to `DataFrame::from_blocks`. A
  frame built in the port has the blocks pandas gives the same construction:
  `DataFrame::new` is `pd.DataFrame(dict)`, `from_records` and a list of dicts (one
  block in C order per numpy dtype in the order the dtypes first appear, a block per
  `str` column; `_form_blocks`); `concat_axis1` gives a block per Series (`concat` does
  not consolidate). Assigning a column adds a block of its own, and selecting columns of
  one block (`frame[[...]]`) gives a view with a step (`[-14, 1]` for two of seven
  columns reversed) or a copy; these come in through `from_blocks`. `isna`/`notna` keep
  the blocks, each a new array in the order of its memory.
- **Index.equals** (`Index::equals`, a `Scalar`): `array_equivalent` without
  `dtype_equal` compares a float64 Index with a numeric one (int64, float64, bool, a
  RangeIndex, datetimes) of the same nonzero length by numpy's `==` and returns
  `np.bool_` (`Scalar::NpBool`); the same object, other lengths, no labels, any other
  dtype on the left and an object or `str` Index give a Python bool. Two numeric
  dtypes compare as numpy does: as float64 if either is (`2**53 + 1` equals `2.0**53`,
  `True` equals `1.0`), else as int64. `index_equals` ("floats with NaN and zeros,
  reversed", "ints past 2**53 and floats", "floats and bools"); unit test
  `equals_of_the_same_object_is_a_python_bool`.
- **Series.sort_values**: an order of every position returns the Series as it is, the
  same index object (`Index::is_`, which `concat` reads) and a `RangeIndex` with its
  own stop; another order takes `index[indexer]`, a new index without `freq`
  (`Series.take` and `Index.take` keep or infer it). `series_sort_values` ("ties in
  order on RangeIndex(1, 6, 3)", "reversed on an hourly DatetimeIndex"), unit test
  `sort_values_in_order_keeps_the_index_itself`.
- **sort_values** by one label (`DataFrame::sort_values`, `pvakkuadaptquality.py:101`):
  `nargsort` of the column, or of the index if the label is its name and no column, as
  `Series.sort_values` sorts (numpy's quicksort leaves equal distances in its own
  order, missing values last). An order of every row in its order returns the frame as
  it is, blocks and strides included (`is_range_indexer`). Otherwise each block takes
  the rows (`take_nd`): a block in Fortran order stays in Fortran order, every other
  one (C order, a step, a zero stride) becomes C order. `KeyError` of a missing label,
  `ValueError` of a label that occurs twice or is both a column and the index name.
  Several labels (`lexsort_indexer`), `na_position`, `key` and `ignore_index` are not
  ported. `frame_sort_values` ("300 comparisons by distance", "transposed, 6 rows, by
  'c4' descending", "every second row of a transposed frame, descending", "a row
  broadcast to 2 rows, by 'c4'").
- **concat(axis=1)** (`_get_combined_index` of the distinct indexes,
  `setops::combined_index`): `_get_distinct_objs` keeps one index per `Index._id`,
  which an Index shares with its views. `Index` holds that `_id`: a clone keeps it (a
  Series and its `copy()`, whose index is a view), every new Index gets another
  (`Index::is_`); equality ignores it. So the same Series twice, or a Series and its
  copy, of repeated labels join inner without the reindex error. `concat` ("repeated
  labels, the same Series twice", "repeated labels, a Series and its copy"). `join="inner"` intersects in order:
  `RangeIndex._intersection` solves the steps (`RangeIndex(0, 10, 2)` and
  `RangeIndex(0, 12, 3)` give `RangeIndex(0, 10, 6)`, two descending ranges a descending
  one), others keep the labels of the first that the others hold. `join="outer"`:
  indexes all of the class `Index` are kept if equal, else the labels of the first and
  then the new ones in order, named only if all share the name; with a `RangeIndex` or
  `DatetimeIndex` among them they are united in order with `sort=False` (a `RangeIndex`
  only where `self` increases and holds the other, else the labels in order). A Series
  whose labels repeat raises `ValueError("cannot reindex on an axis with duplicate
  labels")` unless its index equals the combined one: an inner concat of two equal
  indexes `[1, 1]` raises, of one index object twice does not. Equal `DatetimeIndex`
  keep their `freq`. An unnamed Series is named by the count of the unnamed ones before
  it (`["x", 0]`, dtype object), all unnamed give a `RangeIndex`. `concat` ("one named",
  "unsorted int labels", "overlapping RangeIndex, ...", "both descending, inner",
  "equal labels named and not, outer", "repeated labels, ...", "equal hourly
  DatetimeIndex keep the freq").
- **freq of a DatetimeIndex**: a slice multiplies it by the step (`"h"` by 2 is `"2h"`,
  by -1 `"-1h"`), `take` keeps it for none or one position and multiplies it where the
  positions step evenly (`maybe_indices_to_slice`), a mask (also `dropna`) keeps it only
  where the labels kept are one run. `series_iloc`, `series_take`, `series_filter`,
  `series_dropna` ("hourly ...", "15min DatetimeIndex at ...").
- **groupby sum and mean of sorted keys without NaN are `np.add.reduceat`** (pandas 3.1.1
  `_reduceat_aggregate`): the first value of a group plus the pairwise sum of the others
  (`np::add_reduceat`), so `[-0.0, -0.0]` sums to `-0.0`. Unsorted keys or a NaN value
  take the Cython kernels: Kahan sums in the order of the values, `group_sum` resets the
  compensation when it is not finite, `group_mean` when it is NaN. Keys are sorted, NaN
  keys dropped; `size()` keeps the name of the Series, the `size()` of a frame
  (`groupby::size_frame`, also by a column label) is unnamed. `groupby_aggregate` ("zeros of
  both signs", "rough float64 by hour", "named keys, size"), `groupby_transform`.
- **Groupers** (`groupby::Grouper`): a column label (`Grouper::Column`) raises
  `ValueError("'x' is both an index level and a column label, which is ambiguous.")`
  if it is also the index name, groups by the index if it is only the index name, else
  by that column, `KeyError` if neither. The keys of `level=0` and of an Index
  (`Grouper::Index`) keep the dtype of the index (an object Index of strings stays
  object); those of an array or a Series are inferred (`Index._with_infer`: object
  strings give `str`). An aggregation of a frame by a column label leaves that column
  out in pandas and is not ported (`aggregate_frame` refuses `Grouper::Column`;
  `size_frame` and `named_aggregate` take it). `groupby_frame` ("a label that is a
  column and the index name, size", "an object index of strings, by level 0, size", "by
  an object Index of strings, size", "by an object Series of strings, size").
- **Missing columns of named aggregations** (`groupby::named_aggregate`): the
  `KeyError("Label(s) [...] do not exist")` lists the missing labels as `Index(list)`
  infers them (strings with `None` or NaN give `str`, the missing value shown as `nan`;
  ints with `None` give float64), once each, numbers first in order, then strings in
  order, then missing values in their order (`safe_sort`). `None` and a NaN column of
  one function raise `InvalidIndexError("Reindexing only valid with uniquely valued
  Index objects")` before that (`normalize_keyword_aggregation` looks the pairs up in a
  MultiIndex, which holds both as NaN). `groupby_named` ("missing labels [...]").
- **rolling quantile** keeps the window in a skip list (inserted after equal values,
  removed as the first equal one) and interpolates `vlow + (vhigh - vlow) * frac`. **`q =
  0` and `q = 1` are `roll_min` and `roll_max`**, a monotonic deque in which the last of
  equal values wins; infinities are NaN for the kernels (`_prep_values`); an empty Series
  returns before `q` is checked. `rolling_quantile` ("ties and zeros of both signs",
  "infinities").

### Refusals that need dates

These stay refused in `eos-pandas` and go to the package that joins it with
`eos-pandas-time` (zones, `Timestamp`, `Timedelta`, offsets). The EOS call sites are
the ones the second review found (paths under `src/akkudoktoreos`, `prediction/` left
out):

- **`DatetimeIndex` set operations and alignment** (`setops::union`,
  `setops::intersection`, `setops::combined_index` for `concat(axis=1)` and the join of
  two Series): unions at `priceabc.py:234` (an irregular price grid with 15-minute
  slots), `pvforecastakkudoktorlocal.py:787` (hourly snow and forecast ticks, also with
  repeated raw times) and `:1498`; intersections at `elecpriceresidualloadcore.py:385`
  and the inner concat at `:559`; the division by calibrated baselines at
  `pvakkuadapt.py:785-792,808-820` (the Series join at `:820`). `Index.difference` at
  `pvforecastakkudoktorlocal.py:1500` and `Index.sort_values` of a `DatetimeIndex` at
  `priceabc.py:216`, `pvforecastakkudoktorlocal.py:1484,1498,1500` are not ported.
- **Date reductions**: the row `max` of datetime columns (`DataFrame::reduce_rows`) at
  `pvakkuadapt.py:580-582,593-595,813-815` (the last with `skipna=False`); `diff` of a
  datetime Series to `Timedelta` (`Series::diff`) at `priceabc.py:58,226`,
  `elecpriceenergycharts.py:124`, `feedintariffenergycharts.py:84`; `max` of a UTC
  Series (`nanops`) at `pvakkuadapttrend.py:110-112`.
- **Date scalars** (`Index::label`, `Series::iloc`, `Series::to_dict` of `datetime64`
  labels or values give `Timestamp`s): `core/dataabc.py:1359,1392`,
  `core/pydantic.py:1098,1242`, `priceabc.py:232,253-254`,
  `elecpriceenergycharts.py:121`, `feedintariffenergycharts.py:81`,
  `elecpriceresidualloadcore.py:570`, `pvakkuadapttrend.py:64,89`,
  `pvforecastakkudoktorlocal.py:1346,1487-1489`; the dict of a price Series keyed by
  times at `elecpriceresidualloadengine.py:176`.
- **Date comparisons** with a `Timestamp` cutoff (the comparisons of the port are of
  numbers): `pvakkuadaptmodel.py:56-62,186-190,244-249`, `pvakkuadaptresponse.py:66-67`,
  `pvakkuadapttrend.py:48-53,241`.
- **Grouping, reindexing and resampling by dates and zones**: int32 hours and local
  dates at `elecpricerevision.py:89-102,125`, `elecpriceresidualloadcore.py:843-844,
  920-929`; zoned grouping at `elecpricetibber.py:330`, `pvakkuadaptmodel.py:71-97`,
  `pvakkuadaptresponse.py:91-97`, `pvforecastakkudoktorlocal.py:1454,1615`; `resample`
  at `core/dataabc.py:1436,1442,1449-1450,1469`, `elecpriceresidualload.py:165`,
  `pvforecastakkudoktorlocal.py:1377,1395`; `searchsorted` of times at
  `core/dataabc.py:1377`, `elecpriceresidualloadcore.py:583`,
  `pvforecastakkudoktorlocal.py:1891,1892,1949`.

### Not ported

- The refusals that need dates: see the heading above.
- **concat of DatetimeIndex that differ**: their union sorts and keeps or infers the
  `freq`, which needs the offsets of part 2 (`NotPorted`; the replay skips those calls by
  that condition).
- Group (b) dates and group (c) input and output (part 2): `DatetimeIndex` with a zone,
  `Timestamp`/`Timedelta` scalars and their arithmetic, `date_range`, `to_datetime`,
  `resample`, `tz_convert`/`tz_localize`, `floor`/`ceil`/`round`, `freq` inference,
  `read_*`/`to_*`. The `Index` holds `datetime64` as counts with a unit and a `freq`
  name, so a zone can be added as a field of the dtype.
- Paths of the ported operations: joins and unions of labels that repeat
  (`_join_non_unique`, `union_with_duplicates`), alignment of indexes of different
  dtypes, a bool Series indexer with other labels, the `KeyError` repr of labels other
  than ints and strings, row reductions of a frame without columns, `sum`, `max` and `min` along rows
  of int64 or bool columns,
  a `RangeIndex` past int64, a uint64 result of `to_numeric`, `where` of int64 with a
  whole float from `2**63` on, `int32` keys (`DatetimeIndex.hour`; the port has no
  int32). Not ported at all: interpolation methods other than `linear` and `time`,
  `rolling` other than a fixed window and `quantile`, `groupby` with `as_index=False` or
  several keys for an aggregation, `DataFrame.apply`, and the frame operations of
  finding 11 below.

The dtypes of the ported Series operations, measured by calling each on three values of
each dtype, one of them missing (`/var/tmp/eos-pandas/fix/matrix/matrix.rs`): "yes" is
ported, "raises" the exception pandas raises, "—" `Error::NotPorted`. The rows of
`sort_values`, `astype`, `all, any` and `to_numpy(float)` are the ones of the second
fix round, taken from their golden cases: equal values, the `str` and object
conversions and the object and `str` reductions are ported since.

| Series operation | float64 | int64 | bool | object | str | datetime64 |
|---|---|---|---|---|---|---|
| sum, mean | yes | yes | yes | — | — | — |
| median, quantile | yes | yes | — | — | — | — |
| var, std | yes | yes | yes | — | — | — |
| min, max | yes | yes | yes | — | — | — |
| all, any | yes | yes | yes | yes | yes | — |
| count, nunique | yes | yes | yes | yes | yes | yes |
| abs | yes | yes | yes | — | — | — |
| clip | yes | yes | — | — | — | — |
| diff | yes | yes | — | — | — | — |
| shift | yes | yes | yes | yes | yes | yes |
| fillna(0.0) | yes | yes | yes | yes | yes | — |
| ffill, bfill, dropna, isna | yes | yes | yes | yes | yes | yes |
| interpolate linear | yes | yes | yes | raises | raises | — |
| where (scalar other) | yes | yes | yes | yes | yes | — |
| astype(float) | yes | yes | yes | yes | yes | — |
| astype(int), astype(bool) | yes | yes | yes | yes | yes | — |
| astype(str) | yes | yes | yes | yes | yes | — |
| astype(object) | yes | yes | yes | yes | yes | yes |
| isin, duplicated, drop_duplicates | yes | yes | yes | yes | yes | yes |
| sort_values | yes | yes | yes | yes | yes | yes |
| to_numpy(float) | yes | yes | yes | yes | yes | — |
| to_dict | yes | yes | yes | yes | yes | yes |
| to_numeric | yes | yes | yes | yes | yes | yes |
| s + s | yes | yes | yes | — | — | — |
| s < s | yes | yes | yes | — | — | — |
| groupby sum, mean | yes | yes | — | — | — | — |
| groupby max, min | yes | yes | yes | — | — | — |
| groupby count, size | yes | yes | yes | yes | yes | yes |
| transform("mean") | yes | yes | — | — | — | — |
| rolling(2).quantile | yes | yes | — | — | — | — |

Of the operations of the review's finding 11, `pd.to_numeric(errors="coerce")` of a
Series and `Index.union`/`Index.intersection` are ported. Not ported: `DataFrame.loc`/
`iloc` with row indexers, assignment and `DataFrame.where`; `concat` along rows and of
DataFrames; frame arithmetic (`mul(axis=0)`), `combine_first`, frame `reindex`, fills
and `drop`; frame constructors from records or scalars, `pop`, `insert`, `astype` of a
frame; `sort_values` by several columns, `drop_duplicates(subset=...)`, column reductions,
transpose, `to_numpy` of a frame and iteration; `Series.between`, `map`,
`value_counts`, `unique`, `tail`, `rename`, flex comparisons (`ge`, `le`, `eq`);
`Index.difference`, `searchsorted`; `set_axis`.

### Inventory

What `src/akkudoktoreos` uses of pandas 3.1.1, outside `server/dash/`: 38 modules import
pandas. Counted with an AST walk over those 38 modules (`/var/tmp/eos-pandas/fix/inv/inv2.py`):

- **pandas calls**: calls `x.name(...)` whose receiver the walk resolves to a pandas
  object: the result of a `pd.*` constructor or function, a name or `self.` attribute
  assigned one or annotated `pd.Series`, `pd.DataFrame`, `pd.Index` or
  `pd.DatetimeIndex`, a call of a function of the module whose return annotation names
  one, `.index`, `.columns`, `.loc[...]`, `.iloc[...]`, `.dt` and `[...]` of a pandas
  object, its methods and arithmetic with it. A receiver it cannot resolve is not
  counted; a name the module reuses for a list or dict can be (`append` 7 of 122).
  Rows marked "read" were counted line by line. For `pd.X` the count is the direct
  calls `pd.X(...)`.
- **All**: the name on any receiver, numpy, `datetime`, `pendulum`, lists and dicts
  included, an upper bound; for `pd.X` every reference, annotations included.

So `pd.Series(...)` is called 59 times and referenced 161 times, `pd.DataFrame(...)` 47
and 157, `pd.Index(...)` 5 and 14; `pd.concat` 19 times, 13 along columns and 6 along
rows. Arguments are those the call sites pass (keyword counts in brackets).

The environment: pandas 3.1.1, numpy 2.4.6, **no bottleneck, no numexpr, no pyarrow**
(`pandas.core.nanops._USE_BOTTLENECK` is false), so every reduction runs pandas' own
`nanops` on numpy, and strings infer the dtype `str` =
`StringDtype(storage="python", na_value=nan)` (object array of Python `str` underneath).

The data the reference feeds pandas: nearly always `float64` Series and DataFrames on a
`DatetimeIndex` in UTC (`tz="UTC"`, `datetime64[ns, UTC]` or `[us, UTC]`), with NaN for
missing values; `bool` masks from comparisons; `int64` from `groupby(...).size()`,
`cumcount`, `count`; `object` from records with `None` (`core/dataabc.py`) and `str`
columns from JSON (`day`, `bucket` labels, `members`).

#### (a) Containers and numeric operations

| Name | pandas calls | All | Dtypes | Arguments used | One place |
|---|---|---|---|---|---|
| `pd.Series(...)` | 59 | 161 references | float64, object (`[None]`), bool, int64 | `index=`, `dtype=float`/`np.float64`, `name=`, `data=` (list, ndarray, dict) | `core/dataabc.py:1367` |
| `pd.DataFrame(...)` | 47 | 157 references | float64 columns, mixed | `index=`, `columns=`, dict of Series/arrays | `core/dataabc.py:1605` |
| `pd.DataFrame.from_dict` | 1 | 1 | mixed | `orient="index"` | `core/pydantic.py:1200` |
| `pd.Index(...)` | 5 | 14 references | object/str, int64 |  | `core/pydantic.py:1270` |
| `.index` | 201 | 237 |  |  | `adapter/homeassistant.py:652` |
| `.columns` | 16 | 20 |  |  | `core/dataabc.py:1640` |
| `.name` | 2 | 6 |  |  | `prediction/elecpriceresidualloadengine.py:227` |
| `.dtype`, `.dtypes` | 1, 1 | 3, 7 |  |  | `core/dataabc.py:1585`, `core/pydantic.py:1399` |
| `.shape`, `.size`, `.empty`, `len()` | 1, 1, 35 | 17, 1, 44 |  |  | `adapter/homeassistant.py:655` |
| `.values` | 2 | 33 | float64 |  | `core/dataabc.py:412` |
| `.to_numpy()` | 63 | 104 | float64, bool, object | `dtype=float` (23) | `core/dataabc.py:1580` |
| `.tolist()`, `.to_list()` | 1, 0 | 42, 4 | float64 |  | `core/dataabc.py:2062` |
| `.loc[...]` (get and set) | 53 | 79 | label, slice, bool mask, `(rows, column)` |  | `adapter/homeassistant.py:653` |
| `.iloc[...]` | 7 | 14 | position, slice `[-n:]` |  | `core/dataabc.py:1378` |
| `[...]` with a bool Series / column list | many | | bool | | `optimization/forecast.py:39` |
| `.copy()` | 35 | 52 |  |  | `core/dataabc.py:2893` |
| `pd.concat` | 19 | 19 references | float64 | `axis=1` (13), `join="inner"` (1); rows (6) | `core/dataabc.py:1385` |
| `.reindex` | 29 | 44 | float64, bool, int64 (`fill_value=0`) | labels; `fill_value=0` (1), `method="bfill"` (1) | `prediction/elecpriceresidualload.py:234` |
| `.combine_first` | 2 | 2 | float64 DataFrame/Series |  | `prediction/elecpriceresidualloaddata.py:195` |
| arithmetic `+ - * /`, comparisons between Series/DataFrames | many | | float64, bool | alignment of differently indexed operands | `prediction/pvakkuadapt.py:758` |
| `.mul` | 1 | 1 | float64 DataFrame by Series | `axis=0` | `prediction/pvakkuadapt.py:1279` |
| `.between` | 0 | 2 | float64 | `inclusive="left"` (1) | `prediction/pvakkuadaptresponse.py:71` |
| `.abs()` | 2 | 12 | float64 |  | `prediction/pvakkuadaptresponse.py:357` |
| `pd.isna`, `pd.notna`, `pd.NA`, `pd.NaT` | 9, 11, 0, 0 | 9, 11, 3, 4 references | scalars, object arrays |  | `core/dataabc.py:1589` |
| `.isna()`, `.notna()`, `.isnull()` | 1, 8, 1 | 3, 16, 1 | float64, DataFrame | then `.all(axis=1)`, `.any()` | `prediction/elecpriceresidualloadcore.py:462` |
| `.fillna` | 15 | 31 | float64, bool (`fillna(False)`) | a number; `inplace=True` (3) | `prediction/pvforecastakkudoktorlocal.py:729` |
| `.ffill()`, `.bfill()` | 8, 6 | 8, 6 | float64 |  | `core/dataabc.py:1464` |
| `.dropna` | 14 | 18 | float64, DataFrame | `how="all"` (2) | `prediction/elecpriceresidualloadcore.py:328` |
| `.interpolate` | 5 | 5 | float64 on a DatetimeIndex | `method="time"` (5) | `core/dataabc.py:1462` |
| `.sum` | 27 | 60 | float64, bool | `axis=1` (20), `min_count=n` (~20), `axis=0` | `prediction/pvakkuadapt.py:592` |
| `.mean` | 19 | 38 | float64 | `axis=1` (3), `skipna=True` (2) | `prediction/elecpriceresidualloadcore.py:784` |
| `.median` | 0 | 4 | float64 (seconds) |  | `prediction/priceabc.py:62` |
| `.quantile` | 3 | 8 | float64 | `0.9`, `0.75`, a constant | `prediction/pvakkuadaptresponse.py:76` |
| `.std` | 1 | 3 | float64 | `ddof=1` (1) | `prediction/pvakkuadaptresponse.py:365` |
| `.var` | 0 | 2 |  | (both `np.var`) |  |
| `.min`, `.max` | 12, 32 | 15, 41 | float64, DatetimeIndex | `axis=1` (3), `skipna=False` (1) | `prediction/pvakkuadapt.py:815` (`prediction/priceabc.py:65-86` is numpy) |
| `.all()`, `.any()` | 3, 6 | 31, 17 | bool | `axis=1` (10) | `prediction/elecpriceresidualloadengine.py:384` |
| `.nunique` | 1 | 4 | str/object (`day`), DatetimeIndex |  | `prediction/pvakkuadaptquality.py:108` |
| `.count()`, `.size()` | 1, 1 | 2, 1 | float64 groups |  | `prediction/elecpriceresidualloadcore.py:921` |
| `.clip` | 27 | 63 | float64 | `lower=` (28), `upper=` (15), both positional (6), `min=`/`max=` (1), `upper=None` | `prediction/pvakkuadaptmodel.py:165` (`prediction/priceabc.py:65-86` is numpy) |
| `.where` | 11 | 22 | float64 with bool Series/DataFrame cond | `other=` number or Series | `prediction/pvakkuadapt.py:758` |
| `.diff` | 5 | 10 | float64, DatetimeIndex series | `periods=step` | `prediction/elecpricerevision.py:107` |
| `.shift` | 2 | 2 | float64 | `-step`, `LEVEL_LAG_H` | `prediction/elecpriceresidualloadcore.py:323` |
| `.astype` | 7 | 14 | float64 from bool/object; int64 | `float`, `int`, mapping | `prediction/elecpriceresidualloaddata.py:89` |
| `pd.to_numeric` | 5 | 6 references | object -> float64 | `errors="coerce"` (5) | `core/dataabc.py:1420` |
| `.sort_index()` | 17 | 18 | float64 Series and DataFrames |  | `optimization/forecast.py:38` |
| `.sort_values` | 5 | 5 | DatetimeIndex, DataFrame by column | `"distance"` | `prediction/pvakkuadaptquality.py:101` |
| `.duplicated` | 5 | 5 | DatetimeIndex, column Index | `keep="last"` (3) | `optimization/forecast.py:39` |
| `.drop_duplicates` | 4 | 4 | DatetimeIndex; DataFrame on columns | `["target", "bucket"]` | `prediction/priceabc.py:57` |
| `.unique()` | 2 | 3 | Timedelta series, DatetimeIndex (`prediction/pvakkuadaptmodel.py:142`) |  | `prediction/priceabc.py:226` |
| `.value_counts()` | 0 | 2 | float64 seconds |  | `prediction/elecpriceenergycharts.py:125` |
| `.isin` | 4 | 5 | DatetimeIndex, str/date |  | `prediction/pvakkuadaptmodel.py:97` |
| `.groupby` | 18 | 19 | float64 by a column (str/date), `level=0`, an array of hours/dates | `.mean()`, `.sum()`, `.size()`, `.count()`, `.cumcount()`, `.agg(name=(col, "sum"/"size"))`, `.transform("mean")`, iteration | `prediction/elecpricetibber.py:330` |
| `.agg` | 4 | 4 | float64 | named aggregations; `["mean", "count"]` on resample | `prediction/pvakkuadaptmodel.py:73` |
| `.transform` | 1 | 1 | float64 groups | `"mean"` | `prediction/elecpricerevision.py:125` |
| `.rolling` | 1 | 1 | float64 hourly | `(window, min_periods=n).quantile(q)` | `prediction/elecpriceresidualloadcore.py:322` |
| `.tail` | 3 | 6 | float64 | `n` | `prediction/priceabc.py:59` |
| `.rename` | 5 | 5 | Series name, `columns={...}` |  | `prediction/elecpriceresidualloadcore.py:559` |
| `.insert` | 2 | 2 | DataFrame column (both calls) |  | `optimization/solution.py:360` |
| `.items()`, `.iterrows()`, `.itertuples()` | 8, 3, 1 | 61, 3, 1 |  |  | `prediction/pvakkuadaptquality.py:44` |
| `.equals` | 6 | 6 | DatetimeIndex |  | `prediction/elecpricerevision.py:79` |
| `.union`, `.intersection`, `.difference` | 3, 1, 1 | 3, 3, 1 | DatetimeIndex |  | `prediction/elecpriceresidualloadcore.py:385` |
| `.searchsorted` | 5 | 6 | DatetimeIndex | `side="left"` (3), no `side` (2); no pandas call passes `"right"` (`optimization/forecast.py:47` is `np.searchsorted`) | `core/dataabc.py:1377` |
| `.to_dict()` | 5 | 9 | float64 Series; DataFrame | `orient="index"` (1), `"list"` (2) | `prediction/pvakkuadaptresponse.py:385` |
| `.to_series()`, `.to_frame()` | 4, 0 | 4, 0 | DatetimeIndex |  | `prediction/priceabc.py:58` |
| `.map`, `.apply` | 0, 1 | 3, 2 |  |  | `prediction/elecpricerevision.py:121` |
| `.ge`, `.le`, `.eq` (read) | 3, 1, 2 | 3, 1, 2 | float64 | a number | `prediction/pvakkuadapttrend.py:96` |
| `.T` | 1 | 7 | float64 DataFrame (`np.stack`, `.dot` and the other `.T` are numpy) | | `prediction/pvakkuadapt.py:789` |
| `.set_axis` (read) | 5 | 5 | float64 DataFrame/Series of pvlib onto the weather index | an index | `prediction/pvakkuadapt.py:404` |
| `DataFrame.pop` (read) | 2 | 11 | a column (the others are `dict.pop`) | `"ts"`, `"time"` | `prediction/elecpriceresidualloaddata.py:84` |
| `.has_duplicates`, `.is_unique` (read) | 5, 1 | 5, 1 | DatetimeIndex | | `prediction/pvakkuadaptmodel.py:54` |
| `groupby(...).max()` | 1 | 1 | bool DataFrame | `level=0` | `prediction/pvakkuadaptresponse.py:91` |
| `~` | 5 | 12 | bool Series; `~index.duplicated(...)` is numpy's invert of an ndarray | | `optimization/forecast.py:39` |

#### (b) Dates (part 2)

| Name | Count | Arguments used | One place |
|---|---|---|---|
| `pd.Timestamp(...)` | 114 (+9 `Timestamp.now`) | `tz="UTC"` (15), `unit="ms"` (12), `unit="s"` (2), `tz=` zone | `core/dataabc.py:1377` |
| `pd.Timedelta(...)` | 61 | `minutes=`, `hours=`, `days=`, `seconds=` | `prediction/elecpriceenergycharts.py:147` |
| `pd.DateOffset(...)` | 11 | `days=` | `prediction/elecpriceenergycharts.py:146` |
| `pd.DatetimeIndex(...)` | 74 | `tz="UTC"` (3), `name="time"` (2) | `core/dataabc.py:1369` |
| `pd.to_datetime` | 31 | `utc=True` (26), `format="mixed"` (12), `unit="ms"`, `unit="s"` | `core/dataabc.py:597` |
| `pd.date_range` | 11 | `start`, `end`, `periods`, `freq="1h"`/`"15min"`/`"{n}s"`, `inclusive="left"` (6), `tz=` | `optimization/solution.py:313` |
| `.tz_convert` | 53 | a zone name | `core/pydantic.py:1281` |
| `.tz_localize` | 5 | `None`, a zone | `core/pydantic.py:1279` |
| `.floor`, `.ceil`, `.normalize`, `.round` | 11, 19, 24, few | `"{n}min"`, `"1h"` | `prediction/pvakkuadaptmodel.py:52` |
| `.resample(...)` | 8 | `"{n}min"`, `"1h"`, `"1s"`; `origin="epoch"`, a Timestamp, `"start_day"`; then `.first()`, `.mean()`, `.ffill()`, `.agg(["mean", "count"])` | `core/dataabc.py:1436` |
| `.truncate` | 2 | `before=`, `after=` | `core/dataabc.py:1475` |
| `.dt.*`, `.hour`, `.minute`, `.day`, `.date`, `.weekday`, `.month`, `.year` | 12, 21, 13, 23, ~100, 2, 3, 2 | | `prediction/elecpricerevision.py:93` |
| `.total_seconds()` | 59 | on `Timedelta`, `TimedeltaIndex`, `.dt` | `prediction/priceabc.py:58` |
| `.as_unit`, `.unit` | 1, 3 | `"ns"` | `optimization/forecast.py:40` |
| `.to_pydatetime`, `.timestamp`, `.isoformat`, `.strftime` | 15, ~20, ~20, 5 | | `prediction/elecpriceresidualload.py:242` |
| `is_datetime64_any_dtype` | 1 | | `core/pydantic.py` |
| `.asi8` | 1 | of `to_datetime(index, utc=True).as_unit("ns")` | `optimization/forecast.py:40` |
| `.day_of_year`, `.day_of_week` (pandas) | 1, 3 | of a zoned DatetimeIndex, then `.to_numpy()` | `prediction/elecpriceresidualloadcore.py:304` |
| `.tz` (pandas) | 7 | of a DatetimeIndex, `.dt.tz` | `prediction/pvakkuadaptquality.py:36` |
| `.to_pytimedelta` | 1 | of a `Timedelta` | `prediction/priceabc.py:254` |

#### (c) Input and output (part 2)

| Name | Count | Arguments used | One place |
|---|---|---|---|
| `.to_dict` | 9 | `orient="index"`, `"list"` | `core/pydantic.py:1284` |
| `pd.DataFrame.from_dict` | 1 | `orient="index"` | `core/pydantic.py:1200` |
| `pd.read_csv` | 1 | `index_col=0` | `prediction/elecpriceresidualloaddata.py:164` |
| `.to_json`, `read_json` | 0 | | |
| `.to_csv` | 1 | `compression={"method": "gzip", "mtime": 0}` | `prediction/elecpriceresidualloaddata.py:171` |

## The home appliances (`eos-appliance`)

Port of `devices/appliancemasks.py`, `devices/appliancehistory.py` and
`devices/appliancescheduling.py` (all three in full) on top of `eos-time`, `eos-timewindow`
and `eos-numeric`. The golden cases are recorded by the targets `appliance_masks`,
`appliance_history` and `appliance_scheduling` (`parity/golden/appliance/`); the cases
with dates run with the zone data and the frozen clocks of the `datetimeutil` target. The
replays decode the whole context of a call (the local zone, the process zone `tz`, the
clock, its start and the files) and refuse a `step` or a key they do not know
(`tests/dates/mod.rs`, the same file in `eos-objective`); the cases "naive, process zone
..." of `us`, `order_masks_edges` and `valid_samples` run with a process zone that is not
UTC.

### appliancemasks

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `_us(moment)`: `round(moment.timestamp() * SECOND)` | `us`, an `Int` (`pynum`, a Python int of any size) | The product is a float, rounded half to even. The moments of date-times fit 64 bits; the run, the steps and the sums of the stretches are ints of any size (a step of 2**64, a run of 2**70 µs). A naive date-time is read in the local zone of the process (`tz` of the context): naive 2024-01-01 00:00 is 1704063600000000 in Europe/Berlin, 1704085200000000 in America/New_York and 1704027600000000 in Australia/Lord_Howe. | `appliance/masks/us`, "naive, process zone ..." |
| `round(run_seconds * SECOND)`, `to_duration(f"{run_seconds} seconds")`, `math.ceil(run_seconds / 60)` in this order | `OrderMasks::new` | NaN raises `ValueError`, an infinity `OverflowError` (`round`), before `to_duration`. `to_duration` reads the float's `repr` with its regex when pendulum's parser fails, and the regex has no sign and no exponent: `-90.0` is 90 seconds, `1e-07` and `3.5e-07` are 7 seconds and `1e+30` is 30 seconds. `0.0`, `0.1` and `59.9999999` are pendulum's parse of a time of day today: an `Interval` from the midnight of the clock's date (59.999999 s, truncated to microseconds). `8.64e13` overflows `timedelta` ("Python int too large to convert to C int"). The fields keep what each expression gives, the run and the samples as ints of any size. | `appliance/masks/order_masks_fields`; `appliance/masks/order_masks_edges` "constructor, ..." |
| `self._days`, keyed by the moment of a midnight | a `BTreeMap` kept across calls (`&mut self`) | A day computed for a date-time of one zone is used for any later date-time whose day begins at the same moment: Africa/Lagos and Europe/Berlin share the midnight of 2024-03-31, but not 06:00, so the order of the calls changes the masks. | `order_masks_edges` "a day of Lagos kept for Berlin", "a day of Berlin kept for Lagos" |
| `days[bisect.bisect_right(midnights, moment) - 1]` | `partition_point`, and index -1 is the last day | In America/Santiago 2024-09-08 begins at 01:00; a start at 00:30 (moved to 01:30) lies after its midnight. The raw pendulum value 00:30 with fold 1 (not normalized) lies before it, so a positive step reads index -1 too: with an opening of 2024-09-07 22:00 for 2 h the first stretch has mask 0 (the first day gives 1). | `order_masks_edges` "a start before its midnight", "stretches from 00:30 fold 1 in Santiago, ..." |
| `(threshold - origin) // step` | floor division of `Int` | A step of 0 raises `ZeroDivisionError("integer division or modulo by zero")` only at a threshold: without windows and with one day there is none. A negative step of `of_samples` runs `range(0, count * step, step)` with `count` values; `points[first:last]` with `first` -1 slices from the last point. | `order_masks_edges` "of_samples, step ...", "stretches, step ...", "stretches without thresholds, step 0" |
| `_stretches` with `count <= 0` | index 0 is always a stretch | `of_run` of a run of 0 seconds has `samples` 0 and still one mask. | `order_masks_edges` "run of 0.0 s", "stretches, ..., count 0" |
| `start + self.duration` (`_whole`) | `plus_duration` of pendulum's classes, `add_td` of a `datetime.datetime` | pendulum adds a `Duration` with `add(**duration._signature)`, and the `Duration` of `to_duration("{x} seconds")` has the signature `seconds=x`: the addition is absolute, a run of 90000 s over the fall DST change of Berlin lasts 25 hours. The `Interval` of a parsed time of day lasts less than a day. So an absolute addition of `total_seconds()` instead is equivalent here (a deliberate change that no case can find). | `order_masks_edges` "stdlib whole without windows", `order_masks` "... 90000.0 s" |
| `day.subtract(days=offset)`, `day.add(days=1)` of a `datetime.datetime` | `AttributeError` | `_openings` raises it for the first window ('subtract'), the loop of `_stretches` for the next day ('add'); without windows only the second. `_whole` of a stdlib value without windows works. | `order_masks_edges` "stdlib ...", `appliance/masks/openings` "stdlib" |
| `anchor.day_of_week != window.day_of_week` | `DayOfWeek::Int` against pendulum's weekday | A weekday name is validated to its number by the window's model; a `DayOfWeek::Str` (not validated) never matches. | `order_masks_edges` "a weekday name, validated to its number" |
| `sorted(i for i in intervals if ...)` (`_allows`) | `sort_unstable` of the pairs | Pairs of ints: equal pairs are the same, so stability does not matter. An opening of zero length is never covered unless the run is 0. | `appliance/masks/allows` |
| `1 << cycle`, masks of any size | `Mask` (`pynum`, a bit set of 64-bit words) | 64 cycles give the mask 18446744073709551615, 70 cycles masks beyond 64 bits. Where the port keeps a list for each cycle, the list `CYCLE_BOUND` (2**29) raises the typed `MemoryError` of the port (see "Limits" below). | `appliance/masks/order_masks_edges` "70 cycles", "70 cycles, one window for all"; `appliance/scheduling/appliance_times_wide` "64 cycles", ... |
| `_allows(intervals, start, run, ...)`: `start + run` and the ends of the intervals | ints of any size | `allows([(0, 1)], 2**127 - 1, 1, False)` is `False`; a sum beyond 128 bits is no wrap and no panic. | `appliance/masks/allows` "start 2**127 - 1, merge False", "run 2**64, ...", "merged beyond 64 bits, ..." |
| the fields of a date-time, date or window that reach a public function | `check_moment`, `check_day`, `check_span` | A month 13 or a day 0 that the public fields of `eos-time` can hold is a `NotImplementedError` before anything else, as in `eos-timewindow` (unit test `fields_no_python_value_has_are_refused` in both test files). The fields of `OrderMasks` are private: its getters give the values the constructor computed. | — |

### appliancehistory

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `num_orders <= MAX_EXACT_CYCLES and 1 << num_orders <= MAX_ORDER_SETS` | `exact_rule_applies(&Int)` | Ints of any size (2**64, -(2**64)). Short-circuit: a negative count reaches the shift and raises `ValueError("negative shift count")`; above 8 there is no shift. | `appliance/history/exact_rule_applies` |
| `[0] * (1 << num_orders)` (`safe_choices`) | `list_of_shift`, then a `Vec` | In the order of CPython 3.13: the shift raises first (`ValueError("negative shift count")`; for 2**63 - 1 orders its int of 307445734561825862 digits of 30 bits, 1229782938247303472 bytes, is a `MemoryError` with empty text), then the list: 63 orders and more `OverflowError("cannot fit 'int' into an index-sized integer")`, 53 to 62 orders (2**56 bytes and more, which no x86-64 machine maps) CPython's `MemoryError` with empty text, 33 to 52 orders (above `MEMORY_BOUND`, 2**35 bytes) the typed `MemoryError` of the port, before any list: whether the reference gets that memory depends on its machine. 32 orders (2**35 bytes exactly) pass the check, which does not mean the memory is there: the list grows by `try_reserve`, and where the machine refuses it (31 and 32 orders under a limit of the address space) the port raises its typed `MemoryError` where Python raises one with empty text (test `memory_limit`). The unit test `choices_above_the_memory_bound_are_refused_before_any_list` states the boundaries 33, 40, 52 and 53 as numbers. | `appliance/history/safe_choices` "53 orders, no memory", "60 orders, no memory", "62 orders, no memory", "1048576 orders, a list beyond Py_ssize_t" (the shift succeeds, the list raises the `OverflowError`), "9223372036854775807 orders, no memory for the shift", "63 orders", "100 orders", "negative orders" |
| `min(unknown, num_orders)`, `[x] * unknown` | the same, `list_of` | A negative number of unknown runs down to -2**63 adds none; below, the count does not fit `Py_ssize_t` and the first pass raises `OverflowError("cannot fit 'int' into an index-sized integer")`, after the list of `[0] * size` (`list_of` checks both ends). More unknown runs than orders count as many as there are orders. | `safe_choices` "... negative count ...", "... more unknown runs than orders", "one order, -2**63 unknown runs", "one order, -2**63 - 1 unknown runs", "one order, -2**200 unknown runs", "53 orders, -2**63 - 1 unknown runs" |
| `_matching`: `(free & -free).bit_length() - 1`, recursion of `place` | `trailing_zeros`; the recursion is bounded by the number of orders (each level marks a new order) | Masks beyond the orders do not lie within any set of orders and drop out. | `safe_choices` "random ...", "three orders, masks beyond the orders" |
| `[*known, possible] if unknown else known` | `unknown != 0` | A negative count is true. Masks beyond 64 bits are `Mask`s. | `appliance/history/touched_orders` "negative unknown", "masks beyond 64 bits", "unknown beyond 64 bits" |
| `OpenOrders.allows`: `choice.bit_count() > self.left` first, then `self.safe[choice]` | `Result<bool, PyError>`; `num_orders` and `left` are `Int`s, `touched` a `Mask` | A choice beyond `safe` raises `IndexError("list index out of range")` only if it is not refused by `left` first. | `appliance/history/open_orders` |
| `max(... if self.allows(c)), default=0` (`most`) | `Int`, 0 | The strict rule gives `min(left, num_orders - touched.bit_count())`, ints of any size (70 orders, -2**63, -2**64, `left` 2**64); the exact rule counts the choices of `safe`, at most 2**8. | `open_orders` "strict, 70 orders", "strict, orders -2**64", "strict, left 2**64", ..., `appliance/history/open_orders_of_history` |
| `run_ends(reports: Mapping[float, float], ...)` | the items of the dict, in its order | Keys equal by `==` are one key, as the dict holds them (the first key, the last value): 0.0 and -0.0. `min(later)` and `max(...)` keep the first of equal values (`py::min`, `py::max`), and with a NaN duration `max(NaN, stop)` is NaN, `min(NaN, following)` is NaN, which is not `< inf` and is not recorded. A NaN start is a `NotImplementedError`: each NaN is a key of its own and `sorted` places NaNs by its comparisons (`reports={nan: 1.0}`, `finished=[2.0]`, duration 1 gives `{}` in Python). No request reaches it: `request/devices.py:800-834` takes only finite positive starts no later than the observation and builds the keys from date-times; the narrowing is for direct callers of `run_ends` (unit test `a_nan_start_is_not_ported`). | `appliance/history/run_ends` |
| `count = math.nan if isinstance(value, bool) else float(value)`, `except (TypeError, ValueError)` | `CountValue` by the Python type | `float(str)` is Python's (spaces, underscores, "nan", "inf", exponents); an int beyond the floats raises the `OverflowError` of `float(int)`, which the `except` does not catch. `int(count) == count` is a test for no fraction; the comparison with `num_cycles` (an `Int`, 2**70 too) is exact. | `appliance/history/count_of_day` |

### Checked by deliberate changes (eos-appliance, masks and history)

Each change below was made alone and found by a case; after it the file was restored. In
`appliancemasks`: `<` for the cover of one opening, `>=` for a gap of merged openings, the
order of the openings, no kept days, no thresholds one run earlier, no index after a
threshold, a stretch run of one second in `of_past`, merged shared windows, no whole-run
mask, `<` for the last midnight, `<=` and `<` at the samples of `of_samples` (case
"two starts, a window opens at the end of the first run"), the rounding of `samples`,
halves rounded away from zero, one day fewer back, the weekday, the month and the date of
a window. In `appliancehistory`: `<` against `MAX_ORDER_SETS`, no superset minimum, masks
that only touch the orders, a negative number of unknown runs as none, `>=` against
`left`, a default of -1, a finish at its report, the first report of equal keys, `>` for
a stop reported before the start, the default end of a group without a following run,
the argument order of `max` and `min` with NaN, the overlap with the last run of a group
only, unsorted starts, the latest instead of the first finish, bools as counts, `> 0` for
a count, the reason of a count above the cycles, Rust's float parser, a float comparison
with the cycles, and `>` for 63 orders.

Two changes that were called equivalent are not, and now fail a case: `days[0]` for the
index -1 of `_stretches` (a positive step from the raw pendulum value 00:30 with fold 1
in America/Santiago, before the normalized midnight of its day, reads index -1:
`order_masks_edges` "stretches from 00:30 fold 1 in Santiago, ..."), and dropping
`min(unknown, num_orders)` (`safe_choices` "two orders, unknown beyond 64 bits"; in
Python the list `[x] * unknown` of such a count raises).

Equivalent for every input (no case can find them), checked again against naive and
aware, standard-library and pendulum values: `points[0]` for the index -1 of
`of_samples` in the lookup `points[first]` alone (the points are microseconds of `us`,
so the zone and the class are gone; point 0 is the first start, which every sample
before it touches). The slice `points[-1:last]` must keep -1: from the last point it
holds that point alone, from point 0 all of them (`order_masks_edges` "of_samples, step
-15 from before midnight, three hourly cycles": {0, 1, 4, 7}, and 4 is lost); the absolute addition in
`_whole` for pendulum's classes (see the table; the review compared 5008 durations across
the spring change of Berlin in Python, `absolute.py`, and a naive pendulum value has no
zone to change; a `datetime.datetime` keeps its wall-clock `add_td`); the highest
instead of the lowest free order in `_matching` (a maximum matching has one size); and a
float comparison with the cycles added to the exact one where the conversion of the
cycles succeeds (no float lies between an int and its nearest float); cycles beyond the
floats raise in the conversion, where Python converts nothing (`count_of_day` "cycles
beyond the floats": `(1, None)` for 2**1100 cycles).

### appliancescheduling

The settings model `HomeApplianceCommonSettings` belongs to `eos-devsettings`, which is not
ported yet. The scheduling reads it through the trait `ApplianceSettings`, which that
model will implement. Each method returns the attribute of the validated model:

| Trait method | Attribute of `HomeApplianceCommonSettings` | What to know |
|---|---|---|
| `device_id() -> &str` | `device_id` | |
| `schedule_mode() -> ScheduleMode` | `schedule_mode` (`ConsumerScheduleMode`) | `Once`, `Daily` |
| `earliest_start_datetime() -> Option<&DateTime>` | `earliest_start_datetime` | As validated: `to_datetime` moves an aware value to the local zone. A naive string or pendulum value is read as local wall time, a naive `datetime.datetime` as UTC: with the local zone Europe/Berlin, naive 2024-01-01 00:00 becomes 00:00+01:00 from a string or pendulum, 01:00+01:00 from the standard library (the review's `more.py`). |
| `deadline_datetime() -> Option<&DateTime>` | `deadline_datetime` | As validated, see above. |
| `deadline_policy() -> DeadlinePolicy` | `deadline_policy` (`ConsumerDeadlinePolicy`) | `BestEffort`, `Strict` |
| `effective_num_cycles() -> Result<Int, eos_timewindow::Error>` | the computed field `effective_num_cycles` | `cycle_time_windows.num_cycles()` when the cycle windows are set, else `num_cycles`, an int of any size (the field has only `ge=1`; a window value is the identifier of a cycle, not a count: the windows of the one value 1e20 give 1 cycle, in Python and in the port). The validation accepts an infinite window value; the field raises for it later, `OverflowError("cannot convert float infinity to integer")`, on the validated settings as on the built ones (the recorder compares the exception). |
| `min_cycle_gap_h() -> Int` | `min_cycle_gap_h` | An int of any size (`ge=0`, no upper bound). |
| `time_windows() -> Option<&[TimeWindow]>` | `time_windows.windows`, `None` for `time_windows` `None` | An empty sequence is not `None`: shared windows that allow no run. |
| `cycle_time_windows() -> Option<&[ValueTimeWindow]>` | `cycle_time_windows.windows`, `None` for `None` | The reference reads `windows if sequence else []`: an empty sequence is the same as `None`. |
| `load_profile_power_w() -> Option<&[f64]>` | `load_profile_power_w` | The reference takes `[float(v) for v in ...]`. |
| `load_profile_interval_seconds() -> Option<Int>` | `load_profile_interval_seconds` | An int of any size (`gt=0`, no upper bound); the scheduling takes `float()` of it (`OverflowError` beyond the floats). |
| `duration_h() -> Option<i64>` | `duration_h` | The validation bounds it to 1 ... 24 h (`gt=0`, `le=24`); an `i64` holds every value, and `duration_h * 3600` is computed in `i128`. |
| `consumption_wh() -> Option<Int>` | `consumption_wh` | An int of any size (`gt=0`, no upper bound): 2**63 Wh and 10**400 Wh are planned, the second raises the `OverflowError` of the true division ("integer division result too large for a float"). |

No function of the module waits for `eos-devsettings`: all of them take the settings
through the trait. What waits is the model itself (its validators, its defaults and the
attributes the scheduling does not read). The replay implements the trait with a struct of
the descriptor's values (`tests/golden_scheduling.rs`); the recorder builds the model with
`model_construct` from the same values and refuses a descriptor whose validated model
differs. One descriptor that validation refuses is marked `unvalidated`: a flat load
without a duration. A computed field that raises (`effective_num_cycles` of an infinite
cycle value, which validation accepts) must raise the same exception on the validated and
on the built settings. The logging of the reference is not ported;
the argument of a message that can raise is still evaluated (the run end of the
BEST_EFFORT warning).

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `resample_power_to_slot_energy` | the same, `Vec<f64>` | `int(np.ceil(total / slot - 1e-9))` slots and `int(seg_start // slot)` as Python ints of any size (`Int::ceil_f64`, `Int::trunc_f64`), `seg_start // slot` as Python's float floor division, `out[j] +=` with numpy's index compared before any narrowing (a negative index counts from the end, one beyond raises `IndexError("index j is out of bounds for axis 0 with size n")`). `np.zeros` of the slot count raises numpy's errors: 2**63 slots and more "Maximum allowed dimension exceeded", 2**60 slots and more the size times the item size, from 2**56 bytes (2**53 slots), which no machine maps, numpy's `MemoryError("Unable to allocate 64.0 PiB for an array with shape (9007199254740992,) and data type float64")` (`size_to_string` of `eos-numeric`), and an infinite total `OverflowError("cannot convert float infinity to integer")`; between `MEMORY_BOUND` and 2**56 bytes the typed refusal of the port (see "Limits"). The three `ValueError`s come in the order of the reference. | `appliance/scheduling/resample_power_to_slot_energy` "an interval of 1e20 s", "2**63 slots", "2**62 slots", "2**53 slots of 15 minutes", "2**59 slots of 15 minutes", "an infinite total", ...; `appliance_times_wide` "profile interval 2**76 s" |
| `consumption_wh / duration_h`, `duration_h * 3600` | `Int::true_div`, `i128` | The true division of two ints is correctly rounded (not the division of two floats), with Python's `OverflowError` beyond the floats: the quotient is taken as ints with the sticky bit of the remainder, for a divisor of -2**63 too (`2**1024 / -2**63` is `-2**961`, unit test `division_by_minus_two_to_the_63_divides_the_ints`). | `appliance/scheduling/appliance_times` "washer ..."; `appliance_times_wide` "consumption 2**63 Wh", "consumption 10**400 Wh", "consumption 9223372036854777601 Wh over 3 h" (1/3 above a midpoint: 3.0744573456182595e18 W) |
| `settings.load_profile_interval_seconds or self.slot_seconds` | `Some(s) if s != 0` | 0 counts as unset. | — (validation refuses 0) |
| `ApplianceTimes(...)` | `ApplianceTimes::new`, the settings borrowed | `ValueError`s for a slot that is not finite and positive and for more completed than configured cycles, in this order, then the profile, then `np.zeros(total_slots)` ("negative dimensions are not allowed"). | `appliance_times` "slot of 0 h", "slot of NaN h", "too many completed cycles", "no flat duration", "negative slots", "infinite cycle value" |
| `to_duration(f"{seconds} seconds")` | `to_duration` of the float's `repr` | The regex rules of the masks (no sign, no exponent) apply. The immediate start of slot 0 calls `to_duration(duration_seconds)` of the float, which is seconds. | `appliance_times`, `household` |
| `slot0.timezone` | `AttributeError` for a `datetime.datetime`, `ValueError("The slot origin must have a timezone.")` without a zone | `in_timezone` of a `datetime.datetime` raises `AttributeError` too. | `appliance_times` "naive slot origin", "stdlib slot origin" |
| `start.replace(hour=12, ...)`, `noon.subtract(days=offset)` (`_windows_allow_run`) | `p_replace`, `shift` | A `datetime.datetime` has `replace` but no `subtract`: the `AttributeError` comes with the first window, not without windows. The intervals are sorted as pairs of floats (they are finite). | `appliance/scheduling/windows_allow_run` |
| `self.pinned_load[slot] += ...` | numpy's index | An observation before slot 0 gives a negative slot, which counts from the end of the array. | `appliance_times` "... observation before slot 0" |
| `max(started.add(seconds=d), now)` | `now` only if it is later (`py_cmp`) | The first of equal values. | `appliance_times` "... started this slot" |
| `{start.timestamp(): start for start in ...}` (`open_orders`) | a `Vec` of items found by `==` | One entry per time stamp, the last start in the place of the first. | `household` "dishwasher, the same start reported twice ..." |
| `reported_ends: dict[float, float]` | the items of the dict (`Vec<(f64, f64)>`) | The caller builds them as the dict holds them; `get` is found by `==`. | `household` "dishwasher, one run, its end reported ..." |
| `math.ceil(exact - 1e-9)`, `math.floor(exact + 1e-9)` (`_slot_offset`, deadline, pinned end) | `Int::ceil_f64`, `Int::floor_f64` | Ints of any size, carried through the comparisons that follow (see the table of operations below). | `appliance_times` "earliest ...", "best effort, missed"; `appliance_times_wide` "horizon end -2**63, ..." |
| `1 << cycle`, `sum(1 << r.cycle for r in option)` | `Mask` | Masks of any size, as in the masks; a cycle of -1 raises `ValueError("negative shift count")` at its shift. The bits are added, not joined: twice cycle 63 carries to bit 64. | `appliance_times_wide` "64 cycles", "65 cycles", "200 cycles"; `appliance/scheduling/choose_orders` "strict, cycle -1", "exact, cycle -1", "strict, cycle 63 twice, bit 64 touched" |
| `dict` by date or cycle, `setdefault` | `Vec`s in the order of the first insertion | `sorted(by_date.items())` sorts by date (the keys are unique, so the lists are never compared); `sorted(cycle_slots.items())` by cycle. | `household`, `household_sweep` |
| `sorted(runs, key=_start_order)`, `itertools.combinations`, `min(options, key=...)` | stable `sort_by_key`, `combinations` in the order of itertools, the first of equal keys | The key of `min` is a sorted list of ints, compared as lists. The combinations come one at a time, so the first `IndexError` of `allows` stops them, as in Python (20 of 40 runs would be C(40, 20) lists). | `household` "... strict False", `household_sweep`; `choose_orders` "exact, 20 of 40 runs, one choice" |
| `alternative != ordered` | `ApplianceRun: PartialEq` | Dataclass equality, field by field. | `household` |
| `bisect_left(run.allowed_starts, earliest)` | `partition_point(s < earliest)` | | `household` |
| `run.allowed_starts[0]`, `[-1]` | `first()`, `last()`, `Result<i64>` | The reference never builds a run without starts. A caller of the public `fitting_order`, `choose_orders` or `estimate_daily_load` that passes one gets `IndexError("tuple index out of range")` where Python evaluates the lookup: when the runs are sorted (all keys first, then a stable sort; a single run is sorted too), not for a run the exact rule skips before it is sorted. | `appliance/scheduling/fitting_order` "a run without starts", ...; `choose_orders` "strict, a run without starts", "exact, a run without starts, not allowed"; `estimate_daily_load` "a planned run without starts" |
| `plan_appliance(model, ...)` | takes the `ApplianceTimes` by value; `AppliancePlanInput::model` is it | In Python the caller keeps the same object; after the call it is `planned.model`. `allowed_start_slots` leaves `deadline_relaxed` of the last cycle on it, as in Python. | `household` |
| `estimate[a:b] += values[:c]` | `add_slice` with Python's slices and numpy's broadcasting | Equal lengths add; a source of one value is broadcast; a target of one slot raises `ValueError("non-broadcastable output operand with shape (1,) doesn't match the broadcast shape (s,)")`; other lengths `ValueError("operands could not be broadcast together with shapes (t,) (s,) (t,) ")` (with the trailing space). A slice that ends before its start is empty (`estimate[1:0]`), with equal lengths and with one value. The plans of `plan_appliance` always have equal lengths; a caller that sets `run_slots` or `run_energy_wh` gets the others. | `household` "tail", "whole"; `estimate_daily_load` "one energy value for three slots", "two energy values for three slots", "-1 slots, a reversed slice", "-1 slots, a reversed slice and one value", ... |
| `ApplianceDoesNotFitError` (a `ValueError`) | `Error::DoesNotFit`, class `ApplianceDoesNotFitError` | | `appliance_times` "does not fit, ...", "strict, missed" |

### Operations on values of the settings or of a caller (eos-appliance)

The settings hold ints without an upper bound (`num_cycles` and the cycle window values
`ge=1`/any, `min_cycle_gap_h`, `consumption_wh`, `load_profile_interval_seconds` `ge=0`
or `gt=0`), and a caller of the public functions passes slot numbers, counts and masks.
Each operation on such a value takes the type that Python gives it, not the type of the
usual value: `Int` (`pynum`) for a Python int, `Mask` for an int used as a set of bits,
`f64` for a float. An `i64` or `i128` is used only where every value Python can reach
fits it, as stated; no result is narrowed between an operation and the comparison that
follows it.

| Python | Python type | Rust type |
|---|---|---|
| `settings.effective_num_cycles`, `range(num_cycles)`, `completed_cycles > num_cycles` | int | `Int`, the counters of the loops and `completed_cycles` (constructor and field, `appliance_times_wide` "2**70 cycles, 2**70 completed") included; where a list is kept for each cycle, the typed refusal of `CYCLE_BOUND` (below) |
| `run.cycle`, `cycle_index` (`ApplianceRun`, `allowed_start_slots`, `open_start_slots`) | int | `Int` |
| `1 << cycle`, `mask \|= 1 << cycle`, `sum(1 << r.cycle ...)`, `planned \| ...` | int | `Mask` |
| `min_cycle_gap_h / slot_duration_h`, `math.ceil(...)` (`gap_slots`) | float, then int | `f64` from `Int::to_f64` (`OverflowError` beyond the floats), `Int::ceil_f64` (`OverflowError` for an infinity) |
| `run_slots + math.ceil(gap / slot_h)` (`separation_slots`), `pinned_end_slot + ...` (`next_cycle_earliest_slot`) | int | `Int` (2**63 + 4 slots for a gap of 2**61 h at 15 min) |
| `consumption_wh / duration_h` | float | `Int::true_div` (correctly rounded, `OverflowError` beyond the floats) |
| `duration_h * 3600`, `float(input_interval)` | int, float | `i128` (`duration_h` is an `i64`), `f64`; `load_profile_interval_seconds` by `Int::to_f64` |
| `len(power) * float(input_interval)` (`run_duration_seconds`) | float | `f64` |
| `total_seconds / slot - 1e-9`, `int(np.ceil(...))`, `int(seg // slot)`, `j * slot` (resampling) | float, int | `f64`, `Int`, `f64` of `Int::to_f64` |
| `completed_cycles + int(running) - len(starts)`, `max(0, ...)` (`unknown`) | int | `Int` |
| `num_cycles - len(starts) - unknown` (`left`) | int | `Int` |
| `min(num_cycles, completed_cycles + pinned)` (`completed_cycles_on`) | int | `Int` |
| `math.ceil(exact - 1e-9)`, `math.floor(exact + 1e-9)` (`_slot_offset`, `last_start` of a deadline, `pinned_end_slot`) | int | `Int` |
| `min(horizon_end_slot, total_slots) - run_slots (+ 1)`, `range(first_start, last_start + 1)` | int | `i128` of three `i64`s (exact), then `Int` against `earliest_slot` |
| `slot * slot_seconds` (`slot0.add(seconds=...)`) | float | `f64` of the slot (an `i64` of a range above) |
| `run.allowed_starts[i] + separation`, `previous + separation`, `s >= earliest` (`_fit_in_order`, `_pin_relaxed_runs`) | int | `Int` (a separation of 2**64, an earliest slot of 2**64) |
| `orders.most() - len(chosen)`, `missing += num_cycles - len(later)` | int | `Int` |
| `max(end_slot - start_slot, 0)`, `np.zeros(...)` (estimate) | int | `i128` of two `i64`s, then numpy's errors of `zeros` |
| `(run.allowed_starts[0] if start is None else start) + min_gap_slots`, `start + gap_slots`, `max(earliest, ...)` (estimate) | int | `Int` |
| `min(start + run_slots, end_slot)`, the slice bounds `start - start_slot`, `run_end - start` | int | `i128` of `i64`s (exact) |
| `round(moment.timestamp() * SECOND)`, `round(run_seconds * SECOND)`, `math.ceil(run_seconds / 60)` | int | `Int` |
| `origin + k * step`, `count * step`, `(threshold - origin) // step`, `start + run` (masks) | int | `Int` |
| `1 << num_orders`, `[0] * size`, `min(unknown, num_orders)`, `[x] * unknown` (history) | int | `Int` and `list_of_shift` with CPython's checks; `num_orders` of `safe_choices` is an `i64` (planning calls it only where the exact rule applies, with at most 8 orders) |
| `choice.bit_count() > left`, `min(left, num_orders - touched.bit_count())` | int | `Int`, `Mask` |
| `int(count) == count`, `count > num_cycles` (`count_of_day`) | int, float | exact comparison of the float with the `Int` |
| `value * 100 >= detect_percentage - 1e-9`, `math.isfinite(value)`, `float(value)` (full charge, `eos-objective`) | int, float | `BigInt` samples: exact comparison of the product, `OverflowError` of the conversion before the date |

### Limits (eos-appliance)

- `CYCLE_BOUND` = `MEMORY_BOUND / 64` = 2**29 lists: `open_orders` keeps a list of the
  windows of each cycle, `plan_appliance` a dict entry of start slots, at least 64 bytes
  each in the reference. The port raises its typed `MemoryError` at the list 2**29:
  whether the reference gets the memory depends on its machine. The estimate keeps a list
  only for each day and cycle with a start and counts those lists, not the cycle index:
  2**29 + 1 cycles of which 2**29 are completed keep one list and give `[1000.0]` in
  Python (the review). Unit test `the_estimate_bounds_the_lists_it_keeps` checks this at a
  bound of 4 lists, with 4, 5 and 6 cycles and one due (`[1000.0]` each in Python, as the
  review measured); the real boundary is not run: 2**20 cycles take 3.75 s in a release
  build, so 2**29 would take about 32 minutes. The loops that keep nothing for a cycle
  (`daily_run_has_no_room`, `order_mask`) count with an `Int` and have no bound.
- Below the bounds, the lists that grow with the orders, the cycles or the slots grow by
  `try_reserve`: where the machine refuses the memory the port raises its typed
  `MemoryError` instead of ending the process, where Python raises `MemoryError` with
  empty text (test `memory_limit`: a child process with 64 MiB above its address space,
  `safe_choices` of 31 and 32 orders, `open_orders` and `plan_appliance` of 2**29 - 1,
  2**29 and 2**29 + 1 cycles, each a `MemoryError` in Python under the same room).
  `plan_appliance` counts the cycles of a day where Python compares two sets of all
  cycles: the keys are distinct cycles of `range(num_cycles)`, so the sets are equal
  exactly if every key is expected and the numbers agree. A
  validated configuration has `num_cycles` without an upper bound, so validated settings
  can reach it; it stands for a reference that ends on the memory of its machine
  (`appliance_times_wide` "200 cycles" plans below it). The same holds for an array above
  `MEMORY_BOUND` bytes: a validated `load_profile_interval_seconds` has no upper bound, and
  a profile of more than 2**32 slots and less than 2**53 is the typed `MemoryError` of the
  port, not the `ValueError` class of `eos-numeric`'s refusal (test
  `a_profile_beyond_the_memory_bound_is_a_memory_error`, 2**33 slots stated as a number);
  from 2**53 slots (2**56 bytes, which no machine maps) numpy's own `MemoryError`.
- `pin_run_in_progress` never returns in the reference where a part of a run ends where
  it starts: the loop depends on `segment_start` alone, so the same pass repeats for ever.
  The review's input: 14 slots of 1/7 h (514.2857142857142 s), a run of 2 h and 1000 Wh
  started at the slot origin and observed there, 2024-01-01 00:00 UTC. At
  4628.5714285714275 s, the end of slot 8, `segment_start // slot_seconds` gives 8, so
  the part ends at 4628.5714285714275 s again (`stall.py` of the review was stopped
  after 4 s). The port raises `Kind::DoesNotReturn` at the first such part, the
  convention of `eos-time` for a reference that does not return. No other repetition
  exists: after the first part a segment start that has not reached the segment end is
  the float `k * slot_seconds` of a slot `k` below `total_slots`, which `np.zeros` bounds
  to 2**32, so `k * slot_seconds // slot_seconds` is `k - 1` (the part ends where it
  starts: the error) or `k` (the start grows to the next slot), and the loop ends at the
  horizon or at the segment end (test `pinning_that_never_ends_does_not_return`, no
  recording: Python gives no result). The request layer passes only slots of 900 or
  3600 s (`request/grid.py:104`): their multiples are exact floats, `k` is always `k`,
  and no part ends where it starts. A `slot_seconds` of 0, set on the public field after
  the constructor, raises Python's `ZeroDivisionError("float floor division by zero")`
  (`appliance_times_wide` "pinning with 0 s slots").
- Narrowings that remain, each out of reach of a validated configuration and a request:
  `slot_index` of a slot beyond 64 bits (`NotImplementedError`; no input reaches it: the
  loop runs only where `0 <= first_start <= last_start < total_slots`, an `i64`);
  `to_duration` that returns a string (`NotImplementedError`; no input reaches it: without
  `as_string` it returns a duration or raises); a NaN
  start of `run_ends` (see the history table; direct callers only); the lengths of lists
  in memory as `i64` (no list has 2**63 items); the number of orders of the exact rule as
  `i64` (at most `MAX_EXACT_CYCLES` = 8 there); `left` as an index below the number of
  runs; the first stretch of `of_run` (index 0 is always a stretch); and `np.zeros` of a
  count beyond `i128` (numpy raises the same error from 2**63 on). The typed
  `MemoryError`s above `MEMORY_BOUND` are no narrowing but the memory of the reference's
  machine (see above); `safe_choices` reaches them only from 33 orders, and planning calls
  it with at most `MAX_EXACT_CYCLES` = 8.

### Checked by deliberate changes (eos-appliance, scheduling)

Each change below was made alone and failed a case of `appliance/scheduling`; after it the
file was restored. 80 changes were made, and 77 of them fail a case once these cases were
added: "split shared windows" and "split cycle windows" (merged windows in `order_mask`,
the minute step of `order_masks`), "... exactly two run durations ago" (`>` against the
stale bound), "dryer once, a run since before midnight, no cycle completed" (a ONCE run in
progress counts on the first day), "evening once, no run completed until exactly the
latest end" and "... a second before ..." (`_none_before` and its `>=`), "slots of 1/7 h,
the earliest start on a slot boundary" (the tolerance of `_slot_offset`), "a deadline
exactly at the end of a run from the observation" (`<=` of the immediate start), the step
`["allowed", slot0, 1, ...]` (`earliest_slot <= 0`), "crossed cycles" (the fallback order
of runs that do not fit), "best effort, three cycles" (the previous start of
`_pin_relaxed_runs`), "dishwasher late in the evening, ..." (`_may_run_today` without open
orders and `planned_today`), "robot vacuum, slots of one hour" (the probe of one slot is no
longer than the run), "a heater running, a pump of ten cycles, crossed cycles" (the strict
rule above `MAX_EXACT_CYCLES`, the next earliest slot of the estimate, the sort of the
runs of later days), "a run of 25 hours, slots of 10 min" (`left > 0`) and the estimate
`horizon`. The others failed the cases from before. The review found nine changes that
none of these cases detected; each now fails a case of its own (`appliance_times_review`,
`household_review` and three direct calls):
- `min(slot_seconds, 900)` changed to 600 (the step of the starts of a run of a day or
  more): `appliance_times_review` "a run of 24 h, windows of one minute at 00:10 and
  00:00" (`open_orders` at 00:20 gives the possible masks {0, 2, 3}; the step of 600 s adds
  1).
- The planned orders passed to `_choose_orders` when `skip_planned_days` is false:
  `household_review` "one completed, windows [0, 3) and [4, 6), horizon 3" (the tail
  estimate is [0, 1000, 0, 0]; the planned cycle 0 excludes cycle 1 and gives zeros).
- Sorting the last starts of an option in reverse, as the key of `min`:
  `household_review` "four cycles in windows {2}, {0, 3}, {1, 4}, {6}, gap 3 h" (Python
  chooses the cycles 0 and 3, key [2, 6]; the reverse key chooses 1 and 2).
- The last instead of the `max` of the earliest slots after the planned runs of a day:
  `estimate_daily_load` "a due cycle after a run whose last start is later" (a supplied
  plan with the bounds 3, 8 and 5; Python puts 1000 Wh in slot 8, the last bound in
  slot 5). For the plans of `plan_appliance` the earliest slots only grow along the runs,
  so only a supplied plan shows it.
- `0.0 <` instead of `0.0 <=` in `_within_start_grace`: `appliance_times_review` "naive
  slot origin and planning time" (Python allows the starts [0, 1, 2, 3, 4, 5]; without the
  grace slot 0 goes through `_slot_offset`, which raises "The slot origin must have a
  timezone."). The earlier argument held for aware values only.
- `<=` instead of `<` for the planning after the slot start in `run_end_datetime`:
  `appliance_times_review` "slot origin 00:00 UTC, observation 01:00 Berlin" (the same
  instant: Python returns 03:00 UTC, the change 04:00 in Berlin; the zone of the result
  shows).
- `<=` instead of `<` in the immediate start: `appliance_times_review` "a slot origin of
  the standard library" (Python raises the `AttributeError` of `add`; the change adds 0
  seconds to the pendulum planning time and returns [0]).
- `days_back` without the `+ 1`: `windows_allow_run` "23:00 to 02:00 by its end only,
  00:00 UTC, 1 h, merge False" (a window with an explicit end and duration zero; Python
  allows the run with the opening of the day before).
- Always sorting by the last start instead of the special case of two runs in
  `_fitting_order`: `fitting_order` "an earlier start that cannot be used" (Python gives
  the cycles [1, 0]; by the last start it tries [0, 1] again and gives []).

The second review's fixes were each taken back once, and each change failed its case:
the cycle index as the bound of the estimate (`the_estimate_bounds_the_lists_it_keeps`),
an `i64` of `completed_cycles` (`appliance_times_wide` "2**70 cycles, ..."), the reversed
slice (`estimate_daily_load` "-1 slots, a reversed slice", a panic), the eager
combinations (`choose_orders` "exact, 20 of 40 runs, one choice", the end of the
process), an `or` of the bits (`choose_orders` "strict, cycle 63 twice, bit 64
touched"), negative counts below -2**63 as none (`safe_choices` "one order, -2**63 - 1
unknown runs", unit test `lists_raise_as_cpython_does`), the conversion before the
division by -2**63 and a quotient without the sticky bit (unit test
`division_by_minus_two_to_the_63_divides_the_ints`, `appliance_times_wide` "consumption
9223372036854777601 Wh over 3 h"), NaN for the floor division by 0 s
(`appliance_times_wide` "pinning with 0 s slots"), the typed refusal for 2**53 slots
(`resample_power_to_slot_energy` "2**53 slots of 15 minutes"), and the infallible lists
(`memory_limit`: the children of `safe_choices`, `open_orders` and `plan_appliance` end
with `SIGABRT`).

Equivalent for every input (no case can find them), checked again against naive and
aware origins, standard-library and pendulum values, the zones of the results, windows
with an explicit end and duration zero, and early starts that cannot be used:
- `closing_offset >= 0` for a merged interval. The offsets are `total_seconds()` of
  differences, the same for every class and zone; an interval that closes at the run
  start or before covers nothing of the run and cannot extend the positive coverage, and
  a window that covers the run from a nonpositive offset has already returned.
- The floor branch of `_slot_offset` (`round_up=False`): no call passes it.
- `alternative != ordered`: the fitting is deterministic, so an alternative equal to
  `ordered` fails as `ordered` did.

## eos-pandas-time (pandas date and time scalars and indexes)

`crates/eos-pandas-time` ports the scalar date and time types of pandas 3.1.1 (numpy
2.4.6, CPython 3.13) as EOS uses them: `Timestamp`, `Timedelta`, `NaT`, `to_offset` with
the fixed frequencies (`Tick` classes, `Day`) and `DateOffset(days=…)`, their arithmetic,
comparison and hash, and the operators between them, `NaT` and Python numbers. It sits on `eos-time` for zones (`zoneinfo`, `datetime.timezone`,
pendulum `Timezone`), the CPython `datetime` port and the dateutil parser. The cases are
in `parity/golden/pandastime/` (recorder `parity/targets/pandastime.py`, replay
`tests/golden_pandastime.rs`); the brackets name the case file and the call label.

The pandas sources read were the Cython and C files of the 3.1.1 sdist
(`tslibs/conversion.pyx`, `timestamps.pyx`, `timedeltas.pyx`, `offsets.pyx`,
`parsing.pyx`, `tzconversion.pyx`, `np_datetime.pyx`, `nattype.pyx`, `dtypes.pyx`,
`fields.pyx`, `strptime.pyx`, `src/vendored/numpy/datetime/np_datetime.c` and
`np_datetime_strings.c`, the parts this crate calls). `tslib.pyx` (`array_to_datetime`)
was not read. For the indexes the Python files `core/arrays/datetimelike.py`,
`datetimes.py` and `timedeltas.py` were read in the parts named below; `np_datetime`'s
`add_overflowsafe`/`mul_overflowsafe` and the offsets' `_add_datetime_ndarray` are
compiled, and were probed (their errors and causes are in the cases).

The indexes have their own cases in `parity/golden/pandasindex/` (recorder
`parity/targets/pandasindex.py`, replay `tests/golden_pandasindex.rs`), see "Arrays"
below.

### Cython arithmetic

- `round_nsint64` divides with Cython's `//` and `%`, which floor (`cdivision` is off):
  the half of an odd negative unit rounds down, and a unit of zero raises
  `ZeroDivisionError("integer division or modulo by zero")` [round_nsint64, timestamp_method
  `small -3ns round -3ns`]. No public function of the crate panics; the one helper that
  can (`unit::floor_divmod`, a zero divisor) is private to the crate.
- Untyped variables do Python int arithmetic; where the result goes into an `int64_t`
  the error is `OverflowError("Python int too large to convert to C long")`
  [timestamp `int 1718446830123456789 unit s`]. `<int64_t>` of a float behaves like
  `int()`: infinity gives `OverflowError("cannot convert float infinity to integer")`
  [timestamp `float inf unit s`].
- `np.timedelta64(int, unit)` of a Python int beyond int64 says `int too big to convert`
  [timedelta `kwargs {'days': 1000000000000000}`].
- `Tick.nanos` is a Python product (`_nanos_inc` is a class attribute), so it never
  overflows [to_offset `'4000000000000000000h'`].
- The overflow errors of `npy_datetimestruct_to_datetime` name the file and line of the C
  check that failed (`np_datetime.c:132`, `:476`, `:484`, `:501`, `:511`, ...): the port
  keeps one line per check [timestamp `int 1718446830 unit M`,
  `int 1718446830123456789 unit Y`, `datetime 9 nanosecond`].
- Cython compiles `x not in {"NaT", "raise"}` into `==` comparisons, so a list for
  `ambiguous` gets the `ValueError` of a bad string, not `TypeError: unhashable type`
  [timestamp_method `localize 2024-10-27T02:30:00 Europe/Berlin {'ambiguous': [True]}`].

### Timestamp

- A `datetime.timezone` of a day or more, which Python refuses to make, is the
  `ValueError` of its construction wherever a zone comes in, before anything else: every
  `tz=` (`maybe_get_tz`) and the functions that take a `Zone` (`tz_localize_to_utc`,
  `tz_localize_to_utc_single`, `Timestamp::from_value_and_reso`) [tests
  `zone_limits.rs`]. `DatetimeIndex::new` holds the zone it is given.
- Strings: the ISO parser of `np_datetime_strings.c` first (byte for byte, with its
  unit inference: `.1234567` is ns, `.123` ms) [timestamp `str '2024-06-15T10:20:30.1234567'`],
  digits past nanoseconds are dropped [`str '2024-06-15T10:20:30.123456789123'`], an offset
  gives `datetime.timezone` and `+00:00`/`-00:00`/`Z` give `UTC`
  [`str '2024-06-15T10:20:30-00:00'`], `+24:00` is refused with pandas' own message
  [`str '2024-06-15T10:20:30+24:00'`]. Otherwise `parse_datetime_string`: delimited
  dates (month first, then day first) [`str '15/06/2024'`], `%Y-%m`, `%b %Y`, quarters
  [`str '4Q24'`, `str '2024Q5'`], the "not likely a datetime" check [`str '999'`], then
  dateutil with `datetime(1, 1, 1)` as default, wrapped in `DateParseError` with the
  cause [`str '2023-02-29'`]. dateutil's `tzoffset` stays a dateutil zone
  [`str '2024-06-15T10:20:30+01:60'` gives `tzoffset(None, 7200)`], an unknown zone name
  is refused [`str '2024-06-15 10:20:30 EST'`]. dateutil keeps microseconds; pandas
  rereads the fraction for nanoseconds only where the microseconds are a multiple of 1000
  (`_find_subsecond_reso`) [`str '15 June 2024 10:20:30.123456789'` drops the 789 ns,
  `str '15 June 2024 10:20:30.123000789'` keeps them].
- `_parse_dateabbr_string` checks the length of a quarter string in characters, then
  takes `PyUnicode_AsUTF8AndSize`'s byte length for the rest, so a non-ASCII character
  shifts the checks [`str bytes '202４Q2'`, `str bytes '2021Qé'` give the unknown-format
  error]; `_is_delimiter` uses `strchr`, which matches the NUL byte, so `"13/9\x002020"` is
  2020-09-13.
- `NaT` strings are `NaT`, `nat`, `NAT`, `nan`, `NaN`, `NAN` and the empty string
  [`str ''`].
- Bounds: per unit, `Out of bounds {unit} timestamp: {iso}` without the fraction
  [`str '2262-04-11T23:47:16.854775808'`]; the dateutil path refuses years past 9999
  first [`str '10000-01-01'`].
- Numbers with `unit=`: ints through `cast_from_unit` (`W`, `D`, ... scale, `M`/`Y` go
  through the struct, Generic means ns) [`int 106751 unit M`]; floats keep the fraction
  of the unit in `precision_from_unit` steps [`float 1718446830.123456 unit s` gives
  `…30.123456001`], non-round floats with `M`/`Y` are ambiguous [`float 1.5 unit M`],
  NaN is `NaT`, the int64 minimum is `NaT` [`int -9223372036854775808 unit ns`].
- `datetime` input keeps its zone object, `tz=` with an aware input is refused, `tz=None`
  with an aware string is refused, `nanosecond=` is added at ns [`datetime 1 nanosecond`],
  `fold` is checked [`datetime 1 fold 2`, `datetime 2 fold 1`].
- `Timestamp.now(tz)` is `Timestamp(datetime.now(tz))`; pandas reads the clock through
  the C type, which the recorder cannot patch, so the case records
  `Timestamp(datetime.now(tz))` with the frozen clock [timestamp_now]. Strings that read
  the clock (`"now"`, `"today"`, a time without date) have no case; the replay checks
  that `Timestamp("now", tz)` equals `Timestamp.now(tz)`.
- `floor`/`ceil`/`round` work on the wall time and localize again with `ambiguous` and
  `nonexistent` (round half to even) [timestamp_method `2 round 1min`,
  `dst ceil {'ambiguous': True}`]; `D` and `2D` round to 24 h steps, a frequency that does
  not divide a unit or is zero is refused.
- `tz_localize`: `ambiguous` True/False/"NaT"/"raise", `nonexistent` "shift_forward",
  "shift_backward", "NaT", "raise" [timestamp_method `localize 2024-03-31T02:30:00
  Europe/Berlin {'nonexistent': 'shift_forward'}`]; `tz_convert`, `normalize`,
  `as_unit` (with `round_ok`), `strftime` (through the CPython port; `%f` and `%Z` from the
  pydatetime; the limits of that port, `%s` and `%Z`/`%EZ` with a flag or modifier, are
  listed in the eos-time section above), `isoformat` with `sep` and `timespec`,
  `to_pydatetime` (drops ns), `timestamp()`, the fields and `weekday()`.
- `isoformat(sep)` hands `sep` to `datetime.isoformat`, which takes one character:
  another string gives `TypeError("isoformat() argument 1 must be a unicode character, not
  str")`, checked before `timespec` [timestamp_method `isoformat sep ['..', 'bad']`].
  `Timestamp::isoformat(&str, &str)` takes the strings, `isoformat_with(char, Timespec)`
  the checked values.
- `nonexistent` takes a `Timedelta` (`Nonexistent::Shift`): the wall time moves by it
  and is localized again, converted with `delta_to_nanoseconds(td, reso)` after the
  checks of `ambiguous` [timestamp_method `localize shift ...`: Berlin 2024-03-31 02:15
  plus one hour is 03:15+02:00]. Any other object (a list such as `["NaT"]`, a number) is
  `NonexistentArg::Other(repr)`: it equals no valid string, so `Timestamp.tz_localize`,
  `DatetimeIndex.tz_localize` and `date_range` raise "The nonexistent argument must be
  one of 'raise', 'NaT', 'shift_forward', 'shift_backward' or a timedelta object" where
  they raise it for an unknown string [timestamp_method `tz_localize ... ['NaT']`,
  index_method `... nonexistent ['NaT']`, date_range `tick nonexistent [NaT]`]. The
  `tz_localize_to_utc` of a `Day` range whose endpoints are aware (no point is
  localized then) raises its own text, "nonexistent must be one of {'NaT', 'raise',
  'shift_forward', 'shift_backward'} or a timedelta object", after the length of a bool
  array `ambiguous` and before any wall time [date_range `day arguments aware 02:15
  nonexistent [NaT]`, `day arguments aware 01:00 ambiguous [True] nonexistent wrong`].
- `as_unit(unit)` parses numpy's datetime metadata (`[<n>]<unit>[/<den>]`, `strtol` with
  C whitespace and a sign, `μs`, `generic`, the divisor tables of
  `convert_datetime_divisor_to_multiple`) with numpy's texts for empty and bad metadata
  [timestamp_method `0 unit ['3s', True]`, `0 unit ['3s/2', True]`, `0 unit ['', True]`]; it converts first
  and then refuses units pandas does not store: `M` and `Y` raise `ValueError("Converting
  from M or Y units is not supported.")`, a lossy cast without `round_ok` raises `Cannot
  losslessly convert units`, the order of the overflow and resolution checks is pandas'.
  A zero divisor kills numpy with SIGFPE; the port returns `NotImplementedError`
  [`as_unit_zero_divisor_is_not_ported`]. A unit with a comma outside the brackets makes
  `M8[{unit}]` a list of formats (`unit.rs`: `_check_for_commastring`, `_commastring`
  with its errors 'format number N of "..." is not recognized' and "inconsistent
  byte-order specification < and >"); numpy converts the items in order
  (`_convert_from_list`, `_convert_from_str`: the type characters, kind and size such as
  `f16` and `U536870911`, the names of `np.sctypeDict` of numpy 2.4.6, datetime
  metadata, the removed aliases) and raises the error of the first it refuses
  [timestamp_method `0 unit ['s],bogus[ms', True]`, `0 unit ['s],M8[xyz', True]`, `0 unit
  ['s],int0,M8[ms', True]`, `0 unit ['s],M8abc,M8[ms', True]`]. Where it refuses none it
  makes a structured dtype, on which pandas' `get_unit_from_dtype` crashes the process:
  `NotImplementedError` [`as_unit_structured_dtype_is_not_ported`: `"s],M8[ms"`, and
  `"s],=float64,M8[ms"`, whose `=` `_commastring` drops]. Also refused: an item with a
  repeat count, which `_commastring` reads with `ast.literal_eval` (`SyntaxError` for
  the bare comma of `"s],,M8[ms"`, a subarray for `2i8`), and an item that is itself a
  comma-separated string (`<<4f`).
- Years outside 1..9999 with a `ZoneInfo` (or pendulum `Timezone`): the zone calls
  `toordinal()`, which builds `datetime(self._year, ...)` and raises
  `NotImplementedError("toordinal not yet supported on Timestamps which are outside the
  range of Python's standard library. ")`, so `utcoffset`, `dst`, `tzname`, `str` and
  `isoformat` raise; fixed offsets and UTC read the surrogate year 1970 or 1972 and work
  [timestamp_method `ordinal ...`]. Only the `ValueError` of `datetime(...)` becomes that
  `NotImplementedError`: for a year beyond a C `int` (Berlin at `-2**63 + 1` seconds)
  `toordinal`, and with it `utcoffset`, `dst`, `tzname`, `isoformat`, `str` and `repr`,
  raise `OverflowError("signed integer is less than minimum")` [timestamp_method
  `raw 15 utcoffset []`, `raw 15 isoformat []`]. `tzname()` returns `PdResult<Option<String>>`.
  pandas treats a `ZoneInfo("UTC")` as UTC only if it is the object pandas cached first
  (`is_utc_zoneinfo` compares identities); the port treats every `ZoneInfo("UTC")` as UTC,
  as a process with one such object does. The recorder leaves out `normalize` outside
  1..9999 with that zone: the targets recorded before it clear the zone cache, which made
  the recorded answer depend on the order of the targets.
- `date()` and `strftime` turn only a `ValueError` of `datetime(self._year, ...)` into
  `NotImplementedError`; the `OverflowError` of a year beyond a C `int` passes
  [timestamp_method `raw {i} date []`].
- `.value` (nanoseconds) raises `OverflowError("Cannot convert Timestamp to nanoseconds
  without overflow. ...")` outside the ns range [timestamp_method `raw 0 value`].
- Comparison of naive and aware raises `TypeError` [binary `ts0 lt ts5`]; equality with
  a different zone compares UTC values; comparing to `NaT` is false (`ne` true).
- Hash: Python's hash of a naive `datetime` is randomized per process, so the port gives
  a `HashKey` whose equality is the equality of the Python hashes [binary `ts0 hash_eq
  ts0`]. An aware value hashes as the `timedelta` since 0001-01-01 UTC and one with
  nanoseconds or outside 1..9999 as its `_value`, so it can share a hash with a timedelta
  or an int [binary `hash 0 hash_eq`, `hash 3 hash_eq`]. The hash of a timedelta is a
  number the port computes: CPython's tuple hash of the int hashes of days, seconds and
  microseconds, which no seed changes, so it equals ints as in Python (`hash(Timedelta(
  days=5)) == -711707770805717579`) and collides where `hash(-1) == hash(-2)` does
  (`Timedelta(days=-1)` and `days=-2`) [binary `hash 16` to `hash 19`, `hash 26`, `hash 28`]. An offset hashes
  a tuple that holds its class as a string (seeded): its key holds the int hashes of `n`
  and `days`, so `Day(-1)` and `Day(-2)` share a hash and no offset shares one with a
  number [binary `hash 20` to `hash 25`]. Equal hashes are no equality: `==` and `!=`
  compare the values (`_params`: the class, `n` and `days`), `Day(-1) == Day(-2)` and
  `Day(1) == Day(2**61)` are false [binary `hash {i} eq`, `hash {i} ne` of every pair
  but two numbers].

### Timedelta

- Keywords: the sum is a Python int (`int()` of floats per term), then `np.timedelta64`
  at ns, us, ms or s; past int64 the message lists the terms
  [timedelta `kwargs {'days': 100000000000000000}`]; a `bool` value is refused with
  `Invalid type <class 'bool'>` [`kwargs {'days': True}`] (`PyNum::Other`).
- Strings: `parse_timedelta_string` with exact Python ints [`str '1 days 25:00:00'`],
  ISO durations [`str 'P1DT2H3M4.5S'`], the deprecated units of `c_DEPR_UNITS`
  [`str '1 H'`], `"-1"` is -1 ns, `M`/`Y`/`y` are refused [`kwargs unit Y`].
- Numbers with `unit=`: ints and round floats go to the unit's own resolution or us
  [`-1 unit us`], other floats to ns [`106751.99 unit D`], with the nested OOB errors
  [`9.3e+18 unit s`].
- Numbers through the seeded sweeps: `Timestamp(float, unit=)` and `Timedelta(float,
  unit=)` for floats of a full mantissa in `D` to `ns`, `timestamp()` and
  `total_seconds()` of random int64 values in every unit, `Timedelta * float` and
  `Timedelta / float` [sweep, seed `SEED`, 600 values per sweep].
- `components`, `repr`/`str` (`-1 days +23:59:59.999999999`), `isoformat`,
  `total_seconds` (`int_seconds + residual / pps`; below 2**52 a result that rounded to a
  whole second is moved one float toward the true value with `nextafter`)
  [timedelta_method `15 total_seconds []`, unary `abs td15`], `to_pytimedelta` (ns rounded
  half up; past the C `int` days of `datetime.timedelta` `OverflowError("Python int too
  large to convert to C int")` [timedelta_method `11 to_pytimedelta []`]), `as_unit`,
  `floor`/`ceil`/`round`, `.value`.
- Arithmetic: `+`, `-` keep the finer unit; `*` int or float, `/` by a number (an int
  floors then corrects toward zero), `//`, `/` and `//` by a Timedelta (`NaT` gives NaN),
  comparison and hash [binary].

### Offsets

- `to_offset`: the `opattern` split, `_lite_rule_alias` and the deprecation hints
  [to_offset `'H'`, `'M'`], `Hour(24k)` becomes `Day(k)` only when the string holds a `d`
  or `D` [`'1D1h'` gives `<25 * Hours>`, `'24h'` stays hours, `'1.5D'` gives
  `<36 * Hours>`], fractions step down a unit [`'0.5min'`], the nested `ValueError`
  texts with Python's `repr` of the inner error (a `KeyError` already holds the `repr` of
  its key) [`'sec'`, `'1e3s'`, `'2D-'`].
- `Day` adds calendar days on the wall time and localizes with raise; a `Tick` adds a
  fixed time; `DateOffset(days=d) * n` is `relativedelta(days=int(d * float(n)))` on the
  pydatetime, then the nanoseconds [binary `ts0 add off6`]; its subtraction past year 1
  raises `OverflowError("date value out of range")` [binary `ts0 sub off9`].

- `to_offset` catches `ValueError` (with the `OutOfBounds…` subclasses) and `TypeError`
  of every segment and raises `Invalid frequency: ...` with the inner `repr` and no cause
  [to_offset].
- Every calendar class of pandas' `prefix_mapping` (`offsets::UNPORTED_PREFIXES`: `W`,
  `MS`, `ME`, `B`, `QE`, `QS`, `YE`, `YS`, the business, custom, semi-month, half-year,
  week-of-month and 52-53-week classes) gives the typed `NotImplementedError` for every
  name with its prefix, well-formed or malformed (`W-FOO`, `2QE-XYZ`, `QS-BOGUS`,
  `0.5MS`); pandas raises its `ValueError` for the malformed ones. EOS writes neither.

### NaT and the operators

- `scalar::binary` and `scalar::compare` take two operands of any kind (`Scalar`: `NaT`,
  `Timestamp`, `Timedelta`, an offset, a Python `int` or `float`), `scalar::py_hash` and
  `scalar::unary` one. The two-operand functions run what Python runs: the left operand's
  method, else the reflected one, else the `TypeError` with the `tp_name` of each side
  (`Day(1) - Timedelta("1h")` raises "unsupported operand type(s) for -:
  'pandas._libs.tslibs.offsets.Day' and 'Timedelta'"). The recorded matrix has 22 values
  and every operator in both orders for every pair but two numbers, and `hash_eq` for
  every pair without NaN (`hash(nan)` is the address of the object) [binary
  `m{i} {op} m{j}`], with the unary operators of each value that is no number [unary
  `neg m{i}`]: `NaT` on either side (`NaT + int` is `NaT`, `NaT + float` raises,
  `Timedelta // NaT` is NaN, `Day - NaT` raises "Cannot subtract datetime from offset."
  because `NaT` is a `datetime`), `Timedelta ± nan` is `NaT`, `Timedelta ± Day` and
  `Day + Timedelta` add `np.timedelta64(n, "D")` (seconds) while `Day - Timedelta`
  raises, `DateOffset ± Day` raises with `datetime.timedelta` in the text,
  `DateOffset - DateOffset` keeps the left `days`. `NaT` on the right of a
  timedelta goes through the port's `None` arguments (`Timedelta::truediv(None)`,
  `Timedelta::floordiv(None)`, `compare(None, op)`). Arithmetic of two numbers is plain
  Python: `NotImplementedError`.
- At the limits of the conversions the order of the methods shows. A second matrix of 24
  operands [binary `lim{i} {op} lim{j}`, 6,292 calls] holds ticks whose `Timedelta`
  overflows (`Nano(-2**63)`, `Hour(4 * 10**18)`), days beyond a `timedelta64` in seconds
  or a `datetime.timedelta`, `Day(-2**63)`, `DateOffset(n=-2**63)` and the extreme
  timedeltas, with every operator in both orders:
  - A tick converts itself (`_as_pd_timedelta`, `OutOfBoundsTimedelta`) before every
    comparison and division, on either side, against `NaT` and in `!=` too
    (`Tick.__ne__` is `not (self == other)`); only `Day` and `DateOffset` answer `==` and
    `!=` by `_params` without it.
  - `Timedelta ± tick` takes a `ValueError` of the conversion for `NotImplemented`:
    `td + tick` runs `Tick.__radd__` (the same error again), `td - tick` runs
    `Tick.__rsub__`, `(-tick).__add__(td)`, which negates first
    (`OverflowError("Python int too large to convert to C long")` for `n = -2**63`) and
    then names the negated tick, and `tick - td` raises the `TypeError`.
  - `x - offset` of different classes is `offset.__rsub__`, `(-offset).__add__(x)`: the
    negation comes first, so `NaT - Nano(-2**63)`, `Day(1) - Nano(-2**63)` and
    `Nano(1) - DateOffset(n=-2**63)` raise that `OverflowError`.
  - `Tick.__add__` rewrites an `OverflowError` of `_add_dispatch`: `Nano(1) +
    Timedelta.max` raises "the add operation between <Nano> and 106751 days
    23:47:16.854775807 will overflow" from it; `Timedelta.max + Nano(1)` raises it bare,
    because `Timedelta.__add__` handles the pair.
  - `Day` adds `np.timedelta64(n, "D")`. Where `n * 86400` leaves `int64`, `Timedelta`
    refuses it and NumPy raises `TypeError` with `'Timedelta' and 'int'` (a timedelta)
    or `'numpy.timedelta64' and 'Timedelta'` (a tick, after the tick's own conversion);
    `DateOffset + Day(n)` names `datetime.timedelta` up to 999,999,999 days, `int`
    beyond. `np.timedelta64(-2**63, "D")` is `NaT`: `Timedelta + Day(-2**63)` is `NaT`,
    `Timestamp + Day(-2**63)` raises pandas' `AttributeError("'NaTType' object has no
    attribute '_creso'")` and `DateOffset + Day(-2**63)` names `NoneType`.
- `nat::attribute(name)` answers each name of `NaTType`: `NaT` for the "nat functions"
  (any arguments), NaN for the fields and `total_seconds`, `"NaT"`, `NPY_NAT`, `False`,
  `None`, `ValueError("NaTType does not support strftime")`, or `AttributeError` for names
  `NaTType` lacks (`normalize`, `components`, `to_pytimedelta`, `unit`)
  [timestamp_method `NaT ...`, timedelta_method `NaT ...`]. The recorder writes such an
  `AttributeError` as the descriptor `{"kind": "AttributeError"}`, because the harness
  takes an `AttributeError` raised in a target for a mistake of the target.
- `hash(NaT)` is `NPY_NAT` itself, `hash(nan)` the address of the object (not ported).
- Rust's `PartialEq`, `Eq`, `Hash` and ordering follow pandas `==`: a `Timedelta` by the
  elapsed time in any unit, a `Timestamp` by instant and awareness (no ordering between
  naive and aware), ticks by length (`Hour(1) == Minute(60)`), `Day` by `n`, `DateOffset`
  by `n` and `days`, `Day(1) != Hour(24)` [tests/equality.rs]. Python's own hash differs
  from that equality for ticks of different classes and for timestamps outside 1..9999
  in different units; `hash_key` and `py_hash` model it.

### Arrays: DatetimeIndex and TimedeltaIndex

`index::DatetimeIndex` and `index::TimedeltaIndex` hold what pandas holds: int64 values in
one resolution, `NPY_NAT` for `NaT`, and for an aware index its zone with the values in
UTC. A recorded index is built the same way (`M8[unit]` of the int64 values, localized to
UTC and converted to the zone), so a case can hold any int64. The methods are those of
the index (`DatetimeIndex.as_unit(unit)` passes `round_ok=True`); `indexops::binary`,
`compare` and `unary` dispatch the operators as Python does. Cases: 10,275 calls
[index_binary]: 10,055 of the operator matrix (10 datetime and 7 timedelta indexes
against 26 scalars in both orders, and 23 pairs of indexes), 160 of `Day`, `DateOffset`
and divisors at the int64 limits [`big s …`, `big ns …`, `big divisor …`] and 60 of
offsets added to the int64 ends [`big ends …`]; 3,182 method calls on 21 datetime and 8
timedelta indexes [index_method], 20 [index_unary], and seeded sweeps over indexes of
600 random values (most in 1900..2100, a fifth anywhere in int64, 5 % `NaT`) [
index_method_sweep, 1,132 calls] and of 200 values in every pair of units
[index_binary_sweep, 3,840 calls].

- Overflow: `add_overflowsafe` raises `OverflowError("Overflow in int64 addition")`
  from `OverflowError("value too large")`, and from an empty `OverflowError()` where the
  sum lands on `NPY_NAT`; `mul_overflowsafe` likewise, wrapped by `TimedeltaArray` into
  `OutOfBoundsTimedelta("Overflow in int64 multiplication")` [index_binary `tdi5 mul s20`].
  Unit conversions to a finer unit raise `OutOfBoundsDatetime("Out of bounds nanosecond
  timestamp: ...")` (`astype_overflowsafe`); to a coarser one numpy floors.
- `Day`: a naive index and a `TimedeltaIndex` add `Timedelta(days=n).as_unit("s")`
  (24 hours); an aware index takes the `BaseOffset` branch, `Day._add_datetime_ndarray`
  on the wall times and `tz_localize(tz)` again, so it adds a calendar day and can raise
  for a nonexistent or ambiguous wall time [index_binary `dti2 add s14`]. `index - Day(n)`
  negates the timedelta on a naive index (`Timedelta(days=n)` raises with the positive
  days) and the offset on an aware one; there `n` days beyond int64 in the unit of the
  index raise `OverflowError("Overflow in int64 addition")` [`big s UTC add Day 2e14`].
  `DateOffset(n=n, days=d)` adds `Timedelta(days=d).as_unit("s") * n` to the wall times of
  both kinds (its `_use_relativedelta` is true, so the aware shortcut through
  `_pd_timedelta` is not taken) [`dti3 add s18`]: the product raises
  `OutOfBoundsTimedelta("Overflow in int64 multiplication")`, the cast to a finer unit
  "Cannot cast 106752 days 00:00:00 to unit='ns' without overflow." [`big ns naive add
  DateOffset 106752`]. The wall times of an aware index come first (`_add_offset` calls
  `tz_localize(None)` before the shift is computed, after `-offset` for `-`): at the ends
  of int64 their `OutOfBoundsDatetime` ("Converting 2262-04-11 23:47:16 to Europe/Berlin
  overflows past ...") is raised before the shift's errors [`big ends ns Berlin add Day
  106752`, `big ends ns Berlin sub DateOffset 106752`]. On a `TimedeltaIndex` it raises
  "cannot add the type DateOffset to a TimedeltaArray", after `-offset` for `-` [`big tdi
  sub DateOffset n min`].
- `scalar - index` is `-(index - scalar)` for a `DatetimeIndex` (`__rsub__`), and
  "cannot subtract DatetimeArray from Timedelta" (the short class name) where that
  difference is a `DatetimeIndex`; for a `TimedeltaIndex` it is `(-index) + scalar`
  (numpy negation wraps, `NaT` stays).
- Errors carry the array class (`DatetimeArray`, `TimedeltaArray`): "cannot perform
  __rmul__ with this index type: DatetimeArray", "Invalid comparison between
  dtype=datetime64[ns, Europe/Berlin] and Hour", "unsupported operand type(s) for /:
  'numpy.ndarray' and 'NaTType'", numpy's `UFuncTypeError` for `TimedeltaIndex *
  Timedelta` and for two `TimedeltaIndex` (the right operand's unit first: numpy defers to
  its `__rmul__`), "Cannot subtract tz-naive and tz-aware datetime-like objects" raised
  from the "compare" text it replaces.
- Comparisons: an index of another length raises "Lengths must match to compare"; values
  pandas cannot compare give all `False` for `==`, all `True` for `!=` and `TypeError`
  for an ordering; units that differ compare exactly (`compare_mismatched_resolutions`)
  unless the scalar converts losslessly. `Day == index` and `DateOffset == index` are the
  Python `bool` of `BaseOffset.__eq__` (`False`); `Tick != index` is `not (Tick ==
  index)`, which raises numpy's `ValueError` of `bool()` of an array [index_binary
  `s12 ne dti0`].
- Division: `TimedeltaIndex / int` and `// int` truncate toward zero (numpy's `m8` by
  integer loops), `/ 0` is `NaT`; `/ Timedelta` gives a float `Index`, `// Timedelta` an
  int64 `Index` (float64 with NaN where a value is `NaT`); an integral float operand is
  first made an int (`_exact_if_integral`), beyond int64 `OutOfBoundsTimedelta` for `*`
  and numpy's `OverflowError("int too big to convert")` for `/` and `//`, also for an
  empty index [`big divisor t2 truediv 1e+20`].
- Fields of the wall times are int32 (`days` of a `TimedeltaIndex` int64), float64 with
  NaN where a value is `NaT`; `year` beyond int32 raises "year … is out of range for the
  int32 result" for the first such value [index_method `dti20 year`]. The ported fields
  are, of a `DatetimeIndex`, `year`, `month`, `day`, `hour`, `minute`, `second`,
  `microsecond`, `nanosecond`, `dayofweek` (`day_of_week`, `weekday`), `dayofyear`
  (`day_of_year`), `quarter`, `days_in_month` (`index::DATETIME_INT_FIELDS`) and the bool
  arrays `is_month_start`, `is_month_end`, `is_quarter_start`, `is_quarter_end`,
  `is_year_start`, `is_year_end`, `is_leap_year`, false for `NaT`
  (`index::DATETIME_BOOL_FIELDS`, `get_start_end_field` without a business frequency,
  the only kind the port has) [`field two dti quarter`]; of a `TimedeltaIndex` `days`,
  `seconds`, `microseconds`, `nanoseconds` (`index::TIMEDELTA_FIELDS`). A name the class
  lacks raises Python's `AttributeError` before the values are looked at, also on an
  empty index; `TimedeltaIndex.components` raises its own `NotImplementedError`
  (`tests/index_fields.rs`). `date` is `DatetimeIndex::date`: the
  `datetime.date` of each wall time (`ints_to_pydatetime(..., box="date")`), `None` for
  `NaT`, `ValueError` "year 10000 is out of range" and `OverflowError` "signed integer
  is greater than maximum" from `date()` for years outside 1..9999 and beyond a C `int`
  [construct `construct date berlin`, `construct date year 10000`]. Not ported
  (`NotImplementedError`): the deprecated `daysinmonth` (a `Pandas4Warning`), the object
  arrays `time` and `timetz`, and `components` (a `DataFrame`).
- Rounding of an aware index rounds the wall times, then localizes them with the given
  `ambiguous` and `nonexistent` (`"infer"`, bools and arrays of bools, a `Timedelta`);
  `normalize` localizes with `"raise"` and raises "Cannot normalize Timestamp without
  integer overflow" from "value too large".
- `is_monotonic_*` is false for both directions as soon as a value is `NaT`; `is_unique`
  counts `NaT` as a value; `sort_values` puts `NaT` last in both directions.
- `argsort` of values with two equal values other than `NaT` is a typed
  `NotImplementedError` (tests `argsort_of_equal_values_is_not_ported`): numpy's
  `argsort(kind="quicksort")` orders ties by its introsort or by the SIMD kernel of the
  CPU, so the reference depends on the machine. The recorder records no `argsort` of such
  an index.
- Not recorded and not ported: a `TimedeltaIndex` times an offset in either order
  (numpy multiplies element by element through the offset's `__mul__`; the error depends
  on the values: "Cannot multiply with Hour", "Python int too large to convert to C
  long", ...): `NotImplementedError`. Frequencies of calendar length in `floor`/`ceil`/
  `round` (`"ME"`) fail in `to_offset` as for the scalars. `freq` of an index is not
  kept.

### date_range

`range::date_range` is `pd.date_range` (`DatetimeIndex.__new__` through
`DatetimeArray._generate_range`, `_maybe_localize_point`, `_infer_tz_from_endpoints`,
`generate_regular_range` and `_generate_range_overflow_safe` of `core/arrays/_ranges.py`,
numpy's `linspace` for `freq=None`). Cases: 1,894 calls [date_range]: the forms EOS
writes (below) on a summer day and on both days the clock changes in Berlin, a matrix of
12 endpoints (naive, `UTC`, Berlin, New York, in `s`/`ms`/`us`/`ns`, Python, pendulum and
`ZoneInfo` datetimes) by 10 frequencies by `start`/`end`/`periods` and `inclusive`/
`unit`/`normalize`, naive wall times with `tz=` of six zone inputs (Berlin by name and as
a `ZoneInfo`, New York, Lord Howe, UTC, Kolkata as a fixed +05:30) across their changes with every `ambiguous` and `nonexistent`, Sao Paulo's missing midnight, 4 spans opposite to the
step, and 141 errors and edges (the last calls, from `zones differ`).

The calls in `src/akkudoktoreos` and the case that holds their form:

| Call | Arguments | Case |
|---|---|---|
| `prediction/elecpriceresidualload.py:87` | `today`, `expected_end` (aware `Timestamp`s), `"15min"`, `inclusive="left"` | `eos today 2024-03-31 15min left` |
| `prediction/elecpriceresidualload.py:117` | `day`, `day + pd.DateOffset(days=1)`, `"15min"`, `"left"` | `eos today …` |
| `prediction/elecpriceresidualloadcore.py:151` | start and end of a market day in UTC, `"1h"`, `"left"` | `eos market day … 1h left` |
| `prediction/elecpriceresidualloadcore.py:321` | `s.index.min()`, `s.index.max()`, `"1h"` | `eos reindex … 1h` |
| `prediction/weatherbrightsky.py:256` | `ems_start_datetime` (pendulum `DateTime`), `end_datetime`, `"1h"`, `"left"` | `eos pendulum … 1h left` |
| `prediction/weatheropenmeteo.py:363` | `hours_start`, `hours_end`, `"1h"`, `"left"` | `eos market day …`, `eos pendulum …` |
| `prediction/pvakkuadapt.py:461` | `start`, `end`, `"15min"`, `"left"` | `eos measurements … 15min left` |
| `prediction/priceabc.py:232` | `index[0]`, `index[-1]`, `freq=diff0` (a `Timedelta`), `tz=index.tz` | `eos uniform … tz=…` |
| `optimization/solution.py:313` | `grid.start`, `periods=slots`, `f"{grid.interval_seconds}s"` | `eos grid … 900s` |
| `prediction/pvforecastakkudoktorlocal.py:1381` | `window.start`, `periods=len(...)`, `f"{interval_minutes}min"` | `eos window … 15min` |
| `core/pydantic.py:1501` (docstring) | `'2024-01-01'`, `periods=3` | `eos doc periods=3` |

- Unit: `unit=` or the finer unit of the endpoints, raised to the unit of a `Tick` finer
  than seconds (`"1ms"` gives `ms`); a frequency the unit cannot hold raises "freq=<1500 *
  Millis> is incompatible with unit=s. Use a lower freq or a higher unit instead."
  [`freq 1500ms unit s`].
- Zone: the endpoints' zones must agree with each other and with `tz=`
  ("Start and end cannot both be tz-aware with different timezones" raised from the
  `AssertionError` of `tz_compare`; "Inferred time zone not equal to passed time zone").
  With a `Tick` (or `freq=None`) a naive endpoint is localized first, `ambiguous="infer"`
  becoming `False`; with `Day` the range is built on the wall times and localized with
  `ambiguous` and `nonexistent` after, so a day across a change of the clock keeps the
  wall time [`tz Europe/Berlin 2024-03-29 02:30 D periods`].
- An endpoint that localizes to `NaT` (`nonexistent="NaT"`, `ambiguous="NaT"`) stays in
  the range as pandas keeps it: its value is `NPY_NAT`, so the values start at the
  smallest int64 and are localized again [`tz Europe/Berlin point 2024-03-31 02:30
  nonexistent=NaT`], an `end` gives "Cannot generate range with end=-9223372033254775808
  and periods=3", and `NaT` equals no other endpoint [`linspace endpoints NaT left`].
- `start`/`end`/`freq`: the last value is `start + (end - start) // stride * stride`, the
  bound `stride // 2 + 1` past it (`range` excludes its end); `periods` goes through the
  overflow-safe helpers with their texts ("Cannot generate range with start=… and
  periods=…", from numpy's `FloatingPointError` where `periods * stride` passes
  `uint64`, and a sum on `NPY_NAT` counted as overflow) [`overflow …`, `near min end on
  NaT`]. `freq=None` is `np.linspace(0, end - start, periods, dtype="int64") + start`,
  which floors [`linspace fraction backwards`].
- `inclusive` drops the first value if it equals `start` and the last if it equals `end`;
  for `start == end` both go [`linspace start equals end left`].
- Not ported: `DateOffset` and offsets of calendar length as the frequency
  (`NotImplementedError`, `to_offset` as for the scalars); an endpoint that is `NaT`
  without `unit=` (pandas raises `AttributeError` from `NaT.unit`); a range of more than
  `range::MAX_RANGE_LEN` (100,000,000) values, where pandas' allocation depends on the
  memory of the machine, refused before allocating (tests
  `date_range_beyond_max_len_is_not_ported`); a range whose `range()` bounds pass int64.

### to_datetime

`todatetime::to_datetime` is `pd.to_datetime` (`core/tools/datetimes.py`:
`to_datetime`, `_convert_listlike_datetimes`, `_array_strptime_with_fallback`,
`_to_datetime_with_unit`; `tslib.array_to_datetime`, `strptime.array_strptime` with
`DatetimeParseState`, `parsing.guess_datetime_format`, the format-checking
`parse_iso_8601_datetime` of `np_datetime_strings.c` and the regex fallback
`_parse_with_format` with `TimeRE`; `conversion.cast_from_unit_vectorized`). An input is
`Input::Scalar`, `List`, `Array`, `Index` or `Series` of `Values` (`Objects` of
`Element`s, `Ints`, `UInts`, `Floats`, `Bools`, `Datetimes`); an `Element::BigInt` is a
Python int beyond int64. Cases: 9,571 calls [to_datetime] of
79 sets of strings by 9 keyword sets (`utc`, `format="mixed"` and `"ISO8601"`,
`errors="coerce"`) as a list and a `Series`, by 9 ISO formats with `exact` and
`errors`, 86 lists of `datetime`, pendulum, `Timestamp`, `date`, `int`, `float` and
`bool` values, int64, float64 and bool arrays and Series with each unit, `datetime64`
values of 5 zones and units in an `Index`, a `Series` and an array, 16 scalars, the
argument errors, 2,022 calls of ints beyond int64 (9 values by 14 keyword sets as a
scalar and in 5 lists as a list, an array and a `Series`, and 6 above 50 values), 168
of uint64 arrays, `Index` and `Series`, and 1,034 calls of the cache (27 patterns
repeated to 50, 51 and 52 values as a list, an array, an `Index` and a `Series`, 4 with
`unit=`, 4 with a format, 4 lists around the share of distinct values, 8 of the sample
`set`); and 182 calls [guess_datetime_format].

Every call in `src/akkudoktoreos` (31 matches of `grep "pd.to_datetime("`, 30 calls: the
match at `prediction/elecpricetibber.py:326` is a comment), with what it is fed (read at the call
and where the values come from) and the case of that form:

| Call | Fed | Arguments | Case |
|---|---|---|---|
| `prediction/weatherclearoutside.py:312` | a list of pendulum `DateTime`s, `forecast_start_datetime + to_duration(...)` | none | `objects pendulum berlin ` |
| `core/dataabc.py:1214` | the `dates` of `key_to_lists`, a list of pendulum `DateTime`s | `utc=True` | `objects pendulum berlin utc=True` |
| `prediction/presence.py:271` | a float64 array of epoch seconds, slot starts `+ _SLOT_SECONDS / 2` (whole numbers) | `unit="s", utc=True` | `numbers presence floats array utc=True unit=s` |
| `prediction/elecpriceresidualloaddata.py:84` | a Series of int64 epoch milliseconds (SMARD JSON) | `unit="ms", utc=True` | `numbers smard ms series utc=True unit=ms` |
| `prediction/pvakkuadaptstore.py:511`, `prediction/pvakkuadapt.py:344` | Open-Meteo's `minutely_15.time`, a list of naive `"2024-03-31T00:15"` strings (asked with `"timezone": "UTC"`, `pvforecastakkudoktorlocal.py:656`) | `utc=True` | `strings openmeteo list utc=True` |
| `prediction/elecpriceresidualloaddata.py:124` | a Series of Open-Meteo `hourly.time` strings (previous-runs API, `"timezone": "UTC"`, line 108) | `utc=True` | `strings openmeteo series utc=True` |
| `prediction/elecpricerevisionlive.py:60`, `:197` | `doc["hours"]`, a list of `Timestamp.isoformat()` strings with the offsets of their zone (`:180`) | `utc=True` | `strings isoformat berlin list utc=True` |
| `prediction/elecpriceresidualloaddata.py:165` | the `str` `Index` `read_csv(index_col=0)` gives for a UTC index `to_csv` wrote (`"2024-01-01 00:00:00+00:00"`) | `utc=True` | `strings csv utc str index utc` |
| `prediction/elecpricetibber.py:327` | `[to_datetime(index).isoformat() for index in series.index]`: pendulum `DateTime`s of the supplier's `startsAt` in the configured zone (`:306-310`), written with their offsets, quarter-hours or hours, both offsets around a change of the clock | `utc=True` | `strings tibber pendulum isoformat list utc=True` |
| `prediction/pvakkuadaptmodel.py:56`, `:186`, `:244`, `prediction/pvakkuadapttrend.py:48`, `:110` | `available_at`, the row-wise `max` of the `_available` columns, `to_datetime(pd.Index(list of Timestamp(ms, unit="ms", tz="UTC") and NaT), utc=True)`: `datetime64[us, UTC]` with `datetime.timezone.utc`, naive `datetime64[s]` before the conversion where every value is `NaT` (`pvakkuadapt.py:498-504`, `:593`) | `utc=True, format="mixed"` | `datetime64 pv timestamps series utc=True format=mixed`, `datetime64 pv nat only index utc=True` |
| `prediction/pvakkuadapttrend.py:153`, `:154`, `:155`, `:187`, `:197` | `issue`, `time`, `target_available_at` of the training frame, `Timestamp(ms, unit="ms", tz="UTC")` columns, `datetime64[us, UTC]` with `datetime.timezone.utc` (`pvakkuadaptstore.py:663-666`) | `utc=True, format="mixed"` | `datetime64 pv series series utc=True format=mixed` |
| `prediction/pvakkuadapttrend.py:156`, `:235` | `feature_available_at`: from the JSON features `isoformat()` strings or `None` (`pvakkuadaptstore.py:387-388`), else `Timestamp`s | `utc=True, format="mixed"` | `strings available series format=mixed utc=True`, `datetime64 pv series series utc=True format=mixed` |
| `prediction/pvakkuadapt.py:504`, `:578` | `pd.Index` of a list of `Timestamp(ms, unit="ms", tz="UTC")` and `NaT`, already a `DatetimeIndex`: `datetime64[us, UTC]` with `datetime.timezone.utc`, naive `datetime64[s]` for `NaT` only | `utc=True` | `datetime64 pv timestamps index utc=True`, `datetime64 pv nat only index utc=True` |
| `optimization/forecast.py:40` | `series.index`, the `DatetimeIndex` of a prediction frame | `utc=True` | `datetime64 berlin us index utc=True` |
| `core/pydantic.py:1221` | `df[col]` of a column with a `datetime64` dtype (the index made of `to_datetime(dt, in_timezone=tz)` values) | `utc=True` | `datetime64 berlin us series utc=True` |
| `server/dash/plan.py:815`, `:1566` | `df["date_time"]` of `to_dataframe()`, an aware `datetime64` Series | `utc=True` | `datetime64 berlin us series utc=True` |
| `server/dash/prediction.py:302` | `predictions["date_time"]`, an aware `datetime64` Series (the line before reads `.dt.tz`) | none | `datetime64 berlin us series ` |

- Strings without a format: the format is guessed from the first string that is not
  null, empty, a `NaT` string, `"now"` or `"today"` (`guess_datetime_format`: dateutil's
  parse with the default 1970-01-01, its tokens, the offset token normalized, `GMT`
  written as `strftime("%Z")`, the directives matched by CPython's `strftime` from
  `eos-time`, `%H` made `%I` next to `%p`, then checked by `array_strptime` and by
  `strftime` of the guess against the filled tokens). The guess goes to
  `array_strptime`: for an ISO 8601 format the C parser checks each part against the
  format (`compare_format`, an exact or a partial match); where it refuses a string, and
  for every other format, the regex of `TimeRE` reads it (`strptime.rs`: the entries of
  CPython 3.13's `_strptime.TimeRE` in the C locale with pandas' `%f` to nine digits,
  `%N` and `%Z` of the keys of `zoneinfo.available_timezones()`, compiled
  case-insensitively as `sre` matches, `TimeRE.pattern`'s escapes, flags and widths
  (`%-d`, `%04Y`), and `'` for `'` or `ʼ`; the literal text of the format through
  `eos_time::pyre::translate`, whose refusals no format reaches: `TimeRE.pattern`
  escapes its `[` and `]`, so the only classes are the directives' and the quote's, and a
  character beyond the BMP outside a class matches by its lowered form, as in `sre`
  [`strings format '[%Y-%m-%d]' ...`, `strings format '%Y[𐐀]%m' ...`, `strings format
  '%Y𐐀%m' ...`, `strings format '%Y😀%m' ...`]) and `_parse_with_format` takes the fields:
  names of months and days in the C locale, `%I` with `%p`, `%y` (69 to 99 in the
  1900s), `%j`, `%U`/`%W` with a weekday, `%G`/`%V`/`%u`, `%z` as `timezone_directive`,
  `%Z` as `ZoneInfo(text)` localized with `ambiguous="raise"` [`strings day month name
  list `, `strings rfc 2822 list `, `strings utc name minutes list `, `strings format
  '%Y %j' ...`, `strings format '%G-%V-%u' ...`, `strings format '%Y-%m-%d %H:%M %Z'
  ['2024-10-27 02:30 Europe/Berlin'] `]. A string it does not match raises `time data
  "…" doesn't match format "…"`, text after the match "unconverted data remains …"; the
  `ValueError`s of `array_strptime` end in its hint ("You might want to try: …"), and
  with `errors="coerce"` they give `NaT`. Not caught by `errors` (as in pandas): the
  `KeyError` of a name `sre` matched that lowers to no name (`ſeptember`), the
  `ZoneInfoNotFoundError` of a zone matched in another case (`utc`), and the
  `ValueError`s of `_validate_fmt` and of a bad directive (`'Q' is a bad directive in
  format '%Y-%m-%d %Q'`, `'' is a bad directive` for a final `%`). No guess, and
  `format="mixed"`, go to `array_to_datetime` (each string by
  `convert_str_to_tsobject`, as `Timestamp()` reads it, dateutil where the ISO parser
  refuses it).
- Warnings (`warn.rs`, the recorder's `warned` list, compared with every call of
  `to_datetime` and `guess_datetime_format`): `UserWarning` "Could not infer format, so
  each element will be parsed individually, falling back to `dateutil`. …" where the
  first string gives no guess and another non-null value follows; `UserWarning`
  "Parsing dates in %d/%m/%Y format when dayfirst=False (the default) was specified. …"
  for a guess with `%d` before `%m`; `Pandas4Warning` "Parsing integer or float values
  with a format in to_datetime is deprecated. …" once per pass of `array_strptime` over
  numbers; `Pandas4Warning` "Parsing '2024Q1' as a quarterly string is deprecated …"
  once per `array_to_datetime` call (every time for a scalar) [`strings day first
  slashes list `, `strings quarters list `, `strings format '%Y-%m-%d' [1, 2.5,
  '2024-01-01'] `]. Not issued: CPython's `DeprecationWarning` for a format with a day of
  the month and no year, which `TimeRE.pattern` gives each time pandas compiles the
  format: once until `_get_format_regex` clears `_regex_cache`, which it does before a
  lookup when the cache holds more than five formats, so whether it appears depends on
  the formats parsed before; no recorded format lacks a year. `strptime.rs` holds the
  compiled formats the same way, by format (test
  `strptime::tests::the_cache_of_formats_is_cleared_above_five`).
- The `str` dtype (the index and the columns of `read_csv` without `dtype`, a `Series`
  of provider strings): the recorder builds `pd.Series(values)` or `pd.Index(values)`
  and refuses a set whose inferred dtype is not `str` (`_str_series`, `_str_index`);
  pandas reads it through `ensure_object`, the strings with `NaN` for a missing value,
  which is how the replay feeds it to Rust (`Values::Objects`, `None` as
  `Element::Float(NaN)`) [`strings day month name str series `, `strings available str
  series errors=coerce`, `strings csv utc str index utc`].
- Units: each value's own (`Timestamp._creso`, microseconds for a `datetime`, seconds
  for a `date`, at least microseconds for strings through `array_strptime`, nanoseconds
  for ints and non-round floats); where a later value needs a finer unit the whole array
  is parsed again in it [`strings mixed units list `], so a string beyond the bounds of
  the finer unit then raises [`strings far and nanos list `]. All `NaT` gives seconds.
- Zones: `utc=True` gives `timezone.utc` with the values converted; otherwise strings of
  one offset give `timezone(timedelta(...))` (`timezone.utc` for zero), the first aware
  `datetime` gives its own zone object, and "Mixed timezones detected. Pass utc=True in
  to_datetime or tz='UTC' in DatetimeIndex to convert to a common timezone." for two
  offsets, an offset next to a naive string, a `date` or a number [`strings two offsets
  list `, `objects offset string and date format=mixed`]; aware next to naive `datetime`s
  raise "Tz-aware datetime.datetime cannot be converted to datetime64 unless utc=True"
  or "Cannot mix tz-aware with tz-naive values". With `errors="coerce"` the value that
  raised is `NaT` and the zone found before it stays [`objects datetimes two zones
  errors=coerce`].
- `unit=`: int64 values go through numpy's `astype(f"datetime64[{unit}]")` first, so
  numpy's parse of the metadata raises for any unit text it does not read (`TypeError`
  'Invalid datetime unit in metadata string "[bogus]"', 'Invalid datetime metadata
  string "[]"', also for `"µs"` with the micro sign, `"S"`, `"min"`) and pandas' "Unrecognized
  unit" follows for the texts numpy reads but pandas does not (`"μs"` with the Greek mu,
  `"generic"`, `"10s"`) [to_datetime `numbers unit 'bogus' ints utc=True`]. The values
  are then kept (`us`, `ns`) or converted by `astype_overflowsafe` to microseconds (from
  `Y` to `ms`; years and months through the date) or, from `ps`, `fs` and `as`, to
  nanoseconds by floor division (`[5, -7, 0]` in `ps` is `[0, -1, 0]`), with "Out of
  bounds microsecond timestamp: {date}" beyond, the date read from the value as numpy
  does (weeks times 7 wrap in int64) [`numbers unit 'W' ints big utc=True`]. float64
  values that are all whole numbers (or NaN) take the same path, others are cast to
  nanoseconds by `cast_from_unit_vectorized` (integer and fraction apart, the fraction
  rounded to the digits of the unit) and raise "cannot convert input with unit 's'" from
  "cannot convert input 1e+20 with the unit 's'"; with `Y` and `M` a fraction raises
  "Conversion of non-round float with unit=Y is ambiguous"; with `errors="coerce"` they
  go element by element. Objects with `unit=` go through `array_to_datetime` with that
  unit for the numbers; there a float beyond int64 with `Y` or `M` raises from numpy's
  `OverflowError("int too big to convert")` of `np.datetime64(int(ts), unit)`, with the
  other units from "Python int too large to convert to C long" [`numbers unit 'Y'
  objects huge float utc=True`]. Floats without unit are cast to `M8[ns]` (truncated)
  first; a float array or `Series` beyond int64 (infinities too) gives the int64 minimum,
  `NaT`, as x86-64's `cvttsd2si` does, with one `RuntimeWarning` "invalid value
  encountered in cast" per cast [`numbers floats int64 bounds array `]. A divisor of zero in the unit (`"s/0"`) is refused: numpy divides by it and the
  process dies of `SIGFPE`, so it has no Python result.
- Ints beyond int64 (`Element::BigInt`, a provider's or a REST body's number): as an
  object `cast_from_unit` raises `OutOfBoundsDatetime` "cannot convert input
  9223372036854775808 with the unit 'ns'" (the unit given, `'ns'` without one) from the
  `OverflowError` "Python int too large to convert to C long" of `<int64_t>ts`, from "int
  too big to convert" of `np.datetime64(ts, unit)` with `Y` and `M`; with errors coerced
  the value is `NaT` [`big int with string 2**63 list unit=s`]. A format reads `str()` of
  it, with the deprecation warning of numbers [`big int alone 2**63 list format=%Y`]. A
  scalar in [2**63, 2**64) is the uint64 array `np.array([v])`; a uint64 array, `Index`
  or `Series` (`Values::UInts`) is made Python ints without `unit=` and with it raises
  "cannot convert input with unit 'ms'" for a value beyond int64 before anything else,
  or with errors coerced goes as objects [`uint64 beyond int64 series unit=ms
  errors=coerce`, `big int scalar 2**63 unit=s`]. `DatetimeIndex(list)` of ints only
  raises numpy's `OverflowError` "Python int too large to convert to C long" of
  `astype(np.int64)`, with a zone `convert_to_tsobject` "Out of bounds timestamp
  9223372036854775808" [`construct DatetimeIndex beyond int64 big int and string tz
  berlin`].
- `datetime64` input comes back as it is, with `utc=True` converted to UTC; `format`
  and `unit` are not looked at.
- `"now"` and `"today"` (`parse_today_now`, on every path: no format, a format, `unit=`)
  read the clock of the `eos-time` context once per value: `"now"` is
  `Timestamp.now(timezone.utc)` with `utc=True`, else `Timestamp.now()` (the local wall
  time of the C library zone), `"today"` always `Timestamp.today()`, the local wall time,
  also with `utc=True`; each is in microseconds where the resolution is inferred, and a
  finer value later in the array makes pandas parse the array again, so the clock is read
  again [to_datetime `clock advancing berlin now then ns list `]. The recorder freezes the
  clock pandas' compiled code reads by replacing `datetime.datetime.now` in the type
  itself for the call (`_frozen_type_clock`), and the replay compares the number of clock
  reads (`ctx.reads`).
- The cache of unique values (`cache.rs`: `should_cache`, `_maybe_cache`,
  `_convert_and_box_cache`, `Series.map`): above 50 values, without `unit=` and an ISO
  format, where the first tenth (the first 500 above 5,000 values) holds at most 70 %
  distinct values by Python's `set`, pandas converts the unique values once and looks
  each value up among them. A list becomes `np.array(list)` first: objects next to
  `None`, `NaT` or a date-time, `<U` strings next to a string (numbers as `str()` writes
  them: `'1'`, `'True'`, `'nan'`), else one numeric dtype (`bool` as 0 and 1). So 51
  values of `[1, "2024-01-01"]` raise 'Given date string "1" not likely a datetime'
  where 50 convert `1` as nanoseconds, and `[True, 1]` gives 1 ns for both [`cache int
  and string 51 list `, `cache bool and int 51 list `]. The unique values go by `==`
  and `hash()` (`NaN` one value, `1` and `1.0` one, a timestamp in seconds and the same
  instant in nanoseconds one, so the result is in seconds) [`cache one instant in two
  units 51 list `]; the index of the cache takes the dtype pandas infers for them (an
  `Index` stays object), drops its repeated values, and a list or an array is converted
  to that dtype (`Series(arg, dtype=...)`) before the lookup, a `Series` looked up by
  `get_indexer` on its inferred values; a value not found is `NaT`. So is a string of a
  list that ends in NUL: `np.array` keeps its unique value without the NULs (numpy pads
  `<U` strings with them), which converts, and the lookup of the string with them finds
  nothing; an array, an `Index` and a `Series` keep the objects [`cache string ending in
  nul 51 list `, `cache strings with and without nul 51 list `]. A `datetime` with
  `fold=1` equals the one with `fold=0` (`datetime.__eq__` ignores the fold within one
  zone object) and is no unique value of its own: a list, an array and a `Series`
  convert it to the dtype of the cache index, 01:30 UTC, which the index (00:30 UTC) does
  not hold, so it is `NaT`; an `Index` finds it by `==` and gives 00:30 UTC for both
  [`cache berlin fold datetimes 51 ...`]. The clock is read once per unique `"now"` [`cache now 51 list `, `cache share
  three of five`, `four of five`, `first 500 of 6000`, `cache unit now 51 list unit=s`].
  A `NaN` is one object in the port: `np.nan`, the `NaN` of `json.loads` (one constant)
  and of the recorder's wire, which carries no object identity. Python's `set` takes
  distinct `float("nan")` objects for distinct values (`nan != nan`, the identity check
  fails), so `to_datetime([float("nan") for _ in range(3)] + ["now"] * 48, utc=True)`
  sees 4 distinct of 5, converts without the cache and reads the clock 48 times, where the
  port, with one `NaN`, sees 2, caches and reads it once; one `NaN` object repeated gives
  the port's result.
  `unit=` and an ISO format leave the cache out [`cache format now 51 list
  format=%Y-%m-%d %H:%M`]. An `OutOfBoundsDatetime` of the cache of a list or an array
  with `errors="coerce"` leaves the cache out. Sensitivity: of 23 breaks of `cache.rs`
  and its call, 19 fail a case: keeping the repeated values of a `DatetimeIndex` fails
  [`cache none nat timestamp 51 list `] (`None` and `NaT` are one value of that index;
  a lookup outside the converted values is an `IndexError`, not a panic), a default for
  a string not found fails [`cache string ending in nul 51 list `, `cache string and
  nan 51 list `]. 4 are not observable: the nanoseconds of a `Timestamp` compared with a
  `datetime` (their hashes never meet), the `OutOfBoundsDatetime` catch (no input of a
  probe of 7 forms raises it with `errors="coerce"`), a `Series` of datetimes looked up
  as objects and in the coarser unit (equal instants convert exactly).
- Not ported (`NotImplementedError`): a format that names one directive twice
  (`re.error` in Python: `"%H %H"`, `"%c %a"`); a cache built over two equal
  timestamps whose hashes differ (two beyond `datetime` in two units, which hash their
  value; an aware one with `fold=1` next to the same instant in another zone, which
  hashes as `fold=0`): pandas' object hash table (khash) keeps no hashes and takes them
  for one only where the probe of the second meets the slot of the first, which depends
  on the table's size and on the other keys' hashes, those of strings on the process's
  hash seed (test `to_datetime_cache_of_equal_timestamps_with_unequal_hashes_is_not_ported`).
  The `set` of `should_cache` keeps its entries' hashes and holds such a pair as two
  entries, whatever its layout, so where the sample has too many distinct values the
  values convert without the cache [`cache sample two equal timestamps of unequal hashes
  list utc=True`]; the cache of a list with an int beyond int64 (numpy's dtype of such a
  list: uint64, float64 next to other ints, or objects), and that of an array, an `Index`
  or a `Series` of objects with such an int once its unique values have converted
  (errors coerced: `maybe_convert_objects` of the index of the unique values or of the
  lookup), and `pd.Index(list)` of such an int (a uint64 or an object index in pandas)
  (test `to_datetime_cache_and_index_of_an_int_beyond_int64_are_not_ported`; with errors
  raised the conversion of the unique values raises first, as pandas does [`big int
  cached array `]);
  `dayfirst`, `yearfirst`,
  `origin`, `cache=False`, a dict or `DataFrame` (see "Reachability from EOS" for the
  mapping a provider answer can hold), pyarrow and extension dtypes, `np.datetime64`
  elements.
- Sensitivity: of 20 breaks of `todatetime.rs`, 19 failed a test; the twentieth (the C
  parser accepting a one-digit hour at the end) is observable: for a one-digit hour the
  C parser gives up and the regex path of `array_strptime` reads the string, and that path
  refuses year 0 ("year 0 is out of range", where the C parser reads `"0000-01-01 01"`)
  and negative years ("doesn't match format"), so accepting the digit there gives a
  timestamp instead of the error. The cases `strings one-digit hour '0000-01-01 1' format
  %Y-%m-%d %H` and `'-0001-01-01 1'` now fail that break. Of 16 breaks of the format
  parser, the guess and the warnings, 14 fail a test; two are not observable: the guess's
  last check (`strftime` of the guess against the filled tokens) rejected none of 416
  generated strings whose earlier checks passed, and the `%` that `_get_format_regex`
  shows for a bad directive `\` cannot occur, since CPython 3.13's `pattern()` escapes
  every backslash of the format. A full month name read as a lower month (`%B`) fails
  [`strings full month names list `].

### Index constructors

`construct::datetime_index` is `pd.DatetimeIndex(list, tz=...)`
(`DatetimeArray._from_sequence_not_strict`, `_sequence_to_dt64`,
`tslib.array_to_datetime_with_tz`), `construct::index` is `pd.Index(list)`
(`sanitize_array` with `lib.maybe_convert_objects(..., convert_non_numeric=True,
dtype_if_all_nat=M8[s])`), and `construct::maybe_convert_objects` is that function with
`convert_numeric` given. Cases: 654 calls [construct] of the 32 lists of
`_datetime_elements` and 54 more (empty and one-value lists, `None`, `NaT`, `NaN`,
pendulum `UTC` with pendulum Berlin, `ZoneInfo` and pendulum Berlin, numbers next to
datetimes, bools, strings with missing values, the fold and the gap of Berlin as
`datetime`s, ISO and `dateutil` strings, `"now"` and `"today"`, strings at the bounds of
int64, a far `date` or `Timestamp` next to nanoseconds, quarters) without `tz`, with
`tz=None`, `"UTC"`, `"Europe/Berlin"`, `ZoneInfo` and pendulum Berlin, and as
`pd.Index`; 7 lists with ints beyond int64 for `DatetimeIndex` only; 10 indexes for
`date`. The 54 lists also go to `to_datetime` with and without `utc=True` [to_datetime
`objects … `].

- Without `tz` (and with `tz=None`) the values go through `array_to_datetime` as in
  `to_datetime` with `format="mixed"`, no format guessed: the unit is inferred, the zone
  of aware values becomes the zone of the index, and aware next to naive or two zones
  raise as there [`construct DatetimeIndex pendulum berlin and utc no tz`]. `tz=None`
  given explicitly refuses aware values: "Passed data is timezone-aware, incompatible
  with 'tz=None'. Use obj.tz_localize(None) instead." [`construct DatetimeIndex one
  pendulum tz none`].
- With a zone, `array_to_datetime_with_tz`: an aware `datetime` or `Timestamp` is
  converted, a naive one localized by its `fold` (the fold of Berlin, the gap as the
  zone's `utcoffset` reads it); an ISO string is parsed naive and its wall time
  localized with the others in one `tz_localize_to_utc` with `ambiguous="raise"` and
  `nonexistent="raise"` ("Cannot infer dst time from 2024-10-27 02:30:00, try using the
  'ambiguous' argument", "2024-03-31 02:30:00 is a nonexistent time …"); a string
  `dateutil` parsed is localized by its `fold` like a `datetime`, so the same wall times
  give a value [`construct DatetimeIndex ambiguous dateutil string tz berlin`]. Numbers
  are UTC epochs in nanoseconds, a `bool` raises "Cannot convert input [True] of type
  <class 'bool'> to Timestamp". A finer unit later makes the list be parsed again, so a
  far value raises "Out of bounds nanosecond timestamp: 2500-01-01" [`construct
  DatetimeIndex far date and nanoseconds tz utc`]. A wall time within two days of the
  int64 bounds is localized on its own (pandas' guard against an overflow of the
  vectorized shift); the port's `tz_localize_to_utc` checks the overflow and the `NaT`
  sentinel itself, so both paths give the same answer [`construct DatetimeIndex berlin
  nat sentinel string tz berlin`].
- A list of ints only (`infer_dtype(..., skipna=False) == "integer"`) is taken as
  nanoseconds since the epoch, UTC where a zone is given.
- `pd.Index(list)`: the loop of `maybe_convert_objects` stops at the first `datetime`,
  `Timestamp` or string and at a `date` (an object). Aware values of one zone
  (`tz_compare`, so `ZoneInfo` and pendulum Berlin are one) give a `DatetimeIndex`, two
  zones or aware next to anything else an object index [`construct Index zoneinfo and
  pendulum berlin`, `construct Index pendulum berlin and utc`]; naive values with `None`,
  `NaN` or `NaT` a `DatetimeIndex`, anything else beside them an object index; strings
  with `None` or `NaN` the `str` dtype (`IndexData::Strs`); `NaT` with `None` or `NaN`
  only `datetime64[s]`; bools only `bool`; ints `int64`, ints or floats with a missing
  value `float64`; `None` alone `object`. `DatetimeIndex(objects)` raising
  `OutOfBoundsDatetime` keeps the objects [`construct Index far timestamp and
  nanoseconds`]. An empty list gives an object index (`np.array([], dtype=object)`).
- `name=` is the caller's label, not a property of the values; the port has none.
- The recorder leaves out `timezone.utc` next to `ZoneInfo("UTC")`: pandas takes a
  `ZoneInfo("UTC")` for UTC only if it is the object pandas cached first, which the zone
  cache cleared for the recording is not (see `Timestamp`); the port takes it for UTC.
- Not ported: `dtype=`, `freq=`, `copy=`, the deprecated `ambiguous=`, `dayfirst=` and
  `yearfirst=`, numpy arrays and `Series` as data, `np.datetime64` elements, and
  `pd.Index` of `Timedelta`s, periods and intervals (the port's `Element` has none of
  them).
- Not ported (`NotImplementedError`, before anything else of the call): a `Timestamp`
  outside the years 1 to 9999 given to `DatetimeIndex(..., tz=...)`. For `t =
  pd.Timestamp(253402300800, unit="s").as_unit("s")` (year 10000) `pd.DatetimeIndex([t],
  tz="UTC").asi8` is `[63072000]`, the surrogate year 1972, and `tz="Europe/Berlin"` or
  a fixed -03:30 raise `ValueError("year 10000 is out of range")`; year 0 does the same.
  EOS builds its indexes from civil dates (test
  `construct_zoned_index_of_a_timestamp_beyond_python_years_is_not_ported`, with a
  `"now"` after it that is not read).
- Sensitivity: of 22 breaks of `construct.rs`, `todatetime.rs` and `index.rs`, 19 fail
  `construct`: the int fast path fails [`construct DatetimeIndex int nat sentinel no tz`]
  (`array_to_datetime` gives `NaT` in seconds, the fast path in nanoseconds), the guard
  for wall times at the int64 bounds fails [`construct DatetimeIndex near min string and
  bad tz berlin`] (without it the next element raises first). Three are not observable:
  `pd.Index` of an empty list with numbers converted (no element, the same object index),
  the `date` not ending the loop (an object already decides every later branch), and
  `round_ok` of `ensure_reso` (the unit only gets finer).

### Zones that come back

The `tz` of a result, by input [timestamp]: a zone name gives `ZoneInfo`
(`tz='Europe/Berlin'`), `"UTC"`/`"utc"`/`+00:00`/`Z` give `datetime.timezone.utc`
(`tz='UTC'`), `"+01:00"` gives `datetime.timezone(timedelta(hours=1))` (`tz='UTC+01:00'`),
a dateutil offset from the parser stays `tzoffset`, a `datetime` keeps its own zone object
(pendulum `Timezone`, `ZoneInfo`, `timezone`) [`datetime 1`, `datetime 5`].

The zone of an index and of its elements, by the kind of zone passed in [zone_objects]: an
index made by `tz_localize(z)`, `tz_convert(z)`, `pd.Series(...).dt.tz`,
`date_range(tz=z)`, and `pd.to_datetime` of `datetime`s that carry `z` (with and
without `utc=True`). Every element (`index[0].tzinfo`) is the index's own zone object
(`is` holds in all 68 calls), so the port gives both the same `Zone`.

| Zone passed in (as EOS writes it) | `index.tz`: class, `repr`, `str` |
|---|---|
| `None` | `None` (`utc=True`: `datetime.timezone.utc`) |
| `"Europe/Berlin"` (`config.general.timezone`, `ZONE`) | `zoneinfo.ZoneInfo`, `zoneinfo.ZoneInfo(key='Europe/Berlin')`, `Europe/Berlin` |
| `"UTC"` (29 `tz="UTC"`, 14 `tz_convert("UTC")`) | `datetime.timezone`, `datetime.timezone.utc`, `UTC` |
| `ZoneInfo("Europe/Berlin")` | itself |
| `ZoneInfo("UTC")` | itself: `zoneinfo.ZoneInfo(key='UTC')`, not `timezone.utc` |
| `datetime.timezone.utc` (`tz=timezone.utc`) | itself |
| `timezone(timedelta(hours=1))`, with the name `"CET"` | itself: `datetime.timezone(datetime.timedelta(seconds=3600))`, `UTC+01:00`; `…, 'CET')`, `CET` |
| pendulum `Timezone("Europe/Berlin")` (`TZ_LOCAL`, the `.tz` of pendulum values) | itself: `pendulum.tz.timezone.Timezone`, `Timezone('Europe/Berlin')`, `Europe/Berlin` |
| pendulum `UTC` (`Timezone("UTC")`) | itself: `Timezone('UTC')`, not `timezone.utc` |
| pendulum `FixedTimezone(3600)`, `FixedTimezone(0)` (EOS's ISO parser, `datetimeutil.py:893`) | itself: `pendulum.tz.timezone.FixedTimezone`, `FixedTimezone(3600, name="+01:00")` (also its `str`) |

`utc=True` gives `datetime.timezone.utc` for every kind. Only the strings `"UTC"` and
`"utc"` become `timezone.utc`; a `ZoneInfo("UTC")` or pendulum `UTC` passed in stays
what it is. Sensitivity: 7 breaks of `zone.rs`, `index.rs` and `todatetime.rs` (string
`UTC` to `ZoneInfo`, keys to pendulum zones, `ZoneInfo("UTC")` to `timezone.utc` in
`tz_convert` and in `tz_localize`, an element's `ZoneInfo` replaced in `to_datetime`,
`ZoneInfo("UTC")` for `utc=True`, an offset of zero kept as a fixed offset); the first
six fail `zone_objects`. The seventh changes nothing: `std_timezone` gives the
`timezone.utc` singleton for an offset of zero without a name, as `datetime.timezone`
does.

### pydantic_core.TzInfo

pydantic-core puts a `TzInfo` into every aware date-time it parses
(`TypeAdapter(datetime).validate_python("…+01:00").tzinfo` is `TzInfo(3600)`, a `Z`
gives the singleton `TzInfo(0)`); `eos-time` models it as `Tz::Core`. pandas 3.1.1 has
no case for the class. The rules below were established by running pandas, and are
recorded in `parity/golden/pandascoretz/` (recorder `parity/targets/pandascoretz.py`,
replays `coretz_*` in `tests/golden_pandastime.rs` and `tests/golden_pandasindex.rs`;
1,678 calls). The recorder calls the `pandastime` and `pandasindex` wrappers; a zone
descriptor `{"type": "TzInfo", "seconds": s}` is a new object for each, and
`"object": k` makes every descriptor of one call with that `k` one object (the test
decoder gives it the identity `u64::MAX - k`). Offsets: 0, ±3600, ±19800, ±3661, ±59,
±86399.

- `is_utc` is false for every `TzInfo`, `TzInfo(0)` too; `is_fixed_offset` is true;
  `get_timezone` gives the object itself [zone_facts, `is_utc` of every call]. So a `TzInfo(0)` is
  localized through the fixed-offset table, not the UTC shortcut, and its dtype is
  `datetime64[us, UTC]` (its `str`).
- `tz_compare` is `TzInfo.__eq__`, which compares `utcoffset(None)` in whole seconds and
  is also taken reflected: true with `timezone(+1)` and with another `TzInfo(3600)` both
  ways, with pendulum `FixedTimezone(3600)` only as `tz_compare(TzInfo, Fixed)`
  (`FixedTimezone.__eq__` returns `False`, not `NotImplemented`), false with `ZoneInfo`,
  pendulum zones, `timezone.utc` and `ZoneInfo("UTC")` (both are UTC for pandas, the
  `TzInfo(0)` is not) [zone_facts]. With a dateutil `tzoffset` (the zone of a string
  dateutil parses) it is true both ways for the same offset [date_range `start 10 March
  2024 10:00 +0100 and core 3600`, `end …`].
- A `Timestamp` of a `datetime` with a `TzInfo`, `tz=TzInfo`, `tz_localize` and
  `tz_convert` keep that object; `repr` shows `tz='+01:00'` (`tz='UTC'` for
  `TzInfo(0)`), offsets with seconds print `+010101` in `repr` and `%z` and `+01:01:01`
  in `str`, `isoformat` and `%Z` [timestamp, timestamp_method]. Equality, order,
  difference and hash with the same instant in another zone are those of the instant
  [binary, 520 calls].
- An index of `datetime`s keeps the zone object of the last aware element, also when
  several `TzInfo` objects of one offset are mixed or `None` lies between them; with
  `tz=` it is that object; `date_range` of two aware endpoints takes the start's
  [zone_identity, zone_objects]. Mixed offsets, and `TzInfo(0)` next to `timezone.utc`
  (either order), raise "Tz-aware datetime.datetime cannot be converted to datetime64
  unless utc=True" in `DatetimeIndex` and `to_datetime` and give an object `Index`
  [construct `… mixed offsets …`, `… zero and timezone utc …`]. As `tz_compare` is not
  symmetric with pendulum, `[TzInfo(3600) value, FixedTimezone(3600) value]` gives the
  `FixedTimezone` index and the reverse order raises [construct `DatetimeIndex core and
  pendulum fixed no tz`, `… pendulum fixed and core …`].
- `TzInfo(seconds)` refuses a day or more ("TzInfo offset must be strictly between
  -86400 and 86400 (24 hours) seconds, got 86400"); a `CoreTz` built by hand with such
  an offset gets that `ValueError` where a zone is passed in, like a `datetime.timezone`
  (test `core_tzinfo_of_a_day_or_more_is_refused` in `tests/zone_limits.rs`; Python cannot
  make one, so there is no golden case).

What changed in the crate, and the case that fails when the change is taken back:

| Change | Taken back, fails |
|---|---|
| `fixed_seconds` gives the seconds of a `TzInfo` (the table `dst_info` builds; `None` gave offset 0) | date_range `tz 3600` and 19 more, index_method `3600 hour` and more |
| `timezone_keys_equal`: a dateutil `tzoffset` and a `TzInfo` of one offset are equal, both ways | date_range calls 69, 70, 77, 78 (`start`/`end 10 March 2024 10:00 +0100 and core 3600`, `… +0200 and core 7200`) |
| `check_zone` refuses a `TzInfo` of a day or more | test `core_tzinfo_of_a_day_or_more_is_refused` |
| test decoder: one identity per `"object"` key | zone_identity `Index one` and more |

The other matches on the zone needed nothing: `is_utc`, `is_zoneinfo`, `timezone_key`,
`zone_data` and the `Tz::Std` shortcut of `tz_localize_to_utc_single` end in `_ => …`
arms that are right for a `TzInfo`, and `str`, `repr`, `utcoffset`, `tzname`, `dst` and
identity come from `eos-time`. Not in the cases: pickling (no ported path pickles a
zone), `Timestamp(Timestamp, tz=TzInfo)` (goes through `Timestamp.replace`, not ported,
as for every zone), and `Timestamp` methods the replay does not dispatch (`time`,
`timetz`, `day_name`, `dayofyear`, the `tz` property).

### Not ported

- Not ported yet: unit inference of arrays outside `to_datetime`, the forms of the index
  constructors named in their section, `freq` of an index, `argsort` of equal values
  (see "Arrays"), the limits of `date_range` and `to_datetime` (see their sections). Where
  EOS reaches them: "Reachability from EOS" below.
- Offset classes other than `Tick`, `Day` and `DateOffset(days=…)` (`MS`, `ME`, `W`,
  `B`, `QE`, `YE`, …): `NotImplementedError`. Their deprecation errors (`M`, `Y`, `Q`,
  `BM`) are ported.
- dateutil `tzlocal` and `tzfile` zones, `Timestamp.replace`, a `datetime.timedelta` as
  `nonexistent` (a `Timedelta` is ported), a float times a non-tick offset,
  `NaT.asm8`/`to_numpy`/`to_datetime64`/`resolution`, a unit that numpy reads as a
  structured dtype (`as_unit`, test `as_unit_structured_dtype_is_not_ported`), a
  repeat count or a nested comma-separated item in such a unit: `NotImplementedError`.
- Neither item above is reached from `src/akkudoktoreos` (by `grep`, checked at each
  match). The frequencies are `"1h"`, `"h"`, `"15min"`, `f"{n}min"` and
  `f"{n}s"`, in `date_range`, `floor`, `ceil`, `resample("1h")`
  (`prediction/elecpriceresidualload.py:165`) and `resample(f"{n}min", origin="epoch")`
  (`prediction/pvforecastakkudoktorlocal.py:1378,1397`). There is no `Grouper`,
  `asfreq` or `to_period`, and no calendar offset other than `pd.DateOffset(days=n)`
  (11 calls, ported). No dateutil zone is made (`tzlocal`, `gettz` and `tzfile` have no
  match). Every `.replace(` that is not a string replacement acts on a `datetime`, a pendulum
  `DateTime`/`Time` or a `date`, never on a `pd.Timestamp`. `resample` itself belongs
  to the frame part, not to this crate.
- What still differs from pandas in the review's probe (83,346 calls of the recorder
  functions with random and boundary inputs, rerun after the fix round): 156 calls, each
  a typed `NotImplementedError` of the list above:
  - 56 valid calendar frequencies, where pandas builds the offset: `MS`, `W`, `w`,
    `W-MON`, `ME`, `B`, `QE` and `YE` with no count, `1`, ` 2 `, `+2`, `-0`, `３`
    (a full-width digit) and `1000000000000000`;
  - 46 malformed ones, where pandas raises `ValueError`: fractional counts of those
    classes (`0.5MS`, `-.5W`, `-1.25QE`), a count ending in a dot (`1.ME`), an unknown
    suffix (`W-XYZ` with every count, `ME-XYZ`, `QS-BOGUS`) and `ME1s`; `QS` is a
    calendar class too, refused with the others;
  - 38 `strftime("%s")`, 18 of a naive and 20 of an aware value (glibc `mktime` in the
    process zone, not ported);
  - 13 `strftime` with `%Z` under a flag, width or modifier (`%EZ`) of an aware value,
    which glibc answers from its own `tzname` (Python gives `"UTC"` for `%EZ` of Berlin
    at 01:15Z on 2023-10-29; not ported);
  - 3 `Timestamp(ts, ...)` of an existing timestamp with `fold=0`, `fold=1` or
    `tz="UTC"`, which goes through `Timestamp.replace` (not ported).

### Reachability from EOS

Per call site of `src/akkudoktoreos` (the tables of the third review, each site read
again): what can arrive there and which refusal of this crate it can reach. A refusal
stays only where no REST body, provider answer, configuration or file content reaches
it. The refusals that remain are those of the "Not ported" lists of `to_datetime`,
`date_range`, the index constructors and the arrays, and the list above.

**`pd.to_datetime`** (30 calls). What makes each refusal of `to_datetime` unreachable
everywhere: EOS passes no `format=` but `"mixed"`, and a guessed format names each field
once (`guess_datetime_format` skips an attribute it has placed), so no format names a
directive twice; two equal timestamps with unequal hashes need `Timestamp` objects in an
object container, which only `pvakkuadapt.py:504,578` feeds, all UTC (no fold) and in
one unit; no call passes `dayfirst`, `yearfirst`, `origin`, `cache`, a dict or a
`DataFrame`, and no data has a pyarrow or extension dtype or `np.datetime64` elements.

| Sites | What arrives | Refusal reached |
|---|---|---|
| `weatherclearoutside.py:312` | pendulum `DateTime`s built at `:303` | none |
| `core/dataabc.py:1214` | pendulum `DateTime`s of validated records, `utc=True`; above 50 values the cache, which takes a `fold=1` value for the `fold=0` one of its zone as pandas does | none |
| `presence.py:271` | a float64 array of slot starts, `unit="s"` | none |
| `elecpriceresidualloaddata.py:84` | a `Series` of SMARD JSON values (provider): ints, floats, `None`, strings, `"now"`, ints beyond int64 (a uint64 `Series` raises "cannot convert input with unit 'ms'"), `unit="ms"` | none |
| `pvakkuadaptstore.py:511`, `pvakkuadapt.py:344` | Open-Meteo's `time` list (provider): any strings, a guessed format of any directives, `"now"`/`"today"`, mixed lists, ints beyond int64, the cache | none for a list; a mapping (below) has no `Input` |
| `elecpriceresidualloaddata.py:124` | a `Series` of previous-runs `hourly.time` (provider): strings, or numbers, float64 with a missing value, beyond int64 `NaT` as numpy gives | none |
| `elecpriceresidualloaddata.py:165` | the `str` index of a local CSV (file), any strings | none |
| `elecpricerevisionlive.py:60,197` | `isoformat()` strings of a local snapshot (file), any strings | none |
| `elecpricetibber.py:327` | pendulum `isoformat()` strings of the supplier's `startsAt` | none |
| `pvakkuadapt.py:504,578` | `pd.Index` of `Timestamp(ms, unit="ms", tz="UTC")` and `NaT` (database) | none |
| `pvakkuadaptmodel.py:56,186,244`, `pvakkuadapttrend.py:48,110,153,154,155,187,197` | `datetime64` columns with `NaT` | none |
| `pvakkuadapttrend.py:156,235` | ISO strings or `None` of stored features (file), `format="mixed"` | none |
| `optimization/forecast.py:40`, `server/dash/prediction.py:302` | a `DatetimeIndex`, a `datetime64` `Series` | none |
| `core/pydantic.py:1221` | a column of a REST body declared `datetime64` and not in `datetime_columns`: JSON strings, ints, floats, bools, `null`, any mix, ints beyond int64 (a `uint64` or object column: `Values::UInts`, `Element::BigInt`) | none |
| `server/dash/plan.py:815,1566` | the `date_time` column of the solution frame's `to_dataframe()` (`plan.py:761`, the frame EOS's optimization made, not a column of a request body): the index of `to_datetime(dt, in_timezone=tz)` values of one zone, an aware `datetime64` column, or a column `core/pydantic.py:1221` has converted | none |

The Open-Meteo answer is checked only for its block (`pvforecastakkudoktorlocal.py:690-697`);
`pvakkuadaptstore.py:510-511` and `pvakkuadapt.py:343-344` pass `raw["time"]` on as it
comes. A JSON object there is a mapping, which `to_datetime` assembles from its `year`,
`month` and `day` columns (with `utc=True` `{"year": [2024], "month": [3], "day": [14]}`
gives a `Series` of 2024-03-14 00:00 UTC, and the `DatetimeIndex` around it that index;
without those keys `ValueError` "to assemble mappings requires at least that [year,
month, day] be specified: [day,month,year] is missing"). `Input` has no mapping: the
ports of these callers check the type of `raw["time"]` before they call and give
pandas' result for a mapping.

**`pd.date_range`** (10 calls). The frequencies are `"15min"`, `"1h"`, `f"{n}s"`,
`f"{n}min"` and a `Timedelta`, so no calendar offset or `DateOffset` arrives; every
endpoint is a computed or a parsed timestamp, never `NaT`.

| Sites | Endpoints | Refusal reached |
|---|---|---|
| `elecpriceresidualload.py:87,117`, `elecpriceresidualloadcore.py:151,321` | configured local days, supplier epochs, SMARD's first and last hour (filtered at `SMARD_START`) | none |
| `weatherbrightsky.py:256`, `weatheropenmeteo.py:363`, `pvakkuadapt.py:461`, `optimization/solution.py:313`, `pvforecastakkudoktorlocal.py:1381` | the EMS start and the configured forecast end, the first and last supplied hour, a cutoff and its history days, the task grid, a measurement window | none |
| `priceabc.py:232` | the first and last time of a fee-free slice of the price history (provider answers, stored records), 15 minutes apart | the length limit (`MAX_RANGE_LEN`, 100,000,000 values) only for a slice spanning more than 2,853 years, where pandas' allocation (800 MB and more, then `union`, `reindex` and `ffill` of that size) depends on the machine |

**Index constructors and operations.** `pd.DatetimeIndex(index)` of a `DatetimeIndex`
(`elecpriceresidualloadcore.py:161,192,233,303,457,566,918`, `priceabc.py:57`,
`feedintariffenergycharts.py:83`, `pvakkuadapt.py:402,447,905`,
`pvakkuadaptresponse.py:78-92`, `pvakkuadaptquality.py:137`, `elecpricerevision.py:74`,
`weatheropenmeteo.py:362`, `weatherbrightsky.py:255`) is that index; of a list
(`config/configabc.py:838,1131`, `pvforecastakkudoktorlocal.py:707,757`,
`core/dataabc.py:1369,1382,1395`, `elecpriceresidualload.py:229`,
`elecpriceresidualloadcore.py:583`, `pvforecastakkudoktorlocal.py:1468,1498`) it is
`construct::datetime_index`. `pd.DatetimeIndex(df["date_time"])` at
`core/dataabc.py:1644` takes the `date_time` column of `pd.DataFrame(data)` of the
records' `model_dump()`: of pendulum `DateTime`s of one zone the frame makes an aware
`datetime64` column, which is that index; of several zones an object column, which is
`construct::datetime_index` of its objects and raises the `ValueError` "Tz-aware
datetime.datetime cannot be converted to datetime64 unless utc=True" (the column's
inference belongs to the frame part, not to this crate); and `pd.Index(m.index)` (`elecpriceresidualloadcore.py:922`)
`construct::index`; `name=` (`pvforecastakkudoktorlocal.py:707,757`) is the caller's
label. The fields EOS reads (`hour`, `minute`, `weekday`, `date` and the others of the
market and PV code) are ported; `daysinmonth`, `time`, `timetz` and `components` have no
match. `sort_values` orders equal values without a refusal; no call takes `argsort` of
an index with equal values, reads `freq`, multiplies a `TimedeltaIndex` by an offset or
rounds to a calendar frequency. So no refusal of the arrays is reached.

For the joining part (container operations, not of this crate): `searchsorted`
(`elecpriceresidualloadcore.py:583`), `equals` (`elecpricerevisionlive.py:198`,
`elecpricerevision.py:79`, `core/dataabc.py:2894`), `drop_duplicates` (`priceabc.py:57`,
`feedintariffenergycharts.py:83`), `duplicated` (`priceabc.py:222`, PV model and trend),
`append` (`elecpriceresidualloadcore.py:233`, `elecpricerevision.py:74`), the set
operations (`union` at `priceabc.py:234`), `groupby` (`elecpricetibber.py:330`),
`reindex` (`priceabc.py:221,234,237,279`), `sort_index` of rows with equal timestamps
(numpy's unstable sort orders them), and the `.dt` accessor and aggregations of the
dashboard, at the sites above and `core/dataabc.py:1377`, `optimization/forecast.py:39`.

### What EOS uses (INVENTORY "(b) Dates", checked against `src/akkudoktoreos`)

Counts by `grep` on `src/akkudoktoreos/**/*.py` (the inventory's differ where noted):
`pd.Timestamp(` 46 (inventory 114) and `pd.Timestamp.now` 9; `pd.Timedelta(` 59
(61); `pd.DateOffset(` 11; `.tz_convert(` 56 (53); `.tz_localize(` 9 (5); `.floor(` 20,
`.ceil(` 33 (19); `.normalize(` 24; pandas `.round(` 0 (the four matches are JavaScript in
`server/dash/plan.py`). Missing from the inventory: `pd.NaT` (4, `prediction/pvakkuadapt.py:501`)
and the frequency strings: `freq="1h"` (4), `"15min"` (3), `f"{n}min"`, `f"{n}s"`;
`.floor("15min")` (3), `.floor("h")`, `.floor("1h")`, `.floor(f"{n}min")` (2). Also
missing: `pd.Timedelta(milliseconds=step_ms)` and `milliseconds=step_ms / 2`
(`server/dash/plan.py:926,956,1092`) [timedelta `kwargs {'milliseconds': 450000.0}`],
`diff0.to_pytimedelta()` (`prediction/priceabc.py:254`), `interval / 2`
(`prediction/pvakkuadapttrend.py:89`) [binary `m4 truediv m16`], `ceil(freq)` and
`floor(freq)` of scalars with `freq = f"{interval_minutes}min"`
(`prediction/pvforecastakkudoktorlocal.py:169-171`) [timestamp_method `0 ceil 7min`], and
`pd.date_range(..., freq=diff0)` with a `Timedelta` as the frequency
(`prediction/priceabc.py:232`) [date_range `eos uniform 2024-06-15 tz=Europe/Berlin`].

## pydantic (`eos-pydantic`)

pydantic 2.14.4 with pydantic-core 2.50.5 and annotated-types 0.8.0, on Python 3.13.13:
what `model_validate`, `model_validate_json`, assignment, `model_construct`,
`model_copy`, equality, `repr`, `model_dump` and `model_dump_json` return and raise for
the features the models of EOS use, with `ValidationError` and its `errors()`,
`error_count()`, `title`, `str()` and `json()`. The logic is ported from both sources by
hand; nothing links pydantic-core or PyO3 (licences in `crates/eos-pydantic/NOTICE`).
Recorded by `parity/targets/pydanticfeatures.py` (one small model per feature, golden
`parity/golden/pydantic/features`) and `parity/targets/pydanticmodels.py` (twelve
date-free models of EOS, `parity/golden/pydantic/models`); no case uses a tolerance.
Python values and outcomes cross in the form of `parity/pydanticcodec.py`.

**Inventory.** The 364 model classes below `src/akkudoktoreos` (counted by importing
them and reading `model_fields`, `__pydantic_decorators__` and `model_config`) use:
required fields 604, `Optional` 491, `float` 478, `str` 323, nested models 323,
`PrivateAttr` 323 (the `_uuid` of the mixin), `int` 162, `list` 192, `dict` 44 (bare 2),
`tuple[X, ...]` 19, tuples of two positions 10, `set` 1, `Any` 8, `Path` 9; `Literal` of
str 64, of bool 9, of int 3; enums 31 (`StrEnum` 27, `str, Enum` 4); unions (the largest
of 34 members), a discriminator 4 times; `Field` with default 432 `None`, 96 ints, 62
floats, 67 strs, 64 bools, enum defaults, `default_factory` 147, `validate_default` 2,
`exclude` 1, `alias` / `validation_alias` (27 `AliasChoices`) / `serialization_alias`,
`description` 71, `examples` 18, `json_schema_extra` 745; constraints `ge` / `gt` / `le`
/ `lt` / `multiple_of` (about 370), `min_length` 34, `max_length` 20, `pattern` 1,
`StringConstraints` 19, `Strict` 166, `AllowInfNan` 159, `AfterValidator` 33; field
validators after 50 and before 21 (on several fields and on `'*'`), model validators
after 46 and before 7, `computed_field` 96, `field_serializer` 1; config `extra='forbid'`
30, `'ignore'` 3, `frozen` 6, `populate_by_name` 6, `allow_inf_nan=False` 5,
`use_enum_values` and `validate_assignment` (the mixin). Outside the scope: 114 fields of
dates and durations, the 3 `BaseSettings` classes, 31 generic models (since ported, see
**Generic models** below), the mixin of
`core/pydantic.py` with its overrides of `model_dump`, `__hash__` and others, and
`RootModel` and pandas types of the date-indexed data.

**Declaring a model.** A model is declared in Rust by plain functions, one call per
line of the Python class (`schema::ModelBuilder`, `Type`, `Field`, `Meta`):
`.field(name, Type, Field::default(..).ge(..).alias(..))`, `.field_validator(...)`,
`.model_validator(...)`, `.computed_field(...)` (`.try_computed_field(...)` for a
function that raises), `.config(...)`, then `.try_build()`. The builder generates the
core schema pydantic generates (`_generate_schema.py`, `_known_annotated_metadata.py`):
the order of constraints and validators, where `Strict` and `AllowInfNan` apply, which
defaults count as set. The twelve models of EOS are declared in
`crates/eos-pydantic/tests/golden_models.rs`; `pydantic/models/describe` records
`model_fields` and `model_computed_fields` of each (required, default, factory, aliases,
title, description, examples, deprecated, `json_schema_extra`, exclude, frozen, repr) and
the config that differs from the defaults, with the annotation, its metadata in order,
the validators with their modes and the return types of computed fields, and the test
`declarations_match_the_field_descriptions` compares every declaration with it.
`try_build` returns the exception pydantic raises when the class statement runs (a
constraint the type cannot take, a pattern that does not compile, `multiple_of` not
positive; case `pydantic/features/constrained`); `build` panics with it, for declarations
that are known to be valid. `adapter::TypeAdapter` (`try_new`, `validate_python`,
`validate_json`, `title`) validates a bare annotation as `TypeAdapter(annotation)` does,
and `serialize::to_jsonable_python` dumps any value as `pydantic_core.to_jsonable_python`.
`to_jsonable_python` has the defaults of the function, `by_alias=True` among them: a field
`from_: str = Field(..., alias="from")` (`core/emplan.py`, `Transition`) is dumped as
`"from"`, also inside a dict or list, as the cache keys of `prediction/predictionabc.py`
dump settings. `to_jsonable_python_with` takes `DumpOptions` (`include`, `exclude`,
`by_alias`, `exclude_none`, `round_trip`, `serialize_unknown` are the options the Python
function has). `TypeAdapter::dump_python` and `dump_json` keep the adapter's defaults
(`by_alias=None`, the field names); `dump_python_with` and `dump_json_with` take
`DumpOptions` as `adapter.dump_python(value, by_alias=..., include=..., ...)` does
(`server/eos.py` dumps its response with `by_alias=True, warnings=False`). Case
`pydantic/features/aliased_dumps`.

**What a validator closure may do.** A validator is a Rust closure
`Fn(&Value, &Info) -> Result<Value, FnError>` (`WrapFn` gets a `Handler` as well), the
counterpart of the Python function. `Info` holds `field_name` and `data`, the fields
validated before this one: an `Arc` of the model's own list, lent for the call without a
copy (`data.as_deref()` is the slice; a closure that keeps the `Info` keeps what it saw,
and the model then copies its list once). A model of 200 fields, each a list of 1,000
ints, validated in 383 ms with a copy of the earlier fields per field and validates in
7.6 ms (release build; Python 1.6 ms). A `ValidationError` holds copies of the input:
each `missing` error holds the whole input, as its `input_value`, where Python shares one
object, so 200 missing fields of an input of 200 such lists take 1.7 s (Python 0.03 ms);
`LineError::input` is an owned `Value`, and sharing it would change that field. The
closure returns the new value, or the exception the
Python function raises: `FnError::Value` (`ValueError`, becomes `value_error`),
`Assertion`, `Custom` (`PydanticCustomError`), `Known` (`PydanticKnownError`),
`Validation` (the error of a wrap validator's handler) or `Other` (any other exception,
which propagates out of the validation, as in Python). A wrap closure may call the
handler any number of times. The closure must depend only on its arguments: pydantic-core
calls the validators in a fixed order and the port calls them in the same order, but
the port does not promise how often it calls a closure where Python would not see a
difference (a smart union, for example, tries choices again). It must not panic; a panic
is a bug of the declaration.

**Sizes, depth and memory** (the rule "Sizes and memory" above).
- JSON input nests at most 200 arrays and objects (jiter's `recursion limit exceeded`,
  case `pydantic/features/json/validate`); an int in JSON has at most 4300 digits.
- Validation of a Python value walks the declared type, never deeper; `Any` takes a
  value without walking it.
- The dumps follow pydantic-core's recursion guard of 255 levels, see the rule below.
- A `Value` is a tree. Cloning, `py_eq`, `repr`, `str`, hashing and `Debug` continue on a
  helper thread with a fresh stack once they used 256 KiB of the caller's stack
  (`stack::deep`), so a value nested 9,000 levels (which CPython 3.13 loads, compares and
  prints) clones, compares and prints on a 2 MiB thread, and `Debug` writes 30,000 levels.
  Dropping a `Value` recurses (it has no `Drop` impl): on a 2 MiB thread the drop glue
  releases a dict nested 21,785 levels deep (`{"a": ...}`, one more level overflows) and
  a list, tuple, set or frozenset 43,573 levels deep. JSON input cannot reach that (jiter
  stops at 200 levels), nor can `json.loads`; a direct caller can build such a value or
  hand it in under `Any`, and releases it with `stack::drop_deep`, which empties the
  containers one by one (tested at 50,000 levels of each shape and of a model). The crate
  holds what it creates or takes and lets go of in one guard (`stack::Releasing`), which
  releases it through `drop_deep` on every exit, `?` included: the state an assignment
  replaces and its copies, what validators around an assignment get and return, the
  inputs and outputs of before validators (a root's too), fields built before a private
  or default factory fails, values `model_construct` ignores, the entries and partial
  outputs of a dump, an item a set refuses or holds already, a dict value replaced, a
  union choice it does not keep and the line errors of the choices before. A
  `ValidationError` it returns holds copies of the input (`LineError::input`), which the
  caller releases with `drop_deep`. A `Drop` impl on the containers of the variants is no
  cheap way to make every drop flat: the sequences are `Vec<Value>` of the standard
  library, and `ModelInstance`, `LineError` and `ValidationError` have public fields that
  the crates on this interface move out (`let ModelInstance { .. } = *model`,
  `error.errors`), which a `Drop` impl forbids. Tests `deep_values` and `deep_release`
  (each path at 30,000 levels on a 2 MiB stack, on a thread named after it).
- Tests never allocate by the size they check: the depth cases build at most 300 levels,
  `deep_values` 30,000, `depth/deep_value` 12,000 (the depths of Python's own limit).

**Rules, each with the case that fails without it.** In parentheses: a deliberate change
that was made to the port, and the first call that then failed.
- **Lax and strict tables** of `input_python.rs` and `input_json.rs` for bool, int,
  float, str and bytes: `str_as_bool` ("yes", "on", "f", ...), `str_as_int` with
  underscores, whitespace and leading zeros, `float_as_int` with the i64 bounds as
  floats, `int_parsing_size`, the fractional-part error, `allow_inf_nan`. Strict mode
  refuses every conversion except these, as pydantic-core does: a strict float takes an
  int (`1` becomes `1.0`), and in JSON a strict bytes field takes a str, a strict enum the
  value of a member, a strict UUID and a strict `Path` a str (`"abc"` is
  `PosixPath('abc')`), and a strict tuple and a strict set an array (`[1]` is `(1,)` and
  `{1}`): JSON has no other form for them; a value a before validator hands on in JSON
  validation counts as JSON. Cases `pydantic/features/{bool,int,float,str,bytes}/validate`
  (without "yes": `bool/validate` call 68 and `assign` call 8 fail), `enum/validate`,
  `uuid_path/validate` and `containers/validate` (calls 232 and 236).
- **Error rendering**: the templates of `errors/types.rs` with their plurals, `ctx` in
  `errors()` with hidden placeholders replaced first, the input value in `str()` as its
  `repr` cut in the middle to about 50 bytes of UTF-8 at character boundaries
  (`truncate`, `write_truncated_to_limited_bytes`), `json()` with `url` on every
  error, also a custom one (`errors()` and `str()` leave it out there). Every
  `*/validate` case (a tail one character longer fails six cases or more).
- **jiter's messages and positions**: `EOF while parsing ...`, `trailing comma`,
  `expected value`, line and column, `NaN` and `Infinity` accepted, duplicate keys kept.
  Case `pydantic/features/json/validate` (a limit of 201 fails call 33).
- **Keys of a JSON object** are their own input (`impl Input for str`): `str` strict,
  bool, int and float parsed laxly also in strict mode, bytes strict, containers a type
  error. Case `pydantic/features/containers/validate`.
- **An iterable that is no sequence** (`ExtObject::sequence_items`, a numpy array as the
  validator of `charge_rates` returns it): lax validation of a list, tuple, set or
  frozenset iterates an extension object that yields items, with no known length
  (`too_long` writes `actual_length` `None`, as for a model); strict validation refuses
  it with the object as input ("Input should be a valid list", "... a valid array" for
  JSON input, also after a before validator). `input_type=` names the class by
  `ExtObject::qualified_name` (`type(input).__qualname__`, `Shelf.Rows` for a class
  defined in the body of `Shelf`, `type_name` by default), Python's messages by
  `type_name`. Case `pydantic/features/iterable/validate` (the calls "rows").
- **Constraints in pydantic-core's order**: an int and a float check `multiple_of`,
  `le`, `lt`, `ge`, `gt` in this order and report the first that fails; a str strips
  whitespace, then checks the lengths and the pattern; lists, sets, dicts and tuples
  check their lengths. `Meta::string_constraints` takes `strict`, `min_length`,
  `max_length`, `pattern` and `strip_whitespace`; `to_lower` and `to_upper` of
  `StringConstraints` are not ported (no model of EOS uses them). A constraint the core
  schema of a type cannot take becomes the after validator of `_validators.py` or the
  error pydantic raises, for every constraint on every type of the case. Cases
  `pydantic/features/constraints/validate` (`le` reported as `lt` fails call 124 and two
  cases of models) and `constrained`.
- **The order of `Field(...)` and `Annotated` metadata** (`field_schema`): pydantic puts
  the constraints of the field's `Field(...)` into `FieldInfo.metadata` first, then the
  items of the outer `Annotated` (a nested `Annotated` flattened, its inner items first),
  and applies them in that order; where constraints become after validators (on a union,
  on `Optional`) the first applied fails first. Within one `Field(...)` the order is that
  of the keywords of `Field` (`strict`, `gt`, `ge`, `lt`, `le`, `multiple_of`,
  `min_length`, `max_length`, `allow_inf_nan`, then `_PydanticGeneralMetadata` of
  `pattern`), whatever the order of the builder calls (`Field::all_metadata`).
  `Meta::FieldInfo` holds a `FieldInfo`, one object of `Field(...)` inside `Annotated`
  (`Meta::field_info(&Field)`): its clones are the same object (`FieldInfo::is_same`,
  Python's `is` and `==` of a `FieldInfo`), a second `Meta::field_info` call another
  one. Below the top level of a field it keeps its place and expands into its metadata
  and `discriminator` where it stands, as `Meta::StringConstraints` does. In the
  top-level `Annotated` of a field it is merged as `FieldInfo._construct` merges: each
  attribute a `Field` sets (default or factory, alias with the validation and
  serialization alias it implies, description, title, examples, exclude, frozen, repr,
  validate_default, deprecated, discriminator; two `json_schema_extra` dicts merge) holds
  unless a later `Field` or the assigned one sets it, a default and a factory from two
  of them raise `TypeError` "cannot specify both default and default_factory", and its
  metadata follows the assigned field's (`ModelField::metadata`). `Meta::text` is the
  repr Python writes for an item below the top level (`FieldInfo(annotation=NoneType,
  required=False, default=3, alias='X', alias_priority=2, description='flag',
  metadata=[Ge(ge=5)])` with the attributes set in the order of `__slots__`, without an
  `exclude_if` function, whose repr holds an address; the dataclass repr of
  `StringConstraints`, `AllowInfNan(...)` and `_PydanticGeneralMetadata(...)`), except
  for validators, whose repr holds an address; `Meta::item_texts` gives the expanded texts
  as `FieldInfo.metadata` shows them. Cases `pydantic/features/metadata/validate` (a
  `Field(...)` constraint applied after the outer item fails call 0; the fields of
  `AnnotatedFieldInfo`), `annotated_reprs`, `describe` (`AnnotatedFieldInfo`), `dump`,
  `declared` and `direct` (the identity of a reused `Field(ge=1)`). After a validator the
  general constraints of one item are chain steps in the order of the attributes of
  `_PydanticGeneralMetadata`: `strip_whitespace` before `pattern`, so
  `Annotated[str, AfterValidator(f), StringConstraints(strip_whitespace=True,
  pattern="^a")]` gives `'ab'` for `" ab"` (`GroupedAfterValidator` of
  `metadata/validate`, pattern first fails call 180). The discriminator of a field goes
  on the schema of the type before any metadata (`transform_inner_schema` of
  `_common_field_schema`): a before validator in the same `Annotated` wraps the tagged
  union, so in JSON input the tag of what it returns is read from a Python value
  (`model_attributes_type` "Input should be an object", `TaggedAfterMetadata`), and
  `Strict()` there raises `RuntimeError` "Unable to apply constraint 'strict' to schema of
  type 'tagged-union'" (case `declared`; the discriminator applied last fails calls 39, 40
  and `metadata/validate` 48).
- **Numeric bounds at declaration and in `_validators.py`**: an int schema takes a bound
  by lax int validation (`gt="1"`, `ge=" 2_0 "` and `gt=1.0` are ints; `gt=1.5`, a float
  beyond `i64` such as `1e30` and `"x"` raise the `SchemaError` "must be coercible to an
  integer"); a float schema converts a bound through the float protocol
  (`PyFloat_AsDouble`): a member of an int enum (`Rank.LOW` of `int, Enum`, `Priority.LOW` of `IntEnum`) is its
  int, an int beyond the floats raises the `SchemaError` of `OverflowError`, and a member
  of a str or plain enum raises "TypeError: must be real number, not Color" (case
  `metadata/validate` model `EnumBounds`, `declared` "float gt a member of a str enum"
  and the two after it). In an after validator `%` of an int beyond the floats
  and a float raises `OverflowError` as it is. The context of a known error is a
  `Number`: a bool shows as `1` (the context keeps `True`), an int beyond `i64` as a
  float with Rust's `{}` (`9223372036854776000`), an int beyond the floats is a
  `TypeError` that the validator turns into "Unable to apply constraint". Case
  `constrained` (calls from "int gt='1'" on).
- **Where a `SchemaError` comes from**: pydantic generates the whole core schema first
  (its `RuntimeError` "Unable to apply constraint" and the other errors of pydantic
  raise then, also after a refused bound), then pydantic-core builds it. The first
  refused schema in build order (inner schemas first, a dict's key before its value, a
  union's choices in order) raises. Every validator around it wraps it in
  `Error building "<name>" validator:`, a new line and `  SchemaError: <inner>`: `list`,
  `set`, `tuple`, `dict`, `nullable`, `union`, `tagged-union`, `function-before`, `function-after`,
  `function-wrap`, `chain`, `lax-or-strict` and `json-or-python`; a plain validator
  drops its inner schema and builds. An int or float schema converts its bounds in the
  order `multiple_of`, `le`, `lt`, `ge`, `gt`; a later valid bound of the same key
  replaces a refused one, and metadata the schema takes natively (`strict`) keeps the
  refusal where it is. In a model the levels from outside in are: the after and wrap
  model validators (the last defined outermost), `model`, the before model validators,
  `model-fields`, `Field "<name>":`, `default` for a field with a default or factory, the
  field validators, the field schema; a `RootModel` has only `model` around its root
  schema. A bound whose `repr` raises (an int past 4300 digits) refuses the after
  validator of `_validators.py` (`function-after`, with that `ValueError`); a
  `TypeAdapter` takes the repr of its type first and raises the `ValueError` as it is.
  Case `pydantic/features/declared`.
- **`_validators.py` on enum members and on values whose `str` raises**: a member of an
  enum that is a str or an int is that str or int to `len`, `%`, the comparisons and
  `math.isinf` (`Color.RED` passes `min_length=2`, `Priority.HIGH` passes `multiple_of=2`
  and `allow_inf_nan=False`) and is returned as the member; a plain enum's member raises
  "Unable to apply constraint". That text formats the value with `str`, and what `str`
  raises leaves the validator instead, as from any function validator: a `ValueError` as
  a `value_error` (`str` of a date-time whose zone has no offset, `ExtObject::try_str`),
  anything else as it is (`AttributeError` of a constructed model without a required
  field). `EnumKind::IntEnum` is `IntEnum`, whose `str` is its int's (`2`), apart from
  `class X(int, Enum)` (`X.HIGH`). Case `constrained` (the calls "... on members",
  "... on NeedsField.model_construct()" and "... on Stamp()").
- **`str` and `repr` of an int past 4300 digits** raise `ValueError` "Exceeds the limit
  (4300 digits) for integer string conversion; ..." (`sys.int_info.default_max_str_digits`,
  the sign not counted): `Value::try_repr` and `Value::try_str` return it, so `repr` and
  `str` of a model holding one raise it, and an error shows such an input as
  `<unprintable int object>` (pydantic-core's `safe_repr`). The dumps write all digits.
  Cases `pydantic/features/huge_int/validate` and `repr_str` (the calls "AnyField ...").
- **`multiple_of` on a str or bytes** (`x % multiple_of`) is printf-style formatting with
  one argument (`PyUnicode_Format`, `_PyBytes_FormatEx`, `printf_truthy`): a result that
  is not empty reports `multiple_of`, an empty one (`'%.0s'`) passes, a `TypeError`
  becomes "Unable to apply constraint", a `ValueError` a `value_error` ("incomplete
  format", "unsupported format character 'z' (0x7a) at index 1" with `'?'` outside 31 to
  126 for a str, "width too big", "precision too big" or for bytes "prec too big",
  "cannot convert float NaN to integer", the 4300-digit limit of `str(int)`), and an
  `OverflowError` propagates (`%c` out of range, `%d` of an infinity, `%e` of an int beyond
  the floats in a str, a `*` beyond `ssize_t` or `int`, a byte from 0x80 as the conversion
  of bytes). A bound of `None` (`Field(multiple_of=None)`, also `gt` to `le`) sets no
  constraint. A member of an int or str enum stays the member in `ctx` and shows as its
  value in the message (`_safe_repr`). A bound whose `repr` raises (an int past 4300
  digits) fails the build at the `function-after` validator, which pydantic-core names by
  the repr of its `functools.partial`. Case `constrained`, calls 325 to 348 ("Any
  multiple_of=... on formats"; an empty result counted as a value fails call 325, the
  digit limit at 4301 digits fails 340).
- **Literal and enum lookup** (`LiteralLookup`): bools, ints and strs looked up apart, an
  int beyond i64 raising `int_parsing_size` where the literal holds ints, `use_enum_values`,
  `StrEnum` against `str, Enum` and plain enums. Cases `literal_enum/validate`,
  `enum/validate`. The `int_parsing_size` of an int enum shows the converted int, also
  for the string `"9223372036854775808"` (`input_type=int`). A discriminated union whose
  lookup raises (a tag of `2**80` against `Literal[1]`) reports `union_tag_invalid`, and
  the location of an error inside a choice is the tag of the input as `LocItem` takes it
  (`1.0` gives `'1.0'`, `True` and `Priority.LOW` give `1`), not the declared tag
  (`find_call_validator`). Case `metadata/validate` model `IntTags`.
- **Unions**: smart mode (exact match first, then strict, then lax, the model with the
  most fields set winning), a discriminator, `dict_type` for a JSON input that is not an
  object. Case `pydantic/features/union/validate`.
- **Discriminated unions** as `_ApplyInferenceDiscriminator` builds them: the choices of
  nested unions in order, a schema that is no union (a single model) as a union of one,
  `None` making it nullable, the tags of a choice from its tag field (a `Literal`, `None`,
  a union of them, through an after validator); a tag of two choices is a `TypeError`
  where their core schemas differ as pydantic compares the dicts (functions, classes and
  extension validators by identity, not by name: two after validators both named `f`
  differ, one function twice does not; the calls "DiscA f | ..."), a
  variant that is no model a `TypeError` naming its schema type (`'list'` with the hint,
  `'int'`), a tag field without `Literal`, a missing one, one with a before, wrap or
  plain validator and different aliases a `PydanticUserError` with its link. Where the
  tag fields share an alias, the tag is looked up under the field name and then the
  alias (`'kind' | 'tag'` in the errors). Case `pydantic/features/discriminated`.
- **Containers**: list, set and dict lengths as pydantic-core counts them. A list counts
  every item, valid or not, and fails with `too_long` alone; a set and a dict count after
  deduplication and say "after validation, not more" (no actual length); `min_length`
  only without other errors. A tuple of positions with extra items returns `too_long`
  alone, its maximum the number of positions. Cases `containers/validate` (without the
  tuple rule call 58 fails) and `constraints/validate` ("SetDictBounds": the length of
  a set in its error fails call 854, counting a set before deduplication call 852).
- **Set order**: a set iterates in the order of CPython 3.13's hash table for the hashes
  the crate computes (ints, floats, bools, None, tuples of them). Case `containers/validate`.
- **Fields and config**: defaults (not validated, unless `validate_default`), factories,
  aliases and `AliasChoices` with `populate_by_name`, `extra` forbid / ignore / allow,
  `frozen`, `exclude`, `model_fields_set`. Cases `fields/validate`, `assign` (an extra
  attribute not in the fields set fails `assign` call 13).
- **Validators** before, after, wrap and plain, several in order, on several fields and
  on `'*'`, model validators before and after, with the errors they raise. Case
  `validators/validate`.
- **Assignment through model validators** (`setattr` with `validate_assignment`, and the
  core entry `validate_assignment`, which returns what pydantic-core returns): the
  assignment writes to the target; what each after or wrap validator returns passes to
  the validator around it and comes out of the core entry, `setattr` discarding it. An
  after validator gets the inner result (a replacement another one returned, or the
  target); a function that returns a model in the target's state (class, `__dict__`,
  fields set, extra, private) returns `self`, since values here are no shared objects.
  The state is compared as the identity of its parts, not by `==`: floats by their bits,
  extension objects by `Arc::ptr_eq`, so a NaN field keeps `self` the target (case
  `assign`, `SelfAfterNan`: floats compared by `==` fail call 11).
  A wrap validator's handler assigns to the value it is given: the target where it is
  given the reference it got, else that value (`handler(data.model_copy())` leaves the
  target as it was). The input of a validator's error is the target in its state then,
  after a handler changed it as well. Cases `assign` and `validate_assignment`
  (`Chained`, `OtherThenMark`, `WrapCopy`, `FailWrap`, `ReturnsOther`).
- **Default factories that raise** (`Field::try_factory`, `ModelBuilder::try_private_attr`,
  the `OSError` of a random source): the exception leaves validation, `model_construct`
  (now `Result<Value, PyErrorValue>`) and `init_private_attributes` as it is (a private
  attribute's `ValueError` or `AssertionError` during validation excepted: pydantic-core
  converts what `model_post_init` raises into the `value_error` or `assertion_error` of the
  model's input, after the fields validated; cases `PrivateValueError` and
  `PrivateAssertionError` of `metadata/validate`, raw in `construct`), and ends a
  dump with `exclude_defaults`, which calls the factory of each field it keeps
  (`PydanticSerializationError` "Error serializing to JSON: OSError: ..." in
  `model_dump_json`). Cases `pydantic/features/factories/validate`, `construct` and `dump`
  (`FactoryRaises`, `PrivateRaises`). `exclude_defaults` compares each value with its
  default by `try_py_eq`: a comparison that raises ends the dump with its exception
  (`ValueError` in both modes of `model_dump`, "Error serializing to JSON: ValueError: "
  in `model_dump_json`). Case `pydantic/features/exclude_defaults_dump` (the exception
  taken as unequal fails call 2). A field with a field serializer is never left out by
  `exclude_defaults` and its factory is not called: pydantic sets the field serializer
  as the `serialization` of the `with_default` schema, so the field's serializer is the
  function serializer, and only `WithDefaultSerializer` has a default for
  `exclude_default` (`fields.rs`, `with_default.rs`). This holds in every mode and beside
  `by_alias`, `exclude_computed_fields`, `exclude_unset`, `exclude_none` and `exclude`,
  which apply as without the serializer. EOS's `TimeWindow.duration` (`PT0S`) is such a
  field. Case `dump`, `SerializedDefaults` (calls 268–279; leaving the field out fails
  call 268).
- **`setattr` of a class variable** (`ModelBuilder::class_var`, `ModelClass::class_vars`,
  `ModelClass::is_class_var`; added): `_setattr_handler` checks `__class_vars__` first,
  so assigning a name annotated `ClassVar` on an instance raises `AttributeError` "'config'
  is a ClassVar of `ClassVars` and cannot be set on an instance. If you want to set a value
  on the class, use `ClassVars.config = value`." before the private, frozen and
  validation checks, also for a name with a leading underscore and for the class
  variables of a base class (`config` of the EOS settings models is one). The core
  `validate_assignment` knows no class variables. Case `assign` (`ClassVars`,
  `ClassVarsFrozen`, `ClassVarsChild`, calls 40–46; without the check call 40 fails,
  without the bases' class variables call 45).
- **`setattr` of a computed field**: a computed field is a property without a setter, so
  `setattr` raises `AttributeError` "property 'doubled' of 'AssignComputed' object has no
  setter" after the frozen checks (`_check_frozen`) and before any validator. EOS declares
  no property setter (`git grep -n '\.setter' src/akkudoktoreos`). Case `assign`
  (`AssignComputed`, `NeedsField`, `FrozenComputed`). A computed field with a private name
  (`_y`) raises the same `AttributeError` from `object.__setattr__`, which pydantic calls for
  every name with an underscore, and its `repr` defaults to `False`
  (`ComputedFieldInfo.repr` is `not name.startswith('_')`). Cases `assign` and `construct`
  (`PrivateComputed`).
- **The return annotation of a field serializer** (`ModelBuilder::serializer_return_type`)
  chooses the serializer of the returned value (`return_schema`): `-> float`,
  `-> list[float]` and `-> Optional[float]` keep NaN and infinity in
  `model_dump(mode="json")`, while no annotation and `-> Any` infer and write `None`. A type the
  value does not match (`-> str`, `-> int` for a float) falls back to inference, with a
  warning in Python. EOS has one field serializer, `-> str`
  (`config/configabc.py:283`). Case `pydantic/features/serialization/validate`
  (`SerializerReturns`, `SerializerReturnsConstants`) and `pydantic/features/describe`.
- **The declaration of a computed field** (`ModelBuilder::computed_alias`, `computed_title`,
  `computed_examples`, `computed_deprecated`, `computed_json_schema_extra`, `computed_repr`)
  states what `@computed_field(...)` states; its description is the docstring where none is
  given, and `alias_priority` is 2 where it has an alias. The alias is the key of a dump by
  alias, while `include` and `exclude` name the property (`ComputedFields.serialize`);
  `repr=False` leaves the field out of `repr` and `str`, which then do not call the property.
  A deprecated computed field warns when it is read, and the warning is not ported. Cases
  `pydantic/features/describe`, `dump` and `serialization/validate` (`ComputedInfo`).
- **`frozenset[T]` and containers without parameters** (`Type::frozenset`,
  `Type::bare_list`, `bare_dict`, `bare_set`, `bare_frozenset`, `bare_tuple`): a frozenset
  validates as a set does, with `frozen_set_type` "Input should be a valid frozenset",
  "Frozenset" in `too_long` and `too_short`, a `frozenset` as the only exact Python input and
  as the output (`CoreSchema::Set` with `frozen`); strict JSON takes an array. A bare `list`,
  `dict`, `set`, `frozenset` or `tuple` validates and dumps as `list[Any]`, `dict[Any, Any]`,
  `set[Any]`, `frozenset[Any]` and `tuple[Any, ...]`, and only its text differs ("list").
  EOS declares neither in a model (`git grep -nE 'frozenset\[' src/akkudoktoreos` finds a
  module constant and a function's return type); bare `dict` it does
  (`prediction/pvforecastvrm.py:23`). Case `pydantic/features/containers/validate`
  (`BareContainers`) and `pydantic/features/describe`.
- **`hash` of a str, bytes, enum members and frozensets** (`py_hash`, `str_hash`,
  `bytes_hash`), which decides the order of a set: SipHash-1-3 with the key of `PYTHONHASHSEED=0`, the seed the
  recorder pins, over the internal form of the str (one byte per character up to U+00FF,
  two up to U+FFFF, four above) or over the bytes; `Enum.__hash__` hashes the name of a
  plain member, and a str or int enum hashes its value. A frozenset hashes as
  `frozenset_hash` does: the xor of the shuffled hashes of its items, then its size. Under another seed, or Python's
  default random seed, the order of a set of strings changes from run to run, so a caller
  that compares with Python must run Python with `PYTHONHASHSEED=0`. Case
  `pydantic/features/containers/validate` (`anyset` and `bare_frozenset` calls with strs of
  each width, bytes, enum members and frozensets), and `pydantic/features/hash_value`, the
  hash itself of 60 values: ints around the modulus `2**61 - 1` and past 64 bits, `-1`
  (which hashes to `-2`, as `-2` does), floats, bools, `None`, strs, bytes, tuples,
  frozensets and enum members. `value::tuple_hash` gives `hash(tuple)` from the hashes of
  the items, for a caller that hashes its items itself; the test `hashes` checks it on the
  tuples of the case.
- **`Dict`**: the keys are found by their hash ([`py_hash`]) and Python's `==`, as
  CPython's `dict` compares only keys of the same hash; a key whose hash the crate does
  not compute (a frozen model, an extension value without `ExtObject::py_hash`) is
  compared with every key. Copying a dict of 20,000 str keys took 1.3 s at opt-level 1
  (the test profile) and 0.94 s in a release build when every insert compared all keys;
  at opt-level 1 it takes 4 ms now, and 1,000,000 keys take 0.27 s. `Dict::get_mut`, `Dict::replace` (an existing key's value in its place)
  and `Dict::get_index_mut` change a value without moving its entry; `get_index_mut`
  also reaches a key that is not equal to itself (a NaN float), which Python finds again
  by identity. A NaN key is found by position only (`get_index`, `get_index_mut`): `get`,
  `get_mut`, `replace`, `remove` and `position` do not find it, also not with the float it
  was set with, where Python finds the same object. `remove` costs time linear in the
  entries. Case
  `pydantic/features/dict_ops` (`1`, `1.0` and `True` one key holding the first key
  object, distinct NaN keys, str enum members and their str, positions after `pop`; the
  `swap` call checks the old value `Dict::replace` returns, and `None` for a missing key).
- **Class reprs** (`Value::class_repr`, `ModelClass::repr`, `ExtType::class_repr`,
  `ExtObject::class_repr`): `repr(type(value))` is `<class 'int'>` for the builtins,
  `<enum 'Color'>` for every enum (also a `StrEnum` or an `IntEnum`), `<class
  'module.Qualname'>` for a model (`__main__` where the declaration names no module),
  `<class 'uuid.UUID'>`, `<class 'pathlib._local.PosixPath'>` and `<class
  'pathlib._local.Path'>` (Python 3.13 keeps the classes of `pathlib` in
  `pathlib._local`). The exception classes pydantic and pydantic-core define are in
  their modules: the 8 of `pydantic_core` in `pydantic_core._pydantic_core`, 6 in
  `pydantic.errors`, 14 warnings in `pydantic.warnings` and `PydanticJsonSchemaWarning` in
  `pydantic.json_schema`; any other class name is written as a builtin. The recorder finds
  the classes in `pydantic`, `pydantic.errors`, `pydantic.warnings`, `pydantic.json_schema`
  and `pydantic_core`, so the case names each of them. Cases `pydantic/features/class_repr`
  and `class_attributes`.
- **The module and docstring of an enum class** (`EnumClass::new_in_module`,
  `EnumClass::module`, `module_name`, `doc`, `typing_repr`): `__module__` (`__main__` where
  the declaration states none, as `EnumClass::new` declares) and `__doc__` (`None` without
  a docstring, also for the functional API). `repr` of the class names no module
  (`EnumType.__repr__`: `<enum 'Color'>`), while `typing` writes the module inside the repr
  of an annotation (`typing.Optional[module.Color]`, `list[module.Color]`), which
  `typing_repr` gives. The name is also `__qualname__`: EOS declares no enum inside a class
  or function (an `ast` scan of `src/akkudoktoreos`). Case
  `pydantic/features/enum_attributes`.
- **Order comparisons** (`value::try_py_compare`, `CompareOp`, `py_compare`,
  `ExtObject::try_order`, `ExtObject::try_compare`, `CompareOp::reflected`): `a < b`, `<=`, `>`, `>=` as Python evaluates them: numbers with
  numbers (an int and a float exactly), strs with strs (a member of a str enum is a str,
  of an int enum an int), bytes with bytes, tuples with tuples and lists with lists by the
  first items that are not equal and then by the lengths, sets and frozensets by inclusion
  (the sizes first), UUIDs by their ints and paths by their parts split at `/`. Any other
  pair raises `TypeError` "'<' not supported between instances of 'int' and 'str'" with
  the types of the first pair that does not order (an item inside a list), and what an
  `==` of items raises comes out as it is. Two extension objects compare as
  `do_richcompare` does: `try_compare` of the left one with the operator, and where it
  declines (`NotImplemented`) `try_compare` of the right one with the reflected operator
  (`Left() < Right()` is `Right() > Left()`); where both decline, the `TypeError`.
  `try_compare` answers from `try_order` by default, and a class whose four comparisons
  are all false answers in it (`Partial`); an exception of the comparison comes out as it
  is (`Stamp() < Stamp()` raises `ValueError("no offset")`). Not ported: Python asks the
  right operand first where its class is a subclass of the left one's that overrides the
  reflected method; `ExtObject` states no class hierarchy, and no extension type of EOS
  orders with another one. `py_compare` gives `Less`, `Greater` or `Equal`
  from the operators (`None` where none holds: NaN, sets of which neither holds the
  other). The validators of `_validators.py` compare by it: a `TypeError` becomes
  "Unable to apply constraint". Cases `pydantic/features/order` (every pair with each
  operator, calls 236–271 of `Left`, `Right`, `Partial` and `Stamp`; the test
  `py_compare_follows_the_operators` derives `py_compare` from them)
  and `order/validate` (bounds of tuples, bytes, lists and frozensets).
- **`RecursionError` of `repr`, `str` and `==`** (`Value::try_repr`, `try_str`,
  `try_py_eq`, `try_py_compare` and their `_at_depth` variants;
  `stack::C_RECURSION_REMAINING`): CPython counts `PyObject_Repr`,
  `PyObject_RichCompare` and the call of a builtin against its C recursion limit, and at
  the top of a script 9,999 of them may run nested; one more raises `RecursionError`
  "maximum recursion depth exceeded while getting the repr of an object" or "... in
  comparison". `repr` of a list counts the builtin, each container and the leaf (9,997
  lists pass); the repr of a set or frozenset counts twice a level (`set_repr` takes the
  repr of a list of its items); `str` of a container is its `tp_repr`, one level fewer. An
  exception counts a level for itself and one for its argument (`BaseException_repr` writes
  it with `%R`), so 9,996 lists around `ValueError('x')` pass and 9,997 raise. An order
  of lists compares its items for equality first by `PyObject_RichCompareBool`, which
  counts no level for an item identical to the other: 9,998 lists around `[1]` are less
  than 9,998 around `[1, 2]`, and at 9,999 the comparison raises.
  `==` counts each pair it compares, but `PyObject_RichCompareBool` takes an object as
  equal to itself without a comparison: the port takes as one object the values Python
  shares (None, bools, enum members, ints from -5 to 256, the empty str and strs of one
  character below U+0100, bytes of at most one byte, the empty tuple), and two equal
  values of other kinds as two objects, as `json.loads` makes them. A set or dict lookup
  compares only items of the same hash, and two strs without a counted comparison, so
  frozensets of different hashes nested 12,000 deep compare as not equal. The count
  carries over to the helper threads of `stack::deep`. The `_at_depth` variants
  (`Value::try_repr_at_depth`, `try_str_at_depth`, `value::try_py_eq_at_depth`,
  `try_py_compare_at_depth`) take the number of levels Python already has open around the
  call, a validator or a `__repr__` inside other calls, and raise that many levels sooner;
  the functions without it are the count 0. Case `pydantic/features/depth/deep_value` (the
  target runs each call at the top of a new interpreter, `python -I -c`); the test
  `recursion_errors_with_open_levels` checks the variants with 7 levels open against the
  calls 7 levels deeper.
  Not ported: the hash of an exception is its identity in Python, and a `Value::Exception`
  has none. Two frozensets nested 9,999 or 10,000 deep around two distinct
  `ValueError('x')` compare as not equal in Python, because the lookup finds no item of the
  same hash; the port compares down to the leaves and raises `RecursionError` "maximum
  recursion depth exceeded in comparison". At 9,998 levels both return `False`. The test
  states the port's outcome for calls 69 and 70 of `depth/deep_value` and skips their
  comparison. EOS nests no exception in a set (`ctx.error` of a `value_error` is the only
  `Value::Exception` the crate makes, `validate.rs`).
- **The repr of an exception** (`Value::Exception`): `Class('message')`, the
  `BaseException_repr` of one str argument. The classes of pydantic-core with a repr of
  their own are not ported: `ValidationError` and `PydanticCustomError` write their
  message with its details (`1 validation error for M ...`, `msg 1 [type=t, context={'a':
  1}]`) and `PydanticSerializationError` writes no quotes (`PydanticSerializationError(boom)`).
  The crate makes `Value::Exception` only of `ValueError` and `AssertionError`
  (`validate.rs`); another class comes from a direct caller.
- **Alias forms** (`ValidationAlias::Name`, `Path`, `Choices`; `Field::validation_alias_name`,
  `validation_alias` for `AliasChoices` of names, `validation_alias_form`): a str, an
  `AliasPath` and an `AliasChoices` of one name are three declarations (`repr` of each in the
  description), and `alias=` alone is the str validation alias and the serialization alias.
  A field is looked up by its alias paths where the call looks aliases up, then by its name
  where it looks names up or the field has no alias (`LookupPathCollection`); the first path
  found wins. A path item of a Python value: a str is never indexed, a dict takes a str or
  int key, a list or tuple a negative index from its end, `bytes[i]` is an int, and an item
  that is not there is no value. An error of the value is located at the whole path, and a
  missing field at its first alias path where the call looks aliases up, else at its name.
  JSON without paths of more than one item offers each key to the fields (an alias before
  the name, an earlier alias before a later one), and a key stays a possible extra unless a
  field kept it at its highest priority for the call; with such paths every key is a
  possible extra and the paths are walked below it, a key that repeats forgetting what was
  found below its first occurrence, the last value winning. Afterwards the first key of the
  path each field took is no extra. `model_construct` takes a str alias out of the values and
  searches an `AliasPath` in them, leaving them as they are. A discriminator's tag field takes
  only a str validation alias; others raise "Alias [['k']] is not supported in a
  discriminated union". Case `pydantic/features/aliases/validate` (`AliasForms`,
  `AliasFormsAllow`, `AliasFormsByName`), `pydantic/features/declared` ("tagged by ...") and
  `construct`. EOS declares 27 `AliasChoices` (`server/rest/optimizecompatmodels.py`) and no
  `AliasPath` (`git grep -n AliasPath src/akkudoktoreos` finds nothing).
- **`validate_by_alias`, `validate_by_name`, `populate_by_name` and the `by_alias` /
  `by_name` of a call** (`Config::validate_by`, `Config::with_populate_by_name`,
  `Config::populate_by_name_given`, `ValidateOptions::by_alias`, `by_name`): where
  `validate_by_name` is not given, a given `populate_by_name` sets `validate_by_alias` to
  `True` and `validate_by_name` to its value (`_build_effective_config`), so
  `populate_by_name=True` looks up both and `populate_by_name=False` next to
  `validate_by_alias=False` looks aliases up only; else `validate_by_alias=False` alone
  looks names up. `populate_by_name: true` is given, `false` is given only with
  `populate_by_name_given` (`with_populate_by_name(false)`). Both false raise `PydanticUserError` when
  the class is built. A call with `by_alias=False` and without `by_name=True` raises
  `PydanticUserError` before it validates or parses JSON; the arguments of a call override
  the config of every model it validates, nested ones too, and where they leave neither
  the call raises `ValueError` "`validate_by_name` and `validate_by_alias` cannot both be set
  to `False`.". EOS sets `populate_by_name` only (`git grep -nE
  'validate_by_(name|alias)|[(, ]by_name=' src/akkudoktoreos` finds nothing). Case
  `pydantic/features/aliases/validate` (`ValidateByName`, `ValidateByBoth`,
  `ValidateAliasOff`, `PopulateAliasOff`, `ByNameHolder`), `pydantic/features/declared`,
  `alias_config_class` (the 27 combinations of the three keys not given, `True` and `False`;
  pydantic refuses 3) and `alias_config/validate` (the other 24 by alias and by name).
- **Generic models** (`TypeVar::unbound`, `TypeVar::bound`, `TypeVar::constrained`,
  `ModelBuilder::generic_of`): a field typed by a type variable validates as `Any` when
  the variable is unbound, as its bound when it has one, and as the union of its
  constraints (`_unsubstituted_typevar_schema`). An unbound or bound one dumps by
  inference (pydantic sets the serializer `any`), so an instance of a subclass of the
  bound dumps all its own fields; a constrained one dumps with the union serializer, so a
  `ValueWindow` in `TypeVar("RecordT", Window, str)` dumps the fields of `Window` and an
  unvalidated default `1` of `TypeVar("MixedT", Window, float)` dumps as `1.0`, also as a
  member of another union (`Constrained`). A model inside the bound or the constraints
  is not counted among the shared models of the recursion guard: that count matters
  only for a chain of 255 nested models, and EOS has no constrained type variable. The
  parametrized class `Base[Rec]` is declared as its own class with `generic_of(&base)`:
  its name and qualname are "Base[Rec]", it is a subclass of `Base`, equality compares
  the generic origin (`Base() == Base[Rec]()` is true, a subclass `X(Base[Rec])` is a
  class of its own and not equal), and an instance of the origin given to a `Base[Rec]`
  field is validated again whatever `revalidate_instances` says. Cases
  `pydantic/features/generic/validate`, `generic/generic_class` and
  `generic/equal_across` (`Windows`, `ValueWindows`, `Pair`, `GenericFields`,
  `Constrained`).
- **`RootModel`**: errors are located without `root`, the dumps return the root, and
  `model_construct` takes `root` as a required argument, also where it has a default:
  without it `TypeError` "RootModel.model_construct() missing 1 required positional
  argument: 'root'", with another keyword "RootModel.model_construct() got an unexpected
  keyword argument 'x'". Cases `pydantic/features/root/validate`, `construct` and `equal`
  (`Numbers`, `Series`). The before model validators run around the root in Python and
  JSON input (`RootBefore`); the private attributes' factories run after the root
  validated, a `ValueError` becoming a `value_error` of the input (`RootPrivate`,
  `RootPrivateRaises`); `repr` and `str` show `root` alone (`RootModel.__repr_args__`,
  whatever `repr=False` and computed fields, `RootRepr`; all three in
  `metadata/validate`). An `extra` other than `ignore` in the config raises
  `PydanticUserError` "`RootModel` does not support setting `model_config['extra']`"
  (case `declared`); an explicit `extra="ignore"`, which Python refuses as well, is
  `Config`'s default and cannot be told apart. Equality compares the annotations of the
  roots before the generic origin (`RootModel[int](1) != RootModel[float](1)`,
  `RootModel(1) != RootModel[int](1)`; `schema::same_annotation`, case `direct`).
- **`model_construct_with_fields_set`** is `model_construct(_fields_set=..., **values)`
  (`RootModel.model_construct(root, _fields_set=...)`): the given fields set replaces the
  one of the values. In both, the factories of the private attributes run, then a private
  name among the values the fields did not take sets its attribute, and stays in the
  extra where `extra="allow"` (`PrivateOverride`). Cases `construct` and
  `construct_fields_set`.
- **`model_construct`, `model_copy`, equality, `repr`**: cases `construct`, `copy`,
  `equal`. `repr` and `str` fetch every computed field with `repr` before they write
  a field's repr (`BaseModel.__repr_args__` builds the computed list first), so a
  computed field that raises wins over a field whose repr raises (case `repr_str`;
  computed errors swallowed fails it).
- **Instances of the model and of its subclasses** (`ModelBuilder::subclass_of`, which
  marks the class for `isinstance`; the declaration states what it inherits): an instance
  passes where its class or a base is expected, lax and strict, as it is with
  `revalidate_instances='never'`, as a new instance of the expected class from its
  `__dict__` and extra with its fields set with `'always'` (and with
  `'subclass-instances'` for a subclass); a typed field or a union dumps a subclass
  instance with the fields of the expected class, a union's exact pass taking the class
  only and its lax pass a subclass too. Case `subclass/validate`.
- **UUID and Path**, the extension point: `uuid.UUID` with the parser of the `uuid` crate
  1.23.4 that pydantic-core locks (hand-ported in `src/uuid.rs`: errors of braced and URN
  input index into the inner part, a character is taken as its low byte) and
  `pathlib.Path`. Case `uuid_path/validate` (one wrong group bound fails call 528).
- **Hooks of an extension type** (`ExtType`, `ExtObject`), for the crates of the date and
  time types, the JSON Schema and the settings:
  - `ExtType::serializer` is a plain serializer function (`PlainSerializerFunctionSerSchema`):
    every typed slot of the type calls it with the dump mode, any value in the slot
    included (a default that was not validated, a union member the function takes:
    see **Union serialization**),
    in a field, `Optional`, `list`, `tuple`, `set`, a dict value and a dict key, and in
    `TypeAdapter::dump_python`/`dump_json`. What it returns is dumped by inference; what
    it raises is `PydanticSerializationError` "Error calling function `{name}`: {class}:
    {message}", in `model_dump_json` after "Error serializing to JSON:
    PydanticSerializationError: ". Untyped slots (`Any`, extra, `to_jsonable_python`)
    infer: an object without JSON text is an unknown type there, a dict key as well.
  - `ExtObject::try_json_str` and `try_equals` may raise; the dumps, `ValidationError.json()`
    and `try_py_eq` raise it as Python does (`ValueError` in mode json and in `==`,
    wrapped in "Error serializing to JSON: " by `model_dump_json`, in "Error serializing
    ValidationError to JSON: " by `.json()`). `py_eq` takes a raised comparison as unequal.
    A comparison of keys or items of one hash raises where Python's does: `try_py_eq` of
    dicts looks each key up in the other dict (`dict_equal`) and of tuples compares the
    items before the lengths (`tuplerichcompare`; lists compare the lengths first), so
    `(stamp,) == (stamp2, 1)` raises and `[stamp] == [stamp2, 1]` is false;
    `value::try_py_set` (validation of a set and the set of a mode python dump) and
    `Dict::try_insert` and `Dict::try_get` raise the comparison's exception and
    `TypeError` "unhashable type: '…'" for an unhashable item or key. Set validation
    turns a `TypeError` of `set.add` into `set_item_not_hashable` and lets another
    exception propagate (`validate_add`). `py_set` and `Dict::insert` stay infallible.
    Case `pydantic/features/raising_eq` (an infallible dict lookup fails call 0, the
    tuple's length first call 1, `py_eq` in the set table call 3, an infallible insertion
    call 4, every set error as `set_item_not_hashable` call 6).
  - `ExtType::json_schema` (validation and serialization mode) and
    `core_schema_description` state what `__get_pydantic_json_schema__` and the core
    schema of the type give; this crate only carries them, the schema crate reads them.
  - The error templates of the `date_*`, `time_*`, `datetime_*`, `timezone_*` and
    `time_delta_*` error types, so their crate raises them through `ErrorKind::new`.
  These replace the stopgaps of the date crate (its own serializer pass, its `py_eq`, the
  serializer recipe of `Time` fields, the mark of a duration in error inputs: the input's
  repr and type name come from `ExtObject`). Cases `pydantic/features/ext/validate`,
  `ext_equal`, `ext_adapter`, `ext_core_schema` and `date_errors/validate`, with the
  stand-ins `Celsius` (a type with all hooks) and `Stamp` (a `datetime` whose zone raises
  in `utcoffset`) in `tests/common/celsius.rs`.
- **Typed floats in JSON**: an `int` where the type says `float` (an unvalidated default)
  dumps as a float in `model_dump_json`, a bool there as `1.0`, an int beyond `f64`
  stays an int; `model_dump(mode="json")` converts the int and the bool as well and raises
  `OverflowError` "int too large to convert to float" for a huge int; a union takes its
  first exact choice and retries laxly only if a choice is a model. Cases
  `pydantic/features/dump` ("FloatDefaults", bool in the wrong mode fails call 19, a bool
  left in mode json call 148) and `pydantic/models/dump`.
- **Dict keys that are floats, not finite**, in `model_dump(mode="json")`,
  `model_dump_json` and `to_jsonable_python`: a typed float key (`dict[float, ...]`,
  `Optional[float]`, a position of a typed tuple) is its `str` (`inf`, `-inf`, `nan`)
  whatever `ser_json_inf_nan` says; an inferred one (`Any`, an extra, `tuple[Any, ...]`,
  the value of an enum member, also of a typed plain enum) is `None` with `"null"` and its
  `str` with `"constants"` and `"strings"`, so `{inf: 1, nan: 2}` keeps both keys there.
  `to_jsonable_python` infers with `"constants"` unless it dumps a model. Cases
  `pydantic/features/dump` (`KeysNull`, `KeysConstants`, `KeysStrings`) and `jsonable`.
- **Dict keys under the serializer of their declared type** (`json_key` of each
  serializer), in `model_dump(mode="json")` and `model_dump_json`: inside `Optional`
  (`None` is `"None"`), `Annotated`, a union (its choices tried as for values, then
  inference) and a typed tuple (its items joined by `,`; another length than the
  tuple's is a failed union choice). The serializer function of an extension type writes
  the key, its result inferred. `int` and `float` take every subclass of `int` and write
  its `str` (`True` is `"True"`, an `IntEnum` member `"2"`, an `int, Enum` member
  `"Rank.LOW"`), `float` an int as well; `str` takes a str and a str enum member (its
  value), `bool` writes `"true"`. A key the type does not take is inferred: a non-finite
  float there is `None` with `"null"`; a list, set, frozenset or dict raises `TypeError`
  "`{type}` not valid as object key" (also under a `list`, `set`, `frozenset` or
  `dict` key type, where `None` raises it too), a model raises `TypeError`
  "unhashable type: '…'" unless it is hashable and is then its `str`, a tuple joins its
  items. In `model_dump_json` an error of a key is wrapped in "Error serializing to
  JSON: {class}: " (the unknown type's as well). In a mode python dump a key is dumped,
  then its value, then set: a dumped key without a hash (a frozen model dumps to a dict)
  raises `TypeError` "unhashable type: 'dict'" (`Dict::try_insert`). A tuple key nested
  9,000 levels deep is written without recursion (`to_jsonable_python` of one 30,000
  levels deep ends CPython with SIGSEGV, so no case records it), and `unhashable_type`
  walks without recursion: Python hashes a tuple 30,000 levels deep. Cases
  `pydantic/features/construct` (`KeySlots`; a bool under `int` written `"true"` fails
  call 41, no `TypeError` of a frozenset call 42, no unhashable check call 43, items
  without commas call 44, the int enum arm left out call 45) and
  `pydantic/features/depth/deep_key` (a recursive key or `unhashable_type` overflows the
  stack of the test thread; a lookup that takes a raised comparison as unequal fails the
  30,000 levels call).
- **A model dump in order**: each entry (a field, an extra, a computed field) is built and
  dumped before the next is built, as `GeneralFieldsSerializer` and `ComputedFields`
  dump: the first exception ends the dump, so a computed property after a field whose
  serializer raises is not called. Case `pydantic/features/early_dump` (`Early`: the
  properties called before the fields fail call 0).
- **Union serialization** as `UnionChoices::serialize` tries the choices: the first that
  takes the value with the check on (`SerCheck::Strict`), then, where a choice asks for it
  (`retry_with_lax_check`: a model, an int, a tuple, an enum of ints, and a list, an
  `Optional` or a union holding one; not a float, a str, a dict or a set), the first that
  takes it with `SerCheck::Lax`, which takes a subclass (`IsType::Subclass`: a bool and a
  member of an int enum for an int, these and an exact int for a float, written in JSON
  as the int or float they are); when none does,
  the value dumps by inference (an extension object in mode python is itself, in JSON
  the unknown type error). The check reaches into containers. A serializer function
  takes the value unless it raises, so the port calls it to try the choice and again to
  dump with it: a function runs twice where pydantic-core runs it once (a function with
  side effects would show it). Every other serializer takes `None` with the check on
  (`on_fallback_py`), so `int | Celsius` dumps `None` as `None` and `Celsius | int`
  calls the function with it. Case `pydantic/features/ext_adapter` (`Union[Celsius,
  int]`, `Union[int, Celsius]`, `Union[list[Celsius], int]` in both modes, as text and
  through `to_jsonable_python`; a raising function taken as a choice fails call 8, no
  `None` shortcut call 14) and `pydantic/features/union_dump` (`True` in `Union[int,
  str]` is `1` in JSON, in `Union[float, str]` `true`; without the int's lax retry call 0
  fails, without the enum member's value call 9). A literal choice takes what
  `LiteralSerializer::check` takes: an int that is not a bool among the expected ints, a
  str among the expected strs, the rest by `==` (`True` is no `Literal[1]`; calls 22–32).
  The `include` and `exclude` rules apply while a choice is tried and while floats are
  converted: an item they leave out decides no choice and is not converted
  (`Union[list[int], list[float]]` with `[2, 1.5]` and `include={0}` dumps `[2]`, an int
  past `f64` left out of a `list[float]` raises nothing; calls 33–39).
- **`include` and `exclude` rules** as `SchemaFilter` takes them, each at the level that
  uses it (an empty list uses none, a set never filters and an inferred set passes no
  rule on), the exclude rule first. A dict rule is merged with its `__all__` rule
  (`merge_all_value`, `merge_dicts`); a rule to merge that is neither a dict nor a set (a
  frozenset neither) raises `TypeError` "`include` and `exclude` must be of type
  `dict[str | int, <recursive> | ...] | set[str | int | ...]`", prefixed with
  "'__all__' key of " where the `__all__` rule is the culprit; `True` merges as a whole.
  Any other rule selects by its `__contains__` (`check_contains`): a set, list or tuple
  by `==`, a str and a str enum member by substring, bytes by byte value; where the key
  is not in it, `"__all__"` is looked up and what that raises propagates (bytes: "a
  bytes-like object is required, not 'str'"). A rule without `__contains__` (`False`, an
  int, a model, a plain enum member), or whose call for the key raises (a str for an
  index, bytes for an index from 256), raises `TypeError` "`include` argument must be a
  set or dict." (or `exclude`). `model_dump_json` wraps each in "Error serializing to
  JSON: ". Case `pydantic/features/dump`, calls 171 to 242 (as_dict taking a frozenset
  fails call 187, the error of a dict merge swallowed fails 171). A list or tuple filters
  its items by index after `map_negative_indices`, which resolves the keys of a dict
  or set rule only: -1 in a frozenset, list or tuple rule names no item (calls 243 to 246;
  resolving a frozenset fails 243). It calls `key.__mod__(len)` on every key and keeps the
  key where that raises: an int, a bool or an int enum member becomes an int, a float a
  float of Python's modulo (`-1.0` names the last item, `-1.5` of two items is `0.5` and
  names none, NaN and infinities stay NaN), a str or bytes with a printf conversion is
  formatted with `len` in Python and kept here (a str names no index either way). Calls
  256 to 263 (int enum members kept fail 259, `fmod` without Python's sign 256).
- **Unknown types** in the dumps raise `PydanticSerializationError` "Unable to serialize
  unknown type: <class '...'>"; `ValidationError.json()` writes their `str`. Case
  `none_any_optional/validate`.
- **The depth guard of the dumps** (`RecursionState`, 255 on Linux): every value dumped
  by inference is guarded (a leaf only checks the depth) and so is a model the schema
  references more than once (kept as a definition), counted as `schema_gather.rs` counts
  references; typed serializers and inlined models are not; an inferred enum dumps its
  value one level deeper. Past the limit `model_dump_json` raises
  `PydanticSerializationError` "Error serializing to JSON: ValueError: Maximum
  serialization depth exceeded", `model_dump(mode="json")` the `ValueError`, `model_dump`
  returns an inferred value as it is (a model past it stays a model) but raises for a
  shared model, and `ValidationError.json()` writes `"..."`. Cases
  `pydantic/features/depth/nested_dump` and `depth/deep_error` (a limit of 256 fails
  call 4 and call 1; a model shared only from three references fails call 34; an enum
  value at the same depth fails call 61; raising past the limit in mode python fails
  call 3).

**Left out.**
- Dates, times and durations (`AwareDatetime`, the pendulum types of
  `pydantic_extra_types`, `datetimeutil.Time`), `pydantic_settings`, the mixin of
  `core/pydantic.py`, the config package and FastAPI: other work packages. They plug in
  through `ExtType`, `ExtObject` and `CustomValidator`, which `Path`, `UUID` and the
  stand-ins of the hooks prove.
- Defaults of type variables (PEP 696), generic models over several variables that
  pydantic parametrizes on its own (`Base[int]` of a model that is generic over a
  variable of its base): no `TypeVar` of EOS has a default or constraints, and every
  generic class has one variable (`git grep -nE 'TypeVar\(|Generic\[' src/akkudoktoreos`).
- Recursive models (forward and self references), `from_attributes`, `strict` per call
  except `model_validate(strict=True)`, `model_validate_json(strict=True)` and the
  adapter's, validation context: EOS uses none of them. JSON Schema is no exclusion: EOS
  calls `model_json_schema()` (`server/rest/profile.py:77–80`, `GET /{kind}/schema`), and
  the crate `eos-pydantic-schema` generates it from the declarations of this crate (the
  hooks `ExtType::json_schema` and `core_schema_description` carry what
  `__get_pydantic_json_schema__` gives). Outside `server/dash/`, `git grep -nE
  'from_attributes|info\.context|model_rebuild|update_forward_refs' src/akkudoktoreos`
  finds nothing, no call of `model_validate*` or `validate_python/json/strings` passes
  `strict=` or `context=` (the hits of `context=` are `cache_in_file(key_context=...)` and
  `errors(include_context=False)`, which the port has), and of the 507 class bodies (504
  distinct class names) in `src/akkudoktoreos` outside `server/dash/` none reaches itself
  through the annotations of its fields (an `ast` scan of every class body, the strings of
  `Literal[...]` left out).
- The warnings of the serializer (`PydanticSerializationUnexpectedValue`): a dump returns
  what Python returns, but warns of nothing. The one dump of EOS that sets `warnings`
  turns them off (`server/eos.py`, `dump_json(response, by_alias=True, warnings=False)`).
- The recursion count of models, enum members and extension values in `repr` and `==`:
  CPython runs their Python `__repr__` and `__eq__` in frames of their own, which count
  against `sys.getrecursionlimit()` (1,000) and the C limit; the port counts one level
  for each, so a chain of models nested hundreds deep raises in Python and not here. EOS
  nests its models a few levels deep. Identity beyond the shared values above: an object
  that appears twice in Python is two values here (see "What Python decides by identity").
- An `AliasPath` item on an extension value (`PathItem.py_get_item` calls its
  `__getitem__`): the port finds no value there. EOS declares no `AliasPath`.
- An `AliasPath` of more than 1,000 items (`schema::MAX_ALIAS_PATH_ITEMS`): the model
  declaration raises `NotPortedError`, so that no input runs the lookup that deep. Python
  declares and validates 5,000 items (one `missing` for `{}`) and exits with a stack
  overflow (139) while it defines the class at 10,000. 1,000 items match Python (case
  `aliases/validate` model `DeepAlias`, test `tests/not_ported.rs`).
- The order of a set of values whose hash the crate does not compute (frozen models,
  extension values without `ExtObject::py_hash`): such items keep the order they were
  added in, after the hashed ones.
- The order of a set or frozenset that holds a NaN next to other items: CPython hashes a
  NaN by its address (`_Py_HashPointer`), so `frozenset([nan, 1.0])` iterates as
  `{1.0, nan}` or `{nan, 1.0}` depending on where the float object lies, also with
  `PYTHONHASHSEED=0`. The port hashes every NaN as 0, which gives one of the two orders.
  A set that holds one NaN alone, or no NaN, has its order (cases `containers/validate`
  "floats=[nan]" and "floats=[2.5, 1]"); `parity/test_stableorder.py` checks that no
  recorded set holds a NaN next to another item, and that the targets build sets of three
  or more constants from lists at run time (a set display of constants is a frozenset
  constant whose order the `.pyc` keeps from the process that wrote it). One field of EOS
  is a set of floats, `fitness_score` (`optimization/optimization.py:362`): a NaN score
  next to others has no fixed order in Python either.
- What Python decides by identity: a value that holds itself, and `[nan] == [nan]`, true
  in Python for the same object and false here (the targets use distinct NaN objects).
  A `Value`'s only identity is its address: the items and the `__dict__` values of one
  value at one address compare as one object (`n == n` with `x: float = nan` is true, as
  `py_eq(&n, &n)`; case `pydantic/features/equal_self`, without the shortcut of the
  container items call 11 fails, of the model's values call 0). A copy is a new value:
  `n == n.model_copy()` and `n == n.model_copy(deep=True)` are true in Python, whose
  copies share the NaN float object, and false here (calls 1, 2, pinned by the test).
  The same Python object at two places is two values here, and
  `model_copy` copies the whole tree whether `deep` is set or not, so a shallow copy that
  shares a mutable list with its original in Python shares nothing here.
- `model_copy()` without `deep`: Python copies `__dict__` with `copy.copy`, so the copy
  and the original hold the same value objects. After `c = s.model_copy()` and
  `c.windows.append(w)` (`add_window` of the EOS settings), `s.windows` holds `w` too, and
  `c.windows is s.windows`; `model_copy(deep=True)` shares nothing. The port cannot express
  the sharing: a `Value` owns its containers (`Value::List(Vec<Value>)`, `Value::Dict(Dict)`,
  `Value::Model(Box<ModelInstance>)`), `Clone` copies the tree, and a change goes through
  `&mut`, so no two places see one list. It would take containers behind a shared handle
  with interior mutability (`Arc<RwLock<...>>` for list, dict, set, model and mutable
  extension objects), so that a clone shares and a separate deep copy copies; `is` as
  `Arc::ptr_eq`; cycle handling in `repr` (`[...]`), comparison, hashing and the dumps
  ("Circular reference detected (id repeated)"); validation that keeps the input object
  where pydantic keeps it (`Any`, a model instance under `revalidate_instances="never"`)
  and builds a new one where it does; and a change of every crate that matches on the
  containers or changes them through `&mut Value` (`Value::List(` alone is matched at 105
  places in 21 files of `rust/crates`). Not approximated: `model_copy(deep=False)` is a deep
  copy, and a change made through the copy does not reach the original.
- Lone surrogates: Python keeps `"\ud800"` and `"\udfff"` in a `str` field as code points;
  `Value::Str` holds UTF-8 and cannot represent them, so such a Python input has no
  `Value`. In JSON input jiter reads a lone surrogate escape as pydantic-core does (case
  `json/validate`).
- Bounds that pydantic takes through a protocol the port does not carry, each refused
  with the one `NotPortedError` (`errors::NOT_PORTED`, message "not ported: ...", which
  no Python exception has; test `tests/not_ported.rs`):
  - an extension value as `gt`, `ge`, `lt`, `le` or `multiple_of` of any type, refused
    when the model is declared. Python converts, compares and divides by it through its
    numeric protocol: with `Decimal('2')`, `x: int = Field(multiple_of=...)` takes 2 and
    reports `multiple_of` (ctx 2) for 1, a float field the same with ctx 2.0, `x: Any`
    takes 2 and reports `multiple_of` (ctx "Decimal('2')") for 1, `x: Any =
    Field(gt=...)` reports `greater_than` for 0 and takes 3;
  - an extension value as the context of `ErrorKind::known_number`:
    `PydanticKnownError("greater_than", {"gt": Decimal("2")})` is "Input should be
    greater than 2" (a value that is no number keeps Python's own `TypeError`);
  - `multiple_of` on a str or bytes whose bound is a tuple, a list, a dict or bytes, at
    validation: `%` formats with a tuple's items and looks `%(key)s` up in a mapping, so
    `'1' % b'2'` and `'%s' % (2,)` report `multiple_of` and `'1' % (2,)` raises
    "Unable to apply constraint".
  An extension value as the input of `x: Any` with a number bound is no bound: it raises
  "Unable to apply constraint" as Python does for a type without the operator (a `Path`),
  also where its class has one in Python (a `Decimal` input).
  EOS declares one `multiple_of`, `multiple_of=900` on an int
  (`thermal/thermalsettings.py:257`; `git grep -n multiple_of src/akkudoktoreos`), no
  `Decimal` (`git grep -nE 'import decimal|from decimal|Decimal\(' src/akkudoktoreos`
  finds nothing) and no extension value as a bound.
- `ser_json_bytes` other than `utf8`, and enums with a `float` mix-in: `git grep -nE
  'ser_json_bytes|class \w+\(.*float.*\)' src/akkudoktoreos` finds neither.
- `to_lower` and `to_upper` of `StringConstraints` (`git grep -nE 'to_lower|to_upper'
  src/akkudoktoreos` finds nothing). The two `StringConstraints` of EOS outside
  `server/dash` are `devices/heatpump.py:26` (`strict`, `min_length` and
  `strip_whitespace`) and `thermal/thermalmodels.py:36–38` (`strict` and `min_length`,
  followed by `AfterValidator(_require_nonblank)`).
- Whether a validator function takes `info`, its `__qualname__` beyond the declared name
  and whether it is a method: pydantic writes them only into the function dict of a
  `PydanticInvalidForJsonSchema`, which only a plain validator raises. EOS declares no
  plain or wrap validator (`git grep -nE 'PlainValidator|WrapValidator|mode=.plain|mode=.wrap'
  src/akkudoktoreos` finds nothing); its field validators are before and after
  validators.
- What a wrap model validator reads of its data after the handler returned, on
  assignment. Python's handler assigns to the object the function holds, so
  `handler(data)` followed by `if data.n == 5: raise ValueError("five")`, assigning
  `n=5` from `n=0`, raises a `ValidationError` whose input is `B(n=5)`; the port hands
  the function an immutable `&Value` snapshot, which still reads `n=0` after the handler.
  Exposing the state after the handler would change the signature of `WrapFn`. EOS
  declares no wrap validator (the grep of the item above).
- Dict keys of JSON input with types other than str, int, float, bool, enums and
  literals.

**Outside the parity bar** (`/var/tmp/eos-common/BAR2.md`, from 2026-12-13): left as
they are, because only Python code builds their inputs, or no EOS model, schema or dump
shows them. A failing JSON key conversion (an int key past 4,300 digits, a key property
that raises) writes a text where Python raises. `RootModel` equality compares the
annotation with its metadata and `Literal` members by `==`, so `RootModel[Literal[True]]`
equals `RootModel[Literal[1]]`, where Python compares the stripped annotation and the
literal types. A before validator of a root gets no field name `root` and no outer data,
and assignment to a root does not run it (EOS's one root model, `PydanticDateTimeData`,
has an after validator only). `Dict::try_insert` compares a new key with an equal-hash key
twice, which only a key with its own `__eq__` notices. `ModelField::metadata` of
`StrictBool` (and the other `Strict*` aliases) lists no `Strict(strict=True)`; EOS reads no
field metadata and the JSON schema shows none. Two discriminated-union choices built from
one function with different titles are accepted where pydantic refuses the declaration as
"mapped to multiple choices". `model_validate_strings` and `TypeAdapter.validate_strings`
are not ported (no EOS call site). A serializer function tried as a union choice runs
again for the dump. The recorder's stability test does not look into folded tuple
constants of a set display.

## Device profiles (`eos-profile`)

`src/akkudoktoreos/devices/profile/`: `profilecurve.py`, `batteryprofileruntime.py`,
`batteryprofile.py`, `inverterprofile.py` and `profilestore.py`, one Rust module each. The
golden cases are `profile/runtime/*` (31 cases), `profile/models/*` (validation,
assignment, dumps and field descriptions of the ten models, the generic `ProfileDocument`)
and `profile/store/*` (the
registry functions and the scenarios of the store on disk). Targets:
`parity/targets/profileruntime.py`, `profilemodels.py`, `profilestore.py`.

### Documents and models

- The ten models are declared on `eos-pydantic` line by line, each with the `__module__`
  of its file, so `repr(cls)` is Python's; `ProfileBaseModel` is the configuration of
  `PydanticBaseModel` (`arbitrary_types_allowed`, `use_enum_values`,
  `validate_assignment`, the private `_uuid`) with `extra="forbid"`. `SettingsBaseModel`
  adds no field and no configuration. `ProfileEntry` is a plain `BaseModel`. Proved by
  `profile/models/describe` (the target and the replay use `describe_class` of
  `parity/targets/pydanticmodels.py` and its Rust counterpart, no copies of their own).
- `ProfileDocument(BaseModel, Generic[CompiledT])` is a class
  (`profilestore::profile_document`: no field, `BaseModel`'s configuration), and its
  parametrized classes are classes of their own, declared with `generic_of`:
  `ProfileDocument[BatteryProfile]` (`batteryprofile::profile_document_of_battery_profile`)
  and `ProfileDocument[InverterProfile]` in the modules where Python first writes them,
  `ProfileDocument[Any]` (`profilestore::profile_document_of_any`, the bound of
  `DocumentT`) in `profilestore`. `BatteryProfileSettings` and `InverterProfileSettings`
  derive from theirs. `profile/models/generic_class` records names, module, repr, origin,
  `issubclass` among them, a subclass `OwnDocument(ProfileDocument[BatteryProfile])` and
  the ten models; `generic_validate` that `model_validate` keeps an instance of a subclass
  (a settings document by `ProfileDocument[BatteryProfile]` and by `ProfileDocument`) and
  validates an instance of the origin or of another parametrization again, keeping its
  fields set (a battery document by `ProfileDocument[InverterProfile]` gives
  `ProfileDocument[InverterProfile]()` with the battery's fields set); `generic_equal`
  that `==` compares the generic origin (`ProfileDocument() == ProfileDocument[Any]()`)
  but not a subclass (`OwnDocument()`, a settings document). `ProfileBaseModel`,
  `SettingsBaseModel` and `PydanticBaseModel` are no classes here, only configuration:
  `issubclass` against them is not declared (`PydanticBaseModel` belongs to
  `eos-coremodel`).
- `_uuid` (`PydanticBaseModel`, `PrivateAttr(default_factory=lambda: str(uuid.uuid4()))`)
  is random per instance in the reference; every instance here holds
  `00000000-0000-4000-8000-000000000000` (`declare::UUID_PLACEHOLDER`). The identity per
  instance belongs to the core model mixin (`eos-coremodel`, in progress). Until then
  this differs, measured with pydantic 2.14.4: two validations of the same document
  compare **unequal** in Python (`==` of `BaseModel` compares the private attributes;
  their nested models too) and **equal** here (`eos_pydantic::value::model_eq`), and
  `hash()` (`hash(_uuid)`) differs between them in Python. `model_copy()` and `copy.deepcopy` keep the UUID, so a
  copy compares equal in both. No case records a UUID; the store does not compare
  documents.
- The algorithms read a validated document through a typed view (`BatteryDocument`,
  `EfficiencyCurveDocument`, the inverter readers). With `use_enum_values` a validated
  enum field holds a str, a default holds the member: the views accept both.
- Validators run in declaration order, a field validator of two fields
  (`strictly_increasing`) before the one of one (`soc_in_range`). `profile/models/validate`
  (breaking `soc_in_range` fails 8 of its calls).

### Curves and the battery runtime

- `min(range(n), key=...)` is the first strict minimum: equal distances take the lower
  breakpoint, a NaN distance never wins (`reference_curve_lookup_each`,
  `lookup_efficiency_each`, 12 calls fail with `<=`).
- `PrecomputedCurve.lookup` with nearest interpolation is `bisect_left` of the midpoints;
  `bisect_right` fails 14 calls (`lookup`, `battery_profile_each`). A NaN query of a
  **linear** curve reads `slopes[len(slopes)]` and raises `IndexError: tuple index out of
  range` (`lookup`); `bisect` and Python's negative indexes are ported as such.
- `round()` of the limit map raises `ValueError` for NaN and `OverflowError` for infinity,
  a zero step `ZeroDivisionError`; the grid index is checked on axis 0 before axis 1 with
  numpy's message (`lookup_limit`). `lookup_many` checks every temperature index before
  any SOC index (`lookup_many` "grid smaller than counts"); `rint().astype(int64)` gives
  `i64::MIN` for NaN, infinity and values beyond 64 bits; `np.clip(i, 0, n - 1)` takes the
  maximum first, so `n = 0` gives `-1`.
- The rounded indexes of `lookup` are Python ints: numpy converts both indexes of
  `grid[ti, si]` before it checks a bound, `2**63 <= i < 2**64` raises `OverflowError:
  Python int too large to convert to C long` (also after a temperature index beyond the
  grid), other ints beyond 64 bits the `IndexError` `only integers, slices ...`
  (`lookup_limit` "... index of 2**63 ..."; the latter needs counts beyond 64 bits, which
  the `i64` counts here cannot hold, and is tested in `rounded_indexes_beyond_64_bits`).
  In `lookup_many` the clip bound `n - 1` of a count of `-2**63` is no int64:
  `OverflowError` for the temperature count before the SOC count, also for empty arrays
  (`lookup_many` "... count of -2**63").
- `reference_limit_lookup` touches the axes only where Python does: the cutoffs first,
  then `temps[0]`/`temps[-1]` in the branch of `reject` (the SOC ends only once the
  temperature is inside), then the algorithm: `min()` of an empty axis is `ValueError:
  min() iterable argument is empty` (nearest), `in` of an empty axis is `None` (none),
  `_bracket` reads `axis[0]` (`IndexError`). Validation never gives an empty axis; the
  case `reference_limit_lookup_axes` replaces the axes of a validated document (reading
  both ends of both axes first fails 21 of its 72 calls).
- The grids of `precompute_limit_maps` are read-only (`setflags(write=False)`: compiled
  profiles are cached and shared); a map built from its fields keeps the caller's
  writeable array. `LimitGrid` holds the mark and gives no mutable access while it is
  set: `set` is `ValueError: assignment destination is read-only`, checked before the
  indexes (`precompute_limit_maps_grid_write`, `lookup_limit_grid_write`). The replays
  take the mark from the value (`map_form`), so a writeable compiled grid fails
  `precompute_limit_maps` and `compile_battery_profile`.
- A NaN cell of the grid gives `fill` (`battery_profile_each`, 9 calls).
- `min(temps[0], charge_below, discharge_below)` is folded from the left with
  `py::min` in the order of the source: with a NaN the order decides
  (`precompute_limit_maps` "NaN first temperature True", "NaN cutoffs True").
- `np.arange` of floats is ported in `batteryprofileruntime.rs` (it is not in
  `eos-numeric`): length `ceil((stop - start) / step)`, `arange: cannot compute length`
  for NaN, `Maximum allowed size exceeded` beyond `npy_intp`, one element for a quotient
  that underflows to `+0.0` from a nonzero span (`precompute_limit_maps` "arange
  underflow False": temperatures `[-5e-324, NaN, -5e307]`, `t_step=1e308`,
  `s_step=50`, a charge grid of one row `[[0.1, 0.2, 0.3]]`; without the correction
  that call fails); elements `start + i * delta` with
  `delta = (start + step) - start`, not `step` (`battery_profile_each`, 18 calls fail
  with `step`).
- Validation accepts NaN axes and cutoffs and infinite cutoffs; the reference then fails
  in `np.arange` (`precompute_limit_maps`), and so does the port.

### The text and the files of the store

- `save` writes `PydanticBaseModel.model_dump_json(indent=2)`: `json.dumps` of
  `model_dump()`, not pydantic's serializer. `pyjson.rs` ports `json.dumps` with
  `ensure_ascii` (lowercase `ä`, surrogate pairs), `NaN`/`Infinity`, float `repr`,
  the separators of an indent and no newline at the end. `scenario` "bytes of saved
  documents" (uppercase hex fails it). `model_dump_json_text` records `json.dumps(...,
  default=str)` directly: a key of an int enum is its int (`{"7": false}`), of a str enum
  its value, of a plain enum `TypeError`; `' ' * indent` is computed before anything is
  encoded, so an indent beyond `isize::MAX` is `OverflowError: cannot fit 'int' into an
  index-sized integer` also for a scalar. An indentation beyond `MEMORY_BOUND` bytes is
  `Error::Undefined` (Python's `MemoryError` depends on the machine). An int of more
  than 4300 digits, the sign not counted, is `ValueError: Exceeds the limit (4300 digits)
  for integer string conversion; use sys.set_int_max_str_digits() to increase the limit`
  as an item and as a key, plain or of an int enum, where the encoder reaches it
  (`dump_json_power_of_ten`: 10**4299 encoded, 10**4300 and 10**5000 refused; the
  recorder runs with the default limit, its environment holding only the pinned
  settings, so no `PYTHONINTMAXSTRDIGITS`). The encoder keeps
  its open containers on a stack of its own, not the call stack (the recursive encoder
  overflowed the stack of a test thread at 5000), and stops at 9998 nested lists and
  dicts: the 9999th is `RecursionError: maximum recursion depth exceeded while encoding
  a JSON object`, the text of the C encoder for lists and dicts alike (unit test
  `nesting_takes_no_stack`, with the literal depths 9998 and 9999). 9998 is the bound of
  CPython 3.13 measured with `json.dumps` called from the top level of a module. CPython's
  own bound is the C recursion limit, of which the frames of the caller take their
  share, so in Python a caller deeper in the stack meets `RecursionError` earlier; the
  port's bound does not move. No case records it: a recording would measure the stack
  of the recorder.
- No public function panics for an argument its type can hold: the indexes of the crate
  follow a length check or a checked read (`py_item`), counts are `i128` or checked, and
  allocations pass `MEMORY_BOUND` first (an audit of `repeat`, `with_capacity`, indexing,
  `unwrap`/`expect` and the arithmetic on arguments after the fixes of the review).
- The file is a `mkstemp` file `.{name}.json.XXXXXXXX.tmp` of mode 0o600, written, synced
  and moved with `os.replace` (`read` records mode 384). Its error names the temporary
  file ("a read-only kind folder"). `mkstemp` makes the folder absolute first with
  `os.path.abspath` (lexical: `normpath` of the working directory joined, `..` collapsed,
  no symlink resolved), so with a relative data folder the temporary file and its error
  are absolute while the other paths stay relative ("a relative data folder"; joining the
  name to the relative folder fails it). It tries `tempfile.TMP_MAX` names, 20 in Python
  3.13, not `os.TMP_MAX` (the unit test `mkstemp_tries_tmp_max_names`).
- `os.replace` puts the file in place of a symbolic link at the path; the target of the
  link is not written, and a dangling link is replaced too ("saving over a symbolic
  link"; copying the temporary file onto the path and unlinking it fails it). Errors of
  `write`, `flush` and `os.fsync` act on a file descriptor and name no file (`[Errno 5]
  Input/output error`); the temporary file is removed and the file keeps its text ("a
  failing sync"). The reference scenario patches `os.fsync`; here `ProfileStore::with_sync`
  replaces `pyos::fsync` (`File::sync_all`). Leaving out the sync, or naming the file in
  its error, fails the scenario.
- `read_text` decodes strictly: the spans of `UnicodeDecodeError` follow CPython's
  decoder (a start byte, the valid bytes before an invalid continuation byte, the rest
  of the data at a cut-off sequence); a byte order mark stays U+FEFF and fails the JSON;
  `\r\n` and `\r` become `\n`, which shows in the position and the text of a syntax
  error ("files of other origin": `crsyntax`, `crlfsyntax`, `truncated`, `badstart`,
  `twobytes`, `bom`, `latin`). At the end of the data the valid bytes are the rest, so
  either count gives the same span there.
- `OSError` messages are `[Errno N] strerror: 'path'`, the class by `errno`; `strerror`
  is the C library's, as Rust's `io::Error` shows it without ` (os error N)`.
  `Path.mkdir(parents=True, exist_ok=True)` raises unless the path is a directory
  afterwards ("directories that cannot be written", "a kind folder that is a file").
  `Path.exists`, `is_file` and `is_dir` (Python 3.13, `pathlib._abc.PathBase`) are false
  only for the `errno`s pathlib ignores (`ENOENT`, `ENOTDIR`, `EBADF`, `ELOOP`) and for
  the `ValueError` of a NUL byte; every other error is raised with Python's text. So a
  user folder without search permission raises `PermissionError` naming
  `<user>/<name>.json` from `path`, `load`, `get`, `delete` and the delegates, even where
  a packaged profile of that name exists, instead of taking the packaged one ("a user
  folder without search permission"; `fs::metadata(..).is_ok()` fails it). `glob`
  ignores the errors of scanning, so `list_profiles` of a folder that cannot be read
  lists the packaged profiles, while a folder that can be read but not searched raises
  from `is_file` of the first match. `Path.mkdir(exist_ok=True)` raises the error of its
  `is_dir` check where that fails, `unlink(missing_ok=True)` of the temporary file of a
  failed save raises every error but `FileNotFoundError`. Deleting `a.json` below a
  file raises `NotADirectoryError` from `unlink` (`ENOTDIR` is ignored by `exists`).
- Paths are `Path`s in the reference: `load_file`, `from_json_file` and the folders of the
  store (`user_dir`, `package_dir` from the data folder and the package root of the
  configuration) are normalized as `PurePosixPath` writes them (`pyos::pure_path`: empty
  and `.` parts and trailing slashes dropped, `..` kept, `''` is `.`), so `a.json/`
  reads the file and errors name `x/missing` for `./x//missing/` ("explicit paths", "a
  relative data folder"). A NUL byte is the `ValueError` of the call that meets it:
  `embedded null byte` of `open`, `mkdir: embedded null character in path` (likewise
  `stat`, `unlink`, `open` of `mkstemp`, `replace: ... in src`/`dst`); `exists` and
  `is_file` are false for it ("a data folder with a NUL byte").
- The functions of `pyos` that stand for methods of `Path` (`exists`, `is_file`,
  `is_dir`, `stat`, `read_text`, `mkdir_parents`, `unlink`) take their path as `Path()`
  does (`pure_path`): `a.json/` and `a.json/.` are the file `a.json`, the empty path is
  `.`, and errors name the normalized path; `mkdir_parents` goes up through the parents
  of the normalized path, `.` for a single relative part ("paths as pathlib takes them").
  `mkstemp` and `replace` are functions of `os` and take theirs as written.
- `Path.mkdir(parents=True)` recurses once per missing parent, so in Python a path with
  about 1000 missing parts (the recursion limit, less the frames of the caller) raises
  `RecursionError: maximum recursion depth exceeded` (1100 missing `x` parts under a
  read-only folder, in the review). `mkdir_parents` recurses too, with no such limit:
  there it is the `OSError` of the first `mkdir` that fails (`PermissionError` of that
  read-only folder). Its depth is bounded by the length of a path the system takes
  (`PATH_MAX`, 4096 bytes, at most 2048 parts; a longer path is `ENAMETOOLONG` at once).
  Not recorded: the threshold depends on the stack of the caller.
- File names are bytes: the listing keeps an entry's name as the system gives it,
  matches `*.json` on the bytes and checks `is_file` before the name, so a name that is
  no UTF-8 (`\xff.json`) is skipped in a readable folder and raises the
  `PermissionError` of `is_file` in one without search permission, as `glob` gives
  Python the name with surrogates. Errors write a name as `repr(os.fsdecode(name))`:
  every byte that is no UTF-8 as `\udcXX`, with Python's choice of quotes ("file names
  that are no UTF-8", "a name that is no UTF-8 in a folder without search permission").
- Profile names: `[A-Za-z0-9][A-Za-z0-9._-]{0,99}` with `fullmatch` (`a\n` is invalid,
  100 characters valid, 101 not), `schema` reserved, `Schema` valid ("names"). Kinds:
  `^[a-z][a-z0-9]*$` with `match`, whose `$` accepts one final `\n`, so `battery\n` is a
  valid kind (`validated_kind`). A `KeyError`'s `str()` is the `repr` of its message
  (`profile_type`).
- A member of a str enum is a `str`: `_validated_kind` matches its value and returns the
  member, which the registry keeps as its key (`validated_kind_member`, `register_subclass`
  "member of a str enum"). Keys of the same text are one dict key: registering the same
  class again keeps the first key, and "already used" formats the *new* kind, which is
  `CurveInterpolation.LINEAR` for a member of a `(str, Enum)` (`register_subclass_sequence`).
  The invalid kind names the class by `__name__`, "already used" by `__qualname__`
  (`register_subclass` "nested class, ..."); `ProfileClass::new` takes `__name__` from the
  last part of the qualified name, as a nested `class` statement gives it.
- The cache keys a compiled profile by type, file and the options with the defaults of
  `compile_profile` filled in and sorted (`options_key`); a cached profile is reused while
  the file keeps `st_mtime_ns` **and** `st_size`. A rewrite of the same size and time is
  not noticed ("cache": `same_as` after "other two"); dropping the size fails "cache".
  `get(self=...)` is Python's own `TypeError` of the call, an unknown option is the
  `TypeError` of `compile_profile` after the file was found. `compile_profile(self=...)`
  of either document is `TypeError: BatteryProfileSettings.compile_profile() got multiple
  values for argument 'self'` (`InverterProfileSettings` likewise), before the check of
  unknown options (`compile_profile_battery`, `compile_profile_inverter` "self ...").
- `ProfileDocument.compile_profile`, which a class inherits unless it overrides it, is
  `ProfileClass::inherited_compile_profile`: `NotImplementedError: <__name__> does not
  implement compile_profile` for any options (`ProfileDocument[BatteryProfile]` for the
  parametrized base, `Inner` for `Outer.Inner`), `TypeError:
  ProfileDocument.compile_profile() got multiple values for argument 'self'` for an
  option `self` (`inherited_compile_profile`, `defined_compile_profile`). The two
  profile types of the package override it and compile through
  `DocumentType::compile_profile`; the store compiles only those.

### Not ported, or ported differently

- Logging: the reference logs `Saved ...`/`Deleted ...` with loguru; `save` and `delete`
  return the message with the path (`Logged`). The scenarios compare it.
- The store is not a singleton and reads no configuration: `ProfileStore::new` takes the
  data folder and the package root; the delegates of `BatteryProfileSettings` that call
  `get_profile_store()` are methods of the store (`save_profile`, `load_profile`,
  `from_profile_name`, `from_json_file`).
- The recent checks, `cachebox.TTLCache(256, 1.0)` of cachebox 6.2.11, are a
  `ttlcache::TtlCache`, ported from the sources of the tag `v6.2.11`
  (`src/policies/ttlpolicy.rs`, `src/policies/wrapped.rs`): a queue in the order of
  insertion; an entry expires at its insertion plus the time to live (`expires_at <=
  now`), and `get` checks that and changes nothing. An insert first drops only the
  expired entries at the front, up to the first live one (`TTLPolicy::expire`), so
  expired entries behind a live front stay and count in `len`. A key still in the queue,
  live or expired, keeps its place and gets the new value and time to live
  (`Occupied::replace`); a new key drops the front entry while the cache is full, live or
  not (`TTLPolicy::evict`), and goes last. Recorded on `cachebox.TTLCache` itself
  (`ttl_cache`): the sequence of the review (keys 0 to 255, 0 renewed after 0.55 s, key
  256 after 0.6 s more drops the renewed 0 while the expired 1 to 255 stay), expired
  entries renewed in their place behind a renewed front, and a second insert that renews
  where a get does not. In the store the queue order is the order of expiry as long as
  calls of `get` do not overlap (it inserts after a miss only, and a miss leaves no
  expired entry behind a live one); overlapping calls renew a live entry and reach the
  rest (the overlap of the review). The age is an input: `ProfileStore::with_clock`
  replaces `Instant::now`, and the scenario step `wait` sleeps in the reference and moves
  the clock here. Recorded through the store: an edit right after a read is not seen, a
  hit after 0.4 s does not renew the check, a rewrite of the same size one nanosecond
  later is compiled 1.1 s after the check, the same size and time keep the cached profile
  after the check expired ("recent checks"); 257 keys drop the first, and its check again
  drops the second ("eviction of recent checks", with a time to live of 3600 s:
  `ProfileStore::with_recheck_interval`, the step `recent_ttl`, so that no check expires
  while the cache fills).
- The reference ages by real time, the port by the waits of a sequence, so a recording
  must not depend on the load of the machine. The recorder refuses waits that bring an
  age within 0.25 s below or 0.05 s above the time to live (`_check_waits`); it takes
  `time.monotonic()` around every step, and runs a sequence again on fresh state when a
  check the waits keep live was read 0.95 s or more after the start of the step that
  made it (`_check_timeline`); after 5 such attempts it fails and says the machine was
  too busy. An expired check needs no measurement: real time between two steps is never
  shorter than the waits between them (`parity/test_ttlguard.py`). The reference ages by the wall clock
  (`SystemTime`), so a jump of the system clock expires its entries early or late; the
  port ages by a monotonic clock.
- Windows: the retries of sharing violations (`_retry_sharing_violation`) are not ported;
  on Linux a `PermissionError` is final there too.
- `lookup_many` is ported for one-dimensional arrays of equal length
  (`Error::Undefined` otherwise); numpy would broadcast other shapes.
- Compile options are floats (`(String, f64)`); the reference accepts any hashable value.
- Arrays above `MEMORY_BOUND` (2^35 bytes) are `Error::Undefined`, where Python raises
  `MemoryError` or not by its machine.
- `PydanticBaseModel.model_dump_json` is composed here from `eos-pydantic`'s
  `model_dump` and `pyjson::dumps` (the mixin belongs to `eos-coremodel`, which this
  crate does not have).

### On `eos-pydantic` part 2

- Gone: the `json_mode` dumps of the document with an infinite voltage and a NaN cutoff
  (`profile/models/dump` "BatteryProfileSettings infinite", indent `None` and 2) were
  skipped because `model_dump(mode="json")` turned NaN and ±inf into `None`; part 2 keeps
  them as pydantic does, and both are compared in full. The test helpers are again
  `eos-pydantic/tests/common` as it is (`model_construct` returns a `Result`, each
  observation of an outcome on its own, as `parity/pydanticcodec.py` records it), and
  `describe` is the shared one on both sides. `ProfileDocument` is declared as the generic
  class it is (above).
- Kept: the unit test `nesting_takes_no_stack` leaks the list of 9999 levels it builds
  (`std::mem::forget`), because dropping a `Value` still recurses on the Rust stack
  (clone, eq and repr no longer do). With a drop in its place the test passed on the
  2 MiB stack of its thread in a debug build; the leak keeps it independent of how much
  stack a drop takes.
- The UUID per instance (`declare::UUID_PLACEHOLDER`) waits for `eos-coremodel`, not
  for `eos-pydantic`.

## Device settings (`eos-devsettings`)

Rules found while porting `devices/settings/` (base settings and grid, batteries,
inverters, heat sources, home appliances, former settings) and the configuration models
of `devices/heatpump.py`. Cases are named with their folder under `parity/golden/`.
The models are declared on `eos-pydantic`; the rules of that crate (see its section)
apply.

### What is an argument

- **The profile store** (`devices/profile/profilestore.py:get_profile_store`, which reads
  `get_config()`) is a `profile::BatteryProfileStore` or `profile::InverterProfileStore`
  that the caller hands to `batteries_common_settings`, `inverter_common_settings`
  (their computed fields read it) and to `BatteryDevice` / `InverterDevice` (their
  methods). The compiled profiles and curves are traits (`profile::BatteryProfile`,
  `profile::Curve`, `profile::CurveFactory`), as Python reads them by duck typing (the
  targets hand the settings stub stores and stub limit maps). `profileadapter` puts
  `eos-profile` behind them: `PrecomputedCurve` and `PrecomputedEfficiencyCurve` are
  `Curve`s, its compiled `BatteryProfile` is a `profile::BatteryProfile`, its
  `InverterProfile` converts to `profile::InverterProfile` (each curve behind an
  `Arc<dyn Curve>`, which `dataclasses.replace` of the adjustment and the stub curves of
  the cases need), `PrecomputedCurveFactory` is `from_points` with its defaults (linear,
  clamped), and `EosProfileStore` over an `eos_profile::profilestore::ProfileStore` is
  both stores (the caller reads the folders of the configuration). The lookups can raise
  as in Python: `Curve::lookup`, `BatteryProfile::max_charge_crate`, `max_discharge_crate`,
  `charge_efficiency_at` and `discharge_efficiency_at` return
  `Result<Option<f64>, ProfileError>` with the class and text of the exception.
- **Errors of `eos-profile`** become a `ProfileError` by `profileadapter::profile_error`:
  a Python exception keeps its class, pydantic's error is `ValidationError`, an exception
  of a validator keeps the class it was raised with (`PyException::class_name` of
  `eos-profile` folds an unknown one into `Exception`, which `except (OSError,
  ValueError)` would not catch for a `UnicodeDecodeError`), and `Error::Undefined` (a
  state outside parity: an allocation beyond the machine, a value no validated document
  holds) is the class `Undefined`, which no `except` of the settings catches. The store
  clones a compiled battery profile out of the shared `Arc<Compiled>` (the settings never
  compare profiles by identity). No recorded case reads a real store, as the targets hand
  the settings stub stores; `tests/profile_store.rs` compares the adapters with
  `eos-profile` read directly over the packaged profiles.
- **The test profiles** are built from the cases `devsettings/battery/stub_profiles` and
  `devsettings/inverter/stub_profiles` as the targets build them: real curves of
  `eos-profile` (`PrecomputedCurve.from_points`, `PrecomputedEfficiencyCurve`), with the
  stubs of the targets kept where the targets use stubs: `StubLimitMap` of the battery
  target (101 values per map, a lookup that may raise), `RaisingCurve` of the inverter
  target, and `StubProfileStore` of both.
- **The measurements** (`core/coreabc.py:get_measurement`) are a
  `devicemeasurement::MeasurementSource`, read synchronously (Python awaits them).
- **The heat pump preset catalog** (`devices/heatpump.py:get_heat_pump_preset`, which
  reads the packaged JSON files) is a `heatpump::HeatPumpPresets`
  (`devsettings/heatsource/catalog` holds the data of the stub).
- **The current device settings** of `formersettings.py` (`DevicesCommonSettings` of
  `devices/devices.py`) are a `formersettings::CurrentDevices`, and
  `uses_direct_marketing` takes `current.direct_marketing_enabled`.
- **Logs.** What Python logs with `logger.error` and `logger.warning` while resolving is
  appended to `errors` and `warnings` vectors (`devsettings/inverter/resolve_operating_parameters_or_defaults`
  "... report=True", the battery cases of the same name); the warning of
  `HeatSourceSettings.drop_retired_fields` goes to a `WarningSink` given to the class
  (`devsettings/heatsource/drop_retired_fields` "one", "all", "order"). Debug logs are
  not ported.

### Python semantics

| Python | Rust form | What to know | Case |
|---|---|---|---|
| An exception of a profile lookup: `PrecomputedCurve.lookup(nan)` of a linear curve (`bisect_right` gives the end, `slopes[len(slopes)]`), `int()`/`round()` of a NaN or infinite SoC in a limit map that holds the temperature | the `ProfileError` of the lookup, through `resolve_battery_parameters`, `resolve_battery_power_curves`, `_curve_over_max_power`, `_curve_value` and the methods | `IndexError("tuple index out of range")`, `ValueError("cannot convert float NaN to integer")`, `OverflowError("cannot convert float infinity to integer")` go through every `except ValueError` that does not enclose the lookup; `_curve_value` raises `ValueError("Curve has no value at inf.")` for a rejecting curve. An `except ValueError` that encloses the lookup catches its subclasses too (`UnicodeError` of a limit map or curve): `BatteryError::is_value_error` and `InverterError::is_value_error` check the class against `profile::VALUE_ERROR_CLASSES`. | `devsettings/battery/lookup_failure` and `devsettings/inverter/lookup_failure` (a limit map and a derating curve that raise `UnicodeError("decode failure")`); `devsettings/battery/resolve_battery_parameters` "nan soc lfp-10k", "inf soc lfp-10k", "-inf soc lfp-10k", "nan charge power lfp-10k" and the other profiles; `devsettings/battery/resolve_operating_parameters`, `resolve_operating_parameters_or_defaults`, `resolve_power_curves` "lfp-10k nan soc" ...; `devsettings/inverter/curve_over_max_power` "... xnan"; `devsettings/inverter/resolve_inverter_parameters` "hybrid-10k {'temperature_degC': nan} allow=False", "reject {'temperature_degC': inf} allow=False" |
| `nominal_capacity_wh` of any size (`int` of the adjustment, `round()` of a profile capacity) | `eos_pydantic::value::Int` through the resolution (`resolve_nominal_capacity_wh`, `BatteryOperatingParameters::capacity_wh`, the `capacity_wh` arguments) | The int is kept; a float of it is taken where Python mixes it with a float (`limit * capacity_wh`, `power_w / capacity_wh`, `float(p.capacity_wh)` of `to_storage_params`): `batteryresolution::int_to_float`, `OverflowError("int too large to convert to float")` above the largest float, which no `except ValueError` catches (it fails the dump of an `effective_*` field as well). `round()` of a finite profile capacity beyond 64 bits is the float itself as an int. | `devsettings/battery/big_capacity` "lfp-10k resolve_operating_parameters adjusted 2**63", "... adjusted 10**40", "... adjusted 10**340", "capacity-1e300 dump", "capacity-max to_storage_params" and the other calls |
| `uuid.uuid4()` as the private `_uuid` of `SettingsBaseModel` | a random version-4 UUID from `/dev/urandom` (`common::instance_uuid`) | `BaseModel.__eq__` compares private attributes, so a factory-built model field equals its default only when the two drew the same UUID (a chance of 2^-122), and `exclude_defaults` keeps it. A fixed `_uuid` drops it. If the random source cannot be read, the private-attribute factory raises Python's `OSError` (`ModelBuilder::try_private_attr`), and so the validation or `model_construct` that creates the instance. | `devsettings/battery/dump` "BatteriesCommonSettings defaults {'exclude_defaults': True}", `devsettings/inverter/dump` "InverterCommonSettings defaults {...}" |
| `device_default_id()`: ten `secrets.choice` draws from `ascii_letters + digits` | `device_default_id_from(random_byte)`, `device_default_id()` | Each draw takes the top 6 bits of one `os.urandom(1)` byte and rejects 62 and 63 (bytes 248–255). The draws from given bytes are compared, the shape of real ids, and the `OSError` of a failing random source, which the default factory raises (`Field::try_factory`) out of `model_validate` and `model_construct` as Python's does. | `devsettings/base/device_default_id_bytes` "byte 128", "rejected", "exhausted"; `devsettings/base/device_default_id_shape` "200 ids" |
| `f"{INVERTER_FALLBACK_NOMINAL_POWER_W:g}"` in messages | the constants `"10000"` and `"1"` | `:g` drops `.0`. | `devsettings/inverter/resolve_operating_parameters_or_defaults` "main broken doc #0 None report=True" |
| `<= 0.0` of a derated power (`inverterresolution.py`) | the same comparison | `-0.0 <= 0.0` holds: a profile derated to `-0.0` is refused like 0. | `devsettings/inverter/resolve_inverter_parameters` "negative-zero doc #0 {'temperature_degC': -20.0} allow=True" (with `allow_zero_power=True`, the derated `-0.0` becomes `0.0` on both sides; the effective helpers resolve with zero power disallowed) |
| `allow_zero_power` of `resolve_inverter_parameters` | the same flag (`inverterresolution::resolve_inverter_parameters`) | A profile derated to 0 at the operating temperature resolves only with it. `resolve_operating_parameters_or_defaults` passes `True`; `resolve_operating_parameters` and the effective helpers (`_effective_parameters`, `invertersettings::effective_parameters`) resolve with zero power disallowed. | `devsettings/inverter/resolve_inverter_parameters` "overheated doc #0 {'temperature_degC': 55.5} allow=True" |
| `len(set(coordinates)) != len(coordinates)` (`HeatPumpProfile`) | pairwise `==` of the floats | `-0.0` and `0.0` are one value, as in a set. | `devsettings/heatsource/validate` "HeatPumpProfile python duplicate cop" |
| `sorted(points, key=...)` (`HeatPumpProfile`) | a stable sort with `partial_cmp` | The operating points of one slice are compared in thermal-power order, not input order. Ties cannot arise: thermal power is positive and duplicate coordinates are refused before. | `devsettings/heatsource/validate` "HeatPumpProfile python operating map" (4000 W listed before 2000 W) |
| `validate_home_appliance_load_definition` | the checks in the order of the reference | The first failing check gives the message: NaN before a negative value and the other way round. | `devsettings/homeappliance/validate_home_appliance_load_definition` "nan before negative", "negative before nan" |
| `except (OSError, ValueError)` around the profile store (`_load_battery_profile`, `_load_inverter_profile`, `check_profile`, `resolve_operating_parameters_or_defaults`) | `ProfileError::is_os_error`, `is_value_error`: the class names of each family (`profile::OS_ERROR_CLASSES`, the subclasses `eos-profile`'s `pyos.rs` raises by `errno` and `ConnectionError`; `profile::VALUE_ERROR_CLASSES`) | The concrete class is kept in the error (`TimeoutError`, not `Exception`). | `devsettings/battery/resolve_operating_parameters` "battery timeout", "battery blocking", "battery interrupted", "battery connection-reset", "battery process-lookup", "battery unicode"; the same profiles in `check_profile` and `resolve_operating_parameters_or_defaults` of both device types |
| `str.strip()` of the identifiers (`heatsourcesettings.py`) | `common::is_blank`, Unicode white space as `str.isspace()` | | `devsettings/heatsource/assign` "HeatSourceSettings device_id='  '" |
| `adjustment.setdefault(target, value) != value` (`convert_former_device`) | `!=` (`try_py_eq`) for a value that was present; for an inserted one, unequal only for a bare NaN | `setdefault` returns the value itself, and Python compares the items of a container by identity first: a list holding NaN equals itself, a bare NaN does not and contradicts itself. Two curves nested deeper than Python's recursion limit raise its `RecursionError` "maximum recursion depth exceeded in comparison": called directly from a script, 9,999 levels compare and 10,000 raise (`tests/golden_former.rs` `convert_former_source_adjustment_depth_boundary`); the recorded depths stay clear of that boundary. | `devsettings/former/convert_former_device` "battery nan", "inverter nan curve", "inverter nan curve present"; `devsettings/former/convert_former_source` "inverter curve nan", "inverter curve nested nan"; `devsettings/former/convert_former_source_adjustment_depth` "depth 200" to "depth 20000" |
| `dict(x)` of a profile adjustment or a grid connection | `py_dict`, with the messages of CPython | A text gives "dictionary update sequence element #0 has length 1; 2 is required", an int "'int' object is not iterable", an item that is no sequence "cannot convert ...", an unhashable key "unhashable type: 'list'". A falsy value is `{}` (`or {}`). | `devsettings/former/convert_former_device` "adjustment text", "adjustment int", "adjustment item int", "adjustment item short", "adjustment unhashable", "adjustment zero"; `devsettings/former/move_former_import_limit` "grid pairs", "grid zero" |
| `float(limit)` of a former import limit | `py_float`: `pystr::float` for a text, `OverflowError` for an int beyond a float | | `devsettings/former/move_former_import_limit` "limit text", "limit bad text", "limit list", "limit huge int" |
| `min(limits)` | the first value that no later one undercuts | | `devsettings/former/move_former_import_limit` "limits equal", "limits tiny" |
| `moved is not result`, `devices[group] is value` | a `changed` flag, `None` for the same object | Python returns the given object when nothing changed; the cases record `result is given`. | `devsettings/former/convert_client_devices` "nothing former", `devsettings/former/convert_client_value` "batteries unchanged" |
| `FORMER_FIELDS.keys() & devices.keys()` | `former_groups`: the keys of the smaller view (the right one when both are as long) that the other holds, added to `pyset::StrSet` (copied from `eos-settings`, `keep/settings-29b788f`) and iterated in its order | The order of a set of str with `PYTHONHASHSEED=0`; it decides which error comes first when several collections fail, and depends on the keys and on the order of `devices` only (two of the names share a slot of the table, so the one added first comes first). | `devsettings/former/convert_former_source` and `devsettings/former/convert_client_devices` "failing inverters electric_vehicles", "failing x inverters electric_vehicles y" and the other orders of two and three failing collections; "all groups" |
| `np.unique(arr)` of the rate validators | `numpyarray::unique` over `numpysort::sort`, a lane-by-lane emulation of the AVX2 float64 quicksort of x86-simd-sort in numpy 2.4.6 (sorting networks up to 64 elements, the vector partition, the pivot selection, libstdc++'s `std::sort` as its fallback) | `np.unique` keeps the first of the equal values of the sorted array. `0.0 == -0.0`, and `vminpd`/`vmaxpd` return their second operand for equal values, so which zero stays depends on the positions and the length. numpy picks the kernel by the CPU: the reference is recorded on an `X86_V3` (AVX2) machine; an AVX-512 machine or another architecture can keep the other zero, in Python too. The `std::sort` fallback (after `2·log2(n)` levels) is reached by the recorded "fallback 384", whose pivot samples hold the largest remaining value in every partition (144 elements end in the fallback); it was also compared with libstdc++ (GCC 15) on 6000 arrays outside the suite. | `devsettings/battery/np_sort_unique` (329 arrays of 2 to 1100 elements, "fallback 384" among them), `devsettings/battery/validate` "BatteriesCommonSettings python charge_rates signed zeros (0.0015907543070319274, 0.0, 1.0, 0.8550050755441595, -0.0)" and the other permutations |
| `np.ndarray` returned by `validate_and_sort_charge_rates` (`charge_rates`) | `numpyprint::NdArrayObject`, an extension object of `eos-pydantic` with `repr(arr)` and `str(arr)` of numpy 2.4's `arrayprint.py` (`numpyprint::array_repr`, `array_str`) | pydantic's lax list validation iterates the array, the strict one refuses it with `list_type` and the array as input: "Input should be a valid list" from `model_validate`, "... valid array" from `model_validate_json`, `input_value=array([0. , 0.1, ...])` in the text, `str(arr)` (`[0.  0.1 ...]`) in `json()`. The print options are numpy's defaults (`floatmode='maxprec'`, precision 8, `linewidth=75`, summary beyond 1,000 items with three at each end and `shape=(n,)`): the shortest digits of each float, rounded half to even at the eighth digit after the point; of two equally short digits equally near the float numpy takes the even one and Rust's `{:e}` the larger, so `numpyprint::shortest_e` writes the digit count of `{:e}` again with `{:.*e}` and keeps it where it reads back (`67108864.001953125` is `67108864.00195312`; unreachable for the rates in `[0, 1]`, which reach eight digits only past 16 significant ones, a unit test pins it); scientific notation where a non-zero magnitude is below `1e-4`, at least `1e8`, or the largest exceeds 1,000 times the smallest; integer and fractional parts padded to the widest. | `devsettings/battery/np_array_print`; `devsettings/battery/validate` "BatteriesCommonSettings strict rates none", "... json_strict rates sorted", "... strict rates many", "... strict rates nan" and the other strict rates calls |
| `json.loads` of a curve text from the environment | `pyjson::loads`, the port of CPython's scanner copied from `eos-coremodel` (`keep/coremodel-0aab470`), with `error.rs` beside it | The values, the messages and positions of `JSONDecodeError`, the `ValueError` of an int of more than 4300 digits, the `RecursionError` that names an array or an object. Python's depth limit is the C recursion limit less what the caller uses, the same for arrays and objects: called directly from a script, `convert_former_source` reads 9,998 levels and raises from 9,999; through `Case.call` it reads 9,996 and raises from 9,997; in the recorder it reads 9,995 and raises from 9,996. The port is pinned to the direct call (`pyjson::LOADS_DEPTH_LIMIT`, 9,998), the convention of the other crates; the recorder cannot record that boundary, so the recorded depths stay clear of 9,996 to 9,998 and a Rust test (`convert_former_source_curve_depth_boundary`) checks 9,998 and 9,999 with Python's text. The curve is copied by `Value::clone` and compared by `try_py_eq`, neither of which takes a stack frame per level; the values the conversion builds and gives up are dropped by `common::drop_deep` (the drop of `Value` recurses). A lone surrogate (`"\ud800"`) that stays in the result is the typed error `LoneSurrogate` (Python returns the `str`, a Rust `String` cannot hold it): in a value, an item or a key (a later equal key keeps the first key); one in a value that a later duplicate key replaces is dropped, as in Python. | `devsettings/former/convert_former_source` "inverter curve replaced surrogate", "inverter curve replaced nested surrogate", "inverter curve replaced surrogate pair kept"; the surviving ones in `tests/golden_former.rs` `surviving_lone_surrogate`; "inverter curve invalid", "inverter curve trailing comma", "inverter curve 4300 digits", "inverter curve 4301 digits", "inverter curve bom", "inverter curve extra", "inverter curve numbers", "inverter curve object"; `devsettings/former/convert_former_source_curve_depth` "depth 199" to "depth 20000"; `tests/golden_former.rs` `convert_former_source_curve_depth_boundary` |

### What the port does differently

- **No reference cache.** `BatteriesCommonSettings._reference_cache` keeps a result while
  the settings are unchanged; it changes no result, the port has none.
- **One NaN object in two places (a gap of `eos-pydantic`).** CPython's `json.loads`
  gives every `NaN` of a text the same float object (`json.decoder._CONSTANTS`), and the
  configuration file is read with it (the JSON source of `settings_customise_sources` in
  `config/config.py`, and `json.loads` of the file there). Python
  compares a list with an item by identity first, so with a file holding
  `"capacity_wh": [NaN]` and `"profile_adjustment": {"nominal_capacity_wh": [NaN]}` in one
  battery, `convert_former_device` finds the two lists equal and converts the device (the
  field validation may still refuse the lists later). `Value` of `eos-pydantic` has no
  object identity, so the port compares the two NaNs by value and raises `ValueError`
  "'capacity_wh' contradicts 'profile_adjustment.nominal_capacity_wh'." (the reviewer's
  generated case g204). Two NaNs of different objects disagree in both.
- **A negative battery index.** `to_inverter_params(battery_index=-1)` keeps `-1` in
  Python; `InverterParams` of `eos-models` holds `battery_index` as `Option<usize>`, so
  the port takes only indexes from 0. Skipped: `devsettings/inverter/to_inverter_params`
  "negative battery index".
- **Unreachable branches.** `convert_client_value` raises a `TypeError` of its own where
  the converted device holds no dict as profile adjustment, and `AttributeError` where a
  validated device has no `profile_adjustment`; neither happens for validated settings.

### Stopgaps for `eos-pydantic`

Gone with `eos-pydantic` part 2:

- The computed fields `effective_*` of the battery and inverter settings raise through
  `ModelBuilder::try_computed_field`; the stand-in `computedfield::dump` is removed. A
  dump that evaluates a failing field raises, as `repr` does (`devsettings/battery/dump`
  "BatteriesCommonSettings runtime doc #0", "... runtime include effective" raise,
  "... runtime include" and "... runtime include json" do not; the same in
  `devsettings/inverter/dump`; `devsettings/battery/lookup_failure`,
  `full_charge_failure`, `big_capacity` and `devsettings/inverter/lookup_failure` call
  the dumps of `eos-pydantic` directly).
- The default factory of `device_id` (`Field::try_factory`) and the private `_uuid`
  (`ModelBuilder::try_private_attr`) raise the `OSError` of the random source; the model
  validator `_raise_random_failure` and the counter UUIDs are removed.
- `charge_rates` holds a numpy array after its validator (see the table above); the
  strict cases are recorded and compared.
- Strict JSON reads a `StrEnum` from the value of a member: the calls
  `devsettings/homeappliance/validate` "HomeApplianceCommonSettings json_strict full",
  "... json_strict mode unknown", "... json_strict mode lower", "... json_strict policy
  unknown" are compared in full (no skip).
- `Value::clone` and `try_py_eq` replace `common::clone_deep`, `clone_dict_deep` and
  `py_eq_deep`; `Dict::get_mut` and `Dict::replace` replace the rebuilt dicts of
  `common::set_item` and `formersettings::take_path`; `eos_pydantic::value::str_hash`
  replaces the copy of SipHash-1-3 in `pyset`; `try_py_compare` replaces the hand-written
  `TypeError` of the order comparisons in `validate_home_appliance_load_definition` and
  `move_former_import_limit`.
- The device settings classes are subclasses of `DevicesBaseSettings`
  (`ModelBuilder::subclass_of`): `DevicesBaseSettings.model_validate` keeps an instance of
  one (`devsettings/inverter/validate_as_base`).
- `pyjson::dumps` writes a member of an `IntEnum` as its int, as of an `(int, Enum)`
  (`EnumKind::IntEnum`, `tests/golden_former.rs` `dumps_of_int_enums`).

Kept: one NaN object in two places (above): `Value` has no object identity. `drop_deep`,
`DeepDict` and `DeepValue` stay while the drop of `Value` recurses.

### Not ported (waiting for other packages)

- **Dates** (`eos-pydantic-time`): `BatteriesCommonSettings.capacity_estimate`,
  `min_soc_deadline_datetime`, `charge_start_datetime` with the validator
  `transform_deadline_to_datetime`; `HomeApplianceCommonSettings.earliest_start_datetime`,
  `deadline_datetime` with `transform_to_datetime` and `validate_schedule_bounds`.
- **Time windows** (`eos-timewindow`): `BatteriesCommonSettings.reserve_soc_time_windows`,
  `HomeApplianceCommonSettings.cycle_time_windows` and `time_windows`, and the branch of
  `effective_num_cycles` that counts cycle windows.
- The outcomes of the cases leave these fields out (`parity/devsettingscodec.py`,
  `waiting`), and the inputs never set them.
- **`devices/heatpump.py` beyond its configuration models**: the evaluation functions,
  the result models and the preset catalog.

## The search (`eos-search`)

Rules found while porting `optimization/search/` (`settings.py`, `actions.py`,
`appliances.py`, `checks.py`, `dpkernel.py`, `heatplan.py`, `moves.py`, `warmstart.py`,
`search.py` and the exports of `__init__.py`). The cases are named with their folder
under `parity/golden/`; the problems, objectives and settings are those of
`parity/targets/searchscenarios.py` (`<problem>~<variant>` changes the fields
`search/basics/variant` records; `~long` repeats every per-slot value of a problem).

### Not ported

- **Logging.** The reference logs (`loguru`) where a heat plan fails, a warm start fails
  the check and in the planners; the port logs nothing. Where the reference only logs the
  reason of a `None`, the port keeps it: `heatplan::solve_heat` returns a `HeatOutcome`
  (never runs, input not finite, solver error, solver status), `plan_heat` its plan.
- **Threads on a given clock.** `DeviceSearch.solve` runs its starts and its refining
  searches in threads (`search.py:268-301`); the port does the same on the real clock
  (`DeviceSearch::solve`: one scoped thread per start, each reading a copy of one
  `PerfCounter`, the outcomes in the order of the starts, the first error in that order).
  On a given clock (`solve_with_clock`) the starts run one after the other in their order,
  as the reference runs them with a synchronous executor, so that a scripted clock is
  read in a fixed order. Each start has its own `MoveContext` and state; the problem, the
  objective and the settings are only read, so the result of a start does not depend on
  the others or on the timing. The phases of `stats.seconds` sum the time of all starts:
  on the real clock with threads they exceed `total` in both (measured: `many: targets`
  24 s of phases in 4.2 s Python, 4.5 s Rust).
- **The private state the reference leaves on the instance** after `solve`
  (`_plan`, `_sim`, `_breakdown`, `_trace`, `_stats`, `search.py:350-351`): nothing reads
  it. A run keeps its state in a value of its own (`Run`), so `solve` takes `&self`.

### The clock

`search.py` reads `time.perf_counter()` for the deadline (`solve`, `_out_of_time`, the time
limit of the heat plan in `_device_move`) and for `stats.seconds`. The port reads a
`search::Clock` at exactly the same points and in the same order: `solve` uses the real
clock (`PerfCounter`), `solve_with_clock` takes one, and `StepClock` reads
`start + step * n` at its n-th reading.

- **Reproducible**: a run without a time budget gives the same plan, objective, trace,
  violations and statistics on any clock; only the values of `stats.seconds` differ, its
  phases and their order do not (`search/search/solve_real` "many: targets, real clock",
  "heated: thermal, real clock", "house: none, real clock": the real clock and threads of
  the reference, seconds by phase only; test `a_search_without_budget_ignores_the_clock`).
  With a scripted clock everything the search reads from its clock is reproducible, a
  time budget and the seconds included: the deadline checks, the phases and their seconds,
  the order of the starts and the number of readings. The recorder gives the reference the
  same clock (`time` of the module replaced) and a synchronous executor, and records the
  number of readings (`clock_calls` of a result, and the count in the clock argument after
  the call, also where the search raises: the starts all run before the first error in
  their order is raised, `search/search/solve_events` "many: targets, event vehicle 5",
  `search/search/solve_large_event`). A heat plan under a time limit is not part of this
  (next items).
- **Not reproducible**, on either side: a run with a time budget on the real clock. Where
  it stops depends on the speed of the machine, and the starts of the reference run in
  threads that read one clock in an order that changes from run to run. Neither the plan
  nor the statistics of such a run can be compared, only that the result is valid.
- **The heat plan measures its time limit on the real clock** (HiGHS), and a scripted
  clock does not control it. A scripted budget hands it `max(deadline - now, 0.0)`
  seconds of the scripted clock, at least 1 ms. Whether HiGHS finishes within that
  depends on the machine: with 1 ms the reviewer's searches of a 24-slot heated problem
  (budgets 3, 4, 9, 10 of `heat.py`) finished on some runs and timed out on others, on
  both sides, with different plans and reading counts. A search with a scripted budget is
  therefore reproducible only where every heat plan finishes far within its limit: the
  recorded budgets give every heat plan at least one second of scripted time, and the
  heat plans of these problems take milliseconds.
- **No recorded case depends on HiGHS stopping on time.** The handling of a heat plan that
  reaches its limit is recorded with a stand-in solver on both sides
  (`search/heatplan/plan_heat_timed_out`: `linprog` of `heatplan` replaced in the
  recorder, `heatplan::solve_heat_with` with an injected solver in the replay). The
  stand-in returns status 1 with the message of HiGHS and no solution, and records the
  `time_limit` option it was given; the plan is `None`. At f6cfa2d these inputs ran the
  real solver with limits of 1 ms and less, and every recorded call returned status 1
  there (the reviewer measured 48 of 48 on the same machine); a faster solver can finish.
  The real solver runs in `search/heatplan/plan_heat` without a time limit, with a NaN
  limit, and with 600 s (calls "(not hit)"). These calls run through the public
  `solve_heat`, the path of the search, and compare the `time_limit` option `linprog` got
  with the option the recorder saw at its `linprog`: the replay takes it from
  `heatplan::observe_solver_options`, an observer of the options of the solves
  `solve_heat` starts on the thread. A limit that is not hit gives the plan of no limit,
  so only the option shows a limit the wrapper drops.
- **Solutions a stand-in answers** (`search/heatplan/plan_heat_answered`, a stand-in that
  returns a given status, message and solution). The heat is `np.clip(x[q0 : q0 + slots],
  0.0, top)`: the slice ends with the solution, and `np.clip` broadcasts it with the
  limits of the slots. One value counts for every slot (1e9 is cut to each limit), more
  values than slots are cut to the slots, and 23 values or none for 24 slots raise
  `ValueError("operands could not be broadcast together with shapes (23,) () (24,) ")`.
  HiGHS answers one value per variable; only a stand-in passed to `solve_heat_with`
  answers another length. A status other than 0 gives no plan also where a solution is
  present (status 1 with 24 zeros, status 2 with 24 values), and so does status 0 without
  a solution.

### Python semantics

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `sorted(candidates, key=total_eur)` (`_cheapest_valid`), `sorted(levels)` (`thin`, the level lists of the settings), the batteries by size | `pysort::sort` and `pysort::sorted`: CPython 3.13's `list.sort` for any length (runs, binary insertion, the merges with galloping), with `<` | A copy of `eos-elecprice`'s `pysort` (branch `keep/leaves-a32afee`), to be joined with it once both are merged. With an order (no NaN) any stable sort gives the same; with NaN the order is that of the algorithm. | `search/search/cheapest_valid` "NaN inside, none valid", "descending with equal stretches, none valid", "63 with NaN, none valid", "64 with NaN, ...", "400 with NaN, ...", "two ascending runs around NaN, ...", "a descending run of 80 then NaN, ..."; `search/basics/thin` "NaN inside: ...", "random with NaN: 200 levels to 9"; end to end `search/review/solve_given` "NaN among the starts", "63 starts with NaN totals", "64 starts with NaN totals". |
| `sorted(range(n), key=lambda b: (-capacity_wh, b))` (`_order`, `_pairs`) | the same sort of `(float, int)` tuples: `a0 == b0 ? a1 < b1 : a0 < b0` | Equal capacities keep the index order. | `search/search/order`, `search/search/pairs` |
| dicts of counts and seconds by kind (`SearchStats`) | `Tally`: pairs in insertion order | `get(kind, 0) + value` adds the int 0 as `0.0`: a sum that starts at `-0.0` is `0.0`. The merged `excess_max_eur` starts at `0.0` (`max(get(key, 0.0), value)`, the first argument on ties and NaN), the one of a start at its first excess. | `search/search/solve` (stats of every call) |
| `failed_heat_sources`, a set | `BTreeSet` | Recorded sorted. | `search/search/solve` "heated~fixed: thermal" (none failed in any recorded search: a failed heat plan keeps its device off, which counts only with a heat limit) |
| `np.argmin(totals[1:])` (`_try_rows`) | the first NaN, else the first minimum | | `search/search/solve_settings` "many: targets, default, appliance_joint_limit=0" |
| `objective.problem is not problem` | `std::ptr::eq` | An equal copy of the problem is another problem. | `search/search/device_search` "objective of an equal copy" |
| `space or SearchSpace.default(problem)`, `settings or SearchSettings()` | `None` gives the default | A dataclass is always true: an empty space is a space. | `search/search/device_search` "space without schedules" |
| `DeviceRef(kind, index)` of another kind | planned as a vehicle (`len(batteries) + index`), its time and counts under its kind | | `search/search/solve_events` "many: targets, event heater 0" |
| `deadline = clock + time_budget_s`, `now >= deadline` | the same | A NaN budget never runs out (the heat plan gets a NaN time limit), a negative one at once, an infinite one never. | `search/search/solve_budget` "heated: thermal, budget nan s", "... -1.0 s", "... inf s" |
| `max(deadline - now, 0.0)` | `py::max` | | `search/search/solve_budget` |
| `range(settings.max_passes)`, `range(random_starts)` | `0..max(n, 0)` | | `search/search/solve_settings` "many: targets, default, max_passes=0" |
| `dp_transitions * refine_factor` | `saturating_mul` | Python's int has no limit; beyond i64 the count of nodes is `soc_nodes_max` anyway unless that is above 2^63 / valid actions. Not recorded. | none |
| `_first_changed_slot` | `search::first_changed_slot` | NaN differs from NaN. An appliance row that differs only in negative starts gives slot 0 if nothing else changed. Plans of different shapes are compared as numpy broadcasts them (`broadcast::map`), and the OR into the changed slots raises numpy's in-place `ValueError` "non-broadcastable output operand with shape ... doesn't match the broadcast shape ..." where the reduced shape does not fit; no array of two dimensions gives `max()`'s `ValueError`. | `search/search/first_changed_slot` "house: the idle plan against its copy", "small and many: ..." |

### The parts of the search

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `ApplianceSchedule.runnable` returns `np.asarray(allowed_starts[cycle], dtype=np.int64)` where it filters nothing | a copy of every window | The reference returns the array of the schedule itself where it is already `int64` (recorded as an alias of the argument); nothing writes to a window, so a copy gives the same. | `search/basics/runnable` "one cycle anywhere" (the alias) |
| `appliances.joint_size`, a product of Python ints | `eos_time::pyint::BigInt`, exact | The search compares it with `appliance_joint_limit` as a `BigInt`. | `search/basics/joint_size`, `search/basics/joint_size_digits` (62 to 128 windows of two, compared as decimal digits) |
| `appliances.joint_rows`, recursive (`extend` calls itself once per cycle) | iterative, with a stack of positions | Python raises `RecursionError("maximum recursion depth exceeded")` for a row of 998 cycles called from a script (frame 1001 of the limit of 1000, Python 3.13): the port raises `Error::Recursion` with that text where a prefix reaches `appliances::RECURSION_DEPTH` (998). Called from deeper in a program Python raises earlier; the port keeps the depth of a call from a script. The recorder calls `joint_rows` from deeper, so the limit itself is recorded from a script in a new process (`joint_rows_from_script`: 997 cycles give their row, 998 raise). | `search/basics/joint_rows` "1500 cycles, ..."; `search/basics/joint_rows_from_script` "997 cycles, ...", "998 cycles, ..." |
| `next(inverter for inverter in ... if inverter.battery_index == battery)` (`battery_actions`) | panics | `StopIteration` in the reference: a valid problem gives every battery an inverter. | none (unreachable for a valid problem) |
| `check_plan`'s `RuntimeError` for a simulation without thermal results | `Error::Runtime` | `simulate` returns the thermal results whenever the problem has thermal devices, so the error cannot be reached through the search. | none |
| the compiled planners of `dpkernel.py` (`@njit`, no index checks) | `eos_numeric::unchecked` views of every array; their dimensions checked before the planner runs | numba compiles a planner for the dimensions of its arguments (measured on numba 0.68.1 for one dimension fewer, one more and none, every array): each needs those of the reference, else `TypingError` before anything runs, with the port's own text (the convention of "numba refuses the types of a call" above: the recorder writes `TYPING_MESSAGE`, the replay compares the class). The validities and the outputs `chosen`, `back_label`, `back_action_a`, `back_action_b` and `final_soc` may have more (`Leading`, `LeadingMut`): a write takes its value along the further axes, and a validity part is compared by its truth value (one element: the element; none or several: numpy's `ValueError`). Then every read and write is that of compiled code: a position outside its axis reaches the element at that flat offset (columns beyond the reference's are kept, a count of heat levels above the width reads and writes on into the next slot, label arrays of a larger corridor take the smaller one), and only an access outside the memory of an array is `Undefined` (zero slots read `soc_path[s, 0]` of an empty array in `solve_pair` and `thermal_cost_curve`; a kernel of fewer slots than the house reads beyond its floors; actions of fewer than four controls read on into the next one and past the end of the table). More batteries than storages raise numba's `ValueError("negative dimensions not allowed")` of `make_one_slot_arrays` before any loop. The width `2 * corridor + 1` of `solve_pair`, its square (the label count) and the center are int64 arithmetic that wraps; for a square that wraps to a negative number both loops over the labels still run their first label (measured on numba 0.68.1 for corridors 2^61 and 3 * 2^60: `label_cost[1:, 0]` set to infinity, the `ZeroDivisionError` of a cell width of 0 raised by the first label), the port runs one label there (`label_trips`, `solve_pair_shapes` "corridor ..., label costs of 7"). A storage index beyond the storages is an address that wraps like every other: storage 3 plus 2^61 reaches storage 3 (2^61 elements of 8 bytes are 2^64 bytes) in the views and in the local states of charge, which the port reads and writes through `get_soc` and `set_soc` (`solve_single_shapes` "many: targets, fewer, storage 3 plus 2\*\*61", `solve_pair_shapes` "... storages 0 and 3 plus 2\*\*61": the result and the outputs of storage 3). Every other index of the planners that an argument drives goes through the views as well; the remaining plain indices are of the port's own arrays (`value`, `open_value`, `after`, `base_cost`, `base_tail`, the totals) with positions below their lengths. | `search/dpkernel/solve_single`, `solve_pair`, `thermal_cost_curve`, `solve_single_shapes`, `solve_pair_shapes`, `thermal_cost_curve_shapes`, `usable`, `make_one_slot_arrays`; outside the memory: the tests `zero_slots_of_a_pair_and_a_curve_read_outside_the_states`, `a_kernel_of_fewer_slots_than_the_house_reads_outside_its_floors`, `short_actions_read_on_into_the_next_and_end_outside_the_table` of `golden_dpkernel.rs` |
| `MoveContext.target_penalty` of a storage without capacity | `capacity.is_nan() \|\| capacity > 0.0` keeps the target | `capacity <= 0` is false for NaN, so a NaN capacity keeps its target (and NaN penalties). | `search/moves/target_penalty` |
| `plan_pair(first, first)` | the rows of the second storage written after those of the first, its state from the second | The dict of the reference keeps the later value of a key. | `search/moves/plan_pair` "small: fixed, default, idle, storages 0 and 0" |
| `np.unique` of the nodes after a target is inserted (`plan_single`) | sort with NaN last, equal values once | Removing it changes the plan of an end-to-end search with three nodes (the take-back fails the case). | `search/moves/plan_single` "many: deadline, default, storage 3"; `search/review/solve_given` "inserted target, three nodes" |
| `np.einsum("ij,j->i", room_gain, heat)` (`warmstart.py:266`, in `_trim_heat_window`) | `warmstart::einsum_row`, called by `trim_heat_window`: two lanes, unfused; a block takes eight products, four pairs of one product per lane, from the last pair of the block to the first; the rest pair by pair, an odd last element with `0 * 0` in the second lane; then `0.0 + (lane0 + lane1)` | numpy 2.4.6 on x86-64 (baseline X86_V2, `einsum` not dispatched to AVX2). Probed on 2070 random rows of 1 to 69 values and magnitudes 1e-30 to 1e30: all equal. | `search/warmstart/trim_heat_window` "quarter, device 0, window 0:96", `thermal_rule_heat` "..., 500 slots" |
| `A @ x` of the dynamics (matmul ufunc) | `(s,s)@(s,)`: `eos_scipy::openblas::matrix_dot_vector` (`dgemv_t`); `(s,s)@(s,1)` of a strided column: the same on the gathered column (OpenBLAS copies `x`); `(s,s)@(s,k)`, `k >= 2`: `dgemm` of the transposed operands | A naive dot product differs in the last bits. | `search/warmstart/thermal_rule_heat`, `trim_heat_window` |
| `rng.standard_normal(n)` in `vehicle_rule_plan` | drawn after the checks that skip a vehicle without target or value, before the check of a vehicle never plugged in | The draws of the later vehicles follow from it. | `search/warmstart/vehicle_rule_plan` "rough: targets, noise 0.3, seed 0", "many~away: targets, noise 0.3, seed 0" |
| tuple comparison `(highest, end) > (best_highest, best_end)` (`secure_full_charge`) | `a0 == b0 ? a1 > b1 : a0 > b0` | | `search/warmstart/secure_full_charge` |
| a function that returns the plan it was given (`secure_full_charge`, `drop_cut_charge`, `normalize_discharge`, `release_reserve`) | `None` | The targets record `None` where the reference returned its argument. | `search/warmstart/secure_full_charge`, `search/basics/drop_cut_charge` |
| `shift_plan` of a plan of another length | numpy's broadcast of the rows | Arrays of other dimensions raise what numpy and Python raise, in the order of the reference: `shape[1]` of fewer than two dimensions (`IndexError` "tuple index out of range"), too many indices, the broadcast of the kept columns (`broadcast::assign`, the shape of the value without its dropped leading axes of length 1 as numpy writes it), and for the appliance starts the iteration of a numpy int, the truth value of an array and `int()` of one. | `search/warmstart/shift_plan` "house, a plan of many", "small, ... of one dimension", "many, starts of three dimensions, ..." |
| `thermal_rule_heat`, `_trim_heat_window` with rooms, budgets and targets of other lengths | numpy's broadcast and its errors | `np.any(room < target)` returns before the budget is read; the budget is read per slot where the heat limit is above the run tolerance, so a short budget raises numpy's `IndexError` at the first such slot. | `search/warmstart/thermal_rule_heat` "heated, device 0, a warm room of ...", "... a cold room, a short budget", `trim_heat_window` "heated, device 0, a short room", "... one slot, a long room" |
| the CSR matrix of the heat plan (`linprog`, HiGHS) | the rows in the order of the reference; within a row any order | scipy sorts the columns of a row; the order of the rows changes the solution path (reversing them failed `plan_heat`). | `search/heatplan/plan_heat` |
| `max(time_limit_s, 1e-3)` of the heat plan | `py::max` | A NaN limit is passed on as NaN (HiGHS solves). Every limit of 1 ms or less is passed as 1 ms; whether HiGHS stops then depends on the machine (above: the recorded calls of f6cfa2d at 1 ms, 1e-9 s, 0 s and -5 s all returned status 1, "Time limit reached"). A status 1 keeps the plan (`None`). | `search/heatplan/plan_heat` "heated, time limit NaN"; with the stand-in solver `search/heatplan/plan_heat_timed_out` (the option is 0.001 for all four limits) |
| `lower_hull`: points within `1e-12` in x merged, the lower kept; cross product `<= 0` pops | the same | | `search/heatplan/lower_hull` "x within 1e-12", "on a line" |
| `sim.soc_wh[storage, 0]` of a problem without slots (`MoveContext.storage_range`) | `row.first()`, else `IndexError` "index 0 is out of bounds for axis 1 with size 0" | The search of a problem with no slots fails there, as the reference does (it read the row unchecked before and panicked). | `search/search/solve` "nothing: default" |
| the shape of a deadline from `Objective` (`int()` of a float column, up to 2^63) | `i128` | The DP gets a deadline only below the number of slots. `secure_full_charge` passes the hold window to the compiled `held_full_charge_soc`, which takes a signed int of 64 bits: a window beyond it raises numba's `OverflowError("int too big to convert")` at that call, after the reach checks before it. | `search/moves/target_penalty`, `search/warmstart/secure_full_charge`; end to end `search/review/solve_given` "full-charge hold 9223372036854775807" |

### Inputs of other shapes and sizes

The public functions take arrays of any shape and ints of any size the Rust types allow;
for each such input the port raises what the reference raises, in the order the reference
meets it (all measured on numpy 2.4.6, Python 3.13). The helpers are in `broadcast.rs` and
`error.rs`.

- **Indices.** A numpy index from 2^63 on raises `OverflowError("Python int too large to
  convert to C long")` before any check of the rank (`Error::numpy_index_size`); an index
  of a tuple or list from 2^63 on raises `IndexError("cannot fit 'int' into an index-sized
  integer")` (`Error::index_size`; the event index of `DeviceSearch.solve`,
  `search/search/solve_large_event`). Then "too many indices for array: array is
  {r}-dimensional, but {k} were indexed", then the bounds of the axis. A Python int below
  -2^63 as a numpy index raises the `IndexError` "only integers, slices (`:`), ...".
- **Boolean masks** (`array[i, mask] = value`, `curve[mask]`): too many indices, then the
  first axis whose length differs ("boolean index did not match indexed array along axis
  {j}; ...", the axis of the full array), then the bounds of `i`. numpy skips an axis of
  the mask of length zero and checks the later axes (measured on numpy 2.4.6: a mask
  `(0,)` on `(3, 1)` and `(0, 2)` on `(3, 2, 1)` select nothing, `(0, 3)` on `(2, 2, 1)`
  raises for axis 1); `MoveContext::add_end_value` does the same
  (`search/moves/add_end_value` "an empty mask ..."). The masks of `mask_fill`
  (`drop_cut_charge`, `release_reserve`) are never empty there: both skip a mask
  without a true element before the write.
- **Broadcasting.** The element-wise helpers broadcast as numpy does (a length of one
  stretches) and raise "operands could not be broadcast together with shapes ...";
  assignments raise "could not broadcast input array from shape ... into shape ...", in
  place "non-broadcastable output operand ...". Used by the action helpers (`fill_level`,
  `fill_step`, `import_headroom`, `drop_cut_charge`, `neutral_plan`,
  `normalize_discharge`, `release_reserve`), the move helpers (`MoveContext::load`,
  `add_end_value`), the warm start and `first_changed_slot`. Cases:
  `search/basics/fill_level` "energy of one value", "limit shorter",
  `search/basics/import_headroom_from`, `search/moves/load_from`, `add_end_value`,
  `search/warmstart/*`.
- **Broadcast shapes beyond 64 bits.** Before an element-wise operation runs, numpy
  multiplies the lengths of the broadcast shape in the order of the axes, each step within
  `i64::MAX` ("iterator is too large"; a 0 counts only from its axis on), then creates the
  output: the lengths other than 0 times the bytes of an element, within `i64::MAX`
  ("array is too big; ..."). Measured on numpy 2.4.6 with empty int64 operands:
  `(2**32, 1, 0) != (1, 2**32, 0)` and `(2**31, 1, 0) != (1, 2**32, 0)` raise the first,
  `(0, 2**32, 1) != (0, 1, 2**32)` the second, `(2**30, 1, 0) != (1, 2**30, 0)` gives an
  empty array; `|` of int64 and `np.where` with a float raise "array is too big" where `!=`
  (one byte) does not. `broadcast::check_operation` does both checks for `broadcast::map`
  and `broadcast::where_scalar` before a position is built
  (`search/search/first_changed_slot` "small and many: empty appliance starts of shapes
  ...").
- **Plan rows that are missing** raise numpy's `IndexError` for the first row the
  reference reads, in its order (`neutral_plan`: the vehicle, then the grid charge, the
  export and the discharge limit; `search/basics/neutral_plan` and `drop_cut_charge` "..., no
  rows of battery_export", "..., export of no dimension").
- **The inputs of `plan_heat`** are checked per slot in the order the reference reads them:
  `counts[slot]`, the levels (rank and slot), the curve (rank, slot, its last two axes);
  levels and curves of higher ranks give the `TypeError` of `float()` of an array, the
  truth value `ValueError`s of `max(a, 0.0)` or the `IndexError` of an argsort row where
  the reference meets them; `n_levels - 1` below -2^63 is no numpy index.
  `search/heatplan/plan_heat` "heated, levels of ...", "heated, curve of ...", "heated,
  counts of -2**63".
- **No levels.** `on_levels` and `snap` raise numpy's `ValueError` of a minimum or an
  argmin along an empty axis, also for no values (`search/basics/on_levels`, `snap` "no
  levels ..."); a distance of exactly `1e-9` is on the level, the next float above it is
  not ("on the tolerance", "past the tolerance").
- **Counts of a grid.** `np.linspace(low, high, soc_nodes)` of `plan_single`: a negative
  count raises its `ValueError`; a count whose float is 2^63 or more makes an empty
  `arange`, so the reference raises `IndexError("index -1 is out of bounds for axis 0 with
  size 0")`; from 2^60 elements numpy's `ValueError` "array is too big; ..."; a count below
  that whose array exceeds `eos_numeric::MEMORY_BOUND` (2^35 bytes) is `Undefined` (a
  `MemoryError` in the reference depends on the machine). `search/moves/plan_single_settings`.
  The pair corridor of `plan_pair` raises numpy's `ValueError("Maximum allowed dimension
  exceeded")` where its label arrays exceed numpy's shape limit
  (`search/moves/plan_pair_settings`).
- **Move names** in the error of `SearchSettings` are written with Python's `repr` of a
  str (`eos_pvlib::pystr::repr`: quotes, escapes, non-printable characters;
  `search/basics/settings` "pair move of a no-break space", "... of a delete").
- **Large cycle counts** and their recursion: `joint_size`, `joint_rows` above.

### Aliasing and mutation

**The pool of the winner after refinement** (`search.py:280-303`). Without a warm plan
`cold_outcomes = outcomes` binds the one list to both names, and `outcomes += refined`
extends it in place: the pool `cold_outcomes + refined` is the cold outcomes, the refined
ones, and the refined ones again. With a warm plan `cold_outcomes` is the copy
`outcomes[1:]` and the pool holds every refined outcome once. The port builds the pool of
indices the same way (`DeviceSearch::solve_on`); the statistics read `outcomes`, which holds
each refined outcome once on both paths (`starts` counts them once). The duplicates change
the winner where NaN totals decide the order of the sort (CPython's `list.sort` with `<`,
below): case `search/review/solve_given` "refined twice, rounded data" (Python 0.1503 EUR,
a pool without the duplicates 0.3111 EUR) and "refined twice, full mantissas". The other
reads of `cold_outcomes` come before the extension (`if cold_outcomes and ...`, the first
`_cheapest_valid`) or have a warm plan (`if not cold_outcomes`).

Every other place where the package binds two names to one mutable object, and what the
port does:

| Python | Shared object | Written later? | Port |
|---|---|---|---|
| `cold = [(plan, order, ...) for order in orders]`, the same for `rule` (`search.py:246-255`) | one `Plan` for every order | no: a search adopts its start plan and changes plans only after `Plan.copy` | a clone per start |
| `_try_rows` candidates (`search.py:608-620`) | every array of the current plan but `appliance_starts` | no (adopted candidates are copied before any change) | a full copy per candidate |
| `_appliance_move`'s `current = self._plan.appliance_starts[index, :cycles]` | a view of the current plan | no: `_try_rows` writes the copies | a copy of the row |
| `starts += cold` | the tuples of `cold` | no (`cold` is not read again) | one list |
| `refiners` searching from `best.plan` | one `Plan` for every order | no | a clone per order |
| `warm`, `secure_full_charge`, `drop_cut_charge`, `normalize_discharge`, `release_reserve` returning the plan they were given; `final is not best.plan` | the given plan | no | `None` for "the given plan" |
| `ApplianceSchedule.runnable` returning the schedule's own window | the window of the schedule | no (only read) | a copy |
| `MoveContext._plan_arrays` (`np.ascontiguousarray`, no copy) | the arrays of the plan | no: the compiled planners write only their one-slot arrays and outputs | borrowed slices |
| `MoveContext._add_end_value(curve, final_soc)` | the curve of `plan_thermal` | yes, in place, as the port does (`&mut`) | the same |
| `thermal_rule_heat`'s `top = unit.heat_limit_w` | none: the property builds a new array at every read | (yes, `top[slot] = ...`) | a vector of its own |
| `_trim_heat_window(..., top[window].copy(), added_temperature)` | `added_temperature` | no: the function binds the name to new arrays | a copy |
| `MoveContext.plan_thermal` writing `self.clipped_slots` | the context of one start | yes, as in the port | the same |

**One buffer for several outputs of `solve_pair`: an interface difference.** The reference
takes its six label arrays as separate arguments, so a direct caller can pass one array
twice or views that overlap, and every write lands in the one memory: the later write
wins (`dpkernel.py:509-510`, then every label). The port takes them as the six fields of
`dpkernel::Labels`, each an array of its own, and Rust's borrows do not let two of them
share memory; the moves allocate six separate arrays (`moves.py:393-398`), as the port
does. Two inputs of the review show the difference, and the port cannot express either:
on `many: targets, fewer`, storages 0 and 1 (the first call of the moves, as recorded),
one zero array `(49, 9)` passed as `label_a` and `label_b` changes 254 costs of Python's
result, among them `label_cost[1, 0]` from 50.27195870864506 to infinity; the
overlapping views `q[:, :-1]` and `q[:, 1:]` of one zero array `(49, 10)` change 263,
among them `label_cost[2, 1]` from 52.37902262241709 to infinity (measured by the third
review, `alias2.log`). The first review's figures (250 and 290 costs, 1272.9866472937467
at `[1, 0]`) are of the same call with the random normal prices of iteration 1 of its
`dp.py`. With separate arrays the port gives Python's result of separate arrays
(`search/dpkernel/solve_pair`).

### Proving the port

Every case below failed after the deliberate change and passed again once the file was
restored (`touch`ed, compared with `cmp`).

| Deliberate change | Failing case |
|---|---|
| `lower_hull` pops on a cross product `< 0` | `search/heatplan/lower_hull`, `plan_heat` |
| `lower_hull` keeps the higher of two merged points | `search/heatplan/lower_hull` |
| the heat value not clamped, the dust rule `<= 0`, `initial_running` ignored, the band of a slot its own slot, the overheat cost without hours | `search/heatplan/plan_heat` (the last only with the cases "heat earns") |
| the time limit dropped by `solve_heat` (`time_limit_s.and(None)`) | `search/heatplan/plan_heat` (the `time_limit` option of the calls "time limit 600 s (not hit)") |
| the time limit left out of the options of `solve_heat_with` | `search/heatplan/plan_heat_timed_out`, `plan_heat` |
| `heat_levels` pads with 0, the midpoint formula changed | `search/heatplan/heat_levels` |
| the intercept of a segment from its second point | `search/heatplan/hull_segments`, `plan_heat` |
| all inequality rows of the heat plan reversed | `search/heatplan/plan_heat` |
| `storage_range` with `max` for `min` | `search/moves/storage_range`, `plan_single` |
| `plan_pair` takes a total `<=` | `search/moves/plan_pair` |
| `plan_pair` takes the state of the first storage for both | `search/moves/plan_pair` (the calls from the idle plan) |
| `add_end_value` adds with `+=` to the curve | `search/moves/add_end_value`, `plan_thermal` |
| a vehicle deadline of `None` read as 0 | `search/moves/target_penalty`, `plan_single` |
| `load` ignores `without` | `search/moves/load` |
| `einsum` in another order of the blocks, a naive matrix product | `search/warmstart/thermal_rule_heat`, `trim_heat_window` |
| the noise drawn for every vehicle | `search/warmstart/vehicle_rule_plan` |
| `shift_plan` with `>` for `>=` | `search/warmstart/shift_plan` |
| the removable heat without the initial value | `search/warmstart/trim_heat_window` |
| the tuple comparison on the first item only | `search/warmstart/secure_full_charge` |
| `pysort` a stable sort with NaN equal to everything | `search/search/cheapest_valid`, `search/basics/thin`, `search/review/solve_given` "NaN among the starts" |
| 64 sort keys and more with NaN refused (as at f6cfa2d) | `search/search/cheapest_valid`, `search/review/solve_given` "64 starts with NaN totals" |
| an appliance row that differs only in negative starts gives no slot | `search/search/first_changed_slot` |
| `_out_of_time` with `>` for `>=` | `search/search/solve_budget` |
| no heat seed after the time ran out | `search/search/solve_budget` |
| the merged `excess_max_eur` starts at the value | `search/search/solve` |
| every jittered start on the first order | `search/search/solve` |
| no guard time in `_try_rows` | `search/search/solve` |
| the warm start wins only if strictly cheaper | `search/search/solve_warm` |
| `_tried` ignored | `search/search/solve` |
| vehicles by departure descending | `search/search/order` |
| the partial guard without `min_improvement_eur` | `search/search/solve` |
| the refining search without the refine factor | `search/search/solve` |
| the frozen vehicle move counted as `vehicle` | `search/search/solve` |
| the cold starts of a warm start keep the event | `search/search/solve_events` |

No case failed after the columns of a row of the heat plan were reversed (scipy sorts
them). Three changes no case caught at f6cfa2d are caught now: `0.5 * a + 0.5 * b` for
`(a + b) / 2` in `heat_levels` (`search/heatplan/heat_levels` "heated~huge, device 0": the
sum of 1e308 and 1.1e308 overflows), the two comfort rows of a slot swapped
(`search/heatplan/plan_heat` "heated, swap"), and the `np.unique` after the inserted target
of `plan_single` removed (`search/review/solve_given` "inserted target, three nodes").

## pydantic-settings and the settings of EOS (`eos-settings`)

pydantic-settings 2.16.3 on top of `eos-pydantic`, on Python 3.13.13, as the three settings
classes of EOS use it (`SettingsEOS`, `SettingsEOSDefaults`, `ConfigEOS` in
`src/akkudoktoreos/config/config.py`), and the parts of `config.py` that need no other
package. The logic is ported by hand (licence in `crates/eos-settings/NOTICE`). Recorded by
`parity/targets/settingssources.py` (small settings classes over many environments,
init values and JSON files, golden `parity/golden/settings/sources`) and
`parity/targets/settingseos.py` (the functions of `config.py` in temporary folders, golden
`parity/golden/settings/eos`); no case uses a tolerance.

**Inputs.** Nothing reads the environment of the process. The environment is a list of
pairs in the order of `os.environ` (`settings::Inputs::environ`), the working folder a path
(`Inputs::cwd`, relative paths count from it), the files are read from the disk below it.
Where `Inputs::cwd` is the working directory of the process (the same device and inode as
`.`), a relative name goes to the system as it is, as in Python (`fs::on_disk`); else it
is joined to `Inputs::cwd`, and a relative name that is below `PATH_MAX` only by itself
then fails with `ENAMETOOLONG` where Python finds nothing (`std` has no `openat`, the
crate no `unsafe` and no binding to it). Case `json/build` "JsonRelativeLong no folder
a", "JsonRelativeLong a file a" (4,081 bytes, `{}`) and "JsonRelativeTooLong no folder
a" (4,097 bytes, `OSError: [Errno 36]`), replayed in a child process whose working
directory is the folder of each call.
For `config.py` the platform folders (`platformdirs.user_data_dir`, `user_config_dir`),
`__version__` and `tempfile.mkdtemp` are arguments too. The functions that create folders
and files (`default_data_folder_path`, `setup_config_file`) do so, as the reference does.

**Declaring a settings class.** `settings::SettingsClass` is the model (declared with
`config::base_settings_model_config()`: `extra='forbid'`, `validate_default`,
`arbitrary_types_allowed`, plus the pydantic keys of the class), the settings keys of
`model_config` (`config::SettingsConfig`, the defaults of `BaseSettings`) and an optional
`settings_customise_sources` closure, which receives the four built-in sources and returns
the sources in priority order (`settings::Source`; a callable source of EOS is
`Source::Function` with its `__name__` and its values). `settings::construct` is
`cls(**values)`; `settings_init_sources`, `settings_build_values` and `validate` are its
steps, and `Built::states` holds the values of each source by name as
`_settings_build_values` collects them (what `PYDANTIC_SETTINGS_DEBUG` logs). Case
`settings/sources/construct` replays `construct` itself; the other cases replay the steps.

**Rules, each with the case that fails without it.** In parentheses: a deliberate change
that was made to the port, and a call (by its label) that then failed.
- **Merge order.** `state = deep_update(source_state, state)`: a source of higher priority
  wins key by key, nested dicts merge, and the key order is that of the lowest source that
  has the key. Cases `settings/sources/build` and `settings/sources/json/build` (operands
  swapped: json/build "FromJson env above file").
- **Defaults stripped.** After the merge, a value equal (`==`) to the value of the
  `DefaultSettingsSource` is dropped (only with `nested_model_default_partial_update`
  that source has values: the dumps of model-instance defaults). (No stripping: build
  "Partial nothing", json/build "FromJsonList second file only".)
- **Dump of the init values.** With partial update the init values are
  `TypeAdapter(dict[str, Any]).dump_python` (that of eos-pydantic): the dict is typed, its
  values are inferred,
  so pydantic-core's recursion guard (255) dumps a model up to level 255 below the init
  values and returns it as it is below that. (The whole dict inferred: build_deep "init
  model at level 255".)
- **Discriminated defaults.** With partial update, the dumped default of a discriminated
  union is left out once a higher source names another tag. (Condition inverted: build
  "Partial discriminated json".)
- **Init names restored.** A value given under a field name or another alias is passed on
  under the name the caller used, moved to the end of the dict; which name of two is kept
  is `next(iter(set & set))`, so it follows CPython's set order of `str` with
  `PYTHONHASHSEED=0` (`pyset::StrSet`: the hash and the order of a set built item by item
  are eos-pydantic's `str_hash` and `py_set`; the intersection walks the smaller set, the
  second one of two sets of equal size). Cases `build` "Populate init both", "init choices",
  `settings/sources/pyset/str_hash` and `pyset/set_order` (no linear probing: set_order
  "resized"; the first set walked on a tie: set_order "equal sizes, colliding").
- **Init keys.** `InitSettingsSource` lowers the keys when the *config* is
  case-insensitive (it ignores `_case_sensitive=`); a key that is no `str` raises
  `AttributeError: 'int' object has no attribute 'lower'`, and a non-`str` key that
  reaches the model raises `TypeError: keywords must be strings`. (Alias names not lowered:
  build "Nested init by alias".)
- **Environment names.** The prefix goes in front of the field name; in front of an alias
  only with `env_prefix_target` `alias` or `all`; the field name next to an alias only
  where validation by name is on (`_validate_by_name_enabled`: `validate_by_name`, else
  `populate_by_name`, else `validate_by_alias=False`). Case-insensitive names are lowered (`str.lower`), the last of two
  variables that lower to the same name wins. (Prefix not in front of aliases with `all`:
  build "Nested prefix target all".) An alias is taken by its truth (`if v_alias`,
  `any((alias, validation_alias))`): an empty `str` alias is none, the field name is used;
  `AliasChoices("", "c2")` and `AliasChoices("")` are aliases (build "EmptyAlias by field
  names", "EmptyAlias by the second choice", "EmptyAlias init by field name in capitals",
  "LoneChoice env"; the declaration is `Field::validation_alias_form` of eos-pydantic, read
  with `effective_validation_alias`, so a one-name `AliasChoices` stays apart from a
  `str`).
- **Aliases off and alias paths.** With `validate_by_alias=False` only the field names
  count, in the environment and the init values (build "ByName …"; a nested model reads
  its own config: "ByName nested path head"). An `AliasPath` names the variable by its
  first key, which counts as complex where the path has more items, so the value is
  decoded and kept under that key (the preferred key is not taken from a complex entry);
  the first key of an `AliasPath` among `AliasChoices` comes after the `str` choices, and
  only that of the first path counts in `_get_alias_names` where no `str` choice exists.
  Below a nested delimiter, a value under the first key of a path of more than one item is
  decoded even for a scalar field, a failure kept as a string (`_matches_alias_path_head`).
  Cases build "AliasPaths …", "ByAliasAndName …".
- **Complex values.** A model, list, tuple, set or dict field takes JSON
  (`pyjson::loads`), and the variables below it (`explode_env_vars`) are merged into it,
  split by `env_nested_delimiter` at most `env_nested_max_split - 1` times. A value that is
  no JSON raises `SettingsError('error parsing value for field "x" from source
  "EnvSettingsSource"')` from the `JSONDecodeError`; for a union with a complex member
  (`Optional[Model]`), also for the value type of a dict (`dict[str, str | list[int]]`,
  only an array or an object is taken), it stays a string. Below a bare `dict`
  (`Type::bare_dict()`) no field is found, so a nested value is decoded where it is JSON:
  `P_BARE__X=[1]` is `[1]`, below `dict[Any, Any]` the string `'[1]'` (build "BareDict
  nested list", "two levels"). Only a `ValueError` is caught
  there: a `RecursionError` of `json.loads` propagates. (Every error caught: build "Unions
  union too deep".) (Union tolerance off: build "Nested optional
  not json"; `max_split` not less one: build "Nested max split"; `enable_decoding=False`
  ignored: build "NoDecode not decoded".)
- **A decoded `null` drops the field.** `if field_value is not None`: a variable whose JSON
  is `null` is no value at all, the default applies. (Kept: build "Nested nested
  null".)
- **`env_parse_none_str`, `env_ignore_empty`, `env_parse_enums`, strict config.** As
  `sources/providers/env.py`; an `EnvNoneType` left in a value is
  `Value::Ext(env::EnvNone)`, golden `["env_none", text]`. Strict classes coerce a variable
  with a `TypeAdapter` of the field's type in the default config first and keep the string
  where that fails; below a nested delimiter so does a field of a union with a strict
  member or of a `Literal` of an `IntEnum` or `(int, Enum)` member (`EnumKind::is_int`;
  eos-pydantic has no `(float, Enum)`, which Python counts too). Cases `build` "NoneStr …",
  "Strict …", "Flat parse enums", "Levels enum literal".
- **JSON files.** `JsonConfigSettingsSource` reads the existing files (`Path.is_file`,
  `~` from `HOME` of the environment, the rest of the path joined to the parsed home folder
  as parts, so `~/file` with `HOME=/` is `/file` and with `HOME=.` (no parts) `file`: case
  `json/expanduser`, build "JsonHome home in the working folder, file not readable"),
  UTF-8 with CPython's `UnicodeDecodeError` messages
  and universal newlines, a blank file is `{}`, and merges them with `dict.update`, so a
  file that holds no object raises what `dict.update` raises or gives a dict with other
  keys (`[[1, 2]]` is `{1: 2}`, `["ab"]` is `{"a": "b"}`). A file that cannot be read raises
  the `OSError` with `[Errno n]`. Case `json/build` (`dict.update` message: "FromJson file
  str"; a lone CR kept: "FromJson file cr before an error").
- **Encoding of the JSON files.** `json_file_encoding` is looked up when a file is opened,
  as `open` does, so a name no file needs raises nothing. Module `codecs` ports the lookup
  of `io.TextIOWrapper` on Python 3.13.13: `"locale"` is the locale encoding (UTF-8 on the
  hosts EOS runs on, as for `None`); else C's `_Py_normalize_encoding` runs on the bytes of
  the name's UTF-8 (an ASCII letter, digit or `.` stays, lower-cased; every other byte, so
  each byte of a character that is not ASCII, is a separator, and each run of separators
  becomes one `_`, none at the start or the end), and `encodings.search_function` takes the
  alias of `encodings/aliases.py` (also with `.` as `_`), then imports the first module of
  `encodings` among the alias and the name. The aliases and the modules are tables taken
  from the interpreter (`mbcs` and `oem` do not import on Linux; no module has
  `getaliases`). So `UTF–8`, `utf\u200b8`, `UTF💡8` and `utf８` are UTF-8, `ÜTF-8` (`tf_8`)
  and `utf.8` are unknown. An unknown name raises `LookupError: unknown encoding: name`, a
  codec of bytes (`hex`, `base64`, `rot13`) `LookupError: 'name' is not a text encoding;
  use codecs.open() to handle arbitrary codecs` with the name cut at 400 bytes. A NUL
  raises `ValueError: embedded null character` while `open` parses its arguments, so after
  the check that the file exists and before the file is opened. Other text codecs
  (`utf-8-sig` and `latin-1` too) are `NotPorted`. Cases `json/is_utf8_encoding` (each alias
  and module name, upper case with `-`, and names with each kind of separator),
  `json/build` "JsonEncodingUpper text in UTF-8", "JsonEncodingDash text in UTF-8",
  "JsonEncodingOther no file to decode", and for `JsonEncodingNul`, `JsonEncodingUnknown`
  and `JsonEncodingHex` "no file to open", "a file" and "a file not readable".
- **Checks of files and folders** (module `fs`). `Path.exists()`, `is_file()` and `is_dir()`
  are those of pathlib 3.13 (`pathlib/_abc.py:31-40`): only `ENOENT`, `ENOTDIR`, `EBADF` and
  `ELOOP` (and the `ValueError` of a NUL in the name) count as "not there"; any other error
  of `os.stat` is raised as `OSError(errno, strerror, name)` with the subclass of its errno,
  as a failed `open`, `mkdir` or `write` is. `_existing_files` checks every JSON file before
  the first is read, so a later name that cannot be checked wins over a broken earlier
  file. Cases `json/build` "JsonLongName long name after a broken file", "JsonClosed folder
  not searchable", "JsonNotThere names that are not there"; `get_config_file_path` "config
  dir not searchable", "parent not searchable, file below", "name too long", "link loop",
  "file in the way"; `setup_config_file` "read-only and a file as temporary folder"
  (`NotADirectoryError`).
- **`json.loads`** (`pyjson`) is the C scanner of CPython 3.13: its messages and positions
  in code points, `NaN` and `Infinity`, duplicate keys (first place, last value), the
  limit of 4300 digits of an int. Case `settings/sources/pyjson/loads` (trailing comma
  reported at the bracket: loads "'[1,]' (4)"). The scanner walks arrays and objects
  with its own stack, never the thread's.

**Rules of `config.py` (module `eosconfig`).**
- `get_absolute_path` (`config.py:98-113`): case `settings/eos/get_absolute_path`.
- `is_home_assistant_addon` (`configabc.py:35-40`): either token present, even empty. Case
  `settings/eos/is_home_assistant_addon`.
- `default_data_folder_path` (`config.py:116-158`): `/data` for the add-on, else
  `EOS_DATA_DIR`, `EOS_DIR` (both `resolve()`d) and the platform folder (not resolved) in
  that order, the first that `mkdir(parents=True, exist_ok=True)` creates, else the working
  folder. `Path.resolve()` is `os.path.realpath` of Python 3.13, not strict, ported with its
  link cache and loop handling (`eosconfig::realpath`); every `OSError` of `lstat` counts as
  "no link", a NUL raises `ValueError: lstat: embedded null character in path` (case
  `get_config_file_path` "platform folder with NUL"). Where `resolve()` of `EOS_DATA_DIR` or
  `EOS_DIR` raises before `data_dir` was bound, the warning of the `except` clause raises
  `UnboundLocalError`; `os.environ` holds no NUL, so this is not recorded. `realpath`,
  `mkdir` and the lookup of the configuration file keep names as bytes (`PathBuf`), as
  Python's `str` with surrogates (`surrogateescape`) does; where Python returns a path
  whose name is not UTF-8, the port has done the same on disk and returns
  `Error::NotUtf8Path` with the bytes (`get_config_file_path_os` returns them as a
  `PathBuf`). The replay compares those bytes with the recorded ones (cases
  `default_data_folder_path`, `get_config_file_path`, `setup_config_file` "link not UTF-8";
  `get_config_file_path` "link not UTF-8 after the file" returns the file found first). Case
  `settings/eos/default_data_folder_path` (`..` kept: "data dir relative"; order
  swapped: "data dir before eos dir"; absolute link target appended: "link
  absolute"). `lazy_data_folder_path_settings` (`config.py:863-876`): case
  `settings/eos/lazy_data_folder_path_settings`.
- `ConfigEOS._get_config_file_path` (`config.py:1447-1534`): case
  `settings/eos/get_config_file_path` (the `EOS_DIR/EOS_CONFIG_DIR` folder dropped:
  "eos dir and config dir").
- `ConfigEOS._setup_config_file` (`config.py:1536-1577`) and the file part of
  `lazy_config_file_settings` (`config.py:822-861`, with the package-root check
  `_setup_config_file` lacks): the minimum file `{ "general": { "version": "…" } }`, and in
  a folder that cannot be written the same file in the folder `mkdtemp` gives. Cases
  `settings/eos/setup_config_file`, `settings/eos/lazy_config_file_settings` (no fallback:
  setup "read-only folder"; `/` as package root not containing everything: lazy
  "package is root"). The class attributes the reference sets
  (`GeneralSettings._config_file_path`, `ConfigEOS._config_file_path`) are the caller's.
  The write to the temporary folder is `Path.write_text`: the error of creating the file
  names it (`NotADirectoryError: [Errno 20] Not a directory: '…/EOS.config.json'`), that
  of writing to the open file does not (`OSError: [Errno 27] File too large`). Case
  `settings/eos/setup_config_file_no_space` (`RLIMIT_FSIZE` of 0, `SIGXFSZ` ignored),
  replayed in a child process that `sh` starts with `ulimit -f 0`; its worlds hold no
  files, so that creating them works under the limit.
- The source order of `ConfigEOS.settings_customise_sources` (`config.py:1043-1061`,
  `eosconfig::CONFIG_EOS_SOURCES`): case `settings/eos/config_eos_sources`; what each
  returns and their merge, the source of highest priority winning: case
  `settings/eos/config_eos_source_values`.
  `former_section` (`config.py:992-998`): case `settings/eos/former_section` ("GENETIC0"
  not recognized: "genetic0"). `loaded(position)` (`config.py:1000-1019`) with
  `former_planning_values` (`optimization/optimization.py:114-130`,
  `eosconfig::former_planning_values`): a former section that is a dict gives its
  planning fields in the order of `FORMER_PLANNING_FIELDS` (`optimization.py:41-50`),
  `genetic0` without `horizon_hours`, `penalties` given as text decoded with `json.loads`
  (its errors raised; also the value of a member of a `str` enum), followed by the values
  of `optimization`, which replace those of the same name in their place. Where
  `optimization` holds `penalties` itself, the decoded `penalties` of the section only keep
  that place, so one that holds a lone surrogate is no error (syntax errors still raise).
  Case `settings/eos/loaded_source` ("former genetic", "top level first", "genetic0 without
  horizon", "penalties text", "penalties broken", "penalties str enum", "penalties
  replaced, lone surrogate", "penalties replaced, broken", "penalties replaced below the
  section").
- `_merge_settings` (`config.py:161-187`) of dicts and other values: case
  `settings/eos/merge_settings` (no recursion: "deep").
- `_keep_out_of_config_file` (`config.py:193-252`): case
  `settings/eos/keep_out_of_config_file` (`runtime` not holding a section: "runtime
  dict below"; an emptied section removed: "section emptied"; a section removed since
  the build filled again: "removed since built, file below").
- `SettingsEOS.settings_customise_sources` (`config.py:482-497`): the init values only,
  the environment ignored. `eosconfig::settings_eos_class()` declares the 21 field names of
  `config.py:407-473` with `Any` in place of their model types (which other packages
  declare) and the config of `config.py:475-480`; it serves the sources, not validation.
  Case `settings/eos/settings_eos_build`.

**Sizes and depth.** `json.loads` counts each array and object against
`Py_C_RECURSION_LIMIT` (10000) less the C frames of its caller: a script calling it at its
top level decodes 9998 levels, the recorder fewer (9998 levels raised there), so the exact
boundary depends on the caller and is outside parity. The port raises `RecursionError`
beyond 9998 (`pyjson::MAX_DEPTH`); the cases prove 9000 levels (every caller) and 10000
(no caller). The nested delimiters of a name and the init values set any depth (Python
builds both without recursion). The walks named here keep their own stack on the heap
(module `deep`) and walk model instances (their fields, extra and private values) like
lists and dicts; the claim is no wider than these walks and the depths of the cases below.
`Clone`, `py_eq` and `Debug` of a `Value` do not recurse on the stack (eos-pydantic), so
copies and comparisons are theirs; `Dict::get_mut`, `insert` and `remove` change a dict in
place. The walks: the merge of the sources (`deep_update`), the descent along nested
delimiters (`deep::at_path`), `_merge_settings`, `_keep_out_of_config_file`, a value
replaced under a key (`deep::insert`), and the drop of values given up
(`deep::drop_value`), also of what a source or a walk leaves when it raises. `Drop` of a
`Value` recurses (eos-pydantic): 30,000 levels of dicts end the process with a stack
overflow on a 2 MiB thread. So what the crate returns and holds whose depth the input
sets is a `deep::Deep` (the instance of `settings::construct` and `validate`, the values
of each source, `Built`, the init values of a source, the results of `deep_update`,
`merge_settings` and `loaded_source`), which drops it with `deep::drop_value`; a value
taken out with `Deep::into_inner` is the caller's to drop that way. `pyjson::loads`
returns a plain `Value` (9998 levels at most, which `Drop` takes on a 2 MiB thread).
Stopgap, kept: validation and serialization in eos-pydantic drop copies of their input
with the recursive `Drop` (`validate_model` replaces `state.data`, the fields validated so
far, by a new copy before each field; a `ValidationError` holds the input), and the
serializer recurses. So validation (`settings::validate`, the `TypeAdapter` of the strict
coercion) and the dump of the init values run, for a value of more than 64 levels, on a
thread with 16 KiB of stack a level (`deep::on_stack_for`), and a system that gives no
such thread raises `MemoryError`; without it, `deep_walks` and `construct_deep` abort (a
model with `validate_default` holding 30,000 nested dicts; measured on eos-pydantic part
2). Values equal past 9,999
levels compare unequal (`py_eq`), where Python raises `RecursionError`; only the stripping
of defaults and `_keep_out_of_config_file` compare such values, and the defaults are not
as deep as the input, while Python's `_keep_out_of_config_file` raises long before (see
below). Case `settings/sources/build_deep` (each source with 9000
levels from the environment, 9000 nested delimiters, also over a list of 9000 levels, a
JSON file, init values, and the validated fields; each value as its chain of single items)
replays on a 2 MiB thread in a child process (`tests/child`), and so do case
`settings/sources/construct_deep` (`cls(...)` with 30000 nested delimiters, a variable
over them, a variable that raises after them, a model of 9000 lists and one of 30000 dicts
as init value, the instance dropped by the test), the tests `deep_walks` (the copy of init
values that hold a model of 9000 lists, the drop of a model of 30000 dicts and of 30000
dicts), `deepest_json` (9998 levels, also below 9000 delimiters and merged along them) and
`deep_merges` (`_merge_settings` and `_keep_out_of_config_file` 9000 levels deep).
Measured by taking each back, before eos-pydantic part 2: models walked as leaves in the
drop, `Dict::insert` in place of `deep::insert` below the delimiters, the plain `Drop` in
`Deep`, the plain `Drop` in `deep::drop_value`, and a plain `Dict` for the result of
`explode_env_vars` abort `construct_deep` (the drop also `deep_walks`); keeping what a
failed walk rebuilt aborts the unit test `rebuild_drops_what_an_error_leaves`.

**`RecursionError` of the Python walks: not emulated.** `deep_update` of pydantic,
`_replace_env_none_type_values` of the environment source, and `_merge_settings` and
`_keep_out_of_config_file` of `config.py` call themselves once per level of nested dicts,
so Python raises `RecursionError: maximum recursion depth exceeded` once the levels and
the frames of the caller pass `sys.getrecursionlimit()` (1000): two dicts nested 1,100
levels deep raise in all three functions of `config.py` and pydantic called from a
script, 400 levels do not. Where that limit lies depends on the caller, not on the input,
so the port does not raise there: it returns the result Python returns below the limit,
at any depth (`deep_merges`, `deepest_json`). `json.loads` keeps its own limit (above).

**Left out.**
- pydantic-settings: the CLI source, reading a dotenv file (EOS never sets `env_file` and
  no caller passes `_env_file`, so `DotEnvSettingsSource` returns `{}`; an `env_file` gives
  `Error::NotPorted`), secrets folders (`secrets_dir`, `NotPorted`), the TOML, YAML,
  pyproject and cloud providers, the `NoDecode` /
  `ForceDecode` annotations (only `enable_decoding`), a JSON
  encoding other than UTF-8 (see above), `~user` and `~` without `HOME` (`NotPorted`), the warnings
  (`_settings_warn_unused_config_keys`, incomplete fields) and the debug log,
  `settings_cached`. The set of init names counts only `str` keys, so a non-`str` key
  that reaches `_settings_restore_init_kwarg_names` (only with a case-sensitive config)
  could change the order of a colliding set. `alias_path_args` of `_get_alias_names` (no
  caller of the ported sources passes it).
- Stopgap, kept: an explicit `populate_by_name=False` next to `validate_by_alias=False`
  without `validate_by_name`. `Config::populate_by_name` of eos-pydantic is a `bool`, so it
  reads as not given and `utils::validate_by_name_enabled` returns `True`, where Python's
  `_validate_by_name_enabled` returns `False` (a field name then counts in the environment
  and in the init values). Not recorded, since the port cannot express the input.
- `json.loads` of a lone surrogate escape, a high one (`\ud800`) that no low one follows or
  a low one (`\udc00`) alone, gives a `str` with a lone surrogate, which a Rust `String`
  cannot hold. Such escapes are plain ASCII, so they reach the scanner from an environment
  variable or a file. The port decodes the whole document first, so a syntax error comes
  first and a string that a later duplicate key replaces is no reason; it returns
  `JsonError::LoneSurrogate` only where a lone surrogate is left in the result. The
  recorder writes such a result as `{"lone_surrogate": true}` (case `pyjson/loads`, calls
  `'{"a": "\\udc00", "a": 0}' (23)`, `'["\\ud800",]' (11)`, `'"\\ud800"' (8)`). Where the
  source gives a decoded scalar up, a scalar that holds one needs no Rust string:
  `_decode_union_value` keeps the text of the variable (`pyjson::loads_container`; build
  "Unions union text of a lone high surrogate", "... low surrogate"), and a list or dict
  that holds one is `LoneSurrogate`.
- `config.py`, other packages: `GeneralSettings` and its validators (`config.py:255-399`),
  the model types of the `SettingsEOS` fields (`config.py:401-480`), `SettingsEOSDefaults`
  and its validators (`config.py:500-612`), `ConfigEOS` as a singleton with its life cycle
  (`config.py:615-821`, `878-990`, `1021-1041`, `1062-1446`, `1579-1754`: the CLI, runtime,
  init, env, dotenv, file and secret sources with their flags, `remembered` with
  `convert_former_source` and `move_former_import_limit`, `merge_settings`, nested values,
  backups, `to_config_json`, `to_config_file`), `_merge_settings` into a model (needs
  `core/pydantic.py:merge_models`, `NotPorted`), and `configmigrate.py` entirely.

## Model helpers of `core/pydantic.py` (`eos-coremodel`)

The parts of `akkudoktoreos/core/pydantic.py` that do not hold dates (lines 1–955 and
1519–1540): `deep_merge`, `merge_models`, `PydanticModelNestedValueMixin`
(`track_nested_value`, `_validate_path_structure`, `get_nested_value`,
`set_nested_value`, `_set_nested_value`, `_get_key_types`, `_initialize_value`),
`PydanticBaseModel` (`model_config`, the `_uuid` private attribute, `__hash__`,
`reset_to_defaults`, the overridden `model_dump` and `model_dump_json`, `to_dict`,
`from_dict`, `to_json`, `from_json`, `_field_extra_dict`, `field_description`,
`field_deprecated`, `field_examples`) and `set_private_attr` / `get_private_attr` /
`del_private_attr`; and the leaf modules `core/types.py`, `core/decorators.py`,
`utils/stringutil.py` and `NumpyEncoder` of `utils/utils.py`. Built on `eos-pydantic`
for validation and dumps, `eos-time` for Python's `str` methods and `int()`.

Recorded by four targets on the models of `parity/coremodelmodels.py` (eighteen small
models written for the cases and 22 date-free classes of five EOS models, declared again
in `crates/eos-coremodel/tests/common`): `parity/targets/coremodelnested.py` (golden
`parity/golden/coremodel/nested`, 438 calls), `coremodelbase.py` (`base`, 520),
`coremodeljson.py` (`json`, 546: CPython's `json.dumps`, `json.loads` and `list.sort`,
which the base model and the other call sites of EOS use for their JSON) and
`coremodelleaf.py` (`leaf`, 141), 1,645 calls. Calls the recorder cannot write (Python
functions as keys or as `default`, values nested 9,993 to 50,000 levels) are pinned in
`crates/eos-coremodel/tests/dumps.rs` and `tests/deep.rs` against the results CPython
3.13 printed for the same calls. Values cross in the tagged
form of `parity/pydanticcodec.py`, `PydanticUndefined` as `["undefined"]`; exceptions with
their chain of `__cause__`. No case uses a tolerance.

**How the port expresses Python objects.**
- A model instance is a `Value::Model` the caller owns. Where Python changes an instance
  in place (`set_nested_value`, `reset_to_defaults`) the port takes `&mut Value`. The walk
  of `_set_nested_value` keeps the path of steps from the instance to the value it is at
  (attribute, root, list index, dict key) and changes that value in place, so what Python
  changes through a reference (a list it extends, a nested model it assigns to, a value
  it initializes on the way) changes inside the instance here too, also when the call
  raises later. Proved by `nested/set_nested_value` ("list extended", "none model
  replaced", and "list extended wrong type", which raises after it extended the list).
- `model.__pydantic_validator__.validate_assignment(...)` validates whatever the config
  says: `eos_pydantic::model::validate_assignment`, which validates without
  `validate_assignment=True` and into a frozen model; a frozen *field* still fails. Case
  `set_nested_value` ("frozen model" and "frozen model none" set the field of a frozen
  model, as pydantic does).
- The private state (`_model_private_state`, a `WeakKeyDictionary` keyed by the instance)
  is a `PrivateStore` the caller owns and passes. Python finds an entry by `hash(model)`
  (`hash(_uuid)`) and then by `==` with the instance that made it (the owner) as the
  owner is at the time of the lookup, and drops it with the owner; a copy that shares the
  `_uuid` (`model_copy`) finds the owner's state while it compares equal to the owner and
  gets its own once it differs. The store cannot see the owner (the caller owns it, and
  `eos-pydantic` gives no handle that several owners share), so an entry keeps the owner's
  identity (the address of its `ModelInstance`) and a snapshot of the owner taken when the
  store last saw it (`set`, `del`, `track_nested_value` and `set_nested_value` through the
  owner); a lookup takes the first entry with an equal `_uuid` whose owner is the instance
  itself or whose snapshot is equal to it. Cases `base/private_attr_steps` ("copy",
  "owner changed", "empty uuid": two instances with the empty `_uuid` share the state while
  they compare equal) and `nested/copy_set_nested_value` (a callback registered on the
  original: "original changed, copy equal", "original changed, copy differs"). What
  remains different: a change the store does not see leaves the snapshot behind —
  `set_private_attr(a, "k", 1); b = a.model_copy(); a.x = 2` (by `model::setattr`, not
  through the store); `get_private_attr(b, "k")` is `None` in Python (`b` is no longer
  equal to `a`) and `1` here (`b` equals the snapshot). An entry lives as long as the
  store, not as long as its owner, unless the caller calls `PrivateStore::forget` for the
  owner; a new instance at the address of a dropped owner with the same `_uuid` counts as
  the owner. The exact behaviour needs a model instance behind a shared handle in
  `eos-pydantic`'s `Value` (an `Arc` with interior mutability), so that an entry can hold a
  `Weak` reference to its owner, compare with its current state and end with it (marked
  `WAITING (eos-pydantic)` in `PrivateStore`).
- A callback of `track_nested_value` is a Python function object: a `Value::Ext` made by
  `pydantic::function`, whose `id()` is the address of the shared object. The registry is
  a dict of lists of them as in Python. Case `track_nested_value`, `set_nested_value`
  ("callback same function twice": a function called once per registered path).
- `hash(instance)` is `hash(self._uuid)`: `eos_pydantic::value::py_hash` (Python's
  SipHash-1-3 of a `str` with the key of `PYTHONHASHSEED=0`, which the recorder pins, and
  CPython's tuple hash). With another seed Python's value differs. A tuple holding a
  `PydanticBaseModel`, whose items `py_hash` does not hash, combines the hashes of its
  items with this crate's copy of the tuple hash (`pyhash::tuple_hash`, marked `WAITING
  (eos-pydantic)`; a unit test checks it against `py_hash`). Case `base/model_hash` (22).

**Type hints.** `_get_key_types` walks `model_fields[key].annotation` with
`typing.get_origin` and `get_args`; `_initialize_value` and the type checks of the walk
look at the objects it returns and write their `repr` into messages. A `Type` of
`eos-pydantic` says what pydantic validates, not how Python spells it: `Optional[X]` and
`X | None`, and `list[X]` and `typing.List[X]`, are one `Type` each but different objects
to the mixin. `hint::Hint` is the Python object; `hint::from_type` reads the spelling
from a `Type` (`Optional`, `list`, `dict`, `set`, `frozenset`, `tuple[X, ...]`, the bare
classes of `Type::Bare`, `Literal`, `Any`, type variables with their bound, `Annotated`
with the `repr` of its metadata (`FieldInfo(...)`, `StringConstraints(...)`), classes
with the module and qualified name they state, `<class 'uuid.UUID'>` of an extension
type), and `hint::register_model` records the hints of the fields whose spelling differs
(in the tests: `Settings.home`, `typing_items`, `pep_map`; the `typing.List` fields of
the Tibber and forecast models). `_get_key_types` takes a type variable as its
`__bound__`, else `Any` (`Boxed`, a generic model left open). An enum class has no
module in `eos-pydantic`: `hint::register_enum` records it (marked `WAITING
(eos-pydantic)`), else `__main__`. Case `nested/get_key_types` (146 calls, one per field
of 20 classes; the separator of
`X | None` changed fails calls 4 and 13, `initialize_value` call 3, `track_nested_value`
call 4, `validate_path_structure` calls 3 to 6 and 23 and `set_nested_value` calls 12, 13
and 43).

**Rules and their cases.**
- **Paths**: slashes stripped, split on `/`, empty segments kept; list indices by
  `int()` of the segment (white space, underscores, `+`, Unicode digits, 4301 digits with
  the `ValueError` of the digit limit, huge numbers with `cannot fit 'int' into an
  index-sized integer`), negative indices, dict keys as strings, extra attributes,
  private attributes and computed fields through `getattr`, a name that does not exist
  with Python's `AttributeError`, `__signature__` with the `AttributeError` of pydantic's
  `LazyClassAttribute` (`'__signature__' attribute of 'Settings' is class-only`). Cases
  `get_nested_value` (70), `validate_path_structure` (42).
- **`set_nested_value`**: assignment with validation at the final key, `ValueError
  ("Error updating model: ...")` from the `ValidationError`; `None` on the way
  initialized from the first type of `_get_key_types` (`model_construct()` for a model,
  `[]`, `{}`), `X | None` and `Annotated` refused with `Unsupported type hint`; lists
  extended with initialized items up to an index (the first item initialized before the
  bound on the count of items is checked, as Python fails on the first item); raw assignment into lists and dicts
  after an `isinstance` check of the item type (`bool` is an `int`, `typing.Any` raises
  `TypeError: typing.Any cannot be used with isinstance()`); a root model refused at the
  final key (`'Tags' object has no attribute 'validate_and_set'`); a type variable taken
  as its bound (a model initialized) or `Any`. Then the callbacks of
  the set path and its parents in the order of registration, each function once per
  path; the error of a callback is passed on after the assignment. Case
  `set_nested_value` (116; the registry walked in reverse fails calls 72 and 77, a callback
  error ignored fails calls 80 and 81; "extension of enum refused" asks for index
  1,048,577 of a list of one item, one beyond the bound below, and gets the `TypeError`
  of the enum's initialization). Before the walk, `set_nested_value` reads the old value
  of the path with `get_nested_value` (for the callbacks), also when no callback is
  registered: a computed field on the path is read once more, as in Python. The port
  walks the path without copying what it finds. Case `set_nested_value_reads` (7: a
  counter in the getters of the computed fields of `Counted`; walking only with
  callbacks fails calls 0 and 2).
- **`track_nested_value`**: the path checked by `_validate_path_structure`, errors
  wrapped in `ValueError("Path '...' is invalid: ...")`. Case `track_nested_value` (15).
- **`_initialize_value`**: list, dict, model by `model_construct()` (required fields
  missing, `RootModel` raising), `int()`, `float()`, `str()`, `bool()`, an enum class
  raising `EnumType.__call__() missing 1 required positional argument: 'value'`, `Any`
  raising `Any cannot be instantiated`, `frozenset[str]` refused with `Unsupported type
  hint`. A failure of `model_construct()` (eos-pydantic's error, `RootModel` without its
  root) is wrapped as `TypeError("Failed to initialize model '...': ...")`. Case
  `initialize_value` (36).
- **`deep_merge` / `merge_models`**: dicts merged by key in the order of the source, new
  keys last, everything else replaced; `merge_models` dumps with `exclude_unset=True` and
  without computed fields. Cases `base/deep_merge` (17; swapped operands fail calls 0 to
  7), `merge_models` (8).
- **Dumps**: `model_dump` passes `exclude_computed_fields=not include_computed_fields`
  as a default (`kwargs.setdefault`), so it includes the computed fields unless one of the
  two says otherwise, and an explicit `exclude_computed_fields=False` wins over
  `include_computed_fields=False`; `model_dump_json(*args, indent=None, **kwargs)` is
  `json.dumps(self.model_dump(*args, **kwargs), indent=indent, default=str)`, a dump in
  Python mode unless the caller passes `mode="json"`, so a field `b=b'ok'` is written as
  `"b'ok'"` (the `str` of the bytes) and only `mode="json"` converts it to `"ok"`; the
  indent may be a number or a text (`pyjson::Indent`); `to_dict`, `to_json`. Cases
  `model_dump` (19), `model_dump_json` (18, with `by_alias=True` on a field with an alias
  and the indents `"\t"` and `""`), `to_dict`, `to_json` (4 each; the default of
  `include_computed_fields` changed fails calls 0 and 1 of each, the two models with a
  computed field).
- **`from_dict` / `from_json`**: `model_validate` of the dict, of `json.loads` of the text
  (Python-mode validation: `"1.5"` for a float passes, NaN and big ints read by Python's
  scanner). Cases `from_dict` (5), `from_json` (18).
- **`reset_to_defaults`**: `setattr` of every field to its default or a new factory
  value, with validation; `ValidationError` (also of a frozen model or field),
  `AttributeError` and `TypeError` skipped, other exceptions (a `KeyError` of a
  validator) passed on, with the fields before the failing one already reset; a required
  field of type `Any` gets `PydanticUndefined`, an unvalidated `None` default fails and
  keeps the value. Case `reset_to_defaults` (10; the replay compares the instance after
  the call and the error together, and a field changed before the error is passed on
  fails call 4).
- **Field metadata**: `_field_extra_dict`, `field_description` (`json_schema_extra`
  first, then `description`; computed fields by description, docstring,
  `json_schema_extra`), `field_deprecated`, `field_examples`. Cases `field_extra_dict`,
  `field_description`, `field_deprecated`, `field_examples` (96 each).
- **The base model**: `model_config` (`arbitrary_types_allowed`, `use_enum_values`,
  `validate_assignment`) and `_uuid`, a random UUID 4 string per instance. Cases
  `base_config`, `uuid_factory_shape`.
- **`json.dumps`** of CPython 3.13 (`pyjson::dumps(value, &DumpsOptions)`, the C encoder
  `c_make_encoder`, with or without an indent, walked with a stack of its own): the
  keywords `skipkeys`, `ensure_ascii`, `check_circular`, `allow_nan`, `indent`
  (`Indent::Width`, `' ' * n`, none for 0 and below, or `Indent::Text`), `separators`,
  `default` (`JsonDefault::Raise`, `Str` or `Function`) and `sort_keys`, with Python's
  defaults (`DumpsOptions::default()`). Separators `", "` and `": "`, with an indent `","`
  and a new line with the indent; a top-level str written without the encoder (no indent);
  `ensure_ascii` escapes with surrogate pairs, without it only `"`, `\` and the control
  characters are escaped; floats by `repr`, `NaN`, `Infinity` (`allow_nan=False`:
  `ValueError: Out of range float values are not JSON compliant: nan`, also of keys);
  keys of str, int, float, bool and `None` (else `TypeError: keys must be str, int,
  float, bool or None, not tuple`, or left out with `skipkeys`; a dict whose keys are all
  left out is `{}` without a new line); `StrEnum` as str, `IntEnum` as int, `np.float64`
  as a float (a subclass of float, as value and key, before `default`), other objects
  through `default`; ints beyond 4300 digits raise the `ValueError` of the digit limit.
  Cases `json/json_dumps` (153; the item separator of the indented form changed fails
  calls 77 to 79, 81 to 83, 93 and 94), `json_dumps_options` (55: each keyword alone, the
  combinations of the call sites of EOS outside `server/dash` — `config/config.py` saving
  with `indent=4, sort_keys=True, ensure_ascii=False`, `prediction/predictionabc.py` with
  `sort_keys=True, default=str`, `prediction/pvakkuadaptstore.py` with
  `allow_nan=False, separators=(",", ":")` and others — and sorted keys whose order or
  error follows from the algorithm), `json_dumps_nested` (16: 999 to 2,000 nested lists
  and dicts), `leaf/numpy_json` (30).
- **`sort_keys`** sorts the items of a dict as `PyList_Sort(PyMapping_Items(dct))` does:
  `pysort::sort` is CPython 3.13's `list.sort` (`count_run`, `binarysort`, the galloping
  `merge_lo` and `merge_hi`, the powersort run stack), with the comparisons Python makes
  in the order it makes them and the same operand on the left, so that keys that do not
  compare raise Python's `TypeError: '<' not supported between instances of 'int' and
  'str'` and NaN keys end where Python puts them. Case `json/list_sort_trace` (19: every
  comparison of `list.sort` on lists that reach each part of the algorithm, compared one
  by one; `MIN_GALLOP` 6 or 8, an off-by-one in `powerloop`, `merge_force_collapse`
  merging the last two runs, binary insertion only and the other changes tried each
  fail). When a comparison raises, the list stays as `listobject.c` leaves it: the runs
  reversed by `count_run` and the insertions of `binarysort` stay, `merge_lo` and
  `merge_hi` copy their temporary run back on the failure path as on success, and the
  order reached is applied before the error is passed on. Case `json/list_sort_raising`
  (202 lists of generated keys whose n-th comparison raises: the comparisons made, the
  error and the list after it; the order dropped on the error, or no copy back in
  `merge_lo` or in `merge_hi`, each fail). The comparisons themselves walk tuples and
  lists with a stack, item by item as `tuplerichcompare` does (`==` with the identity
  shortcut of `PyObject_RichCompareBool` for the objects CPython keeps once: `None`, the
  bools, ints from -5 to 256, the empty str and tuple, str of one Latin-1 character, enum
  members; then `<` of the first pair that differs); a single key is not compared. A
  numpy scalar or array is refused (below); a function or any other object takes
  Python's `TypeError: '<' not supported between instances of 'int' and 'function'`
  (`tests/dumps.rs`).
- **`check_circular`**: Python finds an object `default` is still working on by its
  identity (`id`), which the values of `eos-pydantic` do not have. A `JsonDefault::Function`
  says "the object I was called with" with the token `pyjson::argument()`, alone or
  anywhere in the list, tuple or dict it returns (`return obj`, `return [obj]`,
  `return {obj: 1}`). The encoder treats the token as that object wherever it meets it:
  with `check_circular` it is found among the markers after one call (`ValueError:
  Circular reference detected`), without it is handed to `default` again; as a key it is
  the object (`keys must be ... not frozenset`, or left out), and `sort_keys` compares
  the object (`tests/dumps.rs`: `ValueError("bad")` and `frozenset({nan})`, values not
  equal to a copy of themselves, each with Python's result and number of calls). Besides
  the token, an extension object is found by its `Arc`. Where the value of a `default`
  holds no token, the port also takes a value of the same type equal to the object for
  the object (by `==`, which is false past Python's limit), so a `default` written
  without the token still
  meets Python where it returns a copy of its argument. What remains, only for a
  `default` whose value holds no token:
  - false positive: a new object of the same type equal to the argument (`return
    bytes(bytearray(obj))`) raises `ValueError: Circular reference detected` after one
    call, where Python calls `default` again with the new object (`[0]` after two calls
    for a `default` that returns 0 the second time);
  - false negative: a copy that is not equal to the argument (an exception, a container
    holding NaN, a value nested so deep that `==` raises `RecursionError`) is not
    found, and `default` is called again with the copy, where Python raises after one
    call.
  With the token, a copy is another object, as in Python (`[copy, obj]`: two calls, then
  the `ValueError`). No call site of EOS has a `default` that returns its argument (`str`
  and `NumpyEncoder.default` return other types). Cases `json_dumps_options` ("default
  identity", "default identity nested", "default wrap").
- **`json.loads`** (`pyjson::loads`): the C scanner's values, its 4300-digit limit, and
  its `JSONDecodeError` messages with line, column and position in characters (a BOM,
  trailing commas at the comma, control characters, bad escapes); a str with a lone
  surrogate, which a Rust `String` cannot hold, makes it return the typed error
  `LoneSurrogate` after every syntax error and only if the str is still in the value (the
  value of a key that a later item of the same key replaces is not). Case `json_loads`
  (101).
- **Leaf modules**: `str2bool` (a bool as it is; a str stripped, lowered and matched
  against the accepted words; anything else, the int `1` too, refused with
  `ValueError: Invalid boolean value: <str of the value>`), `FillMethod`,
  `ResampleMethod`, `BoundaryMode`, `classproperty.__get__` (the descriptor without owner,
  `RuntimeError` without `fget`), `NumpyEncoder.convert_numpy` and `dumps`. Cases
  `leaf/str2bool` (40; dropping `"on"` fails calls 7 and 16), `literal_values`,
  `classproperty_get`, `convert_numpy`, `dumps`.
- **numpy scalars** (`utils::NumpyScalar::text` and `repr`, numpy 2.4): a float64 as
  Python's `repr` of the float; a float32 with its shortest digits, of two candidates as
  near the one the exact value rounds to half to even (Dragon4; Rust's shortest form may
  take the other, so the port formats again with that many digits and keeps the result if
  it reads back), positional for 0 and `1e-4 <= |x| < 1e6` with the lower bound compared
  as float64 (`np.float32(1e-4)` is `1e-04`), else scientific with an exponent of at least
  two digits (`1.6777216e+07`); ints in decimal; `np.float32(0.1)`, `np.int64(-5)`,
  `np.True_`. The errors of the encoder name numpy classes by `tp_name`
  (`numpy.int64`, `numpy.bool`). Cases `leaf/numpy_text` (35), `numpy_text_each` (2
  sweeps: 3,000 float32 of random bits and magnitudes, 1,000 float64 of random bits).

**Surprising behaviour of the reference, ported as is.**
- `set_nested_value` sets a field of a model with `frozen=True` (the validator does not
  check the model's `frozen`), and a change made on the way stays when the call raises
  afterwards.
- `_get_key_types` keeps `X | None` whole but unwraps `Optional[X]`, so a `None` field
  annotated `X | None` cannot be initialized on the way while one annotated
  `Optional[X]` can.
- A path into a bare `list` or `dict` field raises `IndexError: list index out of range`
  (`_get_key_types` returns one type, the walk asks for the second).
- `convert_numpy` turns only the NaN items of the top level of an array into `None`; a
  NaN deeper in stays NaN, and `dumps` writes it as `NaN`.
- `model_dump_json` writes sets, bytes and other objects that `json` cannot write as
  their `str` (`default=str`), and refuses tuple keys with the `TypeError` of `json`.
- `hash(instance)` is the hash of `_uuid`: two equal instances hash differently, and the
  hash changes when `_uuid` is assigned.

**Limits of the port** (where the reference runs until the memory or the C stack is
exhausted; tests in `crates/eos-coremodel/tests/limits.rs` and `tests/deep.rs`, none
allocating by the size it checks, the deep ones on a thread with a 2 MiB stack in a child
process):
- `set_nested_value` appends at most `LIST_EXTENSION_LIMIT` (1,048,576) items to a list
  and raises a typed `MemoryError` beyond (counted from the end of the list: ten items
  extend up to index 1,048,585, a unit test of `extension_target`); `pyjson::dumps`
  refuses an indent wider than `INDENT_LIMIT` (16,777,216 spaces) with `MemoryError`
  (`indent_allowed`, tested at 16,777,216 and 16,777,217).
- **Depth.** Python's helpers recurse until the interpreter
  stops them, at a depth that depends on the stack of the caller; measured at the top
  level of a script with CPython 3.13.13: `deep_merge` of nested dicts fails at 997
  levels, `merge_models` at 497 levels of the update (`copy.deepcopy`), `json.loads` at
  the 9,999th open container, `json.dumps` when it opens the 9,999th container. The port
  has two bounds of its own and one of Python's:
  - `pydantic::DEPTH_LIMIT` (600 nested containers; list, tuple, dict, set, frozenset and
    model each count, the value itself too): the model helpers (`deep_merge`,
    `merge_models`, get, set, track, `reset_to_defaults`, dumps, `from_dict`, private
    state) refuse a deeper value with `RecursionError: maximum recursion depth exceeded`
    before they copy, compare or hand it to `eos-pydantic`. The bound dates from an
    `eos-pydantic` that cloned, compared, printed and dumped by recursion; it now drops by
    recursion only (about 30,000 levels on a 2 MiB stack), also inside the assignments and
    validations the helpers run, where this crate cannot take a replaced or rejected value
    apart itself. So the bound stays (marked `WAITING (eos-pydantic)` at `DEPTH_LIMIT`)
    until `Value` drops without recursion; then Python's own limits can decide. Their
    own walks (`deep_merge`, the walk of a path, the depth count) use a stack of their own
    and borrow until a copy is needed. `set_nested_value` checks the bound at the place
    the value goes (each key of the path one level down) before the walk changes
    anything, so a value the port refuses leaves the instance as it was, also where the
    walk would fill in lists on the way (`grid = []`, `grid/0/0` = 598 lists: Python
    assigns, the port raises and `grid` stays `[]`); the same at a dict (`tests/deep.rs`).
    Python makes those changes and keeps them where it raises later.
  - `pyjson::LOADS_DEPTH_LIMIT` (500): `loads` refuses the 501st open container with
    `RecursionError: maximum recursion depth exceeded while decoding a JSON array from a
    unicode string` (or `object`, the kind of the container, as Python), so that every
    value it returns passes through the model helpers inside a model.
  - `pyjson::DUMPS_DEPTH_LIMIT` (9,998), Python's own at the top level of a script: an
    open array or object holds one, the value a `default` returned holds one while it is
    written, a call of a Python function as `default` (also `JSONEncoder.default`) needs
    two more and a call of `str` one; the 9,999th container raises `RecursionError:
    maximum recursion depth exceeded while encoding a JSON object`, a call that does not
    fit `maximum recursion depth exceeded` (`str`: `... while getting the str of an
    object`). Below deeper callers Python fails earlier; the port always counts from the
    top level. Measured: 9,998 nested lists are written and 9,999 refused; 9,996 lists
    around an object whose `default` returns `[1]` are written and 9,997 refused;
    `default=str` fits below 9,997 lists, not 9,998; a `default` returning its argument
    with `check_circular=False` is called 9,997 times.

    Below the open containers CPython needs levels for what it calls, and the port counts
    them as it does (`held` the open containers and values of `default`, the limit
    9,998): an exception raised by the C code is built one level deeper (`held + 1`,
    else `... while calling a Python object`: the key `TypeError`, the int beyond 4300
    digits); the `repr` in the message of NaN without `allow_nan` one (`... while getting
    the repr of an object`); `JSONEncoder.default` two for the call (plain message) and a
    third for its `TypeError` (`while calling`); the lookup in the markers that finds a
    circular reference one (`... in comparison`); `sort_keys` compares the items at two
    levels below the dict's place, each level of tuples one deeper (`... in comparison`),
    and builds the `TypeError` of a comparison one deeper again. `tests/deep.rs` pins
    203 calls, 30 cases at 9,993 to 9,999 lists, against the output of this script at the
    top level of a script (the report of the second reading found four of them):

    ```python
    def nest(n, leaf):
        x = leaf
        for _ in range(n):
            x = [x]
        return x
    json.dumps(nest(n, leaf), **keywords)
    ```

    For example: bytes without `default`, `TypeError` at 9,995 lists, `while calling` at
    9,996, plain at 9,997; `{"b": 2, "a": 1}` sorted, written at 9,996, `in comparison`
    at 9,997, a single key written at 9,997; NaN with `allow_nan=False`, `ValueError` at
    9,997, `while getting the repr` at 9,998; `{1: 1, "a": 2}` sorted, `TypeError` at
    9,995, `while calling` at 9,996, `in comparison` at 9,997; a `default` returning
    `[pyjson::argument()]`, `ValueError` at 9,995, `in comparison` at 9,996. Two keys
    `(t,)` and `(t, 1)` with `t` nested 1-tuples sort at the top level up to 9,996
    tuples and raise `in comparison` at 9,997 (two copies of `t`: compared to the 0
    inside); the port walks them with a stack, also at 50,000. Other values the sort
    compares (frozensets, dicts, sets by inclusion) and the `str` of `default=str` go to
    `eos-pydantic` (`try_py_eq`, `try_py_compare`, `Value::try_str`), which counts its
    levels from the top of a script, not below the levels the encoder holds: a value 700
    or 3,000 levels deep compares and prints as in Python
    (`dumps_compares_and_prints_deep_frozensets_as_python_does`); one that needs more
    than the levels left below the encoder raises in Python and not here (marked in
    `pyjson`; `eos-pydantic` takes no starting count).
  - **Values the crate owns.** `eos-pydantic` drops a value by recursion (below), and a
    value nested deeper than it drops ends the process. Wherever this crate owns a value
    whose depth an input, a `default` function or a computed field decides, it takes it
    apart with a stack (`owned::dispose`, the holders `owned::Owned` and
    `owned::OwnedItems`) when it lets go of it: on success, on an error, on a skipped
    entry, at a depth exit, for a default argument it does not use and for a snapshot it
    replaces. The places, each tested in a child process on a 2 MiB thread with 50,000
    levels (`tests/deep.rs`):
    - `pyjson::dumps`: the value a `default` returned, as the encoder writes it (the
      items of a list one by one, the rest when it stops early: an error, `RecursionError`
      at the bound, the end), the keys and values of a dict it returned (also of a key
      `skipkeys` leaves out) and the object `default` was called with
      (`the_encoder_lets_go_of_deep_values_a_default_returned`);
    - `PrivateStore`: an attribute it holds (replaced, deleted, forgotten, dropped with the
      store), the snapshot of its owner (replaced on every change it sees), the default
      of `get` (used or not) (`the_private_store_lets_go_of_deep_attributes`);
    - `get_nested_value` and the old value `set_nested_value` reads: the value of a
      computed field and every value taken from it along the path (the wanted item moved
      out, the rest taken apart), not copied (`deep_values_of_computed_fields_are_read_without_copies`).
    `_validate_path_structure` copies only values of models it initializes on the way
    (their defaults, which the class decides). A value the crate returns is the caller's;
    `owned::dispose` takes apart one of any depth. Copies the crate makes are of values
    within `DEPTH_LIMIT`. What still ends the process lies in `eos-pydantic` (below): a
    computed field whose value is nested deeper than `eos-pydantic` drops (a dump or a
    read drops it there). Below that the dumps are Python's: 20,000 nested lists from a
    computed field are returned by `model_dump()` and `to_dict()`, refused by
    `model_dump(mode="json")` with `ValueError: Maximum serialization depth exceeded` and
    by `model_dump_json()` with the `RecursionError` of `json.dumps`
    (`a_deep_computed_field_dumps_as_python_does`, against CPython's output).
- Where the port meets something it does not cover it returns the typed error
  `Unported`: the hash pydantic generates for a frozen `BaseModel` and the hash of a value
  of another crate, a class attribute of a model through `getattr` (the dunder names of
  `dir(instance)` but `__dict__` and the class-only `__signature__`, and the methods of
  `BaseModel` and of the mixin; a name that does not exist raises `AttributeError` as in
  Python), a type of another crate in `_initialize_value`, sorting keys where a comparison
  meets a numpy scalar or array (numpy compares through ufuncs: `np.int64(3) < "s"` raises
  `UFuncTypeError: ufunc 'less' did not contain a loop with signature matching types
  (<class 'numpy.dtypes.Int64DType'>, <class 'numpy.dtypes.StrDType'>) -> None`, with the
  operands reversed `ufunc 'greater'`; a single numpy key is not compared: it is written,
  refused or left out as in Python). No call site of EOS sorts numpy keys: `config/config.py:1679`
  sorts the settings, a dict made by `json.loads` of the model's JSON and merged with
  dicts of str keys; `prediction/predictionabc.py:64` a dict keyed by configuration paths
  (str); `server/dash/admin.py:233` a configuration read from a JSON response. And a
  registry of callbacks
  (the private attribute `nested_value_callbacks`) that is no dict: Python's
  `track_nested_value` then raises `TypeError: argument of type 'NoneType' is not
  iterable` for `None`; no route of EOS sets the registry to anything but the dict the
  mixin makes.
- **Shared lists.** A `Value` tree cannot hold one list in two places, so a merge cannot
  share one. For `L = []` and `update = {"a": L, "b": L}`, appending `1` to the merged `a`
  shows `[1]` in Python under both keys of the result of `deep_merge({}, update)` and in
  both slots of `update` (`deep_merge` puts the update's objects into the result), and
  under both keys of the result of `merge_models(Y(x=3), update)` with `update` untouched
  (`merge_models` merges a deep copy, which keeps the sharing inside the copy). The port's
  results hold two separate lists, so `[1]` appears only under `a`, and the inputs are
  never changed.

**Gaps of `eos-pydantic`.** Part 2 of `eos-pydantic` closed these, and the crate uses it
now:
- `model_dump(mode="json")` of bytes that are not UTF-8 raises pydantic's
  `UnicodeDecodeError`: the two calls that were skipped (`base/model_dump` "dumped json",
  `base/model_dump_json` "mode json") are compared in full.
- `DumpOptions::exclude_computed_fields` replaces `round_trip`, which stood in for it.
- `model::validate_assignment` replaces the copy of the class with `validate_assignment`
  set and `frozen` unset.
- `model_construct` raises (a `RootModel` without its root): `_initialize_value` wraps
  its error instead of a stand-in for root models.
- `py_hash` hashes `str` (this crate's SipHash is gone), the hash index of `Dict` and
  `Dict::get_mut` / `position` replace the dicts rebuilt to change one value and the own
  index of str keys in `deep_merge`.
- Clone, `==`, `repr`, `str` and `Debug` of `Value` do not recurse: the encoder's guards
  that refused values deeper than `DEPTH_LIMIT` before `str`, `==` and `<` are gone, its
  comparisons are `try_py_eq` and `try_py_compare` (bytes and sets ordered there, not
  here), and `Debug` of `owned::Owned` prints the value.
- `ModelClass::module`, `qualname` and `repr()` replace the registered modules of model
  classes; `Value::class_repr` replaces this crate's `repr(type(value))`; an extension
  type's `class_repr` gives `<class 'uuid.UUID'>`; `Type::Bare`, `Meta::FieldInfo` and
  `Meta::StringConstraints` spell bare classes and the metadata of `Annotated` as Python,
  so their registered hints are gone; `ModelClass::inherits` decides `isinstance` of a
  model class.
- The dumps of a deep computed field no longer recurse (see "Values the crate owns").

What remains, each marked `WAITING (eos-pydantic)` in the code:
- `Value` drops by recursion (about 30,000 levels on a 2 MiB stack): `DEPTH_LIMIT` and
  the `owned` holders stay. For example `get_nested_value(D(payload=<601 nested
  lists>), "payload")` returns the payload in Python and raises `RecursionError` here.
- No shared handle for a model instance and no identity of a value: the private state
  (above), shared lists in merges and `check_circular` (the token above).
- No public tuple hash over item hashes: `pyhash::tuple_hash` stays for a tuple holding a
  `PydanticBaseModel` (`hash((instance,))` with `instance._uuid` a str).
- `try_py_eq`, `try_py_compare` and `try_str` count their levels from the top of a script:
  the encoder cannot start them below the levels it holds (above).
- `EnumClass` has no `__module__`: `hint::register_enum` records it.
- `Type` does not tell `X | None` from `Optional[X]`, nor `typing.List[X]` from `list[X]`:
  `hint::register_model` records those hints.

**Left out.**
- `PydanticDateTimeData`, `PydanticDateTimeDataFrame`, `PydanticDateTimeSeries` and their
  helpers (lines 956–1517): another work package (needs `eos-pandas`,
  `eos-pandas-time`).
- `UtilsCommonSettings` of `utils/utils.py`, a `SettingsBaseModel`: needs `eos-settings`.
- The `logger.debug` calls of the mixin.
- Callbacks that change the instance or register callbacks while they run: a callback
  gets the instance as `&Value` and cannot. The error of a callback that raises is passed
  on, as in Python (`set_nested_value` "callback raises").

## JSON Schema of pydantic (`eos-pydantic-schema`)

The JSON Schema pydantic 2.14.4 generates for a model declared with `eos-pydantic`, byte
for byte as `json.dumps` writes it (`Json::dumps`: `ensure_ascii`, `", "` and `": "`,
`repr` of floats, `NaN` and `Infinity`): `model_json_schema` in both modes with
`by_alias` and `ref_template`, `TypeAdapter(...).json_schema()`, `models_json_schema`
(`generate_definitions`), and FastAPI 0.162.0's `get_definitions` with
`get_schema_from_model_field` (`fastapi/_compat/v2.py`). The logic is ported by hand
from `json_schema.py`, the parts of `_generate_schema.py`, `_known_annotated_metadata.py`
and `functional_validators.py` that shape the core schema, and pydantic-core's
`schema_gather.rs` (licences in `crates/eos-pydantic-schema/NOTICE`). Recorded by
`parity/targets/pydanticschemafeatures.py` (one small model per feature, golden
`parity/golden/pydanticschema/features`) and `parity/targets/pydanticschemamodels.py`
(the twelve date-free models of `pydanticmodels.py`, `parity/golden/pydanticschema/models`)
and `parity/targets/pydanticschemaedges.py` (the declarations of the first independent
review and of its fix round, `parity/golden/pydanticschema/edges`) and
`parity/targets/pydanticschemadeclarations.py` (the declarations `eos-pydantic` part 2
added, `parity/golden/pydanticschema/declarations`) and
`parity/targets/pydanticschemafieldinfo.py` (a `Field(...)` inside `Annotated` and union
members decided by identity, `parity/golden/pydanticschema/fieldinfo`). A result is compared
as the text `json.dumps` writes, with the texts of the `PydanticJsonSchemaWarning`s of
the call; an error is compared by its class (`PyException::class_name`) and its text
(`Display`, which is `str()` of the Python error), with the warnings emitted before it.
Only the address in a function `repr` is normalized (` at 0x...>` to ` at 0x?>`). No case
uses a tolerance.

**Inventory.** `model_json_schema` of the 364 model classes below `src/akkudoktoreos` in
both modes (666 schemas, 31 generic models skipped) and the OpenAPI document of the
server (66 paths, 202 schemas), traced in `GenerateJsonSchema`, use: model, model-fields,
default, nullable, union (flattened `anyOf` 4955 times), float, int, str, bool, literal
(str, int, bool), enum (198, all `str` enums with their own docstring), list, tuple, set,
dict, any, a tagged union on a str discriminator (16), function-after, -before, -wrap
and -plain with an input schema, `Path` (100), `UUID`, computed fields (179 per mode,
`readOnly` with a description), `json_schema_extra` dicts (6816, keys `description`,
`examples`, `x-scope`, `deprecated`, `example`), `examples` and `description` of fields,
constraints of int, float, str, list and tuple, `extra='forbid'` (612) and `'ignore'`,
validation and serialization aliases (`AliasChoices` 232), excluded fields, a definition
referenced with siblings (`description`, `examples`, `default`, `x-scope`), and in the
OpenAPI document a name clash
(`akkudoktoreos__optimization__request__request__RuntimeForecasts` against
`akkudoktoreos__server__rest__optimizecompatmodels__RuntimeForecasts`) and `FieldInfo`
metadata on the inner schema of a parameter. None uses a callable `json_schema_extra`, a
config `title` or `json_schema_extra`, `__deprecated__`, `ser_json_*`,
`json_schema_mode_override` or a custom `GenerateJsonSchema`. Dates and durations (the
pendulum types, `AwareDatetime`, `datetimeutil.Time`, `TimeWindow`) are the other part:
see "Left out".

**The facts Python knows of a class.** The JSON Schema reads the module, qualified name
and docstring of a class (the reference `module.qualname:id`, the names of the
definitions and their clashes, the description). A `ModelClass` declares them, and its
generic origin: `Registry::model(&class)` registers it. An `EnumClass` declares none of
them, so `Registry::enum_class(&class, ClassInfo)` takes them beside it. The `Registry`
also holds the core schema of each type of another package (`ExtHook`) and the cleaned
core schema of each class once built. The targets record `describe_classes` (module,
`__qualname__`, `__doc__` of each class) and the tests compare the declared facts with
it. A parametrized generic model has the reference pydantic gives it,
`module.Base:id[module.Rec:id]`, from its origin and the arguments of its name, so its
definition is `Base_Rec_` and its title `Base[Rec]` (dropping the arguments fails
declarations "GenericHolder validation").

**The hook of a type of another package.** `Registry::ext(name, hook)` maps the name of an
`ExtType` (`ExtType::name()`) to a function that returns the core schema
`__get_pydantic_core_schema__` would return, as a `core::Node`. `Path` (pydantic's
`_path_schema`: a lax-or-strict union of a JSON str and an instance check, a plain
serializer, and the JS function that adds `format: path`) and `UUID` are registered by
`Registry::new` and prove the hook (cases "Defaults", "PathUuid", "Unions", "PlainOnPath",
"SkippedChoice"). A type that states its JSON Schema for a mode (`ExtType::json_schema`,
a `__get_pydantic_json_schema__` that does not call the handler) has it written in that
mode in place of its core schema's, and the title, description and extra of its
metadata are not applied either, as they are inner handlers of the same chain
(declarations "Thermo", "celsius", "celsius_titled": writing the core schema's fails
"celsius validation", calling the handler first raises the
`PydanticInvalidForJsonSchema` of the plain validator of `Celsius`). A type that states
it in both modes needs no hook; the port then stands `any` for its core schema in the
rest of the build. A default of an ext type is encoded with `ExtObject::try_json_str`.

**Rules, each with the case that fails without it.** In parentheses: a deliberate change
that was made to the port, and the first call that then failed. Unnamed cases are below
`pydanticschema/features`.
- **`generate_inner`**: the shortcut to a reference already generated, the handler
  chain (the handler of the type or a serialization schema, then `pydantic_js_updates`,
  `pydantic_js_extra`, the JS functions, then `populate_defs`), a JS function on a
  reference updating the definition, the per-type methods with their key orders. Every
  case.
- **Sorting**: keys sorted at every level except below `properties` and `default`
  (`sort` with the parent key). Every case (sorting `properties` fails
  `models_json_schema` call 0 and 12 more).
- **`json.dumps`** with `ensure_ascii` (the default `"héllo ☃ \x01"`: writing
  non-ASCII as it is fails `model_json_schema` call 6, "Defaults validation").
- **Titles**: `title_from_name` (`str.title()`, `_` to space, stripped; a field
  `trailing_` is "Trailing": without the strip `model_json_schema` call 2 and
  `get_definitions` call 0 fail), the title only where `field_title_should_be_set`, the
  class name as title. FastAPI's parameter title is not stripped (`page_` is "Page ":
  stripping it fails `get_definitions` call 0).
- **Descriptions**: the docstring through `inspect.cleandoc` (3.13); an enum without a
  docstring or with "An enumeration." has none (keeping that one fails
  `model_json_schema` call 22, "Choices validation"); the docstring of a `RootModel`
  replaces the root field's description; a field description equal to the model's
  docstring is dropped next to a `$ref` (`handle_ref_overrides`). FastAPI cuts the
  description of a definition at the first form feed (cutting at nothing fails
  `get_definitions` call 0).
- **Defaults**: `encode_default` with `to_jsonable_python` (enum values, tuples and sets
  as lists, models dumped with `by_alias` of the call, bytes as UTF-8 text), a set of
  more than one item sorted as Python's `sorted` sorts it (`try_py_compare` of
  `eos-pydantic`), bytes, tuples and lists item by item, also a frozenset (declarations
  "Frozen"; not sorting `{"b", "a", "c"}` fails `model_json_schema` call 6; not sorting
  bytes fails edges "SetDefaults"), an undecodable default left out with the warning
  `non-serializable-default` (also bytes that are not UTF-8, which pydantic dumps with
  their type: edges "WarningError"). A plain serializer without info is applied to the
  default when serializing (skipping it fails edges "Tenfold serialization"); a default
  model is dumped with `by_alias` of the call (features "Defaults ... by_alias=False").
  The items of a list, tuple, set or dict default are dumped by inference, which writes a
  NaN or an infinity as `null`; a float default keeps them (`NaN`): edges
  "default_nan*", "default_inf_set". A set default of more than one item with a NaN
  anywhere in it (also inside a tuple) is `Unsupported`: Python's `sorted` compares the
  items in the order of the set, which for a NaN depends on its address, so the port
  refuses also the sets where Python's comparisons never reach the NaN
  (`{(0, 0.0), (1, nan)}` gives `[[0, 0.0], [1, null]]` in Python;
  `a_set_default_of_more_than_one_item_with_a_nan_is_not_ported`). A set of one NaN is
  written as Python writes it, `[null]`.
- **Examples and `json_schema_extra`** through `to_jsonable_python` with its default
  `by_alias=True` (an example `Inner(A=3)` dumped without aliases fails
  `model_json_schema` call 10, "Extras validation"), `deprecated` as `true` for any
  message including `""`. `examples` are converted when the class is built (pydantic
  raises then: edges "BadExample"), `json_schema_extra` only when the schema it belongs
  to is written (`Metadata::js_extra` keeps the dict as declared, merged as
  `{**existing, **extra}`), so the extra of a field the schema leaves out is never
  converted (edges "ExcludedBytes serialization"). Bytes that are not UTF-8 raise
  pydantic-core's `UnicodeDecodeError` ("'utf-8' codec can't decode byte 0xff in
  position 0: invalid utf-8", or "bytes in position 2-3" for an incomplete sequence;
  edges "BadExample", "ExcludedBytes validation"). A `$ref` in an extra is looked up as
  pydantic looks it up: text that names no definition raises the `KeyError` of its
  `repr` (edges "QuotedRef"), a dict or list `TypeError: unhashable type`, another
  value the `AttributeError` of `startswith` (edges "RefInt", "RefList", "RefNone",
  "ref_dict"), except a `$ref` of `None` at the top level, which pydantic keeps
  ("ref_none"); `$defs` that is not a dict raises the `AttributeError` of `items`
  (edges "DefsExtra").
- **Constraints**: the keys of int, float, str, list, tuple, set, frozenset and dict (a
  frozenset takes lengths and `strict` natively, as a set does: `minLength` in their place
  fails declarations "frozenset_bounded validation"), `max_length` on bytes and lengths
  and `multiple_of` on a union as after validators (declarations "Lengths"), a length
  above `2**63 - 1` written exactly (edges "Huge", "after_huge"), an infinite
  bound left out (keeping it fails `model_json_schema` call 12, "Constraints
  validation"), a constraint the schema cannot take as an after validator with the raw
  key (`gt` on a union), `pattern` on an int as a chain of str steps (a chain is its first
  step when validating and its last when serializing: the first when serializing fails
  `model_json_schema` call 13), `allow_inf_nan`, `strip_whitespace`.
- **Unions**: the annotation normalized as `typing` does before the schema is built:
  nested `Union` and `Optional` flattened in place (`Union[Optional[int], str]` is
  `int | None | str`, so `null` comes last in the `anyOf`), members deduplicated by
  `==` keeping the first, `Literal` values deduplicated by value and type (`1` and `True`
  stay apart) (edges "Normalized"); the type of an enum member is its class, so members
  of two enum classes with equal values stay apart in a `Literal` (`{"enum": ["x",
  "x"]}`, edges "literal_twins", "literal_plain_twins") and as union members
  (`a_union_of_literals_of_two_enum_classes_keeps_both`). `Annotated` members compare by their metadata, as
  `typing` does: different values are different members; two `annotated_types` objects
  with equal values (`Ge(1)` and `Ge(1.0)`, compared with `try_py_eq`) merge, as in
  Python (comparing the values as declared fails declarations "merged_bounds
  validation"); `StringConstraints` and `Discriminator` compare by value. A
  `Field(ge=1)` inside `Annotated` has no `__eq__`, so it compares by identity
  (`FieldInfo::is_same`): one object used twice is one member, two equal calls are two
  (fieldinfo "union_one_object", "union_two_objects", the counts of "union_members":
  taking either way fails "union_members"). A validator compares its function by
  identity, an `Arc` standing for one Python function object, as in `eos-pydantic`'s
  `same_annotation` (fieldinfo "union_one_function", "union_two_functions": two `Arc`s
  of the name `_same` are two members). Two general metadata items of equal values
  (`Meta::General`, pydantic's `_PydanticGeneralMetadata`, which compares by identity and
  which Python never writes on its own) are `Unsupported`, as nothing states whether they
  are one object (`a_union_of_members_that_may_be_equal_in_python_is_not_ported`). Then
  `nullable` as
  `anyOf` with `null`, nested `anyOf` flattened, choices deduplicated by
  `_make_json_hashable`, keeping the place of the first and the value of the last
  (`ge=1` and `ge=1.0` give `minimum: 1.0`; keeping the first value fails
  `model_json_schema` call 14, "Unions validation"), a choice that cannot be generated
  skipped (the warning `skipped-choice` is not emitted, as pydantic ignores it), a
  single choice left unwrapped.
- **Discriminated unions**: `oneOf` with `discriminator.propertyName` and `mapping`, a
  model with several tags in the mapping once per tag (a mapping without its first entry
  fails `get_definitions` call 0 and `model_json_schema` call 20). The tags are read from
  the built schema of each choice as `_ApplyInferredDiscriminator` reads them
  (definitions, nullable choices, nested and tagged unions included); a before, wrap or
  plain validator on the tag field, a tag that is not a `Literal`, a missing tag field,
  a choice that is not a model and a tag that leads to two models raise pydantic's
  `PydanticUserError` or `TypeError` with its text and documentation link (edges "tag_*"
  adapters). A
  discriminator on a single model wraps it as a union of one choice (edges
  "SingleTagged", "tag_single"). The property of the discriminator is found as
  `_extract_discriminator` finds it: the first of the name and the alias of the field (a
  validation alias of one name included) that every choice has among its properties,
  through `$ref`s, with the warning `skipped-discriminator` for an undefined one
  (declarations "Tagged", "TaggedAlias", "tagged_alias_union": finding no property fails
  "tagged_alias_union validation"). A frozenset choice is refused as pydantic refuses it
  (declarations "discriminator_frozenset").
- **Literals and enums**: `const` for one value, `enum` for more, `type` from the set of
  the types of the values; an enum a definition, also under `use_enum_values`, except an
  enum without members, which pydantic writes inline (an `IntEnum` is a definition with
  `type: integer`, and under `use_enum_values` an after validator with a simple
  serializer: declarations "Leveled", "LeveledValues") as `{"enum": [], "title": ...}`
  without a definition (edges "WithEmpty", "enum without members"). Its JSON Schema
  function calls the handler, which applies the title, description and extra of the
  metadata, then writes the enum's title and description over them, so `Annotated[E,
  Field(title="hello")]` keeps the title `E` (edges "empty_title", "empty_description",
  "empty_extra_title", "enum without members with a title"); a `$ref` in the extra is
  resolved by the handler with Python's errors: `AttributeError` or `TypeError` for a
  value that is not text, `KeyError` for an unknown ref, `LookupError` for an unknown
  `http` ref, as for the `{'format': 'path'}` function of `Path` (edges "empty_ref_*",
  "path_ref_http").
- **Definitions**: a nested model is a definition and a reference; the top-level
  reference is unpacked when it is referenced once and has no siblings (one level only;
  never unpacking fails `type_adapter_json_schema` call 4, "inner validation"); the
  garbage collection of unused definitions; the names from `get_defs_ref`, the shortest
  of name, name with mode, module and qualified name, with mode and with a counter, that
  is unique, `-Input` and `-Output` where the schemas of the modes differ (preferring the
  module name fails `type_adapter_json_schema` call 6 and 21 more); a clash of two classes
  named `Item` in two modules (cases "Holder", `models_json_schema`, `get_definitions`).
- **Models**: `additionalProperties` for `extra='forbid'` and `'allow'`, `required` in
  field order, the name of a field as `_get_alias_name` gives it: when validating, the
  validation alias if `by_alias` of the call is true, or is `None` and the class's
  `validate_by_alias` is (a `str` as it is, in `AliasChoices` the first choice that is a
  single key, an `AliasPath` alone none), when serializing the alias if `by_alias`
  (declarations "Paths", "PathsByName", "PathsByBoth": ignoring the setting of the class
  fails "PathsByName validation", writing the first key of an `AliasPath`
  fails "Paths validation"), excluded fields left out when serializing (also a nested
  model only they reach: edges "Hidden"), computed fields appended when serializing with
  `readOnly` and their alias, title, description, deprecated, examples and extra
  (`readOnly: false` fails `models_json_schema` call 0, leaving out the title fails
  declarations "ComputedFacts serialization"), `RootModel` as the schema of its root
  (declarations "IntList", "FrozenRoot"). A type variable is `any` unbound, the union of
  its constraints, or the schema of its bound with a simple serializer (declarations
  "WithBound", "WithConstraints", "WithModelBound", "typevar*"); a bare `list`, `tuple`,
  `set`, `frozenset` or `dict` is the schema of its `[Any]` form (declarations "Bare").
- **Declarations pydantic-core refuses** (`CoreSchema::Refused` of `eos-pydantic`): the
  type adapter of the annotation, or of `Annotated[annotation, *metadata,
  Discriminator]` for a field, is built with `TypeAdapter::try_new` first and its error
  returned (declarations "refused_*": leaving out the check fails "refused_bound
  validation" for an annotation and "refused_pattern_field validation" for a field).
- **Field serializers**: the last serializer whose fields name the field or `'*'`
  (edges "Wildcard"), its return type `FieldSerializer::return_type` (edges "Named",
  declarations "Returns"). A return type that names the class itself or a class declared
  after it cannot be declared there (S7: `Type` has no forward or self reference, and no
  model of EOS is recursive): `Registry::model_with_recursive_serializers` gives it by the
  name of the serializer function. A return type that is the class
  itself is a reference to the class's own definition (edges "Recursive",
  "RecursiveList", "RecursiveComputed"); for a root model whose serializer returns the
  model, pydantic's model handler raises `LookupError` "Could not find a ref for ...",
  and so does the port ("RecursiveRoot serialization"). A cycle through two or more
  classes is `Unsupported`, also where Python returns the definitions (48 classes: Python
  writes 48 definitions, the port refuses). Each route ends on a 2 MiB stack
  (`a_serializer_that_returns_its_own_model_ends_on_a_small_stack`,
  `a_cycle_of_serializers_through_two_classes_is_not_ported`,
  `a_cycle_of_serializers_through_256_classes_is_not_ported`,
  `a_cycle_of_serializers_through_48_classes_is_not_ported`); `eos-pydantic`'s `Type`
  has no forward reference, so serializer return types are the only route to a
  recursion.
- **Depth of a declaration** (`depth.rs`): the port builds by recursion as pydantic
  does, and refuses a declaration nested more than 150 units deep with `Unsupported`
  before it recurses further: one unit per type (`list[...]`, `Optional[...]`, ...),
  one per item of `Annotated` metadata, three per class built inside another (a class
  built before counts three and the units it was built through, so a chain of classes
  built one by one is refused too). Each annotation is walked with a stack of its own
  before the build (`check_type`). Python raises `RecursionError` from 165 nested lists,
  99 `Optional[list[...]]`, 67 `Annotated[list[...], Field(min_length=1)]`, 62 classes
  in a chain and 50 classes in a cycle of serializers (pydantic 2.14.4, recursion limit
  1000): at least 164 units for each kind measured, so the port refuses before Python
  fails, and also some declarations Python still writes (a serializer that returns its
  class under 160 lists: Python writes 160 levels of `array`, the port refuses; a chain
  of 38 to 61 classes). Every public entry point runs on a thread of its own with a
  64 MiB stack, so the depth the limit allows fits whatever the stack of the caller and
  the build profile (`a_serializer_returning_its_class_under_160_lists_is_not_ported`,
  `a_type_nested_1000_lists_deep_is_not_ported`,
  `a_chain_of_classes_built_one_by_one_is_not_ported_past_the_limit`, in the dev and the
  test profile).
- **Validators**: before and wrap as their input schema when validating, plain as its
  input schema (`Any` for `PlainValidator`), a plain validator with nothing to show in
  serialization mode raises `PydanticInvalidForJsonSchema` ("PlainOnPath
  serialization") with pydantic's full text: the dict of the core schema
  (`{'type': 'no-info', 'function': <function _same at 0x...>}`, a validator of a class a
  bound method `<bound method V._p of <class 'm.V'>>`) and the link to the error's
  documentation. The address is that of the Rust function, and the type is always
  `'no-info'`, the name the declared one (S3: `eos-pydantic` does not say whether a
  function takes `info`, nor its `__qualname__` and whether it is a method, because EOS
  has no plain or wrap validator whose text could show).
- **Metadata of a field**: the metadata of a `FieldInfo` is applied as annotations of
  their own, validators included, as `expand_grouped_metadata` and FastAPI
  (`fastapi/_compat/v2.py:151-164`) do (edges "plain_meta", "wrap_meta" and the FastAPI
  fields). `FieldInfo.from_annotated_attribute` puts the metadata of the assigned
  `Field(...)` before the metadata of a top-level `Annotated`, so
  `x: Annotated[int, WrapValidator(f)] = Field(ge=1)` writes `minimum`, while inside
  `Annotated[int, WrapValidator(f), Ge(1)]` the order is the written one and the bound
  stays the raw `ge` of an after validator (edges "Ordered"). The metadata of one
  `Field(...)` comes in pydantic's order of the keywords (`Field::all_metadata`), whatever
  the order of the builder calls.
- **A `Field(...)` inside `Annotated`** (`Meta::FieldInfo`, one object): in the top-level
  `Annotated` of a model field, `FieldInfo._construct` merges it into the field;
  `eos-pydantic` does that when the class is built (`ModelField::field`), so its
  default, alias, title, description, examples, deprecated, `json_schema_extra` and
  discriminator are the field's, each later one replacing the earlier, and its metadata
  follow the field's at its place (fieldinfo "Top", declarations "AnnotatedField":
  leaving out its metadata fails "AnnotatedField validation"). Below the top level (a
  list item, a dict value, a member of an `Optional` or a union, around a model) and in
  a type adapter, `_apply_single_annotation` and `_apply_single_annotation_json_schema`
  apply it at its place: its metadata, its discriminator, then its title, description,
  deprecated, examples and `json_schema_extra` as updates of the schema they made
  (fieldinfo "Below", "top", "listed", "model", "two", "after_and_field": without the
  updates "Below validation" fails; without its metadata or its discriminator
  declarations "field_in_list" and "discriminator_in_list" fail); `_annotated_schema`
  then puts the default of each such `Field(...)` around the schema in order, so the
  last one shows (fieldinfo "Below" `defaults`, "default", "default_then_field": without
  them "Below validation" and "default_then_field validation" fail, in reverse order
  "Below validation"). pydantic warns there with `UnsupportedFieldAttributeWarning` that
  a default, alias or `deprecated` has no effect, yet writes the default and
  `deprecated: true`; the warning is not a JSON Schema warning, and the port does not
  give it. A dict value drops its title, as for any value (fieldinfo "Below" `d`). A
  `Field(...)` whose metadata holds another (no Python declaration writes one) is applied
  the same way, one unit of depth per level
  (`a_field_info_nested_200_deep_in_another_is_not_ported`).
- **Fields and type adapters**: a model field and a field of
  FastAPI (`TypeAdapter(Annotated[field_info.annotation, field_info])`) take the metadata
  of the field first; `type_adapter_json_schema` of an annotation and a field is
  `TypeAdapter(Annotated[annotation, *field.metadata, Field(...)])` and keeps the written
  order, the metadata of the annotation first (`Annotated[_Wrapped, Ge(1), Field()]`
  writes `ge`, edges "written_order").
- **FastAPI**: `REF_TEMPLATE`, bytes as `contentMediaType: application/octet-stream`
  (pydantic's `format: binary` fails `get_definitions` call 0), the flat models of the
  fields added as fields of their own (leaving them out fails edges "excluded child"),
  the mode of a model with computed fields kept without separate schemas, the title of
  a field without a reference, from the `field_alias` that `fastapi/openapi/utils.py`
  passes (the first `AliasChoices` choice of the validation alias, edges "alias of the
  parameter"), else from the validation alias or the alias. The schema of a field is
  not sorted, so pydantic's key order shows (edges "every field"). The description of a
  definition that is not text raises the `AttributeError` of `split` (edges
  "description that is not text").
- **Warnings before an error**: a call that fails returns the warnings emitted before
  the error with it (`Failure`), as the recorder catches them (edges "WarningError
  serialization"), also in grouped generation (`models_json_schema` and
  `get_definitions`: edges "a warning before an error, serialization") and with the
  `AttributeError` of FastAPI's description that is not text (edges "description that
  is not text after a warning"). An error of a core schema comes before any warning, as
  in Python, where the class or the field's type adapter is built first.
- **Ref templates**: `ref_template.format(model=...)` as CPython's `str.format` parses
  it, field by field from the left: literal text, `{{` and `}}`, and a plain `{model}`.
  A field on another key raises the `KeyError` of its `repr` (`{other}`, `{it's}`), a
  positional field the `IndexError` of its index (`{}`, `{3}`, `{9223372036854775807}`),
  an index whose leading digits exceed `PY_SSIZE_T_MAX` the `ValueError` "Too many
  decimal digits in format string", also before a character that is not a digit
  (`{9223372036854775808}`, `{99999999999999999999999x}`; `{922337203685477580x}` is a
  key), a malformed template the
  `ValueError` of CPython (`Single '{' encountered in format string`, `expected '}' before
  end of string`, `unexpected '{' in field name`, `unmatched '{' in format spec`, `end of
  string while looking for conversion specifier`, `expected ':' after conversion
  specifier`) (edges "Hidden ref_template ..."). Python also formats `{model!s}`,
  `{model:>6}`, `{model[0]}`: these are `Unsupported`
  (`a_ref_template_that_formats_the_model_otherwise_is_not_ported`).

The order of the numeric keys (`multipleOf`, `maximum`, `minimum`, ...) and the
serializer of `use_enum_values` are ported as pydantic writes them. Both show: FastAPI
does not sort the schema of a field, so swapping `maximum` and `minimum` fails edges
`get_definitions` "every field" and "alias of the parameter"; and a plain validator on
an enum under `use_enum_values` raises `PydanticInvalidForJsonSchema` in serialization
mode, so ignoring the setting fails edges "EnumValues serialization". (An earlier
version of this section claimed both changed no output.)

**Stopgaps for `eos-pydantic`.** Gone with `eos-pydantic` part 2: `ClassInfo` of models
(a `ModelClass` declares its facts), return types of serializers found by name
(`FieldSerializer::return_type`), the crate's own order of bytes, tuples and lists
(`try_py_compare`), its own alias lookups (`Field::effective_validation_alias`), its own
`repr` of classes (`class_repr`), the refusal of a discriminator under an alias, the
missing frozenset, the panics on `max_length` on `bytes`, on lengths and `multiple_of`
on a union and on a length on a schema that does not take it natively (the
declarations now cover them), the `annotated_types` and `FieldInfo` items that could not
be told apart, and the metadata of a top-level `Annotated` applied before the assigned
`Field(...)`. Gone with the `FieldInfo` object of `eos-pydantic`: the three WAITING marks
(two `Field(...)` of the same items undecided in a union, a `Field(...)` inside
`Annotated` that kept only its metadata and discriminator, the builder order of one
`Field`'s metadata), and the refusal of one validator name in two `Arc`s. Kept:
- S3: the text of a plain validator in `PydanticInvalidForJsonSchema` assumes
  `'no-info'` and the declared name (EOS has no plain or wrap validator).
- S7: `Registry::model_with_recursive_serializers` for return types that name their own
  class or a later one (EOS has no recursive model).
- An `EnumClass` declares no module, qualified name or docstring (`ClassInfo`).
- `ExtType::core_schema` is not read: the core schema of a type of another package comes
  from its hook (`Registry::ext`), since the JSON Schema also needs its serializer and JS
  functions, and stands as `any` where the type states its JSON Schema in both modes.
- Its test declarations of `Positive` and `Nonnegative` state the bound `0.0`, where
  Python has the int `0`; validation is alike, the schema writes `0` (the copy in
  `crates/eos-pydantic-schema/tests/golden_models.rs` states `0`).
- `Config` has no `title`, `json_schema_extra`, `str_min_length`, `ser_json_bytes`,
  `ser_json_timedelta`, `json_schema_serialization_defaults_required` or
  `json_schema_mode_override`; `json_schema_extra` is only a value (no callable).

**Left out.**
- Dates, times and durations: the hooks come with `eos-pydantic-time`. It must register
  for each of its types (`Registry::ext` with the name of its `ExtType`) the core
  schema pydantic builds: `Kind::Date`, `Kind::Time`, `Kind::Datetime` and
  `Kind::Timedelta` for the plain types (`format` `date`, `time`, `date-time`,
  `duration`), and for the pendulum types and `datetimeutil.Time` their function nodes
  with the input schema and the serialization (`Ser::FunctionPlain` or `FunctionWrap`
  with the `return_schema`, a `SerFn` where a plain serializer without info changes a
  default), and `json_str` on its values for defaults. `ser_json_timedelta` and
  `ser_json_temporal` of the config are not ported.
- The config settings `Config` lacks (above) take pydantic's defaults; a callable
  `json_schema_extra`, a `__get_pydantic_json_schema__` that calls the handler and
  changes its result, `json_schema_mode_override`, custom `GenerateJsonSchema` classes,
  recursive models: no model of EOS in the scope uses them.
- Valid declarations that are not ported give `SchemaError::Unsupported` (class
  `NotPorted`); the complete list, by site:
  - `core.rs`: a constraint on a schema with a reference (pydantic makes a new
    reference from the repr of the metadata); a lax-or-strict choice of a discriminated
    union; a value of a discriminator that leads to two choices that are not references;
    a union of two `Annotated` members whose general metadata have equal values (see
    "Unions"); a cycle of field
    serializer return types through two or more classes; a discriminator on `None`
    alone, which pydantic-core refuses with `SchemaError` "One or more union choices
    required" (`a_discriminator_on_none_alone_is_not_ported`); a definition without a
    ref, which a malformed node reaches and so does a valid declaration: FastAPI's
    `get_definitions` in serialization mode of a class `R` whose field serializer
    returns `R` (Python writes a component `R` that refers to itself).
  - `generate.rs`: a ref template that formats `{model}` with a conversion, a format
    spec, an index or an attribute, or has a field name with a digit that is not ASCII
    among its leading digits;
    a set default of more than one item with a NaN anywhere in it; a set default whose
    `<` raises an error other than `TypeError`.
  - `depth.rs`: a declaration nested more than 150 units deep (see "Depth of a
    declaration").
  - `pystr.rs`: a title of a name outside ASCII (`str.title()` of Unicode).
  - `encode.rs`: a dict key other than str, int, bool and None in a default, an example
    or an extra.
  - `core.rs`: a `json_schema_extra` that is not a dict (Python keeps a list or another
    value without applying it, and calls a callable, which `eos-pydantic` cannot
    declare).
  - `registry.rs`: an ext type without a hook (`Registry::ext`) that does not state its
    JSON Schema in both modes; a class not registered
    gives `MissingClassInfo`.
- Guards against nodes that no `eos-pydantic` declaration builds, only a malformed hook
  (`Registry::ext`) or a malformed `core::Node`: `Unsupported` for a discriminator on a
  definitions schema, a discriminated union of an unknown
  ref, a field serializer on a definitions schema, a `RootModel` without a root field,
  a plain validator or a plain serializer of a default whose function the node does not
  carry, and an `anyOf` member that is not a dict; errors with a text of the port for a
  pattern of dict keys that is not text (`TypeError`), a ref name no remapping can make
  unique (`StopIteration`), a definition reference the core schema lacks
  (`InvalidSchemaError`) and a constraint the core schema cannot take (`RuntimeError`).
- The flat models of FastAPI: FastAPI adds them from a set, the port in the order it
  finds them. The definitions are sorted, so the order shows only where two classes of
  the same module and qualified name meet (`mod__Item__1` and `mod__Item__2`): Python
  numbers them in the order of the set, which can differ from one Python process to
  the next (with `PYTHONHASHSEED=0`, five processes gave two numberings), and the port
  numbers them in the order it finds them.
- `NaN` compared by value in the deduplication: Python's `==` of two dicts compares the
  float objects by identity first, so two schemas holding the same NaN object are equal
  in Python and unequal in the port. Two union choices with a NaN stay apart, and a
  definition whose default is a NaN differs between the modes in the port
  (`Test-Input` and `Test-Output`) where Python writes one `Test`.
- A default nested deeper than the stack of the calling thread holds (only a caller can
  build one) is outside parity, as for the values of `eos-pydantic`.

## pydantic's date, time, duration and zone fields (`eos-pydantic-time`)

`rust/crates/eos-pydantic-time` gives the `eos_pydantic::schema::Type` of every date, time,
duration and zone annotation of the models of `src/akkudoktoreos` (outside `server/dash/`):
pydantic 2.14.4 / pydantic-core 2.50.5 with speedate 0.18.0 (ported by hand, MIT, see the
crate's `NOTICE`; the source is speedate 0.18.0 of crates.io, which pydantic-core 2.50.5's
`Cargo.lock` names) and `pydantic_extra_types.pendulum_dt` 2.11.2 on top of `eos-time`.
Golden cases: `parity/targets/pydantictime.py` (`pydantic/time/...`, one small model per
annotation, `x: T` and `y: Optional[T] = None`, in the UTC and Europe/Berlin processes) and
`parity/targets/pydantictimemodels.py` (`pydantic/time_models/...`, five EOS models).

### Inventory

197 fields of 146 model classes (113 declared in the class itself, the others inherited),
found by importing each of the 194 source files of `src/akkudoktoreos` (outside
`server/dash/`; a walk of the packages misses `adapter/`, a directory without
`__init__.py`) and reading `model_fields` of its 362 model classes; by annotation (own
fields in brackets). No model sets `ser_json_timedelta`, `ser_json_temporal` or
`val_temporal_unit`: every config keeps pydantic's defaults (ISO 8601 text).

| Annotation | Fields | Defaults | Rust | Validators and serializers on the fields |
|---|---|---|---|---|
| `Optional[AwareDatetime]` | 56 (1) | `None` | `Type::optional(pt::aware_datetime())` | none (`DataProvider.update_datetime`, inherited by 55 providers) |
| `Optional[DateTime]` (pendulum_dt) | 41 (25) | `None`, except 2 required: `ConfigApplianceParameters.earliest_start_datetime`, `.deadline_datetime` | `Type::optional(pt::pendulum_datetime())` | `transform_to_datetime` (before: `DataRecord.date_time`, `HomeApplianceCommonSettings.earliest_start_datetime`, `.deadline_datetime`), `transform_deadline_to_datetime` (before: `BatteriesCommonSettings.min_soc_deadline_datetime`, `.charge_start_datetime`), `parse_start_solution_datetime` (before: `ConfigOptimizationRequest.start_solution_datetime`); `AdapterProvider.update_datetime` (`adapter/adapterabc.py`, inherited by `HomeAssistantAdapter` and `NodeREDAdapter`) has none |
| `DateTime` (pendulum_dt) | 34 (26) | required | `pt::pendulum_datetime()` | none (`core/emplan.py` 21, `CacheFileRecord`, `OptimizationSolution`, `Ohmrakel42Solution` 3) |
| `UTCDatetime` (`thermal/thermalmodels.py`) | 14 (14) | required | `pt::utc_datetime()` | the annotation's `AfterValidator(_as_utc)` |
| `Duration` (pendulum_dt) | 10 (9) | required, except `TimeWindow.duration` and the inherited `ValueTimeWindow.duration`: `Duration()` | `pt::pendulum_duration()` | `TimeWindow.duration`: `transform_to_duration` (before), `serialize_duration` (plain) |
| `AwareDatetime` | 8 (8) | required | `pt::aware_datetime()` | none |
| `Optional[UTCDatetime]` | 7 (7) | `None`, except `ThermalTrackingRequest.pilot_expires_at`: required | `Type::optional(pt::utc_datetime())` | none |
| `datetime` | 5 (5) | required | `pt::datetime()` | none |
| `Optional[datetime]`, `datetime \| None` | 5 (4), 4 (4) | `None` | `Type::optional(pt::datetime())` | none |
| `Optional[Duration]` (pendulum_dt) | 4 (4) | `None` | `Type::optional(pt::pendulum_duration())` | none |
| `Time`, `Optional[Time]` (`utils/datetimeutil.py`) | 2 (1), 2 (1) | required, `None` | `pt::time()` | `TimeWindow.start_time`, `.end_time`: `require_naive_time` (after) |
| `Optional[Date]` (pendulum_dt) | 2 (1) | `None` | `Type::optional(pt::pendulum_date())` | none (`TimeWindow.date`) |
| `dict[str, str \| DateTime \| Duration \| list[...]]` with `GetPydanticSchema` | 1 (1) | required | not offered | `PydanticDateTimeData.root` (`validate_root`, after) |
| `dict[ResourceKey, list[tuple[DateTime, <discriminated union>]]]` | 1 (1) | `default_factory=dict` | `Type::dict(.., Type::list(Type::Tuple(vec![pt::pendulum_datetime(), ..])))` | none (`ResourceRegistry.history`) |
| `dict[str, list[DateTime]]` | 1 (1) | `default_factory=dict` | `Type::dict(Type::Str, Type::list(pt::pendulum_datetime()))` | none (`ConfigOptimizationResponse.appliance_starts`) |

Zone names are `str` fields checked by a field validator: `GeneralSettings.timezone_override`
(`validate_timezone_override`, `pt::zones::timezone_override_validator()`) and the `tz` of
`PydanticDateTimeDataFrame` and `PydanticDateTimeSeries` (`validate_timezone`,
`pt::zones::zoneinfo_key_validator()`). No model field uses `datetime.date`,
`datetime.time`, `datetime.timedelta`, `NaiveDatetime`, `pendulum_dt.Time` or a zone type,
so the crate does not offer them.

### Rules, each with the case that proves it

`dt` is `pydantic/time/datetime/validate`, `pdt` `pydantic/time/pendulum_datetime/validate`,
`dur` `pydantic/time/pendulum_duration/validate`; labels are quoted in part.

speedate (`src/speedate.rs`):

- A date-time text is RFC 3339 with `T`, `t`, ` ` or `_` between date and time; the zone is
  `Z`, `z`, `±HH:MM`, `±HHMM` or the same with U+2212 as minus; `+24:00`, minutes 60,
  `±HH` alone, a space before the zone and seconds 60 fail (`dt` `str #2` to `#14`, `#26`).
- Fraction digits after the sixth are cut, not rounded (`str #21`, `#22`); `,` is a decimal
  mark (`#23`); `.` without digits fails (`#24`, `#25`).
- A text that is not RFC 3339 is tried as a number: an int, else a float only if it holds
  `.` (lexical's grammar): `"20240101"` and `"2024"` are timestamps of 1970 (`str #45`,
  `#50`), `"1.5e3"` is accepted and `"1e9"` is not (`#74`, `#75`), `"1_704_067_200"` and an
  int of 20 digits fail (`#76`, `#77`).
- A timestamp above 2e10 in absolute value counts as milliseconds: `20000000000` is in 2603,
  `20000000001` in 1970, and so is `253402300799`, the last second of 9999 (`dt`
  `number #6`, `#7`, `#10`).
- The fraction of a float timestamp is rounded half away from zero to microseconds
  (`number #20`, `str #79`); NaN fails with `NaN values not permitted`, ±inf and ints beyond
  i64 with the range messages (`number #15` to `#18`, `#26` to `#30`); a bool is
  `datetime_type` (`number #32`).
- The text of a date-time writes the fraction only when it is not zero, then always six
  digits; offset 0 writes `Z` (`dt` `str #15`, `#1`).
- The text of a duration is `P[nY][nD][T[nH][nM][n[.f]S]]` with years of 365 days and the
  trailing zeros of the fraction trimmed; zero is `PT0S` (`dt` `object timedelta zero`, the
  JSON of the error input). An exact `timedelta` is split from its days, seconds and
  microseconds; a subclass (pendulum's `Duration`) from `total_seconds()`, whose microseconds
  are `fract * 1e6` rounded: `Duration(seconds=1, microseconds=1)` writes `PT1.000001S`
  (`object pendulum 1.000001 s`).
- The last millisecond of 9999 is a timestamp (`253402300799000` and `253402300799999` in
  milliseconds), the next one fails (`dt` `number #34` to `#36`).
- speedate writes each field of two digits with `b'0' + (value / 10) as u8` and
  `b'0' + value % 10`, which wraps in pydantic-core's release build: an offset of 100 hours
  (`FixedTimezone(360000)`) writes `+:0:00` (`dt` `object stdlib fixed 100 h`). Where the
  first byte is not ASCII (833 hours, `FixedTimezone(3_000_000)`), `from_utf8(..).unwrap()`
  panics and Python raises `pyo3_runtime.PanicException: called `Result::unwrap()` on an
  `Err` value: Utf8Error { valid_up_to: 1, error_len: Some(1) }`, a `BaseException` the
  recorder cannot keep: `speedate::Time::text` returns it as `DisplayPanic` (unit test
  `a_byte_past_ascii_is_the_panic_of_speedate`), and `ExtObject::try_json_str` of the
  date-time or time as a `PanicException` (unit test
  `the_json_text_raises_the_panic_of_speedate`; see "What remains" below for the dumps).
  Date, time and date-time have `text()` instead of `Display`.
- A duration subclass whose `total_seconds()` reaches 10**9 days
  (`pendulum.Duration(days=999999999, seconds=86399, microseconds=999999)` rounds up) cannot
  be written: `ValueError: duration_days_too_large` (`speedate::DurationError`).

pydantic-core (`src/core.rs`, `src/objects.rs`):

- In lax mode a text that is no date-time is tried as a date, giving naive midnight
  (`dt` `str #41`); its error is then `datetime_from_date_parsing` with the date's message
  when the date fails to parse (`str #7`, `#35`, `#43`), and the date-time's own error when
  the date fails otherwise (`number #28`). Year 0 is `datetime_parsing`, `year 0 is out of range` (`#51`, `#52`).
- Strict mode refuses text and numbers in Python and accepts only date-time objects
  (`dt` `strict str #0`, `strict number #1`, `strict object date`); JSON strict accepts text
  and refuses numbers (`json_strict str #0`, `json_strict number #1`).
- A parsed offset becomes `TzInfo(seconds)` (`Tz::Core` of `eos-time`); a timestamp gets
  `TzInfo(0)` (UTC); a text without a zone stays naive (`dt` `str #0`).
- `AwareDatetime` checks for a zone before it builds the value: naive text fails with
  `timezone_aware` (`pydantic/time/aware_datetime/validate` `str #0`, `#41`).
- The JSON text of a date-time takes the offset from `tzinfo.utcoffset(dt)` called on the
  tzinfo, without the range check of `datetime.utcoffset()`, rounded half away from zero to
  whole seconds and saturated to `i32` (`round() as i32`): pendulum's `FixedTimezone(86400)`
  writes `+24:00` (`pdt` `str #9`), a zone of +59.5 s writes `+00:01` (`dt`
  `object stdlib +59.5 s`), `FixedTimezone(2**31)` and `FixedTimezone(-2**31 - 1)` write
  `+43:14` and `-43:14` (`i32::MAX` seconds are 596523 hours, see the wrap above; `object
  stdlib fixed above i32`, `below i32`); `AwareDatetime` accepts them.
- In lax mode the member of an enum with `int` mixed in is a timestamp (`extract_i64`
  reads an `int` subclass): `Hour.NOON` (12) is `1970-01-01T00:00:12Z` (`dt`
  `object int enum`, also `pdt`, `aware_datetime`, `utc_datetime`); the member of a
  `StrEnum` or of an enum with `str` mixed in is its text (`object str enum stamp`,
  `"2024-01-01T00:00:00Z"`: aware, `TzInfo(0)`; `object str mixin`, `"2024-01-01"`: a
  date, so naive midnight; `object str enum time`, `"12:34"`:
  `datetime_from_date_parsing`); a plain enum is `datetime_type` (`object plain enum`), as
  in strict mode. The error input stays the member. `pendulum_dt.DateTime` parses the
  text of such a member, but pendulum writes its last message with an f-string, so the
  member appears as its `str()`: `Unable to parse string [Label.BAD]` for an enum with
  `str` mixed in (`pdt` `object str mixin bad`), `[not a time]` for a `StrEnum`
  (`object str enum bad`).
- `int | datetime` (smart union): a JSON string is a strict match for `datetime` only, so
  `"2024"` is a timestamp, not the int 2024 (`pydantic/time/int_or_datetime/validate`
  `json str #45`, `#50`); a JSON number is the int (`json number #0`).
- In the JSON of a `ValidationError`, an input is written as pydantic-core infers it: a
  time as speedate's time text, also EOS's `Time` (`"06:15:00Z"`, `dt` `object eos time`),
  a duration as above (`object pendulum duration`: `P1Y70DT5M`). Where the inference
  serializer fails, `ValidationError.json()` raises `ValueError: Error serializing
  ValidationError to JSON: ValueError: duration_days_too_large` (`dt` `object pendulum days
  limit`), `model_dump_json` `PydanticSerializationError: Error serializing to JSON:
  ValueError: duration_days_too_large` and `model_dump(mode="json")` `ValueError:
  duration_days_too_large` (`pydantic/time/any_field/dumps` `object pendulum days limit`).
  The objects give that error from `ExtObject::try_json_str` (also the error of
  `tzinfo.utcoffset()`, which only a `ZoneInfo` offset of 24 hours or more raises, and
  speedate's panic), and `eos-pydantic`'s own dumps and `ValidationError::json` raise it
  where pydantic-core writes the value: inside a list (`any_field/dumps` `object list
  pendulum days limit`), after an earlier failure of another value, which wins (`object
  list bytes and pendulum days limit`: `UnicodeDecodeError`), and not at all where a field
  serializer replaced the value (`nested_field/validate` `DatetimeField UTC python
  instance with a field serializer`, `strict`: `{"x": "masked"}`); a field serializer
  runs once per dump (`field_serializer/dumps` `CountField UTC date`).
- `str()` of a date-time is `isoformat(" ")`, which calls `datetime.utcoffset()` and
  raises for a zone of 24 hours or more, where its JSON text takes the offset from the
  tzinfo and writes `+48:00` (`ExtObject::try_str`, unit test
  `the_str_of_a_date_time_raises_where_its_offset_is_out_of_range`); `Time._validate`
  writes its value with an f-string through `Value::try_str`, so such an error would leave
  the validator as a `value_error`.
- `TzInfo.fromutc(dt)` is `dt.__add__(self.utcoffset(None))`: the standard library adds to
  the fields (`datetime(2024, 2, 29, 1, 0, tzinfo=TzInfo(3600))`, fold 0), pendulum's and
  pydantic_extra_types' `DateTime` add with `add(seconds=..)` and give a naive
  `DateTime(2024, 2, 29, 0, 0, 0)` with fold 1 (unit test
  `core_tz_fromutc_adds_with_the_class_of_the_value` of `eos-time`).

pendulum_dt and EOS (`src/pendulum.rs`, `src/lib.rs`, `src/zones.rs`):

- `DateTime` runs pydantic-core's parser first, then `pendulum.parse(strict=True)` on
  text it refuses, and turns the result into a `pendulum_dt.DateTime` in UTC if naive:
  `"2024-01-01T00:00:00"` is `...Z` also in the Berlin process, `"now"` is the clock,
  `"12:00"` is today at noon UTC, `+24:00` is accepted as `FixedTimezone(86400)`; a text
  pendulum cannot parse fails with `value_error` and pendulum's message (`pdt` `str #0`,
  `#9`, `#13`, `#61`, `#63`).
- `Duration` never calls its handler: `timedelta` and its subclasses (pendulum durations,
  intervals) are rebuilt (`object timedelta`), any other input than those and text is
  `assertion_error` `Assertion failed, ` (`dur` `object stdlib naive`); `P` and `-P` fail;
  all leading `-` are stripped and the result negated once (`--P1D` is `-P1D`); weeks with
  days fail (`P2W3D`); the JSON dump is `to_iso8601_string()`, with three digits of
  milliseconds (`PT0.5S` → `PT0.500S`), weeks as days and zero as `P0D` (`dur` `str #4`,
  `#7`, `#8`, `#11` to `#16`). Python's ints have no bounds, so the dump widens the parts
  before `abs()`: `Duration(years=758085372892173354, months=-(2**63), days=29)` writes
  `-P758085372892173354Y9223372036854775808M29D` (`object pendulum extreme`).
- A negated ISO interval is `Interval.__neg__`, the interval from end to start (built with
  `absolute=False`): `-2024-01-01/2024-01-03` is `-P2D`, `-2024-01-31/2024-03-01` is
  `-P1M1D`, `-2024-03-31/2024-02-29` is `P1M2D` (`dur` `str #44` to `#53`); negating the
  parts would give `-P30D` and `P31D` for the last two. `-2024-01-31/P1M` fails
  (`#50`).
- `ExtType::class_repr` of each annotation is `repr` of its class, measured:
  `DateTime`, `Duration` and `Date` of `utils/datetimeutil.py` are the classes of
  `pydantic_extra_types.pendulum_dt` (`<class 'pydantic_extra_types.pendulum_dt.DateTime'>`,
  not pendulum's `pendulum.datetime.DateTime`), `Time` is `<class
  'akkudoktoreos.utils.datetimeutil.Time'>`, `AwareDatetime` `<class
  'pydantic.types.AwareDatetime'>`; `ExtType::name` is the `__qualname__`
  (`pydantic/time/annotation_class_repr`). The objects give `repr(type(value))` of their
  own class (`pydantic/time/value_class_repr`, every class of the codec).
- `UTCDatetime` converts the aware value with pendulum's `UTC.convert`
  (`pydantic/time/utc_datetime/validate` `str #3`: `+01:00` becomes `23:00Z` of the day
  before).
- EOS's `Time` validates any input with `to_time` and serializes as text also in mode
  python (`pydantic/time/time/validate`). Its serializer `Time._serialize` is the
  `ExtType::serializer` of `pt::time()`, so it writes every value in a slot of the type:
  the items of `list[Time]` and `dict[str, Time]` (`pydantic/time/time_list/all_dumps`)
  and what `model_construct` puts there (`pydantic/time/construct/all_dumps`): `None` is
  `""` (also as an item of a list), a pendulum `DateTime` writes its time of day
  (`TimeField pendulum berlin`, and with `ZZ` where `str(tzinfo)` looks like an offset,
  `pendulum TzInfo`: `12:00:00.000005-0030`), a value of the standard library raises
  `AttributeError: 'datetime.time' object has no attribute 'format'` and any other value
  `'<tp_name>' object has no attribute 'tzinfo'` (`'pydantic_core._pydantic_core.TzInfo'`,
  `'zoneinfo.ZoneInfo'`, `'Hour'`), as `PydanticSerializationError: Error calling
  function `_serialize`: ...` in every mode. The serializer of `pt::pendulum_duration()`
  (`<lambda>`, `when_used='json-unless-none'`) leaves mode python and `None` to inference
  and calls `to_iso8601_string()` in mode json, which pendulum's `DateTime` has too
  (`DurationField pendulum berlin`: `2024-10-27T02:30:00+01:00`) and a pendulum
  `Duration` that is not `pendulum_dt.Duration` lacks (`DurationField pendulum
  duration`). `to_time` reads the first four items of a tuple
  (`(12, 34, 56, 123456, b"x")` is 12:34:56.123456, `other #7`, also strict) and enum
  members with `int` or `str` mixed in as their value (`object int enum` is 12:00,
  `object str enum time` 12:34, both modes); its error names the whole value
  (`Invalid time value: Plain.NOON`, `object plain enum`; `Invalid time value: Label.BAD`,
  `object str mixin bad`), with an f-string, so a member inside a container is its `repr`
  (`Invalid time value: [<Hour.NOON: 12>]`, `{'a': <Text.TIME: '12:34'>}`,
  `[(<Label.DAY: '2024-01-01'>,)]`: `object list of Hour.NOON` and the other containers);
  `None` alone has its own message (`Time value cannot be None`), `[None]` is `Invalid time
  value: [None]`.
- `==` with an EOS `Time` is `Time.__eq__` (Python tries the subclass first): aware times
  compare in UTC on today's date, so `12:00 Europe/Berlin` equals `10:00 UTC` in summer and
  `11:00 UTC` in winter; otherwise `datetime.time.__eq__`, which ignores the microseconds of
  the offsets (`pydantic/time/equal`). `==` of date-times calls `utcoffset()`, which raises
  for a zone of 24 hours or more: `ValueError` from `==` (`equal` `+24:00 objects`,
  `round_trip` `+24:00`). The objects raise it from `ExtObject::try_equals`, so
  `eos_pydantic::value::try_py_eq` returns it, also from inside lists, tuples, dicts
  (`dict_equal`: `{"a": 1, "x": t}` against `{"a": 2, "x": t}` is `False` before `t` is
  compared, `{"x": t, "a": 1}` raises, `pydantic/time/values_equal`) and models (`equal`
  `AnyField +24:00 objects in a dict`); `ExtObject::equals` and `py_eq` take it as
  unequal.
- `UTCDatetime` raises `OverflowError: date value out of range` where the conversion leaves
  the years 1 to 9999 (`pydantic/time/utc_datetime/validate` `str #92`, `#93`; `#94`, `#95`
  stay inside).
- `validate_timezone_override` keeps pendulum's canonical name (`utc`, `Etc/UTC` and `GMT`
  give `UTC`) and turns every failure into `Unknown timezone '<v>'.`; `validate_timezone`
  turns only a missing zone into `Invalid timezone: <v>` and passes ZoneInfo's own
  `ValueError`s on (`""`, `../etc/passwd`, `"\x00"`: `embedded null byte`)
  (`pydantic/time/zones/*`).
- Round trips: the recorded examples of each annotation validate their own dumps to an
  equal instance (`pydantic/time/round_trip`), except where `==` is False or raises: a
  Berlin wall time in the fold dumps with a fixed offset and is then not equal, because
  `==` of an ambiguous time with one of another zone is False (PEP 495; `DatetimeField UTC
  object Berlin fold 0`, `fold 1`: equal after the Python dump, not after the JSON one),
  and a `+24:00` zone raises (above). A model of `PydanticBaseModel` is never equal to its
  round trip, because its private `_uuid` differs (`pydantic/time_models/round_trip`
  `PresenceCorrection`), so the declaration gives every instance a new `_uuid`.
- A model instance with date fields as input (`pydantic/time/nested_field/validate`, in a
  model-typed field and to `model_validate`): pydantic keeps an instance of the class as it
  is, in both modes; a dict in the field is validated (strict mode refuses its text); an
  instance of another model is `model_type`. The recorder's codec decodes the fields of an
  instance with the date tags (`parity/pydantictimecodec.py`).
- The model validators of `ThermalState`, `PresenceCorrection` and `AbsenceRecord` compare
  date-times in UTC, so the fold of a Berlin wall time decides
  (`pydantic/time_models/thermal_state/validate` `fold`, `absence_record/validate` `fold
  reversed`); `ThermalObservation` checks its channel data and `CacheFileRecord` compares
  no dates.

### Left out, and what other packages need to know

- `PydanticBaseModel.model_dump_json` (`json.dumps(model_dump(), default=str)`) belongs to
  `eos-coremodel`; the cases call `BaseModel.model_dump_json`.
- `DataRecord` (needs `ConfigMixin`/`StartMixin`), `TimeWindow` (`eos-timewindow`), the
  settings with `transform_to_datetime`/`transform_deadline_to_datetime` (`eos-settings`,
  `eos-devsettings`) and `ConfigOptimizationRequest` (`RuntimeForecasts`) are declared by
  their packages; their before validators call `eos_time::datetimeutil::to_datetime` /
  `to_duration` on `pt::value::to_input(value)`. `PydanticDateTimeData` (`GetPydanticSchema`,
  with the after validator `validate_root`) is declared by its package too.
- Inputs that have no form in the port: `eos-pydantic`'s `Value` has no `Decimal`, and the
  objects of this crate are the classes of the standard library, pendulum,
  pydantic_extra_types and EOS named above; an object of any other class (`Decimal`,
  `pandas.Timestamp`, `pandas.Timedelta`, a subclass of `datetime`, `date`, `time` or
  `timedelta` defined elsewhere) must be converted by the caller before validation.
  Python, measured in the UTC process (lax | strict):
  - `Decimal("1.5")`: `1970-01-01T00:00:01.500000Z` in `DateTime`, `datetime`,
    `AwareDatetime` and `UTCDatetime` (strict: `value_error` for `DateTime`,
    `datetime_type` for the others); `assertion_error` in `Duration`, `value_error` in
    `Date` and `Time`, in both modes.
  - `pandas.Timestamp("2024-01-01T00:00:00.123456789Z")`: kept as a `Timestamp` in
    `datetime`, `AwareDatetime` and `UTCDatetime` and dumped with six fraction digits
    (`2024-01-01T00:00:00.123456Z`), also strict; `DateTime` gives a pendulum_dt
    `DateTime`, `Date` the date and `Time` `00:00:00.123456 UTC`; `Duration` is
    `assertion_error`.
  - `pandas.Timedelta("1.5s")` and a `timedelta` subclass: `Duration` rebuilds them
    (`PT1.500S` for 1.5 s), the date-time fields give `datetime_type` (`value_error` for `DateTime`),
    `Date` and `Time` `value_error`.
  - A `datetime` subclass is kept by `datetime`, also strict; an aware one (in UTC) is
    kept by `AwareDatetime` and `UTCDatetime` too, a naive one (`MyDateTime(2024, 2, 29)`)
    is `timezone_aware` there, in both modes; a `date` subclass is naive midnight in lax `datetime` (`timezone_aware` for the
    aware types); a `time` subclass is accepted by `Time` only.
  The conversion boundary for `pandas.Timestamp` is to be defined when `eos-pandas-time`
  is joined.
- A zone key with a part longer than the file system allows (255 bytes here; `"A" * 300`,
  `"Europe/" + "A" * 256`): `ZoneInfo` raises `OSError: [Errno 36] File name too long:
  '<site-packages>/tzdata/zoneinfo/<key>'` from the path of the installation, so
  `validate_timezone` lets it out of the validation (no `ValidationError`); the port has
  no such path and its `tzdb` reports a missing zone, so `pt::zones::validate_zoneinfo_key`
  returns `ValueError("Invalid timezone: <key>")` and the field a `value_error`. A part of
  255 bytes is a missing zone on both sides. `validate_timezone_override` turns both into
  `Unknown timezone '<key>'.`.
- The replay decoder (`tests/common/mod.rs`) builds a pendulum `Duration` from its
  arguments; a valid duration whose `days` argument exceeds 64 bits
  (`Duration(years=25269512429739112, days=-365 * 25269512429739112)`, which dumps as
  `PT0S`) has no Rust form. Its calls (`any_field/dumps` and `datetime/validate` `object
  pendulum years beyond the days`) are skipped with that reason; `SKIPS` in the same file
  names every skipped call, and a replay fails if it skips another or misses one.

### Stopgaps gone with eos-pydantic part 2

Each was a stand-in for a hook `eos-pydantic` lacked; the hooks exist now and the
stand-ins are removed:

- `pt::serialize` (a scan of each dump for the failures of date objects before
  `eos-pydantic` dumped again) and `objects::json_failure`: the objects implement
  `ExtObject::try_json_str`, and `eos-pydantic`'s dumps and `ValidationError::json` raise
  its error in place. The calls the replay skipped for the scan are compared in full:
  `field_serializer/dumps` `CountField UTC date`, `any_field/dumps` `AnyField object list
  bytes and pendulum days limit`, `nested_field/validate` `DatetimeField UTC python
  instance with a field serializer` and `DatetimeField UTC strict instance with a field
  serializer`.
- `pt::time_field_serializer` and the mark of validated durations
  (`objects::from_field_duration`, `DurationObject::iso8601`): `Time` and `Duration` have
  `ExtType` serializers, used in every slot, so `list[Time]` dumps as Python does
  (`time_list/all_dumps`) and a duration written by inference gives speedate's text.
- `objects::try_py_eq` and the public `objects::time_eq`: `ExtObject::try_equals` and
  `eos_pydantic::value::try_py_eq`.
- `ExtObject::str` swallowing the error of `DateTime::str()` and of the `str` of a time:
  `ExtObject::try_str`.
- The date error types built from `ErrorKind::custom` in `src/core.rs`: `ErrorKind::new`
  with `eos-pydantic`'s templates.

### What remains

- speedate's panic (an offset of 833 hours, `FixedTimezone(3_000_000)`) is a
  `PanicException` from `try_json_str`. Python raises the `PanicException` itself from
  `model_dump(mode="json")`, `model_dump_json()` and `ValidationError.json()` (pyo3 turns
  the panic into the exception of the whole call); `eos-pydantic` raises it as it is in
  mode json but wraps it like any other exception in the other two
  (`PydanticSerializationError: Error serializing to JSON: PanicException: ...`,
  `ValueError: Error serializing ValidationError to JSON: PanicException: ...`). The
  recorder cannot keep a `BaseException`, so no case shows it; `eos-pydantic` needs a way
  to let an exception of `try_json_str` through unwrapped.
- Not given, because EOS does not use them and no case records them: `ExtObject::try_order`
  (`<` of date objects inside `eos-pydantic`; the crates order through `eos-time`),
  `py_hash` (a date object in a `set`) and `ExtType::core_schema_description` (for the
  JSON Schema crate). None of the six classes defines `__get_pydantic_json_schema__`, so
  `ExtType::json_schema` keeps its default `None`.
- `ExtObject` has no fallible `repr`: the `repr` of EOS's `Time` writes `str(tzinfo)`,
  which raises `NotImplementedError` for a `ZoneInfo` without key; the decoder of the
  port cannot build such a zone.

## The thermal model (`eos-thermal`)

`rust/crates/eos-thermal` ports, one module each, `thermal/thermalmodels.py`,
`thermal/thermaldistribution.py`, `thermal/thermallearning.py`,
`thermal/thermaldistributionlearning.py`, `thermal/thermaldiagnostics.py` and
`measurement/quality.py` (module `quality`; it moves to a measurement crate when one
exists), and of part 2 `thermal/thermalabsences.py`, `thermal/thermalcomfort.py`,
`thermal/thermaltracking.py`, `thermal/thermalsettings.py` and the presence models
`PresenceAbsence`, `PresenceCorrection` and `PresenceEstimate` of `prediction/presence.py`
(module `presence`). `thermaldiagnostics` also holds `calculate_dew_point` and `_finite` of
`devices/heatpump.py` until a heat-pump crate exists. The models are declared on
`eos-pydantic` and `eos-pydantic-time`; `ThermalObservation` and `ThermalState` are now
declared here, not only in the tests of `eos-pydantic-time`.

Golden cases, one target per Python module: `parity/targets/thermalmodels.py`
(`thermalmodels/...`: validation of thirty-five models in the UTC and Berlin processes, and
their descriptions by `describe_class` of `parity/targets/pydanticmodels.py`), `thermaldistribution.py`, `thermallearning.py`,
`thermaldistributionlearning.py`, `thermaldiagnostics.py` and `thermalabsences.py`
(`thermalabsences/store`, `thermalabsences/resolve`; the five models of part 2 are in
`thermalmodels/...`), `thermalcomfort.py` (`thermalcomfort/...`) and `thermaltracking.py`
(`thermaltracking/...`; its six models are in `thermalmodels/...`) and `thermalsettings.py`
(`thermalsettings/...`; its four models are in `thermalmodels/...`). Every replayed call matches
bit for bit, the RC2 fit included: the fit's cases are named `thermallearning/...` and
could use `Exempt::ThermalModelFitting`, but no replay uses a tolerance. Eight recorded
calls are skipped with a reason, all listed under "Left out": they pass a value that no
typed Rust argument holds. None waits on `eos-pydantic` or `eos-pydantic-time`.

The functions take typed values converted from validated instances
(`RoomModel::from_instance`, `Distribution::from_instance`,
`MeasurementSample::from_instance`). Results that the reference returns as models are built
through the declared models, so their `ValidationError`s, `repr` and dumps are pydantic's.
Keyword arguments with defaults are `StateOptions::default()`, `DEFAULT_MAXIMUM_STEPS` and
`FlowOrFan::None`.

Python ints. The rule for the whole crate: a numeric argument stays the int or float the
caller passed until the first operation where Python makes it a float, and every operation
before that is done as Python does it on ints. Python makes an int a float in float
arithmetic (`int + float`, `int * float`, `float / int`), in `float(x)`, in `np.array` and
numpy arithmetic, and in `int / int`, its correctly rounded true division; `math.isfinite`
converts only a copy for its check (and raises `OverflowError` beyond the float range).
Comparisons, `-x`, and `+`, `-`, `*` of two ints stay exact. So an argument is an `f64`
only where the first operation after its checks converts it (`float(int)` and the
caller's conversion give the same float), an `eos_thermal::Number` (an `Int` of any size or
a float) where an exact operation comes first, and an `i64` or `Int` where it is an int
that Python never converts or only after exact comparisons. `eos_thermal::saturating_i64`
turns an int beyond 64 bits into `i64::MAX` or `i64::MIN`, for leases, budgets and
history hours that Python only compares with differences of timestamps (at most about
3.2e11 s from 0001-01-01 to 9999-12-31, far below `i64::MAX`), with event counts or as
`hours * 3600` in 128 bits: the saturation cannot change a result.

The audit, argument by argument (paths below `src/akkudoktoreos/`; "converts" is the first
float operation, the operations before it are listed as Python runs them):

| Argument | Operations in Python up to the first float operation | Port |
|---|---|---|
| `latest_measurement` `maximum_age_seconds` | never converts: `float > int` exactly (`thermal/thermallearning.py:57`) | `i64`, saturated |
| `sample_values` `max_age_seconds` | never converts: `<= 0` (`:66`), `float > int` (`:76`) | `i64`, saturated |
| `rc2_transition` `seconds` | `math.isfinite`, `< 0` (`:97`); converts in `a * seconds` (`:113`) | `f64` |
| `estimate_thermal_state` `max_age_seconds` | never converts: the two functions above (`:172-174`, `:225`, `:237`, `:273-274`, `:306-307`, `:319`) | `i64`, saturated |
| `estimate_thermal_state` `minimum_history_hours` | never converts: `hours * 3600` compared with a float (`:257`) | `i64`, saturated, the product in `i128` |
| `power_to_model_input` | `math.isfinite`, `<= 0` (`:156-157`); converts in `max(0.0, watts) * gain` (`:314`) | `f64` |
| `negative_idle_tolerance_w` | `math.isfinite` after the gain checks, `< 0` (`:158-159`); `float < -int` (`:175`, `:310`); never converts | `Number`, its `isfinite` evaluated in the `or` chain |
| `min_model_input_w` | `math.isfinite`, `> 0` (`:162`); `override < minimum` (`:166`); `heat < minimum` (`:322`); `:.0f` formats `float(int)` (`:169`, `:325`) | `Number` |
| `model_input_power_w` | `math.isfinite` (`:164`); `< minimum` (`:166`); `:.0f` (`:168`); converts in `transition[:2, 2] * model_watts` (`:332`) | `Number`, converted at each step |
| `room_observation_window_seconds` | converts in `float(...)` (`:194`) | `f64` |
| `fit_room_model` `room_c`, `outdoor_c`, `input_w` | convert in `np.array` (`:402-404`) | `Option<f64>` |
| `annual_heat_loss_prior` `delivered_space_heat_kwh` | `math.isfinite` (`:486`), `<= 0` (`:488`), `* 1000` (`:500`); converts in `/ degree_hours` (`:500`) | `Number`, `Number::times_over` |
| `annual_heat_loss_prior` `heating_limit_c` and each of `outdoor_temperatures_c` | `math.isfinite` (`:487`, `:491`); `limit - value`, `max(0.0, d)`, `* interval_seconds` (`:495`); converts in `/ 3600` (`:495`), an int true division for an int product | `Number` and `&[Number]`; `sub`, `mul_int`, `div_int` |
| `annual_heat_loss_prior` `interval_seconds` | never converts: `<= 0` (`:489`), `len * interval` (`:490`), `* interval_seconds` (`:495`) | `i64`, products in `i128` or as big ints |
| `estimate_emitter_temperature` `capacity_j_per_k` | `math.isfinite` in order (`thermal/thermaldistributionlearning.py:67`), `<= 0` (`:70`); converts in `/ capacity` (`:130`) | `Number` |
| `water_conductance_w_per_k`, `room_conductance_w_per_k` | `math.isfinite` (`:67`), `<= 0`, `< 0` (`:71-72`), their sum (`:119`); each converts in `water * tw`, `room * tr` (`:129`), the sum in `/ conductance` (`:129`) at the first segment with both inputs held | `Number`; the sum a `Number` until that segment |
| `minimum_temperature_c`, `maximum_temperature_c` | `math.isfinite` (`:67`), `>=` (`:73`); held as `lower, upper` (`:116`, `:123`); converts in `lower - equilibrium` (`:132-133`); `min <= temperature <= max` exactly (`:142`) | `Number`; `f64` for the arithmetic, both checks exact |
| `maximum_initial_uncertainty_c` | `math.isfinite` (`:67`), `<= 0` (`:74`); converts in `+ 1e-10` (`:139`) | `Number` |
| `minimum_history_hours` (emitter) | `math.isfinite` (`:67`), `<= 0` (`:75`); never converts: `hours * 3600` compared with a float (`:136`) | `Number`, `mul_int(3600)` compared exactly |
| `max_age_seconds` (emitter) | `<= 0` (`:79`), `latest_measurement` (`:86-87`); converts in `t + max_age_seconds` (`:95`), again in `+ 1e-9` (`:111`) | `Int`; saturated for `latest_measurement`, converted once for the events |
| `maximum_steps` | never converts: `isinstance`, `<= 0` (`:76-78`), `len(ordered) - 1 > steps` (`:97`) | `i64`, saturated |
| `_number` arguments: `seconds` of `build_distribution_dynamics` (`thermal/thermaldistribution.py:396`) and `step_distribution` (`:448`), `thermal_power_w` (`:449`), `outdoor_temperature_c` (`:450`), `temperatures_c` (`:455`), a flow `flow_or_fan` (`:247`) | `math.isfinite` (`:212`), `< 0` (`:214`); converts in `float(value)` (`:216`) | `f64` |
| `calculate_dew_point` `temperature_c`, `relative_humidity` | `math.isfinite`, converts in `float(value)` of `_finite` (`devices/heatpump.py:389-391`) | Python value, converted as there |
| `planning_components` weather rows, `maximum_w`, `minimum_w` | `0 < humidity <= 100` exactly (`thermal/thermaldiagnostics.py:24`), then `calculate_dew_point`; the rest is returned as passed | Python values |

The cases of the rule: `int reading 2**53, int limit 2**53 + 1` and its neighbours, `int
readings at 1200 s, one 2**60 + 32 below the limit`, `mixed readings ...`
(`annual_heat_loss_prior`); `int conductances 10**308 at 0 s` and `at 1 s`, `int
maximum_initial_uncertainty_c 10**305`, `int minimum_history_hours 10**305`, `water at 2**53
°C below an int minimum 2**53 + 1`, `nan water conductance before int ... 10**400`
(`estimate_emitter_temperature`); `zero gain, tolerance 10**400`, `thermal history below
int minimum -(2**53 + 3)` (`estimate_thermal_state`), with the rules below.

### Rules, each with the case that proves it

Labels are quoted in part; each was checked by a deliberate change that the named case
caught, where one is given.

Models (`thermalmodels/validate`, `thermalmodels/describe`):

- `FiniteNumber` is a strict float without inf and NaN that stores an int as a float and
  refuses a bool and a str (`ThermalRC2Parameters ... ints`, `bool`, `str`, `nan`).
- `NonemptyText` is blank by Python's `str.strip`, which removes U+001C to U+001F, U+00A0
  and U+3000 as well (`eos_time::pystr::strip`; `ThermalPlan ... unit separator id`, `no-break
  space id`). Rust's `str::trim` keeps U+001C to U+001F; that change fails `unit separator
  id`.
- `ThermalPlan` accepts a lease that ends at the horizon end and refuses one a microsecond
  later (`lease at horizon end`, `lease past horizon`). `TemperatureInterval` runs the
  comfort band's validator before its own (`band and times wrong`).
- `ThermalDistributionSettings` is discriminated by `kind` (`DistributionField ... no kind`,
  `bad kind`, `air errors`).
- `ThermalModel`, the base class, is declared as well (`thermalmodels::thermal_model`):
  no fields, `extra="forbid"`, frozen (`ThermalModel ... extra`, `two extras`). A frozen
  `False` fails `describe` `ThermalModel`. Each model of `thermal/` states its base with
  `ModelBuilder::subclass_of` (`ThermalModel`; `ThermalComfortBand` for
  `TemperatureInterval`), so a `TemperatureInterval` instance passes as a
  `ThermalComfortBand`, lax and strict (`ThermalComfortBand UTC python TemperatureInterval
  instance`, `... strict ...`); without the base both fail.
- `describe` is `describe_class` of `parity/targets/pydanticmodels.py` and its replay
  `eos-pydantic`'s own (`tests/common/describe.rs`, included by path): fields with their
  annotation, metadata and alias forms, the configuration, the validators and the field
  serializers of each declaration. A validator under another name fails `describe`
  `ThermalObservation`.
- `MeasurementSample.quality` has the factory `SampleQuality` (`Field::try_factory`): it
  raises what `SampleQuality()` raises, which validates no input.
- A plan holds at most 384 intervals (`ThermalPlan UTC json 384 intervals`,
  `385 intervals`). A maximum of 385 fails `385 intervals`.
- An encoded dict with the key `"model"` is data, not an instance: `ThermalModel` refuses
  `{"model": 1, 2: 3}` with `extra_forbidden` and `invalid_key` (`ThermalModel UTC python
  dict with the key model`). The target decodes only the full tag `["model", name, fields,
  fields_set, extra]` as an instance; taking any list that starts with `"model"` fails it.
- A `ThermalObservation` at the clock limits (`first instant` 0001-01-01T00:00:00+01:00,
  `last instant` 9999-12-31T23:59:59-05:00) raises `OverflowError` "date value out of range"
  in the lax python and the JSON modes; the replay keeps the class.

Heat distribution (`thermaldistribution/...`):

- `3_600_000 / heat_gain` overflows to inf for a tiny gain, and the capacities are refused
  (`distribution_capacities_j_per_k` `tiny gain ...`); an electrical model is a `TypeError`
  (`electric ...`).
- `_number` refuses a bool, NaN and inf and takes an int; `-0.0` counts as nonnegative, so a
  flow of `-0.0` gives the conductance `-0.0` (`source_flow_conductance_w_per_k` `water flow
  negative zero flow`). A fan signal that is not a str is "requires a declared fan level ID"
  (`air flow`).
- The step is `expm(augmented * dt) @ vector`, numpy's `dgemv`
  (`eos_scipy::openblas::matrix_dot_vector`). A plain row dot fails `step_distribution`
  `direct day`.
- `sum(delta)` and its slices are Python's builtin `sum` over numpy floats, left to right
  from 0 (`eos_numeric::njit::sum`). A sum from the end fails `air int`.
- `build_distribution_dynamics` returns views of the transition: the replay gives the
  arrays the recorded layout (`Array::as_recorded`).
- `step_distribution` passes the temperatures, the buffer-to-water energy and, once a
  NumPy term exceeds the Python 0.0, the endpoint bound violation to the result model as
  `np.float64`, the other fields as Python floats. An overflow shows the NumPy ones as
  `input_value=np.float64(inf), input_type=float64` (`air bound overflow`, `underfloor
  buffer bound overflow`, `buffer 1e+306 overflow` with four errors of both kinds). Plain
  floats fail all five.

Room state and fit (`thermallearning/...`):

- `measured_samples` is a dict by timestamp: a later sample replaces the value and the key
  keeps its first position; the keys are sorted. Keeping the first sample fails
  `measured_samples` `messy end`. The cases return whole samples (key, zone and fold,
  value and quality) and give duplicates another reset and generation; a reset set on
  every result fails `clean end`. The replay reads each input sample with
  `MeasurementSample::from_instance` and encodes each result with
  `MeasurementSample::to_instance`, which sets the quality's status, and its reset and
  generation where they differ from the defaults, as the targets build them. Two `office`
  samples at 00:30 and 01:30 UTC on 2024-10-27 are both 02:30 in Europe/Berlin, folds 0 and
  1 (`office across the autumn fold`); a fold of 0 or the key `room` in `to_instance` fails
  it.
- A float age is compared with the int lease exactly: `exact age` is fresh, `microsecond
  over` is stale. `>=` fails `latest_measurement` `clean 900`.
- `_sample_at_indexed` is `bisect_right`. `bisect_left` fails `sample_values` `clean 1`.
- `rc2_transition` is `expm((a * seconds) / 3600)` elementwise; `-0.0` seconds is accepted
  (`negative zero`). `a * (seconds / 3600)` fails `rc2_transition`
  `ThermalRC2Parameters 300`.
- The window mean is the builtin `sum` of Python floats, compensated since Python 3.12
  (`eos_numeric::py::sum`). A plain sum fails `estimate_thermal_state` `window 3600`.
- Messages write `f"{x:.0f}"` with ties to even (`eos_numeric::pyfmt::float_fixed`):
  -30000.5 W is "-30000 W" (`override below minimum`).
- The history gates compare a float with `hours * 3600` exactly, the coverage is an int true
  division, and the diagnostics append the smoothing entries in their order of insertion
  (`window coverage below eighty percent`, `projection inputs missing in window`, `messy`).
- `fit_room_model`: `np.nanstd` with numpy's pairwise sums, `np.exp`/`np.log` of the
  parameter arrays as libm (`f64::exp`, `f64::ln`), `least_squares` of `eos-scipy`, and
  `np.mean` of the held-out errors, pairwise (`eos_numeric::np::mean`). A plain sum is
  caught only by `fit_room_model` `shifted to zero`. Near 20 °C each error is a multiple of
  2^-48 K, so its sum is exact in any order.
- The gates of `fit_room_model` on one day of zeros with power pulses (`gates ...`): a
  power standard deviation of exactly 50 W passes (`100 W`), `99 W` fails it and `0 W` the
  variation gate; a held-out score of exactly 0.75 K passes (`held-out 11.25`), its
  neighbours pass and fail. `<= 50` fails `gates 100 W`, `< 1` fails `gates 99 W`, `>= 0.75`
  fails `held-out 11.25`.
- `annual_heat_loss_prior` checks `len * interval` as Python ints (i128) and sums with the
  builtin `sum` (`py::sum`). A plain sum fails `annual_heat_loss_prior` `hourly`. An int
  amount is multiplied by 1000 exactly and rounded once (`int 9007199254740993`, ...);
  converting it first fails four of the amounts beyond 2^53, `int beyond 64 bits` and
  `product beyond the float range`. `math.isfinite` of an int beyond the
  float range is `OverflowError` (`int beyond the float range`, `product beyond the float
  range`).
- Ints beyond 2^53 that Python compares exactly: `int tolerance beyond 2**53`,
  `int override beyond 2**53`, `int minimum beyond 2**53`, `thermal history below int
  minimum -(2**53 + 3)` (`estimate_thermal_state`) and `int conductances beyond 2**53`, `int
  bounds beyond 2**53`, `water at 2**53 °C below an int minimum 2**53 + 1`, `water at 2**63
  ...` (`estimate_emitter_temperature`); a float comparison or sum fails each. Leases of 2^63
  and 10^30 and below -2^63 (`lease 2**63`, ...) replay through `saturating_i64`; a wrap at
  64 bits fails `latest_measurement` `lease 2**63`.
- `estimate_thermal_state` checks the gain before `math.isfinite` converts the tolerance: a
  zero gain with a tolerance of ±10^400 is the gain's `ValueError` (`zero gain, tolerance
  10**400`, `-10**400`); converting the tolerance first fails both. The three options as
  10^30 and 10^400 (`int negative_idle_tolerance_w 10**30`, ...) reach Python as ints, as
  the replay reads them.
- `annual_heat_loss_prior` keeps int readings ints: `limit - value` of two ints is exact,
  times the int interval exact, and `/ 3600` the correctly rounded int true division
  (`Number::div_int`), which raises `OverflowError` "integer division result too large for a
  float" beyond the float range (`int reading 0, int limit 10**306`). A float difference
  fails five of the int cases; dividing the converted product fails `int reading 0, int
  limit 10**306` and `int readings at 1200 s, one 2**60 + 32 below the limit`.

Emitter state (`thermaldistributionlearning/estimate_emitter_temperature`):

- The events are a set of floats: each value once, sorted (`messy`).
- The lease of the held inputs is `max_age_seconds + 1e-9`. Near the epoch a sample time
  plus the lease misses the next sample by an ulp, which the 1e-9 absorbs. Without it,
  `near the epoch` fails.
- The step budget counts segments: the 12 h history has 96, so a budget of 96 passes and
  95 fails (`step budget 96, the segment count`, `step budget 95`); `>=` fails `step budget
  96`. The remaining width may exceed its limit by 1e-10 K (`uncertainty 5e-11 K over its
  limit` passes, `2e-10 K over` fails); without the allowance `5e-11 K` fails.
- The seven reals are checked with `math.isfinite` in order: a NaN water conductance
  refuses before an uncertainty limit or history hours of 10^400 convert (`nan water
  conductance before int ...`); converting those two first fails both. The sum of two int
  conductances is converted at the first segment with both inputs held, where Python divides
  by it: conductances of 10^308 with one sample each at `now` refuse the short history
  (`int conductances 10**308 at 0 s`), a second later the sum raises `OverflowError` (`at 1
  s`); the floats 1e308 refuse the history at both (`float conductances ...`). Converting
  the sum before the loop fails `at 0 s`. The history hours times 3600 are exact:
  `int minimum_history_hours 10**305` refuses the history, a converted product raises
  `OverflowError`.
- `history_start` is `to_datetime(known_since, in_timezone="UTC")` of `eos-time`, a pendulum
  date-time. `based_on_observed_at` is the first of the two latest samples with the smallest
  timestamp.

Diagnostics (`thermaldiagnostics/...`):

- `calculate_dew_point` refuses a bool as not finite (ValueError), a str as `TypeError`
  "must be real number, not str", and an int beyond floats as `OverflowError`
  (`calculate_dew_point` `bool temperature`, `str temperature`, `big int`).
  `17.62 * (t / (243.12 + t))` fails `calculate_dew_point_sweep` `uniform`.
- `0 < humidity <= 100` is Python's chained comparison (`eos_pydantic::value::try_py_compare`
  for `<` and then `<=`, with Python's exception): `True` passes and then fails as not
  finite (`planning_components` `bool humidity`); a str is the `TypeError` "'<' not
  supported between instances of 'int' and 'str'" (`str humidity`).

Absences and presence models (`thermalabsences/store`, `thermalabsences/resolve`,
`thermalmodels/...`; the numbered deliberate changes were each caught by the named case):

- The store's implicit inputs are inputs: the file operations (`eos_core::pathlib::Fs`),
  the clock of the `eos-time` context (`to_datetime(in_timezone="UTC")`, read where Python
  reads it: once for a missing `now`, once more for the stamp of a damaged file), the id
  source and the log (`StoreIo`). An id is the first 12 hex digits of the 16 bytes of
  `uuid4()`, drawn after the file is read and before the record is built (`naive bounds
  read in the zone`; 10 digits fail it).
- `PresenceAbsence` and `AbsenceRecord`: the end must lie after the start as instants, a
  naive value read as UTC by `UTC.convert` (`same instant`; `<` for `<=` fails it);
  `PresenceAbsence` refuses mixed awareness, `AbsenceRecord` any naive bound (`revoke with
  a naive now damages the file`: dropping the end check fails it). A lease of exactly seven
  days is valid (`seven days`); `PresenceEstimate` refuses NaN (`nan`).
- `PresenceAbsence.resolve`: a naive bound gets the zone attached; a standard-library
  value keeps its wall time and fold (`validated fold 1 to 10 minutes later at fold 0`;
  fold 0 fails it), a pendulum value from `model_construct` goes through pendulum's
  `replace`, which moves a wall time in a gap forward (`constructed pendulum naive in the
  gap`; attaching as the standard library does fails it). `end <= start` is refused
  (`constructed end equal to start in the zone`). A bound that is no date-time is the
  `AttributeError` of `.tzinfo`. The zone is pendulum's `Timezone(name)`: `InvalidTimezone`
  for `Mars/Olympus` and `utc`, zoneinfo's `ValueError` for `../UTC` (`unknown zone`,
  `lowercase utc`, `zone key not normalized`).
- `_aware` of a body bound: the same attachment; a `time` from `model_construct` gets the
  zone (Python's `time.replace`) and the record refuses it (`bodies from model_construct`;
  an `AttributeError` instead fails it).
- `revoke`: an entry that starts after `now - 60 s` is deleted (`revoke one second before
  the edge`; 59 s fails it); a running one gets `end = now` as given, not as the UTC instant
  (`revoke at the 60-second edge` with a Berlin `now`; the instant fails it), unvalidated
  (`model_copy`): a naive `now` is written and the next read moves the file aside. Every
  row with the id gets the new record (`revoke duplicate running ids`). A missing id writes
  nothing (`revoke without a file`).
- Expiry at each write: an entry is kept if it has no end or its end lies after `now` in
  the store's zone minus `history_days + 2` calendar days (`expiry across the spring
  change`; `+ 1` fails it). More than 64 entries after expiry raise `ValueError` and
  nothing is written (`64 entries refuse one more`; 65 fails it).
- `entries` sorts stably by the instant of the start (`entries sorted by start, ties in file
  order`; the reverse order fails it). `summary` writes `now` and every bound in the
  store's zone (`naive bounds read in the zone`; UTC fails it for `now` and for the bounds).
- The file is `json.dumps(payload, indent=1)` with `ensure_ascii` (`limits of the body`;
  raw non-ASCII fails it, so does `indent=2`), written to `<name>.tmp` and moved with
  `os.replace`; its `OSError` names both paths (`the backup name is a folder that is not
  empty`; dropping `-> target` fails it).
- Reading: `Path.exists` raises every `OSError` but the four `pathlib` ignores (`unreadable
  folder`: `PermissionError`; ignoring it fails it). Everything after `exists` that raises
  moves the file (or folder) to `<name>.damaged-<int_timestamp>` and logs `Absence store
  unreadable (<str(exc)>); moved to <name>, starting empty`: `json.loads` of CPython 3.13
  (module `pyjson`: its messages and positions, `Illegal trailing comma before end of
  array` failing as `Expecting value`; the last of duplicate keys wins, first-wins fails
  `damaged: duplicate key, last wins`), `UnicodeDecodeError`, a folder's
  `IsADirectoryError`, `raw["absences"]`'s `TypeError` and `KeyError` (`'absences'` with
  its quotes; unquoted fails `damaged: no absences key`), iteration and validation errors.
  A stamp from a second clock read fails `damaged twice in one second, the clock
  advancing`.
- `json.loads` nests at most `pyjson::MAX_DEPTH` (9998) containers, the limit at the top
  of a script; `nested 5000 deep reads` and `damaged: nested 9999 deep` record both sides
  (4000 fails the first). The parser keeps its own stack (unit test on a 2 MiB thread).

Comfort bands (`thermalcomfort/apply_comfort_windows`, `.../comfort_bands_from_presence`,
`.../reported_absence_band`; the deliberate changes were each caught by the named case):

- The functions take the instances the reference takes and read their fields as Python
  reads attributes (module `pyops`): Python's comparisons (two date-times by their
  instants, naive against aware the `TypeError`; `naive starts`), `max` and `min` keeping
  the first of equal values (`bool target tied with the minimum: max keeps the first`,
  `bool occupied minimum tied: min keeps the first`; `>=` or `<=` fails them), truth values
  (`constructed estimates`: `0`, `""`, `None`, `"yes"`) and `+ 0.3` (`default minimum`;
  `+ 0.25` fails it). A band built from them is validated (`constructed window with an int
  and a bad band`, `constructed NaN maximum`); a band returned as given is the argument.
- `apply_comfort_windows`: lengths must match (`baseline too short`), windows must not
  overlap, adjacent ones may touch (`two adjacent windows`; `>=` fails it), bounds must be
  whole quarter-hours as `timestamp() % 900` (`a microsecond off`; 1800 fails `two
  adjacent windows`); a slot takes the first window with `start <= slot < end` as a new
  band (`window in Berlin`; `<=` for the end, the last window, or the window itself fail
  `two adjacent windows`, `a constructed backwards window between two that hold one slot`,
  `window before the epoch`).
- `comfort_bands_from_presence`: the lead must be an `int` (no bool, no float) and not
  negative, the coasting flag a `bool` (`negative lead`, `bool lead`, `float lead`, `int
  coasting flag`; refusing 0 fails `no absence band`). At most 288 estimates, each 900 s
  after the previous as UTC instants (`289 estimates`, `a gap`, `a duplicate`, `Berlin
  offsets in the estimates`; 289 or keeping the zone fails them). Without an absence band
  and a reported band every slot is `occupied`, before the lead is added (`lead 10**15 s,
  no absence band`; requiring both fails `absence band`). The slot end is pendulum's
  `add(seconds=lead)` for every slot before its comfort check: `OverflowError` "Python int
  too large to convert to C int" from 10**15 s, "int too large to convert to float" beyond
  the float range (`lead 10**15 s`, `lead 2**63 s`, `lead 10**400 s`). A slot requires
  comfort if `require_comfort` is true or the source is `unknown` (`absence band`); a later
  slot that requires comfort with a start `<= end` gives the warm-up band (`lead 900 s`;
  `<` fails it) with the occupied target (`lead 900 s`); warm coasting raises the absence
  maximum to the occupied one (`warm coasting`); a reported-absence slot uses the reported
  band (`reported band only`). The warm-up band can raise `ValidationError` when the
  absence minimum exceeds the occupied target (`warm-up band refused: ...`).
- `reported_absence_band`: an absence band with no explicit minimum is returned as is;
  otherwise the minimum is `min(occupied minimum, explicit or 14.0)` (`default minimum`;
  15 fails it; `absence band and a minimum` fails returning the absence band). A NaN
  minimum loses to `min` (`NaN minimum`); a text one is `min`'s `TypeError` (`text
  minimum`).

Tracking (`thermaltracking/propose`, `.../maximum_for_target`, `.../current_interval`; the
six models in `thermalmodels/...`; the deliberate changes were each caught by the named
case):

- `ThermalTrackingPolicy` keeps the eleven attributes of the reference as the values it
  stores (`state()`, recorded after every step; the stored power is the source's
  `electric_power_w` as given: `constructed request: power list`, `power None`). Each step
  of a call passes its own clock `now`. A denial clears both plans and the absence timer
  (`a denial clears the plans`, `a denial resets the absence timer`); a zone change clears
  the stamps (`zone change resets the stamps`), an operator revision the plans and the timer
  (`revision change drops a pending plan`).
- Order of the checks, each the first denial (one call per reason, `disabled by default` to
  `bounds disjoint`): the deadline only in the pilot and inclusive (`pilot expiring now`,
  `continuous without a deadline`); ages as `-30 <= age <= maximum` of float seconds
  (`operator seen 30 s and a microsecond ahead`, `operator seen 90 s ago`, `source issued
  1800 s ago`); a repeated stamp must have the same `model_dump_json` SHA-256 (`same stamp,
  other content`), an older one is refused (`older stamp after a newer one`), the stamp is
  stored before the age check; `optimal` and `feasible` succeed (`feasible source`); the
  cold guard `<` and the ceiling `>=` only in the pilot (`room 20.75 ...`, `room 21.5 ...`,
  `recovery active, continuous`); an equal plan revision is fine, a lower one refused
  (`one source while the clock moves`, `plan revision going back`); a plan lease ending at
  `now` is expired (`plan lease ends now`).
- Presence: fresh is `valid`, a `verified_at` and its age in range; an absence needs
  `present is False` (`constructed request: presence 0 present, continuous`) and, in the
  pilot, `require_comfort is False`. The timer starts at the first verified absence and
  restarts after a gap above the presence age (`absence timer`: 90 s keeps it, 91 s
  restarts it); it is ready at `>=` the delay. An attested `absent_since` decides instead,
  if `absent_since <= verified_at <= now` (`absence attested after the verification`). A
  correction holds for `issued_at <= now < valid_until` of its zone (`correction at its
  end`): `comfort` requires comfort (`comfort correction over a verified absence`), `away`
  satisfies the delay only in continuous operation and unless present (`away correction
  while present`).
- Plans: a pending plan whose interval has begun becomes active with its power, the pending
  power reset (`pending promoted while a later plan waits`); a plan with a current interval
  becomes active, another replaces the pending one if that is expired, of another zone or
  revision, too old, or starts no earlier (`... replaced by the same start`). The active
  plan is dropped when expired, superseded or older than the source age (`active plan older
  than the source age`; `>=` fails it).
- The target: in the pilot `max(16.0, band minimum, manual - max_decrease)` (`pilot absent
  at manual 16: floor 16`), in continuous operation `max(minimum, band minimum)`
  (`continuous minimum above the band, away`); comfort raises it to `manual - tolerance`,
  0 in the pilot (`pilot: granted`). `maximum_for_target` is `min(30.0, max(manual,
  preheat), manual + increase)` (`default, 30.6`). In continuous operation with power the
  band's heating is allowed above 1 W or below the minimum (`continuous power exactly 1 W`,
  not in the pilot: `pilot power is reported`); the power is `power[intervals.index(band)]`
  (`continuous power at the second interval`), `IndexError` for a short tuple.
- The lease is `min(to_datetime(clock, "UTC").add(seconds=lease), deadline or plan lease,
  plan lease, band end, correction end)` (`lease cut at the band end`, `... pilot deadline`,
  `... plan lease`); pendulum's `add` takes a bool or float lease and raises for others
  (`constructed settings: lease True`, `lease text`, `lease NaN`, `lease 10**15 s`). A
  lease not after `now` is a denial (`lease 0 s`).
- The proposal id is `tracking-` and 24 hex digits of the SHA-256 of
  `zone:revision:now.isoformat():reason` with `now` as given (`pilot: now in Berlin`, `pilot:
  now in the autumn fold`); a naive `now` is the `ValueError`, a text one the
  `AttributeError` of `.tzinfo`. The quiet mode allows fan 2 (`quiet mode`). Operator errors
  name classes by `tp_name` (`'datetime.datetime'`, `'DateTime'`: `constructed request:
  text operator time`, `text pilot deadline`), the operands in order (`text tolerance`).

Settings (`thermalmodels/...` for the four models, `thermalsettings/assign`,
`thermalsettings/require_thermal_control_disabled`; each deliberate change was caught by the
named case):

- `thermalsettings.py` reads no configuration and no singleton. The four models subclass
  the `SettingsBaseModel` stand-in (`// WAITING (eos-commonsettings)`) with `extra="forbid"`
  (`extra`) over `PydanticBaseModel`'s configuration, whose `validate_assignment` runs the
  field and model validators on an assignment (`thermalsettings/assign`). Every field has
  the reference's default, constraints, description and `json_schema_extra` (`mode`:
  `{"x-scope": ["UNUSED"]}`), checked by `thermalmodels/describe`. `Strict` comes first in
  the metadata, as pydantic collects it. `distribution` is `Optional[Annotated[Union[...],
  Field(discriminator="kind")]]`; `describe_class` of `parity/targets/pydanticmodels.py` now
  writes the `discriminator` of a `FieldInfo` in `Annotated` too (no other golden file
  changes), as `Meta::item_texts` already did.
- Bindings: every key (`@field_validator("*")`) may be `None` but not blank by Python's
  `str.strip` (`blank`, `empty text`, `padded` kept). Zones: six identifiers must not be
  blank (`zone blank outdoor key`), `target_measurement_key` may (`blank target key kept`).
- `require_enabled_zone_inputs` reads the attributes as the reference does, so a
  constructed zone raises the reference's exceptions: `enabled` by its truth (`zone
  constructed, enabled 1`); a zone needs a room key, a comfort band and a model reference
  (`enabled without comfort`); a room window only without a distribution (`zone window
  with air`, `kind 1 with a window`); `kind` is read from the distribution
  (`AttributeError`: `distribution dict`), `bindings.model_dump()` gives the keys of any
  model (`bindings of another model`; `AttributeError`: `bindings dict`), and the lookup of
  the allowed keys is `TypeError` for an unhashable kind (`kind list`) and `KeyError`
  for another (`kind steam`, `kind 1 without a window`). Bindings must match the kind
  (`air with a water key`, `direct with a key`); an observer needs water (`observer with
  air`); a buffer key needs a buffer, by `getattr(..., "buffer", None)` (`water buffer key
  with a buffer`, `water kind without buffer attribute`); air or water needs a building
  model, by `isinstance` (`water with a legacy model`, `air with RC2 parameters`).
- Common settings: the four durations refuse a bool before validation (`bool ttl`).
  `validate_zone_ids` runs before validation on a copy: keys must be nonblank `str`
  (`blank zone key`, `int zone key`), a dict zone gets its key as `zone_id` by `setdefault`
  (`zones`) and an instance keeps its own (`common zone instance mismatch`), and the id
  must equal the key by `!=`, the message with both `repr`s (`zone id mismatch`, `common
  zone int id`); other values pass to pydantic's own error (`zone not a dict`).
  `electric_power_block_seconds` is a strict optional int `>= 900`, a multiple of 900
  (`block 1000`).
- `require_thermal_control_disabled` refuses `mode == "control"` with `ValueError`
  (`control`; a constructed `Control` or `1` passes), and an instance without `mode` is the
  `AttributeError` of reading it (`a zone, no mode`).

### Left out

- `planninginput.py` (not in scope). It calls the ported functions with validated models
  and settings, which the typed arguments here accept.
- `eos-pydantic`'s `try_py_compare` orders no two date-times of `eos-pydantic-time` (its
  `TypeError` for `datetime` and `datetime`) and names a standard-library date-time
  `datetime` where Python's `TypeError` says `datetime.datetime`. `pyops::compare` orders
  date-times by `DateTime::py_cmp` and rewrites that message with `tp_name`; `pyops::equals`
  compares them by `DateTime::eq`.
- `PresenceAbsence` is also declared in `eos-providersettings`, without the date fields.
  This crate's declaration is the complete one; the two are to be joined once both crates
  are merged. `PydanticBaseModel` and `SettingsBaseModel` are stand-ins here (`// WAITING
  (eos-commonsettings)`); `_uuid` counts up instead of being random, which no result shows.
- A JSON string with a lone surrogate (`"\ud800"`): Python reads it, Rust text cannot hold
  it. `pyjson::loads` returns the typed error `LoneSurrogateError` once the text is read
  (a later syntax error comes first, as in Python), and the store does not catch it, so no
  file is moved. The call `lone surrogate in a label` (where Python's validation then
  refuses the label and moves the file) is skipped with this reason, and the replay checks
  that the port returns the typed error.
- The nesting limit of `json.loads` depends on the C calls on the way to the scanner: 9998
  levels at the top of a script, fewer below the recorder. Between the reference's limit
  and 9998 levels the port reads what Python refuses; no case lies there.
- A file name that is no UTF-8 shows in the log line as `\udcXX` text
  (`eos_core::pytext::fs_text`), where Python's line holds a lone surrogate.
- Arguments a typed caller cannot pass: a distribution that is no settings class
  ("A typed thermal distribution setting is required"), a bool or str where an `f64`,
  `i64` or `Number` is taken, and a float where an `i64` is taken (`maximum_steps=20000.0`,
  which Python refuses). The replay skips those eight calls with a reason, pinned by label
  (`tests/support` `Skips`): each label must be recorded and its call must not decode, and
  a call that does not decode and is not pinned fails the replay:
  `build_distribution_dynamics` `water bool seconds`, `water str seconds`;
  `step_distribution` `water flow bool power`, `water flow str state`; `rc2_transition`
  `bool`; `estimate_emitter_temperature` `bool conductance`, `bool steps`, `float steps`.
- An int beyond the float range for an `f64` argument (the `f64` rows of the table above):
  Python raises `OverflowError` in the function, where it converts the int, possibly after
  a `ValueError` of an earlier check; with an `f64` argument the caller's conversion raises
  it first. No case passes one.
- The `IndexError` of `ThermalPlan`'s validator for no intervals: `min_length=1` refuses
  them first.
- `ThermalObservation` and `ThermalState` are still declared in the tests of
  `eos-pydantic-time` as well (that crate is in review; its tests are left as they are).

## The measurement package (`eos-measurement`)

`rust/crates/eos-measurement` ports `measurement/energy.py` in full (module `energy`:
`EnergyInterval`, `valid_reading`, `hourly_energy_to_meter_readings`, `energy_intervals`
and the private helpers `_timestamp` and `_date`). `measurement/quality.py`
(`SampleQuality`) is still `eos_thermal::quality`, where eos-thermal declares it; moving
it here is more than a re-export (eos-thermal's `MeasurementSample` and its learning use
it), so it stays there and this crate depends on `eos-thermal`.

Golden cases: `parity/targets/measurementenergy.py`, folder `measurement/energy`
(`valid_reading`, `valid_reading_each`, `hourly_energy_to_meter_readings`,
`energy_intervals`). Date-times cross in the form of `parity/pydantictimecodec.py`;
long histories are tables of POSIX microseconds in `datetime.timezone.utc`, and the
intervals come back as columns (microseconds of every date-time, `None` as a mark, the
`[class, zone]` forms of all date-times). Every case replays bit for bit.

The argument types follow the callers (`measurement/measurement.py`,
`prediction/pvakkuadapt.py`, `server/eos.py`):

- A raw reading is a `Value` (`record.configured_data[key]` holds any stored object);
  the quality is the entries of `dict[float, SampleQuality]` keyed by POSIX seconds,
  looked up as a dict does (`-0.0` is `0.0`, a NaN key is never found, the last of equal
  keys wins); the channel is the fields of a `MeasurementChannelSettings`, read as they
  are, also in combinations its validator refuses (the cases build channels with
  `model_construct`); the ints `interval_seconds`, `max_gap_seconds` and the channel's
  `interval_seconds` are Python ints of any size (`eos_pydantic::value::Int`).
- An hourly energy is an `f64`: the REST caller converts with `float()` first.
- A typed caller cannot pass: a bool or a float as `interval_seconds` (Python's
  `type(interval_seconds) is not int` refuses them; no caller passes one), a channel
  that is no `MeasurementChannelSettings`, an int energy beyond the floats to
  `hourly_energy_to_meter_readings`, and a quality dict with int keys (callers key by
  `timestamp()` and `time_ms / 1000`, both floats).

### Rules, each with the case that proves it

In parentheses: a deliberate change of the port, the calls it fails or examples of
them, and the number of comparisons with the reference that then differ, summed over the
golden tests of the crate (the report of eos-parity names at most eight calls per test).

- `valid_reading` takes a finite float, an int (also an `int` enum member, `IntEnum` or
  a mix-in) as its nearest float, and nothing else: a bool, `None`, text and containers
  are `None`. An int beyond the floats raises `OverflowError("int too large to convert
  to float")` before the quality is looked at: `math.isfinite` converts it. `2**1024 -
  2**970` rounds up and raises, one less is the largest float (`valid_reading` `10**400,
  invalid`, `2**1024 - 2**970, no quality`; counting bools fails `False, no quality`
  among 8 comparisons, giving the quality first fails `-2**1023 * 3, invalid` among 16).
- `hourly_energy_to_meter_readings` keys the hours by `timestamp()` (local time for a
  naive value, the recorder's process is UTC), so an hour given twice, also in another
  zone, keeps the place of its first occurrence and the last date and energy (`hour
  given twice, last value and date`; keeping the first value fails it, 1 comparison).
  `time + 1 hour` is pendulum's elapsed hour for a pendulum or pydantic `DateTime` and
  the standard library's wall clock (fold 0) for a `datetime.datetime`: on the day the
  clock falls back in Berlin, 02:30 CEST plus one hour is 02:30 CET for a pendulum value
  and 03:30 CET of the wall clock, two elapsed hours later, for a stdlib one (`stdlib
  Berlin, fall back (wall clock)`; elapsed time for stdlib values fails it and `spring
  forward`, 5 comparisons). 9999-12-31 23:00 raises `OverflowError("date value out of
  range")` (`end of year 9999`).
- `energy_intervals` checks in this order: the quantity, `start` and `end` aware
  (`_timestamp`), `end > start` and the interval, every sample aware (the generator is
  consumed by `sorted`), duplicate instants (also in two zones), the interval duration,
  overlapping source intervals (`naive start and end of the past`, `end before start,
  naive sample`, `interval 10**400, no samples`, `interval energy without duration, no
  samples`).
- `float + int`, `float - int` and `float / int` convert the int each time they meet it:
  `interval_seconds=10**400` raises `OverflowError` at the first slot, `2**70` gives one
  interval (`interval 2**70`), an interval duration of 0 (only `model_construct` holds
  one) raises `ZeroDivisionError("float division by zero")` for a valid reading and not
  for a null one (`interval duration 0`, `interval duration 0, nulls`).
- `b - a > max_gap_seconds` compares a float and an int exactly: a pair exactly
  `max_gap_seconds` apart is no gap, one microsecond more is (`gap at the bound`, `gap one
  microsecond over`; comparing with `floor` instead of `ceil` failed `gap one microsecond
  over` while porting, `>=` fails `power hold` among 29 comparisons).
- The arithmetic of the slots is the source's: `pa + (pb - pa) * (lo - a) / (b - a)`
  (`pa + (pb - pa) * ((lo - a) / (b - a))` fails `power linear, 7 s` among 5
  comparisons), `(p_lo + p_hi) / 2 * (hi - lo) / 3600` (`/ 2 * ((hi - lo) / 3600)` fails
  `interval 2**70` among 38 comparisons), `abs(coverage - (stop - slot)) < 1e-6` on
  float seconds, so what a microsecond short weighs depends on the timestamp: at 1.7e9 s
  one microsecond short is 9.5e-7 s and complete, two are 1.9e-6 s and partial
  (`coverage 1 us short`, `coverage 2 us short`; a bound of `1e-5` fails `coverage 2 us
  short`, 3 comparisons); at the epoch an empty slot of one microsecond misses exactly
  `1e-6` and is missing (`one empty microsecond at the epoch`; `<=` makes it complete
  with 0 Wh).
- Coverage ranges are merged when the end of the last one and the start of the next are
  the same **date** (`_date` rounds to microseconds, halves to even), not the same
  float: near the epoch `time - d + d` and the next `time - d` differ below a
  microsecond and merge (`sub-microsecond gap at 394889710 us, 300 s`; comparing the
  float fails it, 2 comparisons).
- Near the epoch the same rounding makes a regular grid `d` apart overlap:
  `(time - d) + d > next_time - d` by an ulp, so `interval_energy` with the end reference
  refuses samples exactly 300 s apart around 1970-01-01 00:05 with "Overlapping source
  energy intervals." (`interval grid near the epoch, end reference`, also `start
  reference`). A microsecond of overlap is refused anywhere (`source intervals one
  microsecond overlapping`; a tolerance of one second fails it among 3 comparisons).
- The quality flags follow the endpoints the rule uses: the start of a segment, its end
  for `interval_energy` with the end reference, and both for a meter and linear power
  (`qualities, meter`, `qualities, interval`; dropping the end fails `qualities, meter`
  among 5 comparisons, taking the start for the end reference fails `qualities,
  interval`, 1 comparison). A meter resets where a value falls, at a `reset` mark and
  where the generation changes (`qualities, meter`, `meter history, fall back`; ignoring
  the generation fails both, 2 comparisons).
- `allocated_energy` marks a meter or interval segment that a slot cuts (`meter kWh, 7 s`
  fails without it, among 23 comparisons); `kW` and `kWh` scale by 1000 (`power kW`;
  scaling `kW` by 1 makes 4 comparisons differ).
- Powers beyond the floats give infinities and NaN totals as in Python (`powers beyond
  the floats`); readings of every kind count as `valid_reading` says (`readings of every
  kind, power`, `reading 10**400`).

### Stopgaps gone with eos-pydantic part 2

- `EnumKind::IntMixin` no longer stands for `IntEnum` too: `valid_reading` reads a
  member of either kind as its int (`valid_reading` `enum, no quality`, an `IntEnum`).
- `tests/common/mod.rs` is again a copy of `eos-thermal/tests/common/mod.rs` as
  eos-thermal has it now.
- Nothing of this crate waits for eos-pydantic. `energy.rs` converts an int to a float
  with its own `int_to_float` (the `OverflowError` of `math.isfinite`), as eos-thermal's
  new `Number::to_f64` does with eos-thermal's error type; they are not joined.

### Left out

- `MeasurementChannelSettings` itself (its validator and the configuration around it):
  the settings crates are not on this base. The conversion never validates the channel.
- Logging: `energy.py` logs nothing.

## The electricity price calibration (`eos-elecprice`)

`rust/crates/eos-elecprice` ports `prediction/elecpricecalibration.py` in full (module
`calibration`: the constants, `new_archive`, `archive_raw`, `observed_entries`,
`fit_parameters`, `apply_parameters`, `adjust_bounds`, `apply` and the private helpers
`_number`, `_day`, `_time`, `_hours`, `_validate_hours`, `_quantile`, `_check_archive`,
`_validate_raw`; `_hours` and `_quantile` are public as `hours` and `quantile`). Module
`pysort` ports `list.sort` of CPython 3.13 (`Objects/listobject.c`), which `_quantile`
needs: its samples can hold NaN (`inf / inf` of a row), and where NaN lands in
`sorted()` depends on CPython's sequence of comparisons, not on an order.

Golden cases: `parity/targets/elecpricecalibration.py`, folder `elecprice/calibration`
(`sort`, `quantile`, `new_archive`, `archive_raw`, `archive_raw_kept`,
`observed_entries`, `fit_parameters`, `apply_parameters`, `adjust_bounds`, `apply`).
`archive_raw_kept` repeats every call of `archive_raw` that raises and records the
exception with the archive after it. Archives, hours, prices, raw quantiles
and records cross in compact forms (seeded specs plus edits) that the target and the
replay expand alike; the module docstring of the target describes them. Every case
replays bit for bit.

The argument types follow the callers (`elecpriceresidualloadengine.py`, which loads the
archive and the policy from JSON, passes `raw.tolist()`, `list(fc.point.index)`, `fc.day`,
`month.strftime("%Y-%m")`, `self.clock().isoformat()` and
`inputs.price.dropna().to_dict()`) and the tests (`tests/test_elecpricecalibration.py`):

- The archive is an `eos_pydantic::value::Value`, the JSON object the engine persists
  (`archive_raw` takes it `&mut` and adds one entry). It round-trips without loss: ints
  stay ints and floats floats (`schema_version` `1`, `1.0` and `True` all pass the check
  and come back as they were), keys keep their kind and order, keys before and after
  `entries` keep their places (`archive_raw` `schema 1.0`, `schema True`, `keys before and
  after the entries`). A refusal leaves the archive as it was, in order and in numeric
  kinds (`archive_raw_kept`, every call; the `mixed keys` calls hold int, float, signed
  zero, NaN and bool keys and values; adding an entry before the origin error makes 3
  comparisons differ, reordering the keys before the `issued_at` error 8, turning whole
  floats into ints before the raw quantile error 1). The functions read it with Python's operations and raise what
  Python raises for every kind of value JSON holds (see the rules).
- The model day, the forecast hours, `issued_at` and the keys of the prices are
  `eos_time::datetimeutil::Input` (text, `date`, `datetime`, anything else). The prices
  are the items of the dict, in its order, with `Value` values (a price can be a bool,
  `None`, an int, text: each is checked). `window_days` is an `eos_time::timedelta::Num`
  (`Option` in `observed_entries`), `outward_only` a `bool`, the names `&str`.
- The raw quantiles are rows of `f64` (`raw.tolist()` of a float array). The records are
  `Vec<(Date, Horizons)>` (rows `(y - q10, y - q90, scale)` of lead days 4 and 5) with the
  semantics of a dict keyed by `Date`: a day given twice keeps its first place and its
  last rows. The parameters are `Parameters` (lead days 4 and 5), the diagnostics a
  `Value::Dict` in the order of the source.
- A typed caller can no longer pass: raw quantiles that are no floats (Python refuses a
  bool and text with `ValueError("non-finite calibration value")` and an int beyond the
  floats with `OverflowError`; an int it converts like the caller does); a `window_days`
  beyond 64 bits (Python's date arithmetic raises for it) or of another type; a
  non-`bool` `outward_only` (Python takes its truth value and puts the object into the
  diagnostics: the engine refuses anything but a bool when it loads the policy); a
  `model_month`, `origin`, `basis_version` or `mode` that is no `str` (Python stores or
  compares it: an int `basis_version` raises "basis version is required" in
  `new_archive`, elsewhere it never equals the archive's text); parameters with a missing
  lead day (`KeyError` in Python) or other than pairs; records that are no dict of dicts
  of lists of triples; hours that are not a sequence (any iterable in Python); a price
  key or hour that is a `pd.Timestamp` with nanoseconds (an `Input::DateTime` holds
  microseconds; the engine's index has whole hours).

### Rules, each with the case that proves it

In parentheses: a deliberate change of the port, the calls it fails or examples of
them, and the number of comparisons with the reference that then differ, summed over the
golden tests of the crate (the report of eos-parity names at most eight calls per test).

- `_check_archive` compares with Python's `==`: `schema_version` `1`, `1.0` and `True`
  pass, `2`, `"1"` and a missing one do not; the archive must be a dict with a dict of
  entries (`archive_raw` `schema 1.0`, `schema True`, `schema text`, `entries a list`;
  comparing the int exactly fails `schema 1.0` and `schema True`).
- `archive_raw` checks the archive, the day, the hours, the shape and order of the raw
  quantiles and the origin in this order, and parses `issued_at` only for a new day: an
  existing day returns `False` even with a bad `issued_at`, not with a bad origin
  (`existing day kept`, `existing day, bad issued_at`, `existing day, bad origin`,
  `shape error before origin`, `hours error before shape`; parsing `issued_at` first
  fails `existing day, bad issued_at`, checking the origin first fails `shape error
  before origin`). The new entry goes into `entries`, whose place among the archive's
  keys stays, and so does every other key, a NaN key too (`keys before and after the
  entries`, `a NaN key after the entries`, `a NaN key before the entries`; moving the
  entries to the end makes 2 comparisons differ, putting back the keys after the entries
  by `py_eq`, as before, makes `a NaN key after the entries` differ).
- The raw quantiles must have five rows of one value per hour, finite, each row at most
  the next: equal rows and signed zeros pass (`four rows`, `six rows`, `a short row`, `a
  NaN`, `an infinity`, `rows not ordered`, `equal rows`, `signed zeros`; `>=` fails `equal
  rows` and `signed zeros`).
- A model day is ISO text (also basic and week dates) or a `date`; a date-time, an
  impossible date, an int or `None` raise as `to_iso_date` raises (`model day a
  date-time`, `model day out of range`, `model day an int`, `week date`). An instant is
  aware ISO text (`Z` allowed) or an aware `datetime`; naive values raise "An ISO
  date-time requires a timezone", a `date` or `time` the `TypeError` of their
  `replace("Z", "+00:00")`, other values the `AttributeError` of `.replace` (`issued_at a
  date`, `issued_at a time`, `hours as dates`, `issued_at an int`, `issued_at None`;
  raising eos-time's error fails the first three).
- The hours must equal `_hours(day)` element by element as instants: the UTC hours from
  Berlin midnight of D+2 to that of D+6, 95 on the day the clock springs forward and 97
  when it falls back; one microsecond off, an hour more or less, shifted or empty is
  refused (`spring forward, Berlin text`, `fall back, basic date`, `one hour short`,
  `one microsecond late`, `hours with Z`). Lead days count Berlin dates (`2026-03-25,
  ...`, `2026-10-21, ...` of `apply_parameters`; counting UTC dates makes 57 comparisons
  differ).
- `observed_entries` builds the price lookup before the entries (`bad price key`; a key
  that is no instant raises even when no entry needs it) and after the archive check
  (`bad price key, other basis`; reading the prices first fails it, 1 comparison). Equal
  instants in two forms are one key, the last value wins (`a price given twice, the last
  NaN`, `a missing price given as text`; keeping the first fails the former, 1
  comparison).
- For each entry, in the archive's order: the key is parsed (`bad key`), the model day
  is parsed again (raising only when there is an entry: `model day bad, no entries`;
  parsing it once before the loop fails it, 2 comparisons), the entry is skipped when
  its day is after `model_day - 6` or before `model_day - window_days`, both bounds
  inclusive (`model day one day earlier`, `window of 3 days`; `>=` and `<=` make 45 and
  14 comparisons differ, the first `apply` `additive, 60 days, outward False` among
  them). A fractional window is pendulum's date arithmetic: 2026-11-05 minus 7.5 days is
  2026-10-28, which counts (`window of 7.5 days`), then `model_day` must equal the key
  (`entry day differs`, `entry day an int`), the hours are read (`no hours`, `hours an
  int`, `hours a text`, `hours a dict`, `hours a list of ints`; a string iterates its
  characters, making it not iterable fails `hours a text`, 1 comparison), and the entry
  is skipped when any hour lacks a finite real price; a bool, `None` or text is no
  price, an int beyond the floats raises `OverflowError` unless an earlier hour already
  lacks a price (`price True`, `price 10**400`, `missing price before an overflow`,
  `overflow before a missing price`; skipping the overflow fails `price 10**400` and the
  latter, 2 comparisons). Only then are the quantiles read, so a broken entry without a
  price is never noticed (`bad entry without a price is not read`, `no quantiles without
  a price is not read`; reading them first fails the latter, 1 comparison).
- The quantiles are read with Python's subscripts, `len` and `_number`: a missing level
  is `KeyError`, a list or text is subscripted by a str (`TypeError` with its message), an
  int has no `len()`, a dict of the right length is subscripted by an int key, text of
  the right length yields characters (`ValueError`), the median is never read (`no q10`,
  `quantiles a list`, `quantiles a text`, `q25 an int`, `q10 a dict of the right
  length`, `q10 a dict of int keys`, `q10 a text of the right length`, `no median is
  fine`). Each hour's four levels must be finite and not decreasing (`quantiles equal`,
  `quantiles not ordered`, `q75 value 2**80`; refusing equal levels fails `quantiles
  equal`, 1 comparison).
- An issue day given twice (`2026-10-30` and `20261030` are one `Date`) keeps the place
  of the first and only the rows of the last (`a day given twice, basic and extended
  text`; appending to the first rows fails it, 1 comparison).
- `fit_parameters` checks the policy before the model day (`policy before the day`; the
  other order fails it, 1 comparison): `window_days` must equal 60 or 120 (`60.0` passes
  and is reported as `60.0`; `True`, `59`, `60.5` and NaN do not: `window 60.0`, `window
  True`; reporting `60` as a float makes 33 comparisons differ) and the mode must be
  `additive` or `normalized`. Eligible days lie in `[day - window, day - 6]`, both
  inclusive (`additive, 60 days, ...`; an exclusive lower bound makes 28 differ); 40
  days are enough (`39 days`, `40 days`; `>` fails `40 days`, 2 comparisons). The bounds
  are computed only when there are records (`model day near year 1`, `model day near
  year 1, no records`). A scale of 0 raises `ZeroDivisionError` in the normalized mode
  only (`scale 0, normalized`, `scale 0, additive`), no rows `ValueError("empty
  calibration sample")` (`no rows of day 4`).
- `_quantile` takes the element of rank `floor((n + 1) p)` (lower) or `ceil((n + 1) p)`
  (upper), clamped to the sample (`quantile` calls; swapping makes 64 comparisons
  differ). The rank is Python's int of any size: a NaN product raises
  `ValueError("cannot convert float NaN to integer")`, an infinite one, also one that
  overflows as `3 * 1e308` does, `OverflowError("cannot convert float infinity to
  integer")`, and a finite rank far outside the sample is clamped before it is narrowed
  (`[1, 2], p=nan, ...`, `p=inf`, `p=1e+308`, `p=-1e+30`, `p=-9.223372036854776e+18`;
  without the NaN check 2 comparisons differ, without the infinity check 10, narrowing
  to 64 bits first overflows on `rank - 1`). A product one ulp off a whole number is
  taken as it is (`[1, 2, 3], p=0.24999999999999997, ...` to `p=0.5000000000000001,
  ...`: the rank 1 and 2 and one ulp on each side; subtracting `1e-12` from the product
  before `ceil` makes 2 comparisons differ, adding it before `floor` 1, neither of which
  the other calls notice). The element is that of `sorted(values)` as CPython sorts it:
  with NaN the result is the arrangement CPython's comparisons leave (`quantile` `1000
  with NaN, lower`, `fit_parameters` `infinite rows, normalized, ...`; a total order
  makes 10 comparisons differ). `sort` proves the port of the sort with NaN, signed
  zeros (stability) and runs of many lengths: the minimum run length (dropping its low
  bits makes 31 comparisons differ over the crate's golden tests), the reversal of equal
  elements inside a descending run (43), binary insertion right of equals (73),
  `gallop_right` in `merge_lo` (25), `MIN_GALLOP` 7 (6 fails `600 ties and NaN` among 4)
  and the choice of the final collapse (always merging the top two fails `runs of seeded
  lengths 6`, 1 comparison).
- `outward_only` clamps with Python's `min(low, 0.0)` and `max(high, 0.0)`: `-0.0` stays
  `-0.0` and NaN stays NaN (`negative zeros, outward`; `f64::min` fails it, 1
  comparison).
- `adjust_bounds` scales by `max(upper - lower, 2.0)` in the normalized mode and by 1
  otherwise (any other text counts as additive: `2026-06-10, other`), checks each new
  bound with `_number` (NaN and infinities raise "non-finite calibration value") and
  never moves a bound inside the inner quantiles, keeping the inner value on a tie
  (`width below the floor`, `NaN lower`, `NaN parameter`, `overflow`, `zeros
  normalized`, `NaN inner`; dropping the floor makes 2 comparisons differ, the check 8,
  swapping the arguments of `min` fails `zeros normalized` and `NaN inner`, 2
  comparisons). `apply_parameters` returns a copy and corrects lead days 4 and 5 only
  (`2026-03-25, additive`: 23 hours of day 4).
- `apply` raises the errors of `observed_entries`, `fit_parameters` and
  `apply_parameters` in that order (`bad archive entry`, `window 90`, `bad raw with
  history`, `bad hours, insufficient`); insufficient history returns the validated raw
  quantiles and the diagnostics without corrections (`too few priced days`). A model day
  `None` passes to `observed_entries`, which then reads every entry without the window,
  and raises in `fit_parameters` (`model day None`, `model day None, broken first
  entry`; parsing `None` in the filter fails the latter).

### Differences in the crates this one builds on

- `eos_time::datetimeutil::to_aware_iso_datetime` raises `AttributeError("'datetime.date'
  object has no attribute 'replace'")` for a `date` and the same with `'datetime.time'`
  for a `time`; Python calls their `replace("Z", "+00:00")`, whose first parameter is an
  int, and raises `TypeError("'str' object cannot be interpreted as an integer")`.
  `calibration::time_of` raises Python's error for those two kinds before it calls
  eos-time (marked there; `archive_raw` `issued_at a date`, `issued_at a time`, `hours as
  dates`, `observed_entries` `an hour a date`, `an hour a time`; without it 8
  comparisons of these five inputs differ: 3 in `archive_raw`, 3 again in
  `archive_raw_kept`, 2 in `observed_entries`). eos-time is unchanged.
- Date, time and date-time objects inside the archive (an hour of `hours_utc`, a key of
  `entries`) are extension values of eos-pydantic-time; `time_of` and `day_of` read them
  through `eos_pydantic_time::value::to_input`, as the typed arguments (`observed_entries`
  `an hour a date`, `an hour a time`, `an hour an aware date-time`, `an hour a naive
  date-time`, `an entry key a date`, `an entry key a date-time`; reading them as values
  without `.replace` fails all six).
- `insert_entry` changes `archive["entries"]` where it is (`Dict::get_mut`), one lookup
  as Python's, and touches no other key (`deep_archive`
  `deep_keys_after_the_entries_on_a_small_stack`, the review's archive with two keys of
  12 000 and 50 000 nested tuples after the entries, and
  `deep_entries_on_a_small_stack`, entries holding 12 000 and 50 000 nested dicts with
  and without a key after them: each returns `True` as Python does, on a 2 MiB stack;
  moving the entries to the end of the archive fails both and `archive_raw`, 2
  comparisons).
- The functions here clone, drop and compare no part of the archive by recursion: they
  read it, look up its keys by hash and change the entries in place. JSON archives of
  the engine are four levels deep; a caller drops a deeper archive as it would drop any
  other `Value` (eos-pydantic's drop recurses until its last round).

### Stopgaps gone with eos-pydantic part 2

- The two ways of `insert_entry` (the entries taken out and put back when they were the
  last key, else a copy of them put in their place) and with them `NESTING` and its
  `NotImplementedError` for deep entries with a key after them: `Dict::get_mut`. The
  copy cost 184 ms for an archive of 10 000 entries and one key after them, where Python
  takes 1.1 ms.
- `EnumKind::IntMixin` no longer stands for `IntEnum` too: an `int` enum member of
  either kind is a number of the archive and of the prices (`real`).
- `tests/common/mod.rs` is again a copy of `eos-thermal/tests/common/mod.rs` as
  eos-thermal has it now (no replays of `round_trip` and the zone validators, the
  `OverflowError` of a dump, the `timedelta` fields of a duration).

### What remains

- Nothing of this crate waits for eos-pydantic. The tests take deep values apart without
  recursion (`dismantle`) until eos-pydantic's drop is iterative.

### Left out

- The persistence of the archive and the policy (`json.loads`, the atomic write, the
  150-day cutoff) is the engine's (`elecpriceresidualloadengine.py`), not this module's.
- Logging: the module logs nothing.

## The REST server (`eos-server`)

`rust/crates/eos-server` ports `server/rest/secrets.py` in full (module `secrets`:
`MASK`, `is_secret_key`, `mask_value`, `redact`, `is_masked`, `strip_masked`, the names
and suffixes of secrets and the three DSN patterns). The callers are `server/eos.py`:
`redact(jsonable_encoder(get_config()))`, `mask_value(key, encoded)` for a secret path
whose value is no dict or list, `strip_masked(update)` of a request body or a model dump
and `is_masked(keys[-1], value)` of a path segment.

Golden cases: `parity/targets/serversecrets.py`, folder `server/secrets`
(`is_secret_key`, `mask_value`, `mask_value_each`, `is_masked`, `redact`,
`strip_masked`). Values cross in the form of `parity/pydantictimecodec.py` (enum members
of four classes of the target, exceptions); chains of thousands of dicts, lists, tuples
and frozensets cross as `{"depth", "first", "kinds", "key", "leaf", "as_key", "outer"}`
and come back as `{"kinds", "keys", "leaf"}` with runs of letters and keys, built and read
without recursion on both sides. The recorder runs `redact` and `strip_masked` as the
server's handlers call them (`_in_handler`, see the depth below). Every case replays
exactly.

Types: the values and dicts are `eos_pydantic::value::Value`; the keys of `is_secret_key`,
`mask_value` and `is_masked` are `&str` (path segments and the keys the caller already
holds). Dict keys inside `redact` and `strip_masked` are any `Value`, read with Python's
`str()` for `is_secret_key` and `.lower()` for the `dsn` check. A typed caller can no
longer pass a non-`str` key to the three key functions (Python takes `str(name)` in
`is_secret_key` and calls `key.lower()` in the others); `mask_value` and `is_masked`
return a value and a `bool` as `str.lower` cannot fail. The functions take `&Value`, so
the copies cannot change their input (`copies_leave_the_input_alone`, which also compares
the encoded input before and after).

### Rules, each with the case that proves it

In parentheses: a deliberate change of the port, the calls it fails or examples of
them, and the number of comparisons with the reference that then differ, summed over the
golden tests of the crate (the report of eos-parity names at most eight calls per test).

- A key is secret when `str(key).lower()` is one of the names or ends in one of the
  suffixes (`is_secret_key` `'x_token'`; dropping the suffixes makes 30 comparisons
  differ). Lower case is Unicode's: the Kelvin sign lowers to `k`, so `TOKEN` is secret
  (ASCII lowering fails `'TOKEN'` with the Kelvin sign and `'my_toKen'`, 2 comparisons).
  Of dict keys, `str()` of a `StrEnum` member is its value, of an `IntEnum` member its
  int, of a `str` or `int` mix-in or plain member `Class.NAME`, so `Mixed.T = "token"` is
  no secret key (`redact` `enum keys`; taking the value of a mix-in fails it, 4
  comparisons), and `{IntMixed.API_TOKEN: "test"}` raises `AttributeError("'IntMixed'
  object has no attribute 'lower'")` (`int mix-in secret key`, `... mask`, `int mix-in key
  at frame bound`; reading an `int` mix-in as an `IntEnum` makes 6 comparisons differ). `str()` of an exception is its message, so `{ValueError("token"):
  "test"}` raises `AttributeError("'ValueError' object has no attribute 'lower'")`
  (`exception key, secret`; reading the exception as its `repr` fails 4 comparisons).
  The port holds the message as `str()` gives it; for a `KeyError` that is the `repr` of
  its argument, quotes included, so `{KeyError("token"): "test"}` is no secret and is
  returned (`KeyError key`, `... of a secret name`, `... with a quote`, `... with a
  backslash`, `tuple key of a KeyError`). The inputs name the argument and the replay
  writes the message from it as Python does (`str_repr` in the tests; taking the
  argument as the message makes 8 comparisons differ, single quotes always 2). `str()`
  of an int of more than 4300 digits, the sign not counted, raises `ValueError("Exceeds
  the limit (4300 digits) for integer string conversion; use
  sys.set_int_max_str_digits() to increase the limit")`, as a key and inside a tuple
  key, where `repr` writes it (`int key of 4300 digits` is read, `... 4301 digits`,
  `negative ... 4301 digits`, `tuple key of a 4301-digit int` raise; no limit fails 8
  comparisons, counting the sign 2). The ints of the inputs are built as `10**k + add`,
  as Python refuses to read their decimal text too.
- `mask_value` keeps `None` and everything equal to `""` (`token, empty`, `plain enum
  secret key, empty`; masking `""` makes 5 comparisons differ), masks only the passwords
  of a `str` (also a str enum member) under a key whose `lower()` is `dsn` (`DSN, text`,
  `dsn, str enum`; comparing the key without lowering makes 47 differ) and returns
  `"***"` for every other value, containers included (`token, list`). A secret dict key
  without `lower()` raises `AttributeError("'Kind' object has no attribute 'lower'")`,
  but only for a value that is neither `None` nor `""`, and in `is_masked` only when the
  value is not the mask (`redact` `plain enum secret key`, `... empty`, `strip_masked`
  `... mask`; lowering every key makes 10 comparisons differ, lowering before the checks
  of the value fails `... empty` (`mask_value`) and `... mask` (`is_masked`), 2 each).
  The class is named as CPython's `tp_name` writes it, which for types written in C
  carries the module: `datetime.datetime`, `datetime.date`, `datetime.time`,
  `datetime.timedelta`, `datetime.timezone`, `zoneinfo.ZoneInfo`,
  `pydantic_core._pydantic_core.TzInfo`; pendulum's, pydantic's and EOS's classes, the
  paths and `UUID` by their name, as measured with Python for each class the extension
  values hold (`named zone key 'token', 'test'` and the others: `str()` of a named
  `timezone` is its name; without the module 10 comparisons differ; `path_key`:
  `{Path("token"): "test"}` raises with `'PosixPath'`, and reading extension keys as
  never secret fails it). Of these only a named zone and a path can have a secret
  `str()`.
- The three patterns are applied in turn, each to the result of the one before (`seeded`
  calls of `mask_value`; applying them to the original makes 15 comparisons differ),
  each replacing all its matches left to right (`?password=&pwd=x#y`, `password=first
  pwd=second`; one match per pattern makes 30 differ):
  - `^scheme://user:password(?=@)` only at the start (no `MULTILINE`); the scheme is an
    ASCII letter, then letters, digits, `+`, `.`, `-`; the user has no `:`, `/` or `@`;
    the password runs to the first `@` and needs one
    (`postgresql://user:se:cr@et@host/db` masks `se:cr`, `postgresql://user:secret`
    stays; without the lookahead 33 comparisons differ, matching anywhere fails
    `post_gres://user:secret@host` among 6).
  - `[?&](password|pwd)=` case-insensitively, the value up to `&` or `#` (`jdbc:mysql://
    host/db?user=x&password=s#t`; running through `#` makes 35 comparisons differ).
  - `(?<!\S)(password|pwd)\s*=\s*` and `'...'` with backslash escapes, else the run of
    non-whitespace: the keyword starts the text or follows whitespace (`xpassword=
    notakeyword` stays, `a​password=x` too: U+200B is no whitespace; without the
    lookbehind 296 comparisons differ). A quoted value without its closing quote, or
    broken by a backslash before a newline, falls back to the run of non-whitespace from
    the quote (`host=db password='open user=x`, `host=db password='a\\\nb' user=x`
    leaves `\nb' user=x`; without the quoted form `seeded 555` fails among 4
    comparisons, without its escapes among 2).
- `\s` is `str.isspace` (also U+001C to U+001F, U+0085, U+3000; not U+200B), the letters
  of `password` and `pwd` match their upper case and `s` also `ſ` (U+017F), and `.` of
  the escape is every character but `\n`: `mask_value_each` checks this for every code
  point but the surrogates, which a Rust `char` cannot hold (without U+001C..U+001F 21
  comparisons differ, without `ſ` 7, letting `.` match `\n` fails `all code points`
  among 3).
- `is_masked` is true for a value equal to `"***"` and for a `dsn` text where any match
  of any pattern has exactly `***` as its password (`postgresql://user:***x@host` is
  not; `password=x pwd=***` is; a prefix test makes 5 comparisons differ, looking at the
  first match only fails `password=x pwd=***` and `?password=x&pwd=***`, 2 comparisons).
- `redact` masks a secret value unless it is a dict or a list, which it redacts in turn;
  it copies tuples, numbers, date-times and the rest as they are (`config`, `tuple
  values`, `dates`; masking containers fails `config` among 4 comparisons).
  `strip_masked` leaves out a secret entry whose value is masked and keeps a masked
  value under another key (`masked config`; leaving out every masked value fails it
  among 9 comparisons).
- Depth: the reference recurses once per dict or list and raises
  `RecursionError("maximum recursion depth exceeded")` where its 1000 Python frames run
  out, which depends on the frames below the call. This port walks with a stack of its
  own on the heap and counts the frames the reference uses when the sync handlers of
  `server/eos.py` call it: `redact` below `_config_response`, six frames below it
  (`_bootstrap`, `_bootstrap_inner`, anyio's `WorkerThread.run`, `_run_sync_endpoint`,
  the endpoint, `_config_response`), `strip_masked` below the endpoint, five. So
  `REDACT_FRAMES = 994` and `STRIP_FRAMES = 995`, the first call the first frame. A dict
  or list is one frame, each item of a list and each `is_secret_key(key)` of a dict one
  more; one more again for the lambda of `re.sub` in `mask_value` when a pattern
  matches, the generator of `is_masked` for a `dsn` text, `Enum.__str__` of a plain or
  mix-in member as a key and `BaseModel.__eq__` of a model value. `redact` copies 993
  nested dicts or lists around a leaf and raises at 994, `strip_masked` copies 994 and
  raises at 995 (`d at frame bound, depth 993`, `... 994`, the same for `l`, `dl`, `d
  then l`, `l then d`, empty leaves; `dsn at frame bound, depth 991` and `992`; `plain
  enum secret key at frame bound, depth 991` raises `AttributeError`, `992`
  `RecursionError`; the old bound of 900 fails 25 comparisons, no frame for list items
  13, none for the lambda 2, none for the generator 3, none for `Enum.__str__` 6). The
  recorder calls both in a worker thread of anyio with these frames and the same C
  levels below (`_in_handler`), checked against a sync endpoint of FastAPI's
  `TestClient`: 992 and 993 nested dicts around a one-item dict return there, one more
  raises, and a key of 9994 nested tuples is read. A script that calls the reference at
  module scope has fewer frames below: CPython 3.13.13 copies 998 nested lists or dicts
  there and raises at 999 in both functions, five levels deeper than the server for
  `redact` and four for `strip_masked`, and reads a key of 9998 nested tuples, four
  more; a caller with more frames below raises earlier. Between, the outcome is the
  caller's, and this port answers as the server.
- Keys that are tuples: `str(key)` writes `repr` in C, and CPython 3.13 bounds the
  nesting of those calls by its C recursion (10000 levels; 9994 are left below the
  server's handlers, however deep the dicts around are). `REPR_LEVELS = 9994` levels: a
  tuple, list or dict takes one for what it holds, a set or frozenset two (its `repr`
  writes a list), an exception one for its message, an enum member four for the value of
  a plain enum and three for the others, a model six; `Enum.__repr__` runs one Python
  frame, a model's `repr` three. Each check that fails raises with the message of what
  CPython was doing: `... while getting the repr of an object`, `... while calling a
  Python object` or the plain one (`key of tuples, depth 9994` is read, `9995` raises;
  `key of tuples of a plain enum, depth 9990` to `9995`, `... frozensets, depth 4997`,
  `4998`, `... an exception`, `... a str enum`; 9995 levels fail 30 comparisons, the
  call check taken as a plain one 8, the recursive `repr` of eos-pydantic 48 in the test
  profile and overflows the stack in the dev profile). The text of such a key is not
  needed: the `repr` of a tuple, set, list, dict or model never reads as a secret name.
  Models as keys (frozen pydantic models) have no golden form: their levels are measured
  with Python, not recorded, and tested in Rust (`model_key_at_the_repr_bound`: a frozen
  `M(i=2)` below 9988 tuples is read, below 9989 raises `... while calling a Python
  object`; its fields one level deeper fails it). `repr(model)` walks what
  `BaseModel.__repr_args__` yields: the entries of `__dict__` that are fields with
  `repr`, then the extra, so the value of a `Field(repr=False)` field is never read
  (`{M(i=10**4300): "ok"}` is returned, the int kept; `fields_left_out_of_the_repr`,
  walking every field raises the `ValueError` of the 4300 digits). Computed fields,
  which it yields last by calling their property, are not walked; a model key with a
  computed field of `repr=True` can differ where its value's `repr` raises.
- Extension objects in keys (dates, times, durations, zones, paths, UUIDs, directly or
  inside a tuple key): their `str` and `repr` run C levels and Python frames of their
  own that differ by class and by value, measured with CPython 3.13 at module scope from
  0 (a stdlib `date`, `timezone.utc`) to 10 levels (a pendulum `Interval`) and 0 to 10
  frames (an EOS `Time`, 9 for a `Duration`); a named `timezone` takes one level more
  than `timezone.utc`. The port does not count them; counting them per class would need
  the sources of each `__str__`/`__repr__` and a recorded case per class and value. So
  it refuses instead: an extension object whose `str` or `repr` would run deeper than
  `REPR_LEVELS - EXT_LEVELS` (`EXT_LEVELS = 100`) levels of `repr`, or in a dict walked
  within `EXT_FRAMES = 50` frames of the limit, raises `NotImplementedError("an
  extension object in a dict key within 100 levels or 50 frames of the recursion limits
  is not ported")`. Up to there Python returns, since the costs are ten times smaller
  than the margins (`extension key ..., tuples, depth 9894` and `... lists, depth 942`
  for `redact`, `943` for `strip_masked`, one object of each of 18 classes; a margin one
  level larger makes 36 comparisons differ); one level or frame deeper is refused
  (`extension_keys_near_the_limits`; without either margin, or without the check of a
  key that is the object itself, it fails).
- Leaves, which the reference returns as they are (tuples, sets, models, ...), are
  cloned with all they hold, the private attributes of a model too
  (`private_attributes_of_a_model_leaf`; dropping them fails it); eos-pydantic clones
  without recursion on this stack, so a chain of 100 000 tuples is copied under any key
  (`tuple leaf, depth 100000`, `tuples under token, depth 100000`). The tests
  `containers_on_a_small_stack`, `tuples_on_a_small_stack` and
  `compared_keys_on_a_small_stack` run on a thread with a 2 MiB stack and pass in the
  dev and the test profile.
- The dict built for a dict that is walked compares its keys as eos-pydantic's `Dict`
  does: a new key with the earlier keys of the same `py_hash` and with every key whose
  hash eos-pydantic does not compute (a model, an extension object). Python compares the
  keys of the same hash, so two keys of 501 or 4000 nested tuples or frozensets around
  `"a"` and `"b"` are returned with both entries (`compared_keys_on_a_small_stack`). Two
  limits of such a comparison are not counted by eos-pydantic, and a dict of two keys it
  compares that could reach them raises `NotImplementedError("a dict of two keys
  compared deeper than 500 levels or past the frames left is not ported")` before it is
  built:
  - CPython's C recursion, which inside the server's handlers leaves 9994 levels where
    `try_py_eq` counts 9999 from the top of a script: both keys nested deeper than
    `KEY_NESTING = 500`, counted over all that `py_eq` compares (items, keys and values,
    the value of an enum member, the fields, extra and private attributes of a model).
    500 is far inside the limit; tuples around -1 and -2, whose hashes are equal, are
    returned at 500 levels and refused at 501, lists and dicts as keys (no key of
    Python's) too, and the two frozen model keys of the review, whose private attributes
    hold 12 000 and 50 000 nested tuples around 0 and 1, are refused where Python
    returns both entries (`private_attributes_of_keys_on_a_small_stack`: eos-pydantic
    computes no hash of a model, Python's of `M(i=0)` and `M(i=1)` differ). Comparing
    every pair of deep keys fails the first test, a bound one level lower too, no bound
    fails both.
  - Python's frames: each model the comparison passes runs `BaseModel.__eq__`, one frame
    above the frame of the dict for the first (measured with CPython 3.13.13 at module
    scope: two keys of `k` nested frozen models that agree down to 0 and 1 return from
    the innermost of `997 - k` nested dicts and raise `RecursionError` from one more,
    for `k` from 4 to 20, where the `repr` of the keys raises first below 4). Both keys
    holding more nested models than frames are left above the dict are refused
    (`compared_model_keys_near_the_frame_limit`, 8 and 20 models at the last frame that
    returns and one deeper; one frame more or less room, no check, or the models of the
    private attributes not counted fail it). Before this base the port compared such
    keys without counting the frames and returned both entries where Python raises.
- A dict key that is an extension object takes its `str` from `ExtObject::try_str`, so
  an exception of that `str` is raised as Python raises it. No case records it: each
  object whose `str` raises (a date or time whose offset is a day or more) also fails
  `hash`, so Python cannot make it a key.

### Differences in the crates this one builds on

- `eos_time::pyre` translates Python patterns to the `regex` crate, which has no
  look-around; the three patterns of this module need it (`(?=@)`, `(?<!\S)`), so they
  are written out as matchers in `secrets.rs`, with the reasoning why backtracking cannot
  change their matches.
- eos-pydantic's drop of a `Value` recurses (its last round makes it iterative). The
  walk drops what it built without recursion when it fails (`discard`), the tests build
  and take apart chains of 100 000 containers without it (`dismantle`), and a caller
  drops a result as deep as its input as it drops the input.

### Stopgaps gone with eos-pydantic part 2

- The copy of leaves without recursion (`copy` with its own stack of containers, which
  rebuilt each dict by `Dict::insert`): `Clone` of a `Value`, which neither recurses on
  this stack nor compares keys. With it the refusal of two deep keys in a dict inside a
  leaf is gone, as is the build of deep inputs on a 1 GiB stack in the tests.
- `KEY_NESTING` for every dict of two deep keys, which waited for a `Dict` that inserts
  without comparing (`Dict::push_unique`): the `Dict` looks keys up by hash, as Python's
  does, and `py_eq` does not recurse on this stack. The rule stays only for keys the
  `Dict` compares (see the rules above). The copy of a dict of `n` `str` keys costs `n`
  lookups: `redact` of 10 000 keys takes 3.4 ms in release on this machine and of 100
  000 25 ms, where the review measured 0.53 s for 10 000 before.
- `EnumKind::IntMixin` for both `IntEnum` and `class E(int, Enum)`: the port read every
  `int` enum key as an `IntEnum`, and `{IntMixed.API_TOKEN: "test"}` returned where
  Python raises `AttributeError` (see the rules above).
- `str()` of an extension key that swallowed its exception: `ExtObject::try_str`.
- `tests/common/mod.rs` is again a copy of `eos-thermal/tests/common/mod.rs` as
  eos-thermal has it now.

### What remains

Requests for eos-pydantic:

- A starting count for `try_py_eq` (being added in its last round), and the frames of
  `BaseModel.__eq__` in a comparison of models (not announced), so that `Dict::insert`
  can raise where Python's comparison of two keys raises: then the rest of `KEY_NESTING`
  goes. A comparison that raises is false in `Dict::insert`, where Python's dict raises
  it; the port refuses before that can happen.
- `py_hash` of a frozen model (pydantic hashes the values of its fields): then two model
  keys of different fields are not compared, and the review's keys with private
  attributes of 12 000 nested tuples are returned with both entries.
- A starting count for `try_str` and `try_repr`: `str()` of a dict key here walks `repr`
  with the levels and frames of the server (`check_repr`), counted by this crate.
- An iterative drop of `Value` (being added): then `discard` and `dismantle` go.

### Left out

- The routes of `server/eos.py` that call these functions: the server is not on this
  base.

## The energy management plan (`eos-emplan`)

`akkudoktoreos/core/emplan.py`, module `eos_emplan::emplan` (one submodule per part:
`enums`, `values`, `instruction`, `pebc`, `ppbc`, `ombc`, `frbc`, `ddbc`, `plan`, `ids`,
`pystr`). Built on `eos-coremodel` (`PydanticBaseModel`, its dumps, the
hints of the descriptions), `eos-pydantic` (validation), `eos-pydantic-time` (the
`pendulum_dt.DateTime` and `pendulum_dt.Duration` fields) and `eos-time` (clock and zones
of a call).

Ported: the whole module. The ten enums and 63 model classes: the fourteen leaf value
models (`PowerValue` to `PowerForecast`), the abstract `BaseInstruction`, the 47 concrete
classes of the five control types (PEBC, PPBC, OMBC, FRBC, DDBC) with `duration()`, and
`EnergyManagementPlan` with its six methods and `_update_time_range`; the unions
`ResourceStatus` and `EnergyManagementInstruction`.

Recorded with the helpers of `parity/emplanmodels.py` by `parity/targets/emplanleaf.py`
(golden `parity/golden/emplan/leaf`, 17 cases, 1,912 calls; replayed by
`crates/eos-emplan/tests/golden_leaf.rs`) and `parity/targets/emplancontrol.py`
(`emplan/control`, 55 cases, 6,211 calls; `tests/golden_control.rs`) and
`parity/targets/emplanplan.py` (`emplan/plan`, 6 cases, 633 calls; `tests/golden_plan.rs`);
35,009,245 bytes in all. `parity/test_emplanmodels.py` records each target twice in one
process and compares the cases: a recording leaves its shared inputs as they were
(`_instance` validates a deep copy, as `accept_resource_id` pops from the dict it gets).
The plans of `emplan/plan` are those of a day as the optimization writes them, across the
night of the change to winter time in Berlin (02:00 to 03:00 twice), of PEBC instructions
with an end, of equal execution times, and without instructions. Values cross in the form of
`parity/pydantictimecodec.py`, decoded and encoded by `eos-pydantic-time/tests/common`.
Every call runs in its own context: a frozen clock, a local zone (UTC or
Europe/Berlin), the bundled zone data, and the counted UUIDs below. No case uses a
tolerance.

**Cases.** For every model, `<model>/validate`: a minimal and a full realistic input in
`python`, `strict`, `json`, `json_strict` and the class called (`init`), in UTC and
Berlin; for every field the inputs of its annotation (missing, `None`, wrong type, `1`
vs `1.0`, bools, numbers as strings, NaN, ±inf, -0.0, timestamps, ISO texts, enum values
and members, nested dicts and instances, empty and one-item lists), some of them also in
`strict`, `json` and `json_strict`; an extra key, an empty dict, all `None`, inputs that
are not a dict, and an instance of the class. A model that holds other models leaves out
the `strict` and JSON calls of a field declared as a field of a model without nested
models (annotation, metadata, discriminator, its validators, the model validators and
the config: `proven_declarations`), whose calls prove the declaration; 474 calls were cut
so (36,610,686 bytes before). `dump`:
ten option sets of `model_dump` (python and `mode="json"`), `model_dump_json`, and the
`PydanticBaseModel` overrides with and without computed fields. `describe`: every field
(`FieldInfo` attributes with the name of a default factory, the `repr` of the validation
alias and `validate_default`, annotation, metadata, discriminator), the computed fields, the
config, the validators and the abstract methods of each model. `enum_members`: name and
value of every member in order. For the instruction classes in addition the inputs of
`accept_resource_id` (`input resource_id ...`, `input id ...`, inputs that are no dict);
`base_instruction/validate` (the abstract class, also `model_construct`: kind
`construct`), `instruction/duration` (with the `_signature` of the result),
`instruction/constructed_duration` (`model_construct` with `power_envelopes` of any type,
date objects and envelopes of instructions among them),
`instruction/validate_input_after` (the dict of the caller), `instruction/real_uuid` (the
system `uuid4`, by its shape) and `instruction/resource_id_steps` (steps in one process, so
the ids show the UUIDs asked for: a `resource_id` whose `str()` fails or is long, also
models, enum members and instructions of `model_construct`, then a valid instruction;
assigning `resource_id`). The dump case of `control` dumps the full
inputs only. `plan/validate_status` validates `ResourceStatus` in a model that holds it
(`StatusHolder`, declared in the target and in the test); `plan/plan_method` calls each
method and `_update_time_range` on each plan and records the result or the exception and
`valid_from`, `valid_until` and the instructions after the call;
`plan/constructed_plan_method` does so on plans of `model_construct` whose `instructions`
are a tuple, dict, set, frozenset, str, bytes, `None`, an int, a model instance, another
plan, instructions whose `id` is no str, or a date object.

### Rules, each with the case that proves it

- The enums are `str` enums whose values are their names, except those of
  `CommodityQuantity` (`ELECTRIC_POWER_L1` is `ELECTRIC.POWER.L1`); members in definition
  order, 161 of `Currency` (`enum_members`).
- `use_enum_values`: a validated enum field holds the value, not the member, and dumps it
  as a string (`role/validate` "role member UTC python", `dump`).
- The `type` fields are `Literal` tags with the class name as default; a wrong tag is
  `literal_error` (`power_measurement/validate` "type other tag UTC python").
- `Transition.from_` has the alias `from`; the config adds `populate_by_name` and
  `extra="forbid"`: both `from` and `from_` validate, both together make `from_` extra
  (`transition/validate` "input alias and field name UTC python"), the dump writes
  `from_` unless `by_alias` (`dump`). `FieldInfo` derives `validation_alias` and
  `serialization_alias` from `alias` (`describe` "Transition").
- `PowerForecastElement.power_values` and `PowerForecast.elements` have `min_length=1`
  (`power_forecast_element/validate` "power_values empty UTC python").
- Date-time fields are `pendulum_dt.DateTime`: a naive input is taken in UTC, a
  timestamp as seconds or milliseconds by speedate's watershed, the dump in JSON keeps the
  offset (`power_measurement/validate` "measurement_timestamp naive text UTC python",
  "measurement_timestamp timestamp UTC python" and their Berlin calls).
  `PydanticBaseModel.model_dump_json` writes `str()` of a date-time
  (`"2024-01-01 00:00:00+00:00"`, `eos_dump_json` of every outcome).
- Duration fields are `pendulum_dt.Duration`: the JSON text is `to_iso8601_string()`
  (`PT0.500S`), also for an instance given as input, whose field holds what the field
  validator returned (`resource_manager_details/validate` "instance UTC python").
- The descriptions are the `description` keys of `json_schema_extra`, the computed field
  descriptions their docstrings (`describe`).
- Subclasses (`OMBCSystemDescription` of `OMBCSystemDefinition`, the `...Description`
  classes of FRBC and DDBC, every instruction class of `BaseInstruction`): pydantic puts
  the fields of the base class first; the port builds the subclass with the base's fields
  in that order (`instruction::instruction_model` for the instructions) (`describe`).
- Bounds keep the type the reference writes: `ge=0.0, le=1.0` of OMBC (`Ge(ge=0.0)`),
  `ge=0, le=1` of FRBC and DDBC (`Ge(ge=0)`) (`describe` "OMBCStatus", "FRBCInstruction").
- `accept_resource_id` (before): an input that is no dict raises what `values.pop(
  "resource_id", None)` raises: `TypeError` for a list ("pop expected at most 1 argument, got
  2") and a set, `AttributeError` "'<type>' object has no attribute 'pop'" otherwise
  (`ombc_instruction/validate` "not a dict list UTC python", "input set UTC python",
  "input other model UTC python"); an instance of the class itself skips it ("instance UTC
  python"). A true `resource_id` (by Python's truth: `0`, `""`, `None` are false) makes the
  id `f"{resource_id}@{uuid4()}"` with `str()` of the value unless `id` is true ("input int
  resource_id", "input list resource_id", "input zero resource_id", "input resource_id and
  empty id"); `id=5` beside it stays and fails as `string_type` ("input resource_id and
  int id").
- `str(resource_id)` comes before `uuid4()` and can fail (`pystr::python_str`): an int of
  more than 4,300 digits (the sign not counted) and a date-time whose offset `timedelta`
  refuses (+24:00, which the date fields accept) raise `ValueError`, a `value_error` of the
  validation, and no UUID is used; inside a container a date-time is written by its
  `repr`, which does not fail (`instruction/resource_id_steps` "int of 4301 digits",
  "negative int of 4300 digits", "date-time +24:00", "date-time +24:00 in a list", "int of
  4301 digits before a date-time +24:00": the first error in the order of the text). The
  containers are written as Python writes them, from an explicit stack ("containers",
  "scalars in a list", "objects in a tuple", "50 dicts", "set of numbers", "frozenset of
  numbers in a list"), and so are model instances, as `__repr_args__` gives them (the
  computed fields evaluated first; the entries of `__dict__` that are fields with
  `repr`, the extra, the computed fields): `Class(name=value, ...)` inside a container,
  `name=value ...` at the top ("model", "constructed model in a list", "model with a
  hidden attribute"), and enum members inside a container as `<Class.NAME: repr(value)>`
  ("enum in a list"). An int in them is checked too ("int of 4301 digits in a model", "...
  in a model in a list", "... as the value of a member in a list"); `str()` of a plain
  member at the top writes only `Class.NAME` ("int of 4301 digits as the value of a
  member"). Beyond CPython's C recursion
  limit `str()` raises `RecursionError`: measured with CPython 3.13.13 in
  `OMBCInstruction.model_validate`, 9,994 nested dicts, lists or tuples around a scalar
  are written and 9,995 are not; a non-empty set or frozenset counts twice (4,997
  frozensets); an empty container counts as a scalar (`pystr::STR_DEPTH`;
  `deep_resource_id_raises_recursion_error_where_python_does`, the unit tests of `pystr`
  with small limits). Python counts the C frames below the call too (`str()` at the top
  of a script writes 9,998 dicts), so the limit is this one where the validator is entered
  as `model_validate` enters it. The port counts one level more for the value of an enum
  member and for the fields of a model, as for the items of a container; a leaf whose
  `repr` is Python code takes more of Python's limit, and more the deeper the caller's
  stack is (in the recorder `Commodity.GAS` in 9,991 dicts already raises): near the
  limit the port writes what Python refuses. Pinned with two calls that Python refuses
  and the port writes (`resource_id_steps` "Commodity.GAS in 9992 dicts", "constructed
  PowerValue in 9989 dicts", `LEAF_FRAMES`); not modelled. The deepest nesting of dicts
  around the leaf that each side writes, Python measured with `model_validate` at the top
  of a script (CPython 3.13.13), the port with `pystr::python_str`, and, for comparison,
  `Value::try_str` of `eos-pydantic`, which counts as `str()` at the top of a script does
  (Python writes 9,998 dicts around a str there, four more than in the validator):

  | Leaf | Python | Port | Levels the port writes and Python refuses | `try_str` |
  |---|---|---|---|---|
  | str, int, empty list, naive `datetime.datetime`, `datetime.timedelta` | 9,994 | 9,994 | none | 9,998 |
  | aware `datetime.datetime` (UTC), an exception | 9,993 | 9,994 | 1 | 9,998 |
  | pendulum `Timezone` | 9,992 | 9,994 | 2 | 9,998 |
  | a `StrEnum` member (`Commodity.GAS`) | 9,991 | 9,993 | 2 | 9,997 |
  | pendulum `Duration`, `Date`, `Time`, `FixedTimezone` | 9,991 | 9,994 | 3 | 9,998 |
  | a plain enum member | 9,990 | 9,993 | 3 | 9,997 |
  | a validated `PowerValue`; `PowerValue.model_construct(value=5)` | 9,988 | 9,993 | 5 | 9,997 |
  | `PowerValue.model_construct()` (no field); a pendulum or field `DateTime` | 9,988 | 9,994 | 6 | 9,998 |
  | `OMBCInstruction.model_construct(id="x@y")` | 9,987 | 9,993 | 6 | 9,997 |

  Inside the validator Python allows exactly four levels fewer than at the top of a script
  for every leaf of the table (measured again on the base of eos-pydantic part 2). A
  starting count of four for `try_str` would match the first row; the frames of a leaf
  whose `repr` is Python code it does not count either.
  The second reviewer measured the same for `Commodity.GAS` (9,991) and the constructed
  `PowerValue` (9,988).
- `resource_id` (computed) is the part of `id` before the last `@`, `""` without `id`
  ("input id with two at", "input id without at"); it is in the dumps and the `repr`. Of
  an instruction that `model_construct` filled, it is `self.id.rsplit("@", 1)[0] if
  self.id else ""` with Python's errors (`instruction::resource_id_of`): for a true `id`
  that is no str `AttributeError` "'int' object has no attribute 'rsplit'", `TypeError`
  "a bytes-like object is required, not 'str'" for bytes, the str of a member of a str
  enum; formatting such an instruction in a `resource_id` raises it before a UUID is asked
  for (`resource_id_steps` "constructed instruction with an int id", "... in a list",
  "... with a bytes id", "... with a datetime.date id", "... with a StrEnum id", "... with
  id 0"), and so do the plan methods that read it (`constructed_plan_method` "instruction
  with an int id get_resources", "... bytes id ...").
- `BaseInstruction` is abstract: `model_validate` and `model_validate_json` validate first,
  so a valid input raises `TypeError: Can't instantiate abstract class BaseInstruction
  without an implementation for abstract method 'duration'` after the validation, an
  invalid one gives the `ValidationError`, a list the `TypeError` of `accept_resource_id`
  (`base_instruction/validate`; `instruction::refuse_abstract`). The class called and
  `model_construct` make the instance first and raise the `TypeError` for any input,
  before a validator asks for a UUID ("invalid init", "empty init", "valid construct";
  `instruction::instantiate`, `instruction::construct`).
- `duration()`: `None` except for `PEBCInstruction`, which sums each envelope from
  `Duration(seconds=0)` through `Duration.__add__` (`total_seconds()` of both as floats, in
  the order of the elements, so years are 365 and months 30 days and the sum has neither)
  and returns the longest, the first of equal ones (`instruction/duration` "months and
  years", "fractions", "negative element", "weeks"). The float sum depends on the order:
  P1000Y, -P1000Y, PT0.000001S gives 1 µs, the reversed order 0 ("order of the sum", and
  40 seeded "sweep" calls). Equal envelopes can differ in `_signature`: PT0.3S and PT0.1S +
  PT0.2S are both 300,000 µs with the seconds 0.3 and 0.30000000000000004 ("equal, other
  signature" and its reverse). `model_construct` can fill `power_envelopes` with any value,
  which Python iterates (`python_iter`): `""` and `()` give `None`, `"oops"` the
  `AttributeError` of its first character, `None` and an int `TypeError`
  (`instruction/constructed_duration`). An instruction as an element gives its method
  `duration` (a non-data descriptor, which an entry of its `__dict__` overrides):
  `TypeError` "unsupported operand type(s) for +=: 'Duration' and 'method'" ("envelope
  with an instruction as element", "envelope with an instruction holding a duration").
- `FRBCInstruction._reject_bool_threshold` (before) refuses a bool as `value_error` in
  python and JSON; `ge=0` and `allow_inf_nan=False` follow (`frbc_instruction/validate`
  "input threshold true UTC json", "peak_shaving_threshold_w nan UTC python").
- `ResourceStatus` and `EnergyManagementInstruction` are tagged unions by `type`: a missing
  tag is `union_tag_not_found`, an unknown or non-string one `union_tag_invalid` with the
  list of tags (`plan/validate_status` "missing tag python", "int tag python";
  `energy_management_plan/validate` "input unknown tag UTC json", "input tag of a status
  UTC python"); the error path holds the tag ("input invalid inside UTC python":
  `instructions.0.FRBCInstruction.operation_mode_factor`); an instance of a member passes
  as it is ("input instruction instance UTC python"), one of another class fails by its tag
  as `union_tag_invalid` ("input status instance UTC python"). `instructions` is described as
  `list[Annotated[Union[...], FieldInfo(..., discriminator='type')]]` (`describe`).
- The instructions of a plan given with `resource_id` take the counted ids in the order of
  the list ("input two resource ids UTC python").
- `add_instruction` appends without validation, sorts by the timestamp of
  `execution_time` (stable: equal times keep their order) and updates the range: an empty
  plan is valid from `to_datetime()` (local zone, clock of the call) without end;
  otherwise `valid_from` is the earliest execution time (the first of equal ones), and
  `valid_until` is `None` once an instruction is open-ended, else the latest
  `execution_time + duration()` of pendulum. The sum of a `P1D` element is 86,400 seconds,
  so the end of such an instruction is 24 hours after its start also across the change
  of time: from 2024-10-26 12:00 in Europe/Berlin it is 11:00 on the next day ("empty
  add_instruction pebc zone"); from the fixed offset of the envelope plan, 2024-10-26
  12:00+02:00, it is 2024-10-27 12:00+02:00, the same span ("envelopes
  _update_time_range Berlin"). A value that is no instruction stays appended and the sort raises
  `AttributeError` ("'dict' object has no attribute 'execution_time'") with the list
  unchanged (`plan_method` "ties add_instruction tie", "day add_instruction dict", "empty
  add_instruction frbc"). `_update_time_range` on a plan without instructions (by
  Python's truth) sets `valid_from` to now and `valid_until` to `None` ("empty with bounds
  _update_time_range UTC").
- `clear` empties the list, `valid_from` is now, `valid_until` `None` ("day clear Berlin").
- After `model_construct` `instructions` holds any value: the methods iterate it as Python
  does (a dict by its keys, a str by its characters, bytes by its ints, a model instance by
  the `(name, value)` tuples of the entries of its `__dict__` whose names do not start with
  `_`, then its extra: `pydantic/main.py` `__iter__`), `clear` empties a list, dict or set
  in its type, clears a plan held there first (its instructions, then its bounds, then
  those of the outer plan) and raises `AttributeError` for any other value before
  anything changes, `add_instruction` raises the `AttributeError` of `append` for a value
  that is no list (`plan/constructed_plan_method`; "model with a hidden attribute ...",
  "plan clear", "plan of a plan clear", "plan of a tuple clear").
- Exception texts name a type as Python's `tp_name` does (`emplan::py_type_name`, by
  `pt::objects::tp_name`): with
  its module for the types written in C, `'datetime.date' object is not iterable` (also
  `datetime.time`, `datetime.datetime`, `datetime.timedelta`, `datetime.timezone`,
  `zoneinfo.ZoneInfo`, `pydantic_core._pydantic_core.TzInfo`), without it for pendulum's
  classes (`'Date'`, `'Duration'`, `'Timezone'`, ...) and the others
  (`constructed_duration` and `constructed_plan_method` "datetime.date" to "pendulum
  FixedTimezone", `resource_id_steps` "datetime.date as the input").
- `get_resources`: each `resource_id` once, in the order of the instructions ("day
  get_resources UTC").
- `get_active_instructions(now)`: nothing at or after `valid_until`; per resource, in the
  order it first has an instruction that started (`execution_time <= now`), the latest one
  (the first of equal ones), if open-ended or `now` before its end ("day
  get_active_instructions late", "second 02:30", "in Berlin", "ties ... ties noon").
  `now.timestamp()` is taken at each comparison, as in Python: first for the comparison
  with `valid_until` (`now.timestamp() >= self.valid_until.timestamp()`, where the plan has
  one), after the instruction's side in the comparisons with the instructions. A `now` of
  +24:00 raises its `ValueError` only on a plan that compares it, and an empty plan
  without `valid_until` gives `[]` and `None` ("empty get_active_instructions offset
  +24:00", "day get_next_instruction offset +24:00").
- `get_next_instruction(now)`: the earliest that starts after `now`, the first of equal
  ones ("ties get_next_instruction ties morning"); `get_instructions_for_resource` compares
  with `==` ("ties get_instructions_for_resource ''", "ties ... int").

### Factories

- `_uuid` of every `PydanticBaseModel` keeps its system randomness (`eos-coremodel`); it
  is in no outcome.
- `uuid4()` of `core/emplan.py` (the instruction ids of `accept_resource_id`) is
  `emplan::ids::uuid4`: the source set by `with_uuid_source` on the thread, else the
  system `uuid4` of `eos-coremodel`. The recorder replaces `emplan.uuid` with a counter
  (`00000000-0000-4000-8000-{n:012x}` from 1, reset per call, `counted_uuids`); the replay
  runs every call in `with_counted_uuids`. `instruction/real_uuid` runs without it and
  compares the shape of the id.
- `to_datetime()` and the clock come from the `eos-time` context of the call.

### Left out, and what other crates need

The skipped and pinned calls of this crate and its stand-ins, each with what it waits for:

- **The class `repr` of the date annotations.** The types of `pt::pendulum_datetime()` and
  `pt::pendulum_duration()` write the default `<class 'DateTime'>`; pydantic's annotation
  is `<class 'pydantic_extra_types.pendulum_dt.DateTime'>` (and `typing.Optional[...]` of
  it). `emplan::register` registers the hints of the date fields with a wrapper of the type
  that writes the qualified name (`QualifiedExt`), compared in the `describe` cases.
  `// WAITING: eos-pydantic-time: ExtType::class_repr`.
- **The module of an enum class.** `EnumClass` has none; `enums::str_enum` gives it to
  `eos-coremodel` (`hint::register_enum`) for the hints. `// WAITING: eos-pydantic`.
- **The depth of `str()` in the validator.** `pystr::python_str` writes the containers,
  models and enum members of a `resource_id` from an explicit stack and counts the depth
  as Python does inside the validator; `Value::try_str` counts as at the top of a script,
  four levels more (the table above). The leaves go through `Value::try_repr` and
  `Value::try_str`. `// WAITING: eos-pydantic: a starting count for try_str`.
- **Leaves whose `repr` is Python code near the recursion limit.** Pinned, not modelled
  (see the rules above): 2 calls of `resource_id_steps` skipped (`LEAF_FRAMES`). Neither
  `pystr` nor `try_str` counts those frames.
- **Deep values.** This crate writes and borrows a deep `resource_id` without recursion;
  `eos-pydantic` drops a `Value` recursively. On a thread of 2 MiB 20,000 nested dicts
  give Python's `RecursionError` and 25,000 overflow the stack
  (`deep_resource_id_does_not_end_the_process`); the test of the measured limit (9,994 and
  9,995 dicts, 4,997 and 4,998 frozensets, 6,000 dicts with Python's id of 42,040
  characters) runs on 2 MiB. A deep JSON input ends in the error of the JSON parser
  (`deep_inputs_do_not_end_the_process`, 2 MiB). `// WAITING: eos-pydantic: drops without
  recursion`. No golden call waits.
- **The dict of the caller, and shared objects.** Python's `accept_resource_id` pops
  `resource_id` from the dict given to `model_validate` and writes `id` into it; the port
  validates a copy and leaves the input as it was. `eos-pydantic` has no shared, mutable
  input and no model handles, which the side effects and identity of Python need; the plan
  getters return copies (`plan.rs`), so changing a returned instruction does not change the
  plan. `instruction/validate_input_after` compares the input after the call where Python
  left it unchanged (1 of 4 calls) and skips it where Python changed it (3). An error whose
  input is the changed dict shows the change in Python: three calls of
  `energy_management_plan/validate` are skipped (`INPUT_CHANGED`), and of the 8 errors of
  `resource_id_steps` the full error is skipped and its line errors without the input are
  compared. No caller in EOS reads the dict afterwards (`optimization/solution.py` passes
  keywords).
- `logger.error` of `get_active_instructions` sits in a branch that cannot run (a group
  without instructions) and is not ported.

Gone with eos-pydantic part 2, the adapted `eos-coremodel` and `eos-pydantic-time` and
`Duration::plus` of `eos-time` (the calls they skipped or pinned are compared in full):

- NaN and ±inf in `model_dump(mode="json")` (`NAN_DUMP`): the 132 validation calls whose
  dump holds one (52 of `emplan/leaf`, 80 of `emplan/control`).
- A JSON key that lost to the alias (`BOTH_KEYS_JSON`): the 7 JSON calls of
  `transition/validate` that give `from` and `from_`.
- Strict JSON after a before model validator (`STRICT_JSON_AFTER_BEFORE`): 6 `json_strict`
  calls of `pebc_instruction/validate`, 2 of `energy_management_plan/validate`.
- A subclass instance where the base class is declared (`SUBCLASS_INSTANCE`,
  `SUBCLASS_INSTANCE_OF_BASE`): the 5 calls "input description instance UTC python" of
  the OMBC, FRBC and DDBC definitions and "subclass instance python" of
  `base_instruction/validate`. The four `...Description` classes are declared with
  `subclass_of` their `...Definition`, every instruction class with `subclass_of`
  `BaseInstruction`; `instruction::is_instruction` is `ModelClass::inherits`.
- Assigning the computed `resource_id` (`COMPUTED_ASSIGNMENT`): `resource_id_steps`
  "setattr resource_id", refused before validation, so the next id takes the first UUID.
- `AllowInfNan` in `FieldInfo.metadata` (`DIFFERENCES` and `TextDifference` of the
  replay): the `describe` call of `FRBCInstruction`.
- `Duration + Duration` (`instruction::add_durations`): `Duration::plus`, for the 51 PEBC
  calls of `instruction/duration`, the 4 calls of `instruction/constructed_duration` that
  give a sum and the PEBC plans of `plan_method`.
- The unions inside `list[...]` (the type `plan::Discriminated` and
  `plan::resource_status_hint()`): `ResourceStatus` and `EnergyManagementInstruction` are
  `Annotated[Union[...], Field(discriminator="type")]` (`Type::annotated` with
  `Meta::field_info`), and `eos-coremodel` reads their hints from the type.
- The fallible computed field: `resource_id` is a `try_computed_field` that raises what
  `instruction::resource_id_of` raises, in `getattr`, the dumps and the `repr`.
- Formatting that cannot fail: the leaves of `pystr` go through `Value::try_repr` and
  `Value::try_str`. `Value::repr` writes `<unprintable int object>` for an int past 4,300
  digits, which the length check of `pystr` let through: the four calls "int of 4301
  digits", "negative int of 4301 digits", "... in a list", "... before a date-time
  +24:00" of `resource_id_steps` failed that way on the new base.
- `IntEnum` and an int mixin: `EnumKind::IntEnum`; `str()` of `N.A` writes `8`, of the
  mixin `M.A` (unit test of `pystr`).
- The order of a set of mixed items: `py_set` hashes str and bytes as CPython does with
  `PYTHONHASHSEED=0` and orders `set([None, 'x', b'k', 5])` as Python built at run time
  does, `{None, 5, 'x', b'k'}` (unit test of `pystr`). The other order the second reviewer
  found, `{None, 'x', 5, b'k'}`, is that of the set display of constants.
- `emplan::py_type_name` is `pt::objects::tp_name`; the module of a model class is
  `ModelBuilder::module`; the field durations of a decoded instance need no mark in the
  replay (`Duration` has its own serializer).

### Deliberate changes and the case that failed

| Change | Failed |
|---|---|
| `Transition.from_` without the alias | `transition/validate`, `describe`, `dump` |
| `Transition` with `extra="ignore"` | `transition/validate`, `describe` |
| `PowerForecastElement.power_values` without `min_length` | `power_forecast_element/validate`, `power_forecast/validate`, `describe` |
| `PowerMeasurement.type` default `PowerMeasurements` | `power_measurement/validate`, `describe`, `dump` |
| `Currency.EUR` with the value `Eur` | `enum_members`, `resource_manager_details/validate`, `dump` |
| A description without its full stop | `describe` |
| `accept_resource_id` replaces a given `id` | the validate cases of the 7 instruction classes, `validate_input_after` |
| The id as `{resource_id}-{uuid}` | the 7 instruction validate cases, `real_uuid`, `validate_input_after` |
| `resource_id` up to the first `@` | the 7 instruction validate cases, `real_uuid` |
| `int` 0 counted as true | the 7 instruction validate cases |
| Another message of `set.pop` | the 7 instruction validate cases |
| The sum of durations as `pendulum.Duration` | `instruction/duration` |
| `FRBCInstruction` takes bools | `frbc_instruction/validate` |
| `BaseInstruction` not refused | `base_instruction/validate` |
| `OMBCStatus` with `ge=0` instead of `ge=0.0` | `describe` |
| `PEBCInstruction.duration()` keeps the last of equal envelopes | `instruction/duration` "equal, other signature" and its reverse (first round: none; the signature is recorded since) |
| The elements of an envelope summed in reverse | `instruction/duration` "order of the sum", "fractions" and 6 sweep calls |
| The sum keeps the first element's own duration (`P1D` as one calendar day) | `plan_method` "empty add_instruction pebc zone", "envelopes add_instruction pebc zone" |
| `BaseInstruction(...)` validated before the abstract class is refused | `base_instruction/validate` "invalid init", "empty init" |
| `now.timestamp()` taken before the comparisons | `plan_method` "empty get_active_instructions offset +24:00", "empty get_next_instruction offset +24:00" |
| `resource_id` written with the `str()` of `eos-pydantic` | `resource_id_steps`: the five calls whose `str()` raises (the error and the next id of each) |
| `str()` of the containers by the recursive `Value::repr` | the unit test of 100,000 nested lists on 2 MiB (overflow), `deep_resource_id_raises_recursion_error_where_python_does` |
| The plan methods without Python's iteration, `clear` without the method check | `constructed_plan_method` (64 of the 72 calls it had then), `constructed_duration` (12 of 17) |
| `_update_time_range` keeps `valid_until` on an empty plan | `plan_method` "empty with bounds _update_time_range UTC", "... Berlin" |
| `_instance` of the recorder without the copy | `parity/test_emplanmodels.py` (emplan_plan records other inputs the second time) |
| A model iterated with the names of `__dict__` that start with `_` | `constructed_plan_method` "model with a hidden attribute" (5 methods), `constructed_duration` (1) |
| The tuples of a model iterated as `(value, name)` (the second reviewer's mutation) | the unit test `a_model_iterates_as_name_value_tuples_in_the_order_of_its_dict` |
| Exception texts with the short name of `eos-pydantic` | `constructed_duration` (the 5 standard date types), `constructed_plan_method`, `resource_id_steps` "datetime.date as the input" |
| Models and enum members by the infallible `repr` of `eos-pydantic` | `resource_id_steps` "int of 4301 digits in a model", "... in a list", "... as the value of a member in a list"; the unit test of `pystr` |
| The infallible computed `resource_id` in `pystr` / in the plan methods | `resource_id_steps` (the instructions with an int, bytes and date id) / `constructed_plan_method` (6 calls) |
| `clear` without the inner plan | `constructed_plan_method` "plan clear", "plan of a plan clear", "plan of a tuple clear" |
| `element.duration` of an instruction as a missing attribute | `constructed_duration` "envelope with an instruction as element" |
| The items of a set, or of a frozenset, written in reverse (the second reviewer's mutation) | `resource_id_steps` "set of numbers" / "frozenset of numbers in a list" |
| `int` of the leaves of `pystr` by the infallible `Value::repr` (the base of eos-pydantic part 2) | `resource_id_steps` "int of 4301 digits", "negative int of 4301 digits", "... in a list", "... before a date-time +24:00" |
| `OMBCSystemDescription` without `subclass_of` | `ombc_system_definition/validate` "input description instance UTC python" |
| The unions without the discriminator in `Annotated` | `validate_status`, `dump`, `plan_method`, `energy_management_plan/validate` |
| The date hints without the qualified class name | `describe` of `emplan/leaf` and `emplan/control` |
| `add_instruction` sorts descending | `plan_method` |
| `max` and `min` of the plan keep the last of equal ones | `plan_method` (each) |
| Instructions that start at `now` count as future | `plan_method` |
| `get_active_instructions` still active at `valid_until` | `plan_method` (after `valid_until` was added to the day plan; first round: none) |
| `_update_time_range` ignores open-ended instructions | `plan_method` |
| `get_resources` keeps duplicates | `plan_method` |
| `clear` keeps `valid_until` | `plan_method` (after the same addition; first round: none) |
| `to_datetime()` in UTC instead of the local zone | `plan_method` |
| An instruction active also at its end | `plan_method` |
| The list without the value appended when the sort raises | `plan_method` |
| The unions without discriminator | `energy_management_plan/validate`, `validate_status`, `dump`, `plan_method` |
- A panic of pydantic-core in a serializer. speedate panics on a zone of 833 hours
  (`FixedTimezone(3_000_000)`: `from_utf8(..).unwrap()` of the offset's digits), and
  Python lets the `pyo3_runtime.PanicException` through unwrapped from
  `model_dump(mode="json")`, `model_dump_json()` and `ValidationError.json()`. The crate
  of the date-time types returns it from `ExtObject::try_json_str`; eos-pydantic raises it
  as it is in mode json and wraps it like any other exception in the other two
  (`PydanticSerializationError: Error serializing to JSON: PanicException: ...`,
  `ValueError: Error serializing ValidationError to JSON: PanicException: ...`). Decided
  to stay: no real zone has an offset of a day or more (`TzInfo` itself refuses one), and
  the recorder cannot keep a `BaseException`, so no case shows it.
- A `repr` that raises, of an extension object: `ExtObject::repr` returns a `String`, and
  nothing the decoders of the crates can build raises in `repr`. In Python the `repr` of
  EOS's `Time` writes `str(tzinfo)`, which raises `NotImplementedError` for a `ZoneInfo`
  without a key; no decoder of the port builds such a zone.

## The heat pump (`eos-heatpump`)

Port of `devices/heatpump.py` on top of `eos-pydantic` and `eos-coremodel`. The golden
cases are recorded by the target `heatpump_models` (`parity/golden/heatpump/models/`).
The twelve models are declared on `eos-pydantic` (`heatpump::classes`, one class each,
built once); the typed structs of `heatpump::models` read a validated instance
(`FromInstance`) and hold the rules of its validators, which the class calls as `after`
model validators. A field the struct cannot read (a constructed instance with a field
left out or of another type) is `Error::Unported`, never a panic.

### Models and validators

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `PydanticBaseModel` with `extra="forbid"`, `frozen=True`, `allow_inf_nan=False` | `heat_pump_config()` over `pydantic_base_config()`, the random private `_uuid` | The number fields are `FiniteNumber` (`Annotated[float, Field(strict=True, allow_inf_nan=False)]`, `classes::finite_number`): NaN and the infinities fail with `finite_number` in every mode. Without `strict` and with `strict=True` an int is taken as a float, a numeric str and a bool fail with `float_type`; `strict=False` overrides the field's strictness and takes all three. A frozen instance refuses `setattr`; `model_copy(update=)` keeps the `_uuid` and skips validation. | `heatpump/models/validate` (`HeatPumpCOPPoint ... all ints`, `all strings`, `all bools` in the modes `python`, `lax`, `strict`), `assign`, `copy` |
| `@model_validator(mode="after")` raising `ValueError(text)` | `after(check)` returns `FnError::Value(text)` | The texts and the order of the checks are Python's; the error is one `value_error` at the model's location. | `validate` "several errors", "both ramps wrong", "both wrong" |
| `validate_maps`: `strip()` of the id and source | `pystr::strip` (Unicode whitespace of `str.strip`) | "id with blanks" is accepted, " " is refused. | `validate` "blank id", "blank source", "id with blanks" |
| duplicates by `len(set(coordinates)) != len(coordinates)` | `has_duplicate`: item-wise `==` | 0.0 and -0.0 are one coordinate; two NaN objects are two (identity of the object is not modelled: the recorded NaNs are separate objects). | `validate` "duplicate cop zeros", "operating same heat other zero", "nan cop coordinates", "nan max coordinates" |
| `maxima = {(d, o): p}`, `maxima.get((d, o))` then `minimum > maximum` | the last equal maximum, `>` | A minimum at coordinates without a maximum passes, NaN compares false. | `validate` "min equal max", "min elsewhere", "min above max", "nan min power", "nan max power" |
| slices grouped by `(delivery, outdoor)`, `sorted(slice, key=thermal_power_w)`, nondecreasing electric power | `operating_slices` in first-seen order, `sort_by_float` (CPython's list sort through `pysort`, `<`) | Equal heats keep their order (stable); NaN heats sort as CPython's merge sort places them. | `validate` "operating heats unsorted", "nan operating heats", "nan operating slices", "operating electric equal"; `validate_each` (300 seeded random profiles) |
| `max_length=2048` of the four point lists, `min_length=1` of `thermal_max_points` | `Meta` constraints of the list fields | Lengths 0, 1, 2048 and 2049 of each list, each without `strict`, with `strict=False`, with `strict=True` (the profile's lists as tuples: strict mode refuses a list with `tuple_type` before its length) and through `model_validate_json`. 0 points: `too_short` of `thermal_max_points`, the model validator's `value_error` for no `cop_points`, accepted for the others; 2048 equal points: the duplicate check; 2049: `too_long` before the model validator. | `validate_repeated` |
| `validate_frost_ramps`, `require_explicit_electrical_boundary`, `require_ordered_curve`, `require_named_source` | the struct's method of the same name | `x or 0.0` of an optional value: `None` and 0 alike, NaN is true but cannot reach it. | `validate` "zeros", "standby without boundary", "warm-up above 900"; `startup_modelled` |
| `HeatPumpElectricalSettings.startup_modelled` | `startup_modelled()` | Also on constructed instances with negative, NaN and -0.0 values. | `startup_modelled` "constructed ..." |
| `PydanticBaseModel.__hash__`: `hash(self._uuid)` | `eos_coremodel::pydantic::model_hash` | Every instance is hashable, also a constructed one with a list or dict attribute; a copy keeps the hash; a second instance of the same state has another hash and is not equal (the private UUID differs). The value is random and not recorded. | `heatpump/models/hashable` |
| `model_construct()` | `model::model_construct` | Defaults are set, required fields left out; no validator runs. | `construct` |
| `model_dump()`, `model_dump(mode="json")`, `model_dump_json()`, `repr` | `eos-coremodel` `model_dump`, `model_dump_json` | The overrides of `PydanticBaseModel`. | `dump` |
| titles, descriptions, examples, `Literal`s of the JSON schema | the class declarations | Compared with `describe`, the same description of a class as for `eos-pydantic`. | `describe` (`declarations_match_the_field_descriptions`) |

### Checked by deliberate changes (eos-heatpump, models)

Each change below was made alone and found by a case; after it the file was restored:
`>=` instead of `>` for the minimum against the maximum (`validate`), duplicates compared
by their bits (`validate`, `validate_each`), a `max_length` of 2047 (`describe`,
`validate_repeated`), no sort of an operating slice (`validate`, `validate_each`). Two
changes found no case because they give the same answer: the first instead of the last
maximum of equal coordinates (duplicate maxima are refused before), and NaN as 0 in the
`x or 0.0` of `startup_modelled` only (neither NaN nor 0 is greater than 0). The same change
in the shared `or_zero` is not equivalent: constructed settings with a NaN energy or
standby give other electricity and inverse outcomes (`heat_pump_electricity`, `inverse`).

### Curve, electricity, dew point and frost

The golden cases are recorded by the target `heatpump_functions`
(`parity/golden/heatpump/functions/`): single calls for the edges, sweeps of edge values
and seeded random sweeps of 800 calls each (29 sweeps, 16,913 calls).

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `weather: WeatherDataRecord` | `WeatherRecord` trait, `WeatherAttributes` (`// WAITING (weatherabc)`) | A validated record holds a float or `None`: ints, bools and numeric strings become floats before the function sees them. | `evaluate_water_heating_curve` "outdoor none", "outdoor true", "outdoor int", "outdoor string" |
| `_finite(value, name)` | `finite(f64, name)` | NaN and the infinities raise `ValueError(f"{name} must be finite")`, checked in the order of the source. | every case, "... nan", "... inf" |
| `min(curve.max, max(curve.min, unbounded))` | `py::min`, `py::max` in this argument order | Of equal zeros the first argument stays: a minimum of -0.0 and an unbounded 0.0 give -0.0, with no clamp flag (`-0.0 != 0.0` is false). | "minimum -0.0, unbounded 0.0", "unbounded equals minimum" |
| results built as `Model(**fields)` | `Validated::new` | A result that is not finite (overflow of the room target, a power over a tiny COP) or is negative (a constructed negative COP or standby) is the `ValidationError` of the result model, listing each refused field. | "room target overflow", "constructed cop tiny", "constructed negative standby" |
| divisions | `py::true_div` | `ZeroDivisionError("float division by zero")` for a constructed curve of no width, a COP of 0 (also `0.0 / 0.0`), hours that round to 0 (`5e-324 / 3600`) and ramps of no width. | "constructed no width", "constructed cop zero", "hours underflow", `frost_defrost_rate_per_hour_sweep` "constructed zone of no width" |
| `settings.x or 0.0`, `if started and settings.startup_warmup_seconds` | `or_zero`, `filter(w != 0.0)` | -0.0 is false (a validated startup energy of -0.0 gives 0.0), NaN is true; a warm-up of 0 adds nothing, so `0 * inf` is never computed. | "startup energy -0.0", "constructed cop tiny, warm-up zero", "constructed nan warm-up" |
| the 1e-5 W tolerance | `POWER_TOLERANCE_W` | Within it the load passes with the flag `capacity_boundary_roundoff_tolerance_1e-5_w`; a running minimum only. | "max within tolerance", "min within tolerance", "below min off" |
| the quality flags | appended in the order of the source | The rating's flags, the tolerance flag, the unmodelled extras (no startup energy flag with a warm-up), the boundary, the startup flag. | every settings variant |
| `math.log(rh / 100)` | `eos_numeric::math::log` | A humidity of 5e-324 divides to 0 and raises `ValueError("math domain error")`. A huge temperature at 100 % gives `alpha` of 17.62 (refused); an overflow to infinity too. | `calculate_dew_point_sweep` "edges" |
| `min(max(x, 0.0), 1.0)` of the frost ramps | `py::min(py::max(x, 0.0), 1.0)` | A NaN ramp keeps NaN; a constructed inverted zone gives -0.0 at its end, kept. | "constructed nan zone end edges", "constructed inverted zone edges" |
| `max([...] + [...])` | `max_of`: the first item, replaced by a greater one | A NaN first item stays the maximum; a later NaN is skipped. No items raise `ValueError("max() iterable argument is empty")` (Python 3.13's text). | `frost_energy_per_defrost_kwh` "nan first", "nan only later" (a later NaN; "nan later" slices both NaNs out), "no points" |
| `frost_physics_skip_flag` | `Option<&str>` | The three checks in order. | `frost_physics_skip_flag` (all 12) |

### Checked by deliberate changes (eos-heatpump, functions)

Each change below was made alone and found by a case; after it the file was restored:
the argument order of `max` of a list (`frost_energy_per_defrost_kwh`), of the curve's
`max` and `min` (`evaluate_water_heating_curve`), no clamp flag and `<=` for
`heating_requested` (both curve cases), a tolerance of 0, a warm-up of 0 as true, no
skip of the startup flag with a warm-up, another sum order of the total and `unwrap_or`
for `or 0.0` (`evaluate_heat_pump_electricity`, and the sweep where it shows), `<` for
-243.12, a plain `ln`, `>` for 17.62 (`calculate_dew_point_sweep`), a humidity of 100
outside, the argument order of the zone's `max`, a plain division of the gate, another
product order (`frost_defrost_rate_per_hour_sweep`), the humidity checked first
(`frost_physics_skip_flag`). One change found no case because it gives the same answer:
a plain division `base / hours` where the hours are 0 yields NaN, but `total / hours`
raises the same `ZeroDivisionError` right after.

### Performance maps and operating points

The golden cases are recorded by the target `heatpump_maps` (`parity/golden/heatpump/maps/`):
138 single calls (92 of `evaluate_heat_pump`, 46 of the operating points) and 21 seeded
sweeps with 8,250 calls (catalog presets, profiles of the
target, seeded random operating-point grids, both defrost modes).

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `_linear`: `sorted(samples)` of tuples | `pyops::sorted_pairs`: CPython's list sort with tuple `<` (first unequal item by `==`, then `<`) | Samples with equal x are ordered by their y, the smaller first. Below or at the first x the first sample decides, at or above the last x the last one: at x = 1, (1, 5), (1, 2) give (2, True), and with (0, 1) added (5, True). | `evaluate_heat_pump` "constructed equal outdoors", "constructed equal outdoors reversed" |
| `_linear`: `value <= xs[0]`, `value >= xs[-1]`, `bisect_left`, `samples[right - 1]` | `linear`, `pyops::bisect_left` (the halving of `bisect`) | At an end the support is `value == end`. A NaN value (an interpolated NaN load) fails both end tests and bisects to 0, so `samples[-1]` (the last) and `samples[0]` (the first) are the segment and the divisor is the first x minus the last x: 0 when they are equal numbers (`ZeroDivisionError("float division by zero")`, one finite sample or (1, 1), (1, 2)), otherwise a quotient that is NaN (with [(NaN, 1)] the result is (NaN, True)). | "outdoor at the map end", "outdoor above map"; `get_heat_pump_operating_points` "constructed one nan heat, interpolated", "constructed one nan heat, two points elsewhere" |
| `_map_value`: `slices` keyed by delivery, `sorted(slices)`, `slices[level]` | slices in the order of first sight, each level carrying its slice | 0.0 and -0.0 are one level (the first key); each NaN delivery is a level of its own, sorted as CPython sorts them, and finds its own slice (by identity in Python). Clamped below and above the levels, not supported. No points raise `IndexError("list index out of range")` (`levels[0]`). | "between levels", "below levels", "above levels", "one-point level elsewhere", "constructed zero levels", "constructed nan delivery level", "constructed nan delivery level first", "constructed no maxima" |
| `_source_temperature` | `source_temperature` | An explicit source temperature wins over the weather; a non-air source requires one. | "source given over weather", "water without source", "water with source" |
| the order of the checks of `evaluate_heat_pump` | the same order | Operating-point profiles first, then the source, non-air defrost (mode `off` passes), delivery, load, the maps, the interpolated minimum against the maximum, the dew point (`> outdoor + 0.5`), humidity (0 and -0.0 flag the missing dew point; others go through `calculate_dew_point` and its `ValueError`), then the humidity range. | "operating only", "water with defrost", "water with defrost off", "interpolated minimum above maximum", "dew point at the limit", "dew point with humidity 150", "humidity -0.0", "humidity 150" |
| `defrost or HeatPumpDefrostSettings()` | `Option`, the defaults | A model is always true. | "plain" |
| `html_heuristic` | the same chain | Strict `humidity > 88`, `-4 <= outdoor <= 3`, `load > minimum * 1.2`, `min(1.0, load / maximum)`. | "html humidity 88", "html humidity above 88", "html at -4", "html below -4", "html penalty", "html no penalty, low load" |
| `frost_physics` | the same chain | A load of 5e-324 makes the electricity 0: with no defrost energy `electric / (electric + extra)` is `ZeroDivisionError`. | "frost tiny load, warm", "frost tiny load", "frost energy", "frost zero load" |
| `HeatPumpPerformance(cop=..., min_electric_power_w=minimum / effective_cop, ...)` | `Validated::new` in the keyword order | A COP of 0 divides by 0 before validation; NaN and negative ratings are its `ValidationError`. | "constructed cop zero", "constructed cop nan", "constructed electric overflow", "constructed negative energy" |
| `get_heat_pump_operating_points`: the exact slice | the profile's points, `sort_by_float` | The struct holds the fields; the replay compares the field values, not `model_fields_set`. | "exact slice", "exact slice at -0.0", "constructed nan exact" |
| `bracket(values, value)`: `sorted(set(values))` | `pyops::sorted_set`, `SetOrders` | Of equal values the first is kept; NaNs alone are levels that enclose nothing. A NaN together with numbers: Python's set order follows the NaN's hash, its address, and `sorted` with a NaN keeps whatever order the comparisons leave (`[3, nan, 1]` stays). The port runs the interpolation once for every result `sorted` gives for any order of each such set (up to seven items, at most 4096 combinations) and returns the result if all runs return the same points or raise the same class and text; otherwise `Error::Unported`. | "zero sinks", "zero sinks at -0.0", "constructed all nan sinks", "constructed all nan sources", "constructed nan sink, query below", "constructed nan sink, query above", "constructed nan load, both orders", "constructed nan source, both orders", "constructed nan sink, seven items"; inverse "constructed nan sink"; `address_dependent_inputs_are_refused`; "set table: ..." (skipped, see below) |
| `lower = max(...)`, `upper = min(...)`, `loads = sorted({lower, upper, *heats})` | `max_of`, `min_of`, `common_loads` | A NaN bound comes from the first corner (a later NaN never replaces). Two NaN bounds are one item when they are one point; a NaN bound with a number goes through every order as in `bracket`. -0.0 and 0.0 are one load, the first kept. | "disjoint loads", "one common load", "constructed two nan heats", "constructed zero loads" |
| `electric_power_w=sum(weight * _linear(...)[0] ...)` | `py::sum` (Neumaier's summation of Python 3.12+) | The terms in the order of the corners. | `get_heat_pump_operating_points_sweep` |
| `quality_flags=tuple(sorted({...}))` | `BTreeSet<String>` | Code point order. | "one common load" |

### Checked by deliberate changes (eos-heatpump, maps)

Each change below was made alone and found by a case; after it the file was restored:
index 0 instead of -1 for `samples[right - 1]` (`get_heat_pump_operating_points`), `<` at
the first end, support at the last end always, no exact level, the last level for a
delivery below the levels, clamped levels supported, a non-air profile refused with mode
`off`, `>=` for the interpolated minimum, `>=` for the dew-point limit, humidity 0 not
special, `>=` for 88 %, `> -4` for the outdoor temperature, no factor 1.2 (all
`evaluate_heat_pump`), a plain sum (`get_heat_pump_operating_points` and its sweep), tuples
sorted by their first item only (`evaluate_heat_pump`), the last of equal set items kept
(`get_heat_pump_operating_points` "constructed zero loads"), `<=` in `bisect_left` (every
case). Five changes found no case because they give the same answer:
`min(load / maximum, 1.0)` (the ratio is never NaN), `< 3` for the outdoor temperature (at
3 °C the evaporator is never below -0.5), index 0 instead of -1 in `bracket` (only NaN
levels reach it), `<` instead of `<=` for the heats within the bounds (a heat equal to a
bound is the same set item), and two NaN loads for a one-point corner (the first NaN load
raises, whatever follows).

### The inverse and the catalog

The golden cases are recorded by the targets `heatpump_inverse`
(`parity/golden/heatpump/inverse/`: 68 single calls, 8 seeded sweeps with 4,800 calls) and
`heatpump_catalog` (`parity/golden/heatpump/catalog/`: the package catalog, every preset and
unknown identifiers, and 171 calls on catalog files of the cases: 144 in `read_catalog`,
27 in `read_catalog_limits`).

| Python | Rust form | What to know | Case |
|---|---|---|---|
| the checks of `infer_thermal_power_from_electric` | the same order | Electricity and delivery finite, electricity nonnegative (-0.0 passes and reaches the zero base), the source temperature (its value unused), a modelled startup refused. | `infer_thermal_power_from_electric` "electric -0.0", "electric nan and delivery nan", "water without source", "startup modelled", "startup zero" |
| `flags` a set, `tuple(sorted(flags))` | `BTreeSet<String>` | The unmodelled extras skip the startup energy when a warm-up is set, also a warm-up of 0. | "startup warm-up zero only" |
| the standby band (`<= standby + 1e-8`), `base = electric - (standby or 0.0) - (auxiliary or 0.0)`, `base < -1e-8`, `base < 0` then `base == 0` | the same | A base within the tolerance below 0 is set to 0 and then refused as a zero input: the tolerance flag never reaches a result. | "standby band tolerance", "above standby band", "auxiliary tolerance", "auxiliary only, tolerance", "at auxiliary" |
| a COP profile: `evaluate_heat_pump(...)`, `base * cop`, the 1e-5 W bounds | [`evaluate_heat_pump`] without load and defrost | Unsupported conditions are refused; the rating's flags join the estimate's. | "cop profile", "cop profile outside map", "cop profile above max", "cop profile below min", "preset unsupported" |
| operating points: the support with 1e-8, `min(last, max(first, base))`, exact points by `abs(...) <= 1e-8`, segments `lower <= base <= upper`, plateaus `<= 1e-8` | the same, `py::min`/`py::max` | The first candidate is the estimate; candidates further apart than 1e-5 are refused. | "operating tolerance at the start", "near the first point", "spread candidates", "plateau", "near plateau", "constructed ambiguous", "constructed equal points" |
| `files("akkudoktoreos").joinpath(name).read_text("utf-8")` | `CatalogFiles`, `PackageFolder` (eos-core `Fs::read_text`) | The files in their order; a missing file is `FileNotFoundError` with its path; not UTF-8 is `UnicodeDecodeError`. | `read_catalog` "first missing", "second missing", "not utf-8", "truncated utf-8", "crlf" |
| `json.loads` | `eos_coremodel::pyjson::loads` | `JSONDecodeError` texts, the BOM, a duplicate key keeps its first place and its last value, a nesting of 30,000 brackets is `RecursionError` (run on a 2 MiB stack). | "not json", "empty file", "bom", "duplicate key in a file", "duplicate profiles key", "deep nesting", "deep profiles" |
| `data["profiles"].items()` | `profiles`, the type names of Python's messages | `KeyError('profiles')`; `TypeError` of a list, str, int, float, bool or None; `AttributeError` of a profiles value that is not a dict. | "no profiles", "list", "string", "int", "float", "true", "null", "profiles list", "profiles null" |
| `if key in result: raise ValueError(...)`, `HeatPumpProfile.model_validate(value)` | the same | Duplicates across the two files; the `ValidationError` of a profile (also one deep nesting below the limit, with pydantic's truncated input). | "duplicate across files", "invalid profile", "profile not a dict", "profile with an extra key", "deep profile", "invalid after valid" |
| `tuple(sorted(_read_catalog()))` | `sort` of `String`s | Code point order. | "ids beyond ascii"; `list_heat_pump_presets` |
| `try: return _read_catalog()[preset_id] except KeyError as error: raise ValueError(...) from error` | `get_heat_pump_preset` | Every `KeyError` in the `try` becomes the `ValueError`, also the `KeyError('profiles')` of a broken file. | `get_heat_pump_preset` "unknown", "empty"; `read_catalog` "no profiles: get a" |

The replay reads the files of a case from an absolute temporary folder and puts
`hp-catalog` in place of it in the messages, as the recording names the folder.

### Checked by deliberate changes (eos-heatpump, inverse and catalog)

Each change below was made alone and found by a case; after it the file was restored:
`<` without tolerance for the standby band, no tolerance below 0, a zero base allowed, no
skip of the startup energy flag with a warm-up, no boundary flag, strict exact matches, a
plateau tolerance of 0, open segments, the last candidate, a uniqueness of 1e-3 (all
`infer_thermal_power_from_electric`), the base without the auxiliary power (and its
sweep), a `profiles` key of any case, no duplicate check, `KeyError` not turned into the
`ValueError`, no cause, the files in reverse order (`read_catalog`), and unsorted
identifiers (`read_catalog`, `list_heat_pump_presets`).

### What is not ported, and the stand-ins

- `WeatherDataRecord` (`prediction/weatherabc.py`) is not ported: `WeatherRecord` and
  `WeatherAttributes` stand for its three attributes (`// WAITING (weatherabc)`). A record
  built by `model_construct` with an int, bool or str attribute is not expressible.
- The float arguments of the functions are `f64`: the bool that `_finite` refuses and the
  int beyond 2**53 or beyond the float range that `float()` rounds or refuses are the
  caller's; the running states of `evaluate_heat_pump_electricity` are `bool`, so its
  `ValueError` for other states cannot arise.
- Inputs whose answer depends on object addresses are `Error::Unported`: a NaN among numbers
  in `sorted(set(...))` (`bracket`, the common loads) where two orders of the set give
  different results, and such a set of more than seven items or with more than 4096
  combinations of orders. Where every order gives the same result the port returns it: with
  the delivery levels `{NaN, 45}` and the query 40 Python returns `()` in both orders (with
  `[45, NaN]` 40 is below the first level; with `[NaN, 45]` the bisection ends at the NaN,
  the corner at 45 has no source around 5 °C), and the inverse at 300 W then raises
  `ValueError("No exact operating-point weather/delivery slice for thermal inference")`.
  Refused, each seen in Python with fresh NaNs or derived from the source: deliveries 35, 45
  and NaN (source 5, heat 1, electric 300) at (5, 40) give one point or none; a NaN source
  beside 10 at (5, 35) gives `()` or `IndexError`; the loads `{NaN, 800}` give one
  `ValidationError` for `electric_power_w` (800 first) or `ZeroDivisionError("float
  division by zero")` (the NaN first: its load at the single-point 10 °C corner divides by
  800 - 800 before any validation). With the default allocator the recorder's CPython put
  800 first every time (the hashes of 20,000 fresh NaNs all fell into odd slots of a set of
  eight, 800 takes slot 0); with `PYTHONMALLOC=malloc` the review found NaNs in every slot,
  slot 0 included, and saw the `ZeroDivisionError`.
- The port does not model the table of CPython's `set`. Which orders of a set Python can
  produce depends on the order of insertion, the hashes of the numbers and the size of the
  table (a number that takes its slot before the NaN is inserted keeps it), and only the
  NaN's slot follows its address. The rule is: the result where every order agrees, up to
  seven items; a typed refusal (`Error::Unported`) otherwise. Such inputs exist only in a
  profile built with `model_construct` or changed by `model_copy(update=...)`: validation
  refuses NaN levels. Refused although Python is determined (source 5 °C, heat 1 W,
  electric 300 W, each recorded as `set table: ...` in the operating points and the inverse
  at 300 W, and skipped by their replays with the reason `SET_TABLE_NOT_MODELLED`):
  - deliveries 32, 33 and NaN at (5, 32.5): 32 and 33 own slots 0 and 1 of the eight before
    the NaN comes, so Python always iterates `[32, 33, NaN]` and returns one point at 1 W
    and 300 W (the inverse 1 W); the order `[32, NaN, 33]`, which this table cannot
    produce, gives `()`;
  - sources 0 and NaN at delivery 35 (query (5, 35)): 0 owns slot 0, so Python iterates
    `[0, NaN]` and raises `IndexError("list index out of range")` in both calls; `[NaN, 0]`
    cannot occur;
  - deliveries 30 to 36 and NaN at (5, 40.5): all 40,320 orders give `()` (and the inverse
    the `ValueError` of no slice), but the set has eight items, more than the port tries.
- The port treats every NaN as an object of its own; the same NaN object twice in a profile
  compares equal to itself in Python's tuples, dict keys and sets. Only `model_construct`
  or an unvalidated `model_copy(update=...)` can build such a profile, never validated JSON.
  Example: COP samples at outdoor 0 with (delivery, COP) in the order (n, 1), (30, 3),
  (n, 2), (50, 4), `n` one NaN object, maximum 100 W at (0, 35): at (0, 50) Python groups
  the two `n` keys and returns COP 4 and 25 W; the port (as Python with two NaN objects)
  raises the `ValidationError` of `HeatPumpPerformance` for the COP and
  `max_electric_power_w` that are not finite.
- An instance whose attribute does not have the type of its field (`model_construct`
  of a str for a float) is `Error::Unported` when a function reads it.
- The exact slice of `get_heat_pump_operating_points` returns the profile's points as
  typed structs, without their `model_fields_set` and private UUID.
- `hash()` values (random, from the private UUID) are not reproduced, only their behaviour.
- Two limits of `eos-coremodel`'s `pyjson::loads`, which `read_catalog` calls
  (`// WAITING (eos-coremodel)` in `catalog.rs`; the case `heatpump/catalog/read_catalog_limits`
  records them, and `limit_files` skips these calls with the reason while the dependency
  refuses them and compares the rest):
  - It reads at most 500 nested containers; Python's limit is its recursion limit. 500,
    501, 1000 or 1501 nested arrays in an unused key `meta` beside `"profiles": {}`, with
    `{"profiles": {}}` as the second file: Python lists `()`, reads `{}` and raises
    `ValueError("Unknown heat-pump preset: a")` for `a`; the port raises
    `RecursionError("maximum recursion depth exceeded while decoding a JSON array from a
    unicode string")` for all three. 498 and 499 arrays (499 and 500 containers with the
    object) are compared and agree, and both raise for the 30,000 open arrays of the case
    `read_catalog` "deep nesting".
  - A lone surrogate escape cannot be held in a `String`. With the first file
    `{"profiles": {}, "meta": "\udc00"}` and a valid second file with `a`, Python ignores
    `meta` and lists `('a',)`; the file `"\ud800"` gives Python's `TypeError("string
    indices must be integers, not 'str'")`, and a profile whose `profile_id` is `"\ud800"`
    its `ValidationError`. The port raises the typed error `LoneSurrogate` for each
    (list, get and read).

## Settings models of core, optimization, utils, server and dash (`eos-commonsettings`)

The settings models that belong to no device and no forecast provider, each with its
fields (type, default, constraints, `json_schema_extra`), validators, computed fields,
error texts and dumps, and the functions of their modules: `config/configabc.py` without
the time windows, `core/emsettings.py`, `core/logsettings.py` with `core/logabc.py`,
`UtilsCommonSettings` of `utils/utils.py`, `optimization/searchsettings.py`,
`optimization/optimization.py` without `OptimizationSolution`, `ServerCommonSettings`
of `server/server.py` with `ipaddress.ip_address` and `urllib.parse.urlsplit` of CPython
3.13.13, and `server/dash/dashsettings.py`. Built on
`eos-pydantic` (validation, dumps) and `eos-coremodel` (`PydanticBaseModel`: config,
`_uuid`, the overridden `model_dump` and `model_dump_json`).

Recorded by `parity/targets/commonsettings.py` (golden `parity/golden/commonsettings`),
replayed by `crates/eos-commonsettings/tests/golden_*.rs`. Each model has a `validate`
case (Python values of every JSON type, the strings an environment variable gives —
`"1"`, `"true"`, `" 5 "`, `""`, `"null"`, `"٣"` —, big ints, NaN and infinities, lists,
dicts, bytes, tuples, and JSON texts of every kind, per field) and an `assign` case
(`validate_assignment` of the base model: for `SettingsBaseModel` and
`UtilsCommonSettings`, which have no fields, unknown names; for the others some fields,
valid and refused; `dash/assign` gives every field of `EOSdashPlanSettings` and the
`plan` of `EOSdashCommonSettings`; `configabc/assign_classvar` the class variable
`config` of each model, skipped, see below). A `validate` or `assign` that raises another
exception than `ValidationError` records its class and message as the entry `raised`
with the observations and, for an assignment, the state after it. The shared cases are
`dump` (the overridden
dumps with `exclude_unset`, `exclude_defaults`, `exclude_none`, `by_alias`, `mode="json"`,
`include`, `exclude`, `include_computed_fields`, `exclude_computed_fields` and an indent)
and `describe` (`model_fields`, computed fields, config and validators of each class,
compared with the declaration). No case uses a tolerance.

**What a model reads from outside** is one process-wide `runtime::Runtime`: the
environment (`os.environ`), the configuration (`SettingsBaseModel.config`, a class
variable that `ConfigEOS` sets), the log sink (loguru), and from the optimization and
server settings on the energy management, the host lookup and the user database. Python
reads these globals at the moment a validator or computed field runs; the port reads the
installed runtime at the same moment (`runtime::install`; `runtime::scoped` for a
closure: scopes nest on the owning thread, other threads wait until its outermost scope
ends, a panic restores the runtime). The replays build the classes once in the runtime of
the recorder (an empty environment), as the classes read the environment while they are
built. The target sets them per call (`_runtime`) and records what the
call did with them: log records (level and message), the names given to
`socket.gethostbyname` and `pwd.getpwnam` with their answers. The configuration and the
energy management are traits of this crate, marked `WAITING (eos-cache)`, until the
registry of `core/coreabc.py` is ported.

| Python | Rust | What to know | Case |
|---|---|---|---|
| `ems_default_mode()` as `default_factory` of `mode` | `emsettings::ems_default_mode` | Reads the environment at each new instance: `OPTIMIZATION` where `HASSIO_TOKEN` or `SUPERVISOR_TOKEN` is set (also empty), else `DISABLED`. The description of the field names the default of the environment when the class is built (Python: at import). | `ems/validate` "defaults add-on", "defaults supervisor" (a wrong member fails calls 248, 249); `ems/ems_default_mode_env` |
| `Field(default=5, ge=1)` and `default=300.0` on `float` | `Field::default(5)`, `Field::default(300.0)` | Defaults are not validated: `startup_delay` stays the int `5` (`5` in Python mode, `5.0` in JSON), `interval` the float. | `dump` (`300` for `300.0` fails call 24 "EnergyManagementCommonSettings defaults plain") |
| `_validate_notify_url` | `emsettings::validate_notify_url` | `str.strip()` with Python's white space (`\x85`, `　`); empty after stripping is `None`; the stripped text must start with `http://` or `https://` (case matters: `HTTP://a` is refused). | `ems/validate` "notify_url '\\t'", "' '", "'\\x85'" (`is_empty` without strip fails calls 257, 262, 263) |
| `validate_level` (after, `console_level`, `file_level`) | `logsettings::validate_level` | `str.upper()` of Python (`ﬁ` is `FI`, `straße` `STRASSE`, neither a level); `NONE` in any case is `None`; both messages format the object with `str()` (`Logging level HostText.LEVEL not supported` for a member of a str mixin, `Invalid <class 'bool'> of logging level True`), and formatting an int past 4300 digits raises its `ValueError`. `api_level` has no validator. | `logging/validate` (`NONE` dropped fails calls 98, 158, 197); `logging/validate_level_observed` (direct calls with values field validation never hands over) |
| `file_path`: `SettingsBaseModel.config.general.data_output_path / "eos.log"` in `try/except Exception` | `logsettings::file_path`, `join_path` | `None` without a configuration and for a path of `None`; the join normalizes as `PosixPath` (`a//b/./c/` gives `a/b/c/eos.log`, `''` gives `eos.log`, `/` gives `/eos.log`, `//net` keeps two slashes). | `logging/validate` "file_path config ..." (a second slash after a root fails call 229) |
| `SearchCommonSettings.time_budget_seconds: Optional[float] = Field(None, gt=0, allow_inf_nan=False)` | `Field::default(None).gt(0).allow_inf_nan(false)` | NaN and both infinities are refused before `gt`; `5e-324` passes. | `search/validate` (without `allow_inf_nan` calls 26 to 28 fail) |
| `runtime_environment()` | `configabc::runtime_environment(python_version)` | The Python version is an argument (`REFERENCE_PYTHON_VERSION`, `3.13.13`). `os.getenv("HOMEASSISTANT_VERSION", "unknown")` keeps an empty value. `/.dockerenv` is asked of `Runtime::files` (`FileSystem::exists`; `SystemFileSystem` uses `Path::exists`, which takes every error for "no" as `os.path.exists` does); the target answers it present and absent for each environment (`os.path.exists` patched), the replay with a stand-in. A value that is not UTF-8 is the typed `Unported` error (Python keeps lone surrogates). | `configabc/runtime_environment_env` ("none docker True", "version only docker True") |

### Optimization settings (`optimization/optimization.py`)

`OptimizationCommonSettings` translates the settings of former releases in its model
validator (`normalize_legacy_settings`, mode `before`), which calls
`normalize_optimization_settings` on the raw input. The port does the same on
`eos_pydantic::value::Value` with the semantics of the Python operations the function
applies to a value of any type: `or {}` (truthiness), `name in former` and `former[name]`
on a former section that is no dict, `float(penalty)`, `json.loads(penalties)`. The
target records the function itself (`normalize_optimization_settings_observed`, with and
without migration, 171 inputs), `client_optimization_settings` (12 of the inputs), `former_planning_values`,
`ignore_former_search_setting`, `planning_setting_path`, the constants and the model with
the same inputs (`optimization/validate`), assignments and dumps.

| Python | Rust | What to know | Case |
|---|---|---|---|
| `normalize_optimization_settings`: the classic optimizer | `optimization::normalize_optimization_settings` | Only without `algorithm`, without a truthy `genetic` or `genetic0` (after `or {}`) and with `hours` or `penalty` the defaults `interval_sec=3600`, `tail_horizon_hours=0`, `terminal_value_mode="FIXED"` are set. | `normalize_optimization_settings_observed` "hours with algorithm ..." (dropping the algorithm test fails calls 113, 114 and `validate` call 662) |
| `former_planning_values` | `optimization::former_planning_values` | `genetic0` drops `horizon_hours`; penalties given as str (also a str enum member) are decoded with `json.loads` (`eos_coremodel::pyjson::loads`); a value that is no dict takes the operators of its type: a str or list that holds a field name raises `TypeError` (`string indices must be integers, not 'str'`, `list indices ...`, `'set' object is not subscriptable`), bytes and numbers raise on `in`, a model matches nothing. | `former_planning_values_observed` "genetic0 full" (keeping `horizon_hours` fails call 4 and 6 others); `normalize_...` "genetic set with name" (another message fails calls 79 to 82) |
| `float(data.pop("penalty"))` | `py_float` | Python's `float()`: strs with `pystr::float`, ints with overflow (`OverflowError: int too large to convert to float`), bools; the `ValueError` of a str enum member shows its `repr` (`<SearchEffort.LOW: 'LOW'>`). Bytes as `PyFloat_FromString` reads them: ASCII only (C-locale white space, underscores between digits, `inf`, `infinity`, `nan` with a sign), a NUL or a byte beyond ASCII is junk, the message shows the `repr` of all bytes. | `normalize_...` "penalty enum ..." (the text's repr fails calls 149, 150 and `validate` call 680); "penalty int enum" (`IntMixin` only fails calls 159, 160 and `validate` 685); "penalty bytes ..." (all bytes as `Unported` fails 42 `normalize_...` comparisons from call 161 and 21 `validate` comparisons, the errors included; only the successful conversions as `Unported` fail 16 and 8) |
| `ignore_former_search_setting` and `_ignored_search_settings` | `optimization::ignore_former_search_setting`, `ignored_search_settings`, `set_ignored_search_settings` | The value is checked with the `TypeAdapter` of its path; a value other than `None` and `"OHMRAKEL42"` logs the WARNING once per path and process (a static set, as the module global). An unknown path is `KeyError(path)`. The inputs "bound ..." give each path at and below its bound (`pin_workers` a bool and a text) without an algorithm and with each of the three. | `normalize_...`, `validate` "bound ..." (a minimum of 11 for `genetic/generations` fails `normalize_...` "bound genetic/generations 10 algorithm None migration True" and 15 more, `validate` "legacy bound genetic/generations 10 algorithm None"); `ignore_former_search_setting_observed` "known path" (a warning every time fails call 12, `normalize_...` call 347, `validate` call 779) |
| exceptions of the model validator | `validator_error` | pydantic-core's `convert_err`: the `ValidationError` of a former search setting gives its line errors at the location `()` of the model; a `ValueError` and a `JSONDecodeError` give a `value_error` whose `ctx.error` keeps the class; a `TypeError` or `OverflowError` propagates out of `model_validate`. | `optimization/validate` "legacy genetic penalties not json" (the class lost fails calls 622, 623) |
| `horizon`: `int(float(self.horizon_hours * 3600) / self.interval_sec)` | `horizon` | Float arithmetic on a big int: `2**53 + 1` hours and `10**300` hours give the float's result, not the exact quotient; `10**305` hours raise `OverflowError` in each dump and in `repr`. | `optimization/validate` "horizon 9007199254740993 ..." (integer division fails calls 798, 799, 804, 805) |
| `keys`: `sorted(set(columns))`, `[]` in documentation mode and where `get_ems()` raises | `solution_keys` | `Runtime::documentation_mode` and `Runtime::ems` (`EnergyManagement::optimization_solution_columns`), both `WAITING (eos-cache)`. Only the exception of `get_ems()` is caught; one of `optimization_solution()` propagates into the dump. | `optimization/validate` "keys columns", "keys documentation"; `dump` "OptimizationCommonSettings keys ..." (no dedup fails `validate` call 808 "keys columns" and `dump` "OptimizationCommonSettings keys duplicate columns"; no documentation check `validate` call 806 "keys documentation" and `dump` "OptimizationCommonSettings keys documentation") |
| `planning_setting_path` | `optimization::planning_setting_path` | `str.strip("/")` strips only slashes; only `genetic/<field of FORMER_PLANNING_FIELDS>` and `genetic0/penalties` move. | `planning_setting_path` (moving every field of `genetic0` fails call 6) |
| `interval`, `hours` with `setdefault(..., data.pop(...))` | `normalize_optimization_settings` | The old key is always removed; a value given under the new key wins. | `normalize_...` "interval and interval_sec ..." (replacing fails calls 119, 120, `validate` call 665) |
| `migration` | `normalize_optimization_settings(value, migration)` | Only with migration `GENETIC0` sets `interval_sec=3600` and `measurement_max_age_seconds=86400`; `client_optimization_settings` is the call without. | `client_optimization_settings_observed` "algorithm GENETIC0" (defaults without migration fail calls 7, 8 and `normalize_...` 20, 22) |
| `penalties` `default_factory=lambda: dict(...)`, `search` `default_factory=SearchCommonSettings` | `Field::factory("OptimizationCommonSettings.<lambda>", ...)`, `Field::try_factory("SearchCommonSettings", ...)` | The factory name is the qualified name; the default dict is not validated (`10` stays an int, `1.0` a float). | `describe` call 5 |
| `GridInterpolatorBackend` of `utils/gridinterpolator.py` | `optimization::grid_interpolator_backend` | A StrEnum class of this crate for the field; `eos-core` has the backend as a Rust enum without the pydantic class. | `enum_members`, `optimization/validate` |

### Server settings (`server/server.py`)

`ServerCommonSettings` checks its hosts with `validate_ip_or_hostname` (an address of
`ipaddress.ip_address`, else a host name of the pattern that `socket.gethostbyname`
finds), its ports with `int()` of any value, `eosdash_public_url` with `urlsplit` and
`run_as_user` with `pwd.getpwnam`. `crate::ipaddress` and `crate::urlparse` port the two
standard library functions as far as the validators use them; the host lookup and the
user database are traits of the runtime (`HostLookup`, `UserDatabase`). In the target and
the replays they are stand-ins with the same table (`HOSTS`, `USERS`); a call records the
names asked and the answers (`lookups`, `users`), so the order and number of lookups are
compared too. `validate` of a host that is unknown raises `gaierror` out of
`model_validate`, as in Python; the case records it as the entry `raised` with the lookups.

| Python | Rust | What to know | Case |
|---|---|---|---|
| `ipaddress.ip_address(text)` | `ipaddress::ip_address` | `IPv4Address` then `IPv6Address`: octets of 1 to 3 ASCII digits without leading zero, at most 255; hextets of 1 to 4 ASCII hex digits, one `::`, an IPv4 suffix, a zone after `%` that is non-empty and holds no `%`, no `/`. The limit of 45 characters of `_ip_int_from_string` changes no outcome (no valid address is longer), it only picks the message, which `ip_address` replaces. | `server/ip_address_version` (a leading zero fails calls 4, 5, 40; an empty zone call 45, `urlsplit_parts` call 54 and `server/validate` call 746; one `::` part too many call 32) |
| `urlsplit(url)` | `urlparse::urlsplit` | Leading C0 controls and spaces stripped, `\t\r\n` removed anywhere; a scheme of `scheme_chars` that starts with an ASCII letter, lower case; brackets checked (`Invalid IPv6 URL`, `IPvFuture address is invalid` for `v` hosts, `An IPv4 address cannot be in brackets`, the message of `ip_address`). | `server/urlsplit_parts` (no strip of `\x20` fails calls 35, 80; the scheme's case calls 18, 19, 90; an empty IPvFuture tail call 43) |
| `_checknetloc` with `unicodedata.normalize('NFKC', ...)` | `urlparse::NFKC_DELIMITER_CHARACTERS` | The 19 characters whose NFKC form holds one of `/?#@:` (Unicode 15.1, e.g. `℀`, `＠`, `﹖`); none of the five delimiters starts a composition, so the check per character equals the check of the normalized netloc. | `server/netloc_nfkc_delimiters` (the table recorded over all code points); `urlsplit_parts` "'http://a＠b'" (one entry missing fails it, call 60) |
| `SplitResult.hostname`, `.port`, `.username`, `.password` | `SplitResult` | `hostname` is `str.lower()` up to `%`, the zone kept as given; `port` takes ASCII digits only (`¹` and `٣` are refused although `isdigit`), converts them with `int()` (`pystr::int`: beyond 4300 digits, leading zeros counted, the `ValueError` of the limit comes before the range check), `0` to `65535`; a user name is present wherever the netloc holds `@` (also empty). | `urlsplit_parts` (the hostname not lowered fails calls 4, 91, 92; the range calls 9 and `validate` 701; zeros stripped before the limit calls 69, 71, 73 and `validate` 761, 763, 765) |
| `validate_eosdash_public_url` | `server::validate_eosdash_public_url` | The URL is refused with one message for a wrong scheme, no host, a user or password, query, fragment, `?`, `#`, `\`, a white space of `str.isspace` or a character below U+0020; the port error of `urlsplit` comes after that check, a port of 0 last; trailing slashes are stripped. | `server/validate` "eosdash_public_url ..." (control characters allowed fails call 728; one slash stripped calls 695, 863) |
| `hostname_regex` (`[A-Z\d-]` with `re.IGNORECASE`) | `server::hostname_matches`, `is_hostname_character` | The class holds the 680 decimal digits of Unicode and `İ`, `ı`, `ſ`, the Kelvin sign besides ASCII letters and `-`: 737 characters. Labels of 1 to 63, not starting or ending with `-`, one optional trailing dot, at most 253 characters (checked twice in the reference, once before the pattern). The message `Not a valid hostname: {value}` formats the object: a member of `class HostText(str, Enum)` (the `before` validator gets it unconverted) shows `HostText.BAD`, its text is matched and looked up; `ipaddress.ip_address` parses `str(address)`, so a member with the value `::1` is no address (`Not a valid hostname: HostText.IPV6`) and one with `127.0.0.1` goes on to the lookup of its text; `run_as_user` is an `after` validator and gets the plain str. | `server/hostname_characters` (the class recorded over all code points; without the Kelvin sign it fails); `validate_ip_or_hostname_observed` (a label ending in `-` fails calls 15, 18; both limits at 254 calls 11 to 13) |
| `socket.gethostbyname(value)` | `runtime::HostLookup`, `SystemHostLookup`, `idna_encode_ascii` | CPython encodes the name with the codec idna first; its ASCII path is ported (`label empty`, `label too long` with their positions). After it `SystemHostLookup` follows `setipaddr`: the `TypeError` of a NUL (`gethostbyname() argument 1 must be encoded string without null bytes, not str`), `0.0.0.0` for the empty name, `255.255.255.255` for `<broadcast>`, else the first IPv4 address of `getaddrinfo` through the standard library. Only a name with a character beyond ASCII is the typed `Unported` error (see below). | `server/system_gethostbyname` (the machine's `gethostbyname` for names that need no resolver; the empty name as unknown fails call 0, NUL before the codec call 3) |
| `int(value)` of `validate_server_port`, `validate_eosdash_port` | `server::py_int` | Python's `int()`: a str with `pystr::int` (Unicode digits and white space, underscores, 4300 digits), bytes as `PyLong_FromString` reads a C string (ASCII only, a NUL ends the parse, the part before it may exceed the 4300 digits before the rest makes the literal invalid; the message shows `repr(value[:200])[:200]`), floats truncated (NaN `ValueError`, infinity `OverflowError`, which propagates), the `repr` of a str enum member in the message; other types raise `TypeError`, which propagates. In an add-on the port must be the default. | `server/validate` "port ..." (bytes with UTF-8 digits fail calls 781, 782, 826; non-ASCII bytes refused before the parse calls 788, 833; the repr not cut after 200 characters calls 786, 787, 789 to 803 and 831, 832, 834 to 848; the repr of all bytes the 13 probes of the review, calls 791 to 803 and 836 to 848; the member's text instead of its repr calls 784, 829; no add-on check `assign` call 13, `validate` calls 808, 809; `IntMixin` only calls 804, 805, 849, 850; the member's text in the host message calls 686, 687; the text in the address check calls 864 to 867 and `assign` calls 14 to 17) |
| `pwd.getpwnam` of `validate_user` | `runtime::UserDatabase`, `SystemUserDatabase` | `KeyError` becomes `User '<name>' does not exist.`; the `ValueError` of a NUL character (`embedded null byte`) becomes a `value_error` of its own. `SystemUserDatabase` reads `/etc/passwd`; Python asks the name service switch, which may know users of other sources. `pwd` missing (not on Unix) is not ported. | `server/validate` "run_as_user 'a\x00b'" (taking NUL as unknown user fails call 860) |
| `get_host_ip`, `_is_port_available`, `wait_for_port_free`, `drop_root_privileges`, `fix_data_directories_permissions` | not ported | Process and network helpers, no part of the settings (lines 39, 98, 154, 210, 310 of `server.py`). | |

### EOSdash settings (`server/dash/dashsettings.py`)

| Python | Rust | What to know | Case |
|---|---|---|---|
| `Alias = Annotated[str, StringConstraints(strip_whitespace=True, min_length=1, max_length=32)]` | `dashsettings::alias` | The value is stripped before the lengths are checked: 32 characters with spaces around pass, an alias of spaces fails `min_length`. | `dash/plan/validate` "alias item ..." (no strip fails 18 calls, among them `dump` 120 "EOSdashPlanSettings values plain", 121 "EOSdashPlanSettings values json mode"; a limit of 33 call 688) |
| `HexColor` (`^#[0-9A-Fa-f]{6}$`) | `dashsettings::hex_color` | pydantic-core's regex: `$` is the end of the text, a trailing `\n` is refused; fullwidth and Arabic digits are no hex digits. | `dash/plan/validate` "color item ..." (without `$` calls 698, 699 fail) |
| `LineWidth = Annotated[int, Field(ge=1, le=5)]`, `Literal["line", "bar"]`, `Literal["solid", "dashed", "dotted"]` | `line_width`, `literal` | The constraints of the dict values, at the location of the key. | `dash/assign` call 3 and `dash/common/validate` call 70 (`le=6`); `dash/plan/validate` call 738 (`dotted` missing) |
| `plan: EOSdashPlanSettings = Field(default_factory=EOSdashPlanSettings)` | `Field::try_factory("EOSdashPlanSettings", ...)` | A new instance per default; the factory name is the class name. | `describe` call 8 |
| `__doc__` of each class | `ModelBuilder::doc` | As Python 3.13 stores it: the shared indentation removed, the line of the closing quotes kept as a final `\n`. | `model_docs` (one changed line fails call 0) |

### Outside the parity bar

Under the bar of 2026-12-13 (only inputs a real installation can produce must agree), no
item of the last fix round was dropped: all were committed before the change. Several
cases of this crate test inputs only Python code can build and stay as committed: members
of `class HostText(str, Enum)` and `IntEnum` members in the host, port and level fields,
bytes for ports and the former penalty, the direct calls of `validate_level`, and the
nesting depth of the JSON reader (`optimization/validate_json_limits`, skipped).

### What is not ported, and the deliberate differences

- `OptimizationSolution` (dates and data frames) and the time windows of `configabc.py`
  (`TimeWindow` and its models), marked `DATE FIELDS WAITING` in the sources.
- `get_config()`, `get_ems()` and `documentation_mode()` are read through the runtime
  (`SettingsConfig`, `EnergyManagement`, `Runtime::documentation_mode`), marked
  `WAITING (eos-cache)`; nothing in this crate creates the singletons.
- The process helpers of `server.py` (lines 39, 98, 154, 210, 310).
- The codec idna for names beyond ASCII (nameprep over the Unicode 3.2.0 database of
  `stringprep` and `unicodedata.ucd_3_2_0`, punycode), decided as not ported: a package
  of its own. The host pattern lets the Unicode decimal digits and `İ`, `ı`, `ſ` and the Kelvin sign (U+212A) through, so
  such names reach the lookup from JSON, the environment (`EOS_SERVER__HOST`) and REST,
  for both host fields. Python accepts and resolves them: `localhoſt` is encoded as
  `localhost` and `１２７.０.０.１` as `127.0.0.1` (both resolved to `127.0.0.1`), and
  `"İ" * 63` raises `UnicodeEncodeError` (`'idna' codec can't encode characters in
  position 0-125: label too long`, nameprep doubles each `İ`), a `value_error` of the
  field. `SystemHostLookup` refuses every name with a character beyond ASCII with the
  typed error `Unported`. The stand-ins of target and replay answer such names with
  `gaierror` (`[Errno -2] Name or service not known`) where the real codec maps them or
  raises `UnicodeEncodeError`. The cases `server/validate_ip_or_hostname_observed_idna`
  and `server/validate_idna` record the three names with CPython's codec and a table of
  answers (`IDNA_HOSTS`, context `idna`), ready for a port of the codec; the replay skips
  them with the reason and checks that `SystemHostLookup` refuses them.
- `SystemHostLookup` asks `getaddrinfo` through the standard library and reports every
  failure as `gaierror` `[Errno -2] Name or service not known`; CPython's
  `gethostbyname` gives the error code of the resolver. `SystemUserDatabase` reads
  `/etc/passwd` instead of the name service switch. Both are outside the replays.
- `runtime_environment` takes the Python version as an argument
  (`REFERENCE_PYTHON_VERSION`).
- The typed error `Unported` where the port meets a value it does not reproduce: `in` on
  an enum member that is no str, objects of an extension type, a
  `HOMEASSISTANT_VERSION` that is not UTF-8. None of them is in a recording.
- WAITING (eos-pydantic): the class variable `config` of `SettingsBaseModel` is no
  `ClassVar` of the declared class (eos-pydantic has no such metadata). Python refuses
  `instance.config = value` with `AttributeError: 'config' is a ClassVar of
  `<Class>` and cannot be set on an instance. ...`; the port gives the validation error
  `no_such_attribute`. The case `configabc/assign_classvar` (each model, `None` and `1`)
  is recorded and skipped by the replay.
- WAITING (eos-coremodel): former penalties given as JSON text are decoded with
  `eos_coremodel::pyjson::loads` before the penalties given now take precedence. Python's
  `json` reads a lone surrogate escape (`{"a":"\ud800"}`) and 9500 nested lists; the
  reader of eos-coremodel raises `LoneSurrogate` and `RecursionError` (a limit of 500
  nested containers), which propagate out of `model_validate`. The case
  `optimization/validate_json_limits` (both sections, Python values and JSON text) is
  recorded and skipped by the replay.
- `_ignored_search_settings` is a static set of the crate, as the module global is one of
  the process (`ignored_search_settings`, `set_ignored_search_settings` read and replace
  it).

## Settings models of the providers, measurements and adapters (`eos-providersettings`)

The `SettingsBaseModel` classes of `prediction/`, `measurement/` and `adapter/`, with the
enums, constants and module functions their types, defaults, validators and computed
fields use; not the providers, containers and adapters of the same files. One Rust module
per Python module, one function per model that returns its class; `Classes::new` builds
them all once (a nested class must be the same `Arc` wherever it is a field type).
`SettingsBaseModel` is a stand-in (`base::settings_base_model`, marked `WAITING
(eos-commonsettings)`): `PydanticBaseModel` with its config and `_uuid`, the class
variable `config` being no field. Docstrings are declared as `inspect.cleandoc` gives
them (`ModelBuilder::doc`, the description of a JSON Schema).

Recorded by `parity/targets/providersettings.py` (golden `parity/golden/providersettings`)
against the real singletons of the reference, per step of the port: `validate` (labelled
inputs, Python and JSON), `validate_field` (every field alone with values of every JSON
type and the strings of an environment variable: `None`, bools, `0`, `1`, `-1`, `2**63`,
`1.5`, `-0.0`, NaN, infinity, `""`, `"1"`, `"true"`, `"off"`, `" 5 "`, `"null"`, `"None"`,
JSON text of a list and a dict, `[]`, `["a"]`, `{}`, `{"a": 1}`, in Python and JSON
input), `assign` (`validate_assignment`), `dump` (the overridden `model_dump` and
`model_dump_json` of `PydanticBaseModel` with `mode`, `by_alias`, `exclude_unset`,
`exclude_defaults`, `exclude_none`, `include_computed_fields`, `exclude_computed_fields`,
`indent`) and `describe` (`describe_class` of the pydantic models target, the docstring,
and the fields again without the values of their factories); `provider_ids` records the
lists the stand-in of the seam returns, `adapter_provider_ids` those of the adapter seam,
`record_attribute` the answer of `DataRecord` for every name `hasattr` can find on it (the
stand-in answers from these calls, `False` for any other name). The adapter group is
recorded with a stand-in `socket` in `server/server.py` (`localhost` in any case is
`127.0.0.1`, every other name raises `socket.gaierror(-2, "Name or service not known")`)
and without `SUPERVISOR_TOKEN`, so no name lookup and no request leaves the machine; the
Rust stand-ins answer the same. `HouseholdInput` and `HouseholdSettings` are plain
`BaseModel`s: their dumps are those of `eos_pydantic::serialize`, and a dump entry whose
keyword the plain method does not take (`include_computed_fields`, `mode` of
`model_dump_json`) is skipped. `PVForecastAdaptiveAkkudoktorCommonSettings` validates alone only its own fields and the five `validate_adaptive` reads (`FIELD_SUBSETS`): the other 25 are the declarations of its base, from the same Rust function (`local_fields`), recorded on the base. The tests include the replay helpers of
`eos-pydantic/tests/common` (`#[path]`) and add their own in `tests/support`.

**Seams** (`src/seams.rs`; one trait per source, the closures of a class keep it):

| Trait | Python | Implemented by |
|---|---|---|
| `PredictionProviderIds::prediction_provider_ids(&self, kind: ProviderKind) -> Vec<String>` | `prediction/prediction.py:prediction_provider_ids(provider_type)`: the `provider_id()` of the classes of `PredictionProviderType` derived from the base class, in the order of the union; `elecprice_provider_ids()`, `elecfee_provider_ids()`, `feedintariff_provider_ids()`, `load_providers()`, `weather_provider_ids()`, `pvforecast_provider_ids()` | `WAITING (eos-prediction)`, the provider classes |
| `RecordAttributes::record_attribute(&self, key: &str) -> Result<bool, PyErrorValue>` | `hasattr(DataRecord, key) or key in DataRecord.model_fields` of `MeasurementCommonSettings.validate_channels`; `hasattr` lets through what a class property raises (`RuntimeError("Config access before init.")` of `config`, `"EMS access before init."` of `ems`). Once `get_config()` and `get_ems()` are initialized, `config` and `ems` are attributes like `ems_start_datetime`, `date_time` and `keys`: a channel with one of these keys gets the value_error "Invalid or reserved measurement channel key", no RuntimeError; `pv` is none and validates. The second stand-in `InitializedAttributes` answers that way; `initialized_record_attributes` records it in a child process. | `WAITING (eos-dataabc)`, `core/dataabc.py` |
| `HostResolver::gethostbyname(&self, name: &str) -> Result<Option<String>, PyErrorValue>` | `socket.gethostbyname` in `server/server.py:validate_ip_or_hostname`. The recorder patches `socket.gethostbyname` with the stand-in that `StandInResolver` repeats: `localhost` in any case is `127.0.0.1`, every other name it is asked (one `ipaddress` does not take) raises `gaierror(-2, "Name or service not known")`. The real resolver differs there: it accepts `127.1`, `127.000.0.1` and `2130706433` (each `127.0.0.1`, measured on this machine), so `validate_ip_or_hostname` returns them, where the stand-in raises. | `WAITING (eos-server)` |
| `AdapterProviderIds::adapter_provider_ids(&self) -> Vec<String>` | `[p.provider_id() for p in adapter_providers()]` of `adapter/adapter.py` (`["HomeAssistant", "NodeRED"]`) | `WAITING (eos-adapter)` |
| `HomeAssistantRuntime::{homeassistant_entity_ids, eos_solution_entity_ids, eos_device_instruction_entity_ids}(&self) -> Result<Vec<String>, PyErrorValue>` | the three computed fields of `HomeAssistantAdapterCommonSettings` in whole: `[]` in documentation mode and where `get_adapter()` or the adapter call raises, `TypeError` for a provider that is no `HomeAssistantAdapter` | `WAITING (eos-adapter)` |

`Classes::new` takes them together as `Seams`. The stand-ins of the tests answer as the
recording: the case `initialized_homeassistant` records the three Home Assistant computed
fields against the real adapter with the configuration, energy management and adapter
initialized in a child process (temporary `HOME`, no settings source, the resolver
stand-in, `requests.get` and the solution and plan replaced): no runtime state (`[]`
three times), a runtime state (entity states without `sensor.eos_` ones, sorted;
`sensor.eos_` and each solution column; `sensor.eos_` and each plan resource; three
different lists), and a provider `HomeAssistant` that is no `HomeAssistantAdapter` (the
`TypeError` from each field); `ScenarioHomeAssistant` answers each, so a field wired to
another callback fails `home_assistant_computed_fields_per_runtime_state`.

**Rules that are not obvious from the source**, each with the case that fails without it
(a deliberate change of the port and the test that then failed):

| Rule | Case |
|---|---|
| An enum default stays the member (`EnergyChartsBiddingZones.DE_LU`): defaults are not validated, so `use_enum_values` does not apply; `repr` shows `<EnergyChartsBiddingZones.DE_LU: 'DE-LU'>`, `model_dump` the member, and a validated input is the str value. | `price/dump`, `validate`, `assign`, `describe`, `validate_field` (the default as the value `"DE-LU"` fails these five; `validate_field` through the field `energycharts` of `ElecPriceCommonSettings` validated alone from `{}` and `{"a": 1}`, Python and JSON, calls 674 to 677, which hold the nested default) |
| `Optional[Union[str, Path]]` is `Union[str, Path, None]`; the smart union keeps a str a str (also bytes, which lax str takes), a `Path` a `Path`; the validator then makes a `Path`. | `price/validate` ("path bytes", "path object ..."), `describe` (str and `Path` swapped fails `describe`, `validate`, `validate_field`) |
| The import file validators: `Path(value)` normalizes (`/etc/passwd/` and `/etc/./passwd` are `/etc/passwd`, `//etc//passwd` keeps its two leading slashes, `..` stays, `""` is `.`), `resolve()` is called for its errors only (`realpath(strict=False)`: every `OSError` ignored, a NUL byte raises `ValueError: lstat: embedded null character in path`, a `value_error`), `is_file()` ignores not found, not a folder, bad descriptor and link loops and raises every other `OSError` out of the validation (`PermissionError` of `/root/x`, `OSError: [Errno 36] File name too long`); the message shows the normalized path. One function, `base::import_file_path`, for the validators of all six import models, which have three names in the reference (`validate_import_file_path` of the electricity price, fee, weather and PV import settings, `validate_feedintariffimport_file_path`, `validate_loadimport_file_path`). | `price/validate` ("path ..."; dropping `resolve()` fails it, `exists()` for `is_file()` fails `validate`, `validate_field` and `assign`, the message of the original value fails the same three) |
| `realpath` asks `os.getcwd()` for a relative path only: an absolute path never reads the working folder. | not pinned by a case (a removed working folder) |
| The provider validators compare with `==` (case and white space count) and name the ids in the message as the Python list (`['ElecPriceAkkudoktor', ...]`); `None` passes. | `price/validate` ("provider lower", "provider padded"; a case-insensitive comparison fails it; a changed message fails `validate` and `validate_field`) |
| `providers` is a computed field (`-> list[str]`, its docstring the description): it is in `repr`, in the dumps unless `include_computed_fields=False` and an explicit `exclude_computed_fields=False` wins; assigning to it raises `AttributeError` ("property 'providers' of ... has no setter"), and an input key `providers` is an ignored extra. | `price/dump`, `assign` ("providers=['x']"), `validate` ("computed given"), `describe` (another docstring fails `describe`) |
| A nested settings field has the class as `default_factory`: `Class()` validates an empty input; `exclude_defaults` compares the dumped value with a new instance. | `price/dump`, `describe` (a changed default fails all but `provider_ids`) |
| Secrets are plain `Optional[str]` (`ElecPriceTibberCommonSettings.access_token`) or `str` (`LoadVrmCommonSettings.token`, default `"your-token"`), no `SecretStr`: `repr` and every dump show them. The masking of the REST layer is another package. | `price/dump` ("ElecPriceTibberCommonSettings #8"), `loadweather/dump` ("LoadVrmCommonSettings #4"; `token` as `Optional[str]` fails `describe`, `validate`, `validate_field`) |
| `FeedInTariffCommonSettings` declares no field for `FeedInTariffAkkudoktorCommonSettings` and `FeedInTariffTibberCommonSettings`: an input key `akkudoktor` is an ignored extra. | `price/validate` ("akkudoktor extra") |
| `LoadAkkudoktorCommonSettings.loadakkudoktor_year_energy_kwh` is `Optional[float]` with the int example `40421`: lax float makes every accepted input a float (`40421` is `40421.0`, `True` is `1.0`), takes `"3500"`, `" 3500 "`, `"nan"`, `"-Infinity"` and negative values, refuses `"3500,5"` (`float_parsing`); `10**400` is a `float_type` error as Python input and `inf` as JSON input. | `loadweather/validate` ("energy ..."; `Optional[int]` fails all five tests) |
| A subclass that redeclares a field with a bare default (`backend: Literal[...] = "local"`, `calibration_enabled: bool = False` of `PVForecastAdaptiveAkkudoktorCommonSettings`) drops the `json_schema_extra` of the base; the field keeps its place among the base's fields, the subclass's own fields follow, the base's validators run first (`validate_calibration_bounds`, then `validate_adaptive`). | `pv/describe` (the base's description on `backend` fails it; `validate_calibration_bounds` skipped fails `validate`, `validate_field`, `assign`) |
| `validate_adaptive` adds the regional model by assignment, `self.weather_models = [...]`: with `validate_assignment` that validates the list, runs both model validators again and adds `weather_models` to the fields set, also of a default instance (`PVForecastAdaptiveAkkudoktorCommonSettings()` has `{'weather_models'}` set, `exclude_unset` keeps it). `["icon_d2"]` gets `"icon_seamless"` appended in place (no validation, the fields set unchanged). | `pv/dump`, `validate`, `assign`, `describe` (writing the list without the assignment fails all five; the append dropped fails `validate`, `validate_field`, `assign`) |
| `normalize_akkudoktor_settings`, the before validator of `PVForecastCommonSettings`: a non-dict passes as it is; `provider_settings.PVForecastAkkudoktorLocal` set to `None` counts as absent; a migration (legacy settings or `provider: "PVForecastAkkudoktorLocal"`) refuses legacy settings and an `akkudoktor` that are not a dict, also an `akkudoktor` instance (`value_error` at `()`); only where the legacy provider is selected (`provider: "PVForecastAkkudoktorLocal"`) the provider becomes `PVForecastAkkudoktor` and `backend` `"local"` unless `akkudoktor` sets it, while legacy settings alone leave the provider as given and copy their `backend` to `akkudoktor` (`provider_settings.PVForecastAkkudoktorLocal.backend = "local"` alone gives provider `None` and backend `"local"`): `backend` is the default `"remote"` only where neither `akkudoktor` nor the legacy settings give one and the legacy provider is not selected; `provider_settings` loses the legacy entry and goes when empty. | `pv/validate` ("legacy ...", "current backend remote"; `None` as legacy settings fails it, `backend` not set fails `validate` and `dump`); `pv/normalize`, the function called directly with other provider entries next to the legacy one (the validation ignores a `provider_settings` left in place; removing another key than the legacy one fails `migration_of_legacy_pv_settings_called_directly`) |
| The computed plane lists (`planes_peakpower`, `planes_azimuth`, `planes_tilt`, `planes_userhorizon`, `planes_inverter_paco`) put `5000.0`, `180.0`, `30.0`, `[0.0, 0.0]`, `25000.0` for `None` and `float()` of the value otherwise (the user horizon list as it is): `inverter_paco` is an unbounded `Optional[int]`, and an int beyond the floats raises `OverflowError: int too large to convert to float` out of `repr` and every dump that holds the computed fields (the default); a dump with `include_computed_fields=False` or `exclude_computed_fields=True` succeeds (the instance validates). | `pv/validate`, `dump` ("planes paco huge"; saturating to infinity fails both) |
| `validate_resolution` and `validate_transposition_model` print the value with `str()` and `TRANSPOSITION_MODELS` as the tuple `('isotropic', ..., 'perez')`; `validate_mountingplace` and `validate_pvtechchoice` print `Invalid <field>: <value>` and let `None` pass. `str()` of an int past 4300 digits (the sign not counted) raises `ValueError: Exceeds the limit (4300 digits) for integer string conversion; ...`, which leaves `validate_resolution` in place of its message, a `value_error` with that text (10**4299 is still printed). | `pv/validate`, `validate_field` (a list display fails both; a quoted value fails them and `assign`); `pv/validate_power`, `assign_power` (local and adaptive model, the int built from its exponent; the infallible `repr` fails both) |
| `PVForecastPlaneSetting.validate_list_length` checks the learning keys (a guard key needs `learning_guard_max` and the reverse; not both a curtailment key and a guard; `measurement_key`, when not empty, differs from both) before the orientation (`trackingtype == 2` needs `surface_azimuth`, any other `surface_tilt` and `surface_azimuth`). | `pv/validate` ("measurement ..."; a changed check fails it) |
| `ConfigDict(extra="forbid")` of the presence models merges into the configuration of `PydanticBaseModel` (`frozen=True` too for `PresenceAbsence`): an unknown key is `extra_forbidden`; setting an unknown attribute (`PresenceCommonSettings().x = 1`) raises the `ValidationError` of type `no_such_attribute` (`Object has no attribute 'x'`), a subclass of `ValueError`. | `prediction/validate`, `describe` (`extra="ignore"` fails both) |
| `PresenceCommonSettings.validate_bindings`: area ids match `[A-Za-z0-9][A-Za-z0-9_-]*` in full (ASCII only: `"\u0661"`, `"ä"`, `"a\n"` and `""` are refused), a measurement key differs from its `str.strip()` (`eos_time::pystr::strip`: also `\x1c` to `\x1f`, not U+200B), a provider needs at least one zone; the checks run in this order and only after every field validated. | `prediction/validate` ("zone ..."; `_` allowed first fails it, `str::trim` fails it, the provider check dropped fails `validate`, `validate_field`, `assign`) |
| `Field(strict=True)` ints of `PresenceCommonSettings` refuse `"56"`, `56.0` and `True`, from JSON too. | `prediction/validate` ("strict ..."; lax fails all but `dump`) |
| `HouseholdSettings.validate_topology`: duplicate keys or branches first, then the roles without `ev` and `device` must hold the required ones (`site` for `direct`, `grid` otherwise, `inverter` too for `hybrid_ac`) and no other than the allowed (`site`; `grid`, `pv`, `battery`; `grid`, `inverter`, `pv`). Both household models are plain `BaseModel`s with `extra="forbid"` (no `_uuid`, pydantic's own dumps: compact `model_dump_json`) and without `validate_assignment`: an instance changed by assignment and validated again (`model_validate(instance)` runs the after validators on it as it is) holds any value, so both validators read the actual values with Python's semantics: `inputs` iterated as `iter()` does (`TypeError: 'NoneType' object is not iterable`, the characters of a str, the ints of bytes, the members of a set, the keys of a dict, the items of an iterable of another package (`ExtObject::sequence_items`, `Samples`), the `(name, value)` tuples of a model: the `__dict__` without names that start with `_`, then the extras), `item.key` as `getattr` (`AttributeError: 'dict' object has no attribute 'key'`), `set()` and the set comprehension of the roles add each value as they read it (`PySet`: `TypeError: unhashable type: 'list'` of the first role before an input without role is read; `1` and `True` are one member; `==` is called only on members of the same hash, the member first, and its exception propagates, a `ValueError` as `value_error`), the hash of a value is computed without recursion (`py_hash_of`: 15,000 and 30,000 nested one-tuples) and an EOS model has the hash of its `_uuid` (`PydanticBaseModel.__hash__`, also in a tuple; the two household models have none), the topology lookup raises `KeyError` with the `repr` (`'other'`, also of an unhashable value the `TypeError`; where `repr` raises, past 4300 digits or nested past the recursion limit, the `KeyError` stays and its message holds the exception of `repr` after `UNFORMATTED_ARGUMENT`, since Python raises only from `str()` of it), and `MeasurementCommonSettings` names the key with its `repr` (`Unknown household measurement key: 17`; the `ValueError` of `repr` past 4300 digits is a `value_error`, the `RecursionError` of a deep tuple propagates). | `measurement/validate` ("direct with grid", "hybrid without inverter", "duplicate branch", "reused ..."; the branch check dropped fails it, `inverter` not required fails it, `extra="ignore"` fails `describe`, `validate`, `validate_field`; no hash check, `ValueError` for the `KeyError`, a dict read as a model each fail `validate`, the key as `''` fails `validate`, `assign`; the EOS model hash dropped, the extension items or the underscore filter dropped, the roles hashed after all are read, `==` that swallows its exception, and the bytes, set or dict key iteration dropped each fail `validate`); `measurement/unformatted` (`10**4400`, in a one-tuple, 1 in 10,000 one-tuples; the `ValueError` of `repr` propagated or the `KeyError` lost fail it); `household_operations.rs` (built at run time: 15,000 and 30,000 nested tuples on a 2 MiB thread, which the recursive `unhashable_type` aborts; objects of one hash whose `==` raises and of two hashes, which are never compared) |
| `MeasurementChannelSettings.validate_semantics` checks in this order: temperature and presence need their unit and no integration field; power needs `W`/`kW`, then `integration_method` and `max_gap_seconds`; energy needs `Wh`/`kWh` and no `integration_method`; interval energy needs `interval_seconds` and `timestamp_reference` and no `max_gap_seconds`; others no interval metadata. The strict ints refuse `"60"`, `60.0`, `True` and `0`. | `measurement/validate` ("power ...", "meter ...", "interval ..."; power without the gap check fails it) |
| `MeasurementCommonSettings.validate_channels`, per channel in dict order: a key that is empty, differs from its `str.strip()` (`\x1f` too), starts with `_`, is a record attribute or field (the seam, asked only after the earlier tests, so `"config"` raises its `RuntimeError` out of the validation) or is `sample_quality` is refused with its `repr`; a key in a `*_emr_keys` list must be `cumulative_energy` in `kWh`; then every household input key must be in `keys`. `keys` is the sorted set of the channel keys and the items of the truthy `*_keys` fields (code point order). | `measurement/validate`, `dump` ("channel key ...", "legacy ...", "household ..."; `str::trim` fails `validate`, the seam not asked fails `validate`, `validate_field`, reversed `keys` fails `validate`, `dump`, `Wh` accepted fails `validate`) |
| The Home Assistant prefix validators name the field kind ("optimization solution", "instruction") and the first id without the prefix `sensor.eos_` (case counts); `None` passes. | `adapter/validate` ("solution ...", "instruction ..."; "device instruction" fails `validate`, `validate_field`; another message fails `validate`, `validate_field`, `assign`) |
| `validate_ip_or_hostname` (before validator of `NodeREDAdapterCommonSettings.host`, for every `str`, a member of a str enum too (`EnergyChartsBiddingZones.AT` reaches the resolver), checked by its str and shown in the messages as `f"{value}"` formats it: a member of a `(str, Enum)` class as `OutOfRangeBehavior.CLAMP_TO_NEAREST`, of a `StrEnum` as its value; `None` passes, bytes are a str only after it): an `ipaddress.ip_address` passes (IPv4: four octets of one to three ASCII digits, at most 255, no leading zero, no `/`; IPv6: a non-empty scope id without `%` after `%`, at most nine `:`, one `::`, an IPv4 tail as two hextets, hextets of one to four hex digits); else more than 253 characters or no RFC 1123 name is `Not a valid hostname: <value>`; the pattern under `re.IGNORECASE` takes ASCII letters, `-`, every Unicode decimal digit and `İ`, `ı`, `ſ`, `K` (Kelvin), labels of 1 to 63, no `-` at either end, an optional final `.`; a name the resolver does not know raises its `socket.gaierror` out of the validation. The IPv6 limit of 45 characters is not observable: no valid address is longer. | `adapter/validate` ("host ...", "host str enum", `OutOfRangeBehavior.CLAMP_TO_NEAREST`, `NodeREDHost.BAD` and `.LOCAL`, and their assignments; only `Value::Str` checked fails `validate`, `assign`; the str in the message fails both; leading zeros, an empty scope id, ASCII digits only or the four case folds dropped each fail it; the `gaierror` as `value_error` fails `validate`, `validate_field`, `assign`; the length limit dropped fails nothing) |
| `validate_server_port`: `None` passes, else `1024 <= port <= 49151`. | `adapter/validate` ("port top"; an open upper end fails it) |
| `AdapterCommonSettings.validate_provider` names the whole list (`Provider '['HomeAssistant', 'HA']' is not a valid adapter provider: ['HomeAssistant', 'NodeRED'].`), not the unknown id; `None` passes. | `adapter/validate` ("provider unknown"; the unknown id fails `validate`, `validate_field`, `assign`) |
| The field order is the class order (dumps, `repr`, errors). | `price/describe` (two fields swapped fails it) |

**Waiting for dates** (`DATE_FIELDS_WAITING`, `// DATE FIELDS WAITING` at each place): the
fields typed with dates, times and time windows, and their validators, are not declared:
the `ValueTimeWindowSequence` fields (`config/configabc.py`, the class itself `WAITING
(eos-commonsettings)`) `ElecPriceFixedCommonSettings.elecprice_marketprice_amt_kwh`,
`ElecFeeFixedCommonSettings.consumption_amt_kwh`, `consumption_percent_amt`,
`feedin_amt_kwh`, `feedin_percent_amt`, `FeedInTariffFixedCommonSettings.feed_in_tariff_amt_kwh`;
`PresenceZoneSettings.ignore_windows` (`list[tuple[str, str]]` of clock times, with its
validator `_valid_windows`, which needs `datetime.time.fromisoformat`, not public in
`eos-time`); `PresenceAbsence.start` and `end` (`datetime`, `WAITING (eos-pydantic-time)`)
with the model validator `validate_period`. `PresenceAbsence` lacks a required field, so no
input validates as in the reference (`DATE_MODELS_WAITING`). The cases hold all of them as
Python has them. The replays skip, with the reason, only what holds a missing field: a
call whose input reaches a waiting field or a dict for `PresenceAbsence` (`input_waits`);
of `validate`, a success whose instance holds an instance of a model that declares a
waiting field (`value_waits`; an instance of the same outer class without one, such as
`PresenceCommonSettings()`, is compared in full); of `validate_field`, a success whose
returned field holds one (the other fields of the instance do not count); of `assign` on
such an instance, the entry `state` and an `error` whose input holds the instance (the
errors of a model validator), the exception, `ok` and the other errors compared; of
`dump`, the `python` or `json` entry whose recorded dump holds a key named as a waiting
field (`exclude_unset` can leave the fixed time windows out, and those dumps are compared;
`exclude_defaults` does not: each of the eight calls on the outer price models keeps a
waiting key in both entries, such as `elecpricefixed.elecprice_marketprice_amt_kwh = {}` of
`ElecPriceCommonSettings`, so these 16 entries are skipped). Exceptions are always
compared; validation errors are compared except the `error` entry of an assignment whose
input holds the waiting instance (the two of `PresenceZoneSettings`). `describe` records
the fields again without the values of their factories and without the waiting fields
(`fields_without_factory_values`), compared for every model; `fields` is skipped for a
model that declares a waiting field or whose factory builds an instance without one, and
only the two validator lists that name a validator that waits
(`PresenceZoneSettings.field_validators`, `PresenceAbsence.model_validators`). The case
`computed` records every computed field on its own (the provider lists of the three outer
price models, whose instances lack the fixed windows, among them): a provider list built
from another kind fails it.

**Limit: identity.** The values of the port have no identity (`eos_pydantic::value`, see
its module docs): a value that Python shares as one object is two values here. One NaN
object reused for two household keys (`a.key = b.key = nan`) is one member of `set(keys)` in
Python, which tests identity before `==`, and raises the duplicate error; the port holds two
`Value::Float(NaN)`, which are not `==`, and accepts the household. Two NaNs made apart
(`float("nan")` twice) pass on both sides. The port follows Python for every other value of
the household checks.

**Waiting for eos-pydantic** (`// WAITING (eos-pydantic)` at each place; no other crate is
changed here):

- ClassVar metadata. `SettingsBaseModel.config` is a ClassVar: `instance.config = x`
  raises AttributeError "'config' is a ClassVar of `<name>` and cannot be set on an
  instance. If you want to set a value on the class, use `<name>.config = value`." on every
  settings model. A `ModelClass` holds no ClassVar, so the port takes `config` as a name
  the model does not declare. Every `*/assign` case records `config = "a"` on each of its
  models, 45 settings models: `replay_assign` skips 44 with the reason `WAITING_CLASSVAR`
  (`PresenceAbsence`, whose input waits for dates, is skipped before as `WAITING_INPUT`) and
  compares the plain household models, which have no ClassVar (`ValueError
  '"HouseholdSettings" object has no field "config"'`).
- Serializer warnings. A dump of an instance whose field holds a value of another type (an
  input `key` set to 17, which `HouseholdInput` does not validate on assignment) writes the
  value and warns `PydanticSerializationUnexpectedValue` in Python; `eos_pydantic::serialize`
  writes the same value and warns nothing. `measurement/dump` holds that household; its
  dumps are compared, the warning is not recorded.

## The singleton registry and the caches (`eos-cache`)

`crates/eos-cache` ports `core/coreabc.py`, `core/cache.py` and `core/cachesettings.py`.
The targets are `parity/targets/corecoreabc.py` (folder `core/coreabc`) and
`parity/targets/corecache.py` (folder `core/cache`).

### Design of the registry (for the crates that build on it)

Python keeps its process state in module globals and class variables; the port keeps it
in one value, `coreabc::Registry`, so that a test is a process of its own:

- **`SingletonMixin`.** `Registry::singleton_new::<T>()` is `__new__`: under the lock it
  returns the one `Arc<Instance<T>>` of the class `T` (a `T: Singleton`, keyed by its
  `TypeId`: a subclass is another type and has its own instance) or makes a blank one
  (`Singleton::blank`, what `object.__new__` gives). `Instance<T>` derefs to `T` and
  carries the `_initialized` mark (`is_initialized`, `mark_initialized`).
  `Instance::mixin_init(base)` is `SingletonMixin.__init__`: `base` (the `__init__` of
  the next class of the MRO) runs only while the mark is not set. A class's own
  `__init__` runs on every construction, as Python calls it every time: the class
  writes its constructor as `singleton_new` followed by its body, guarded or not as in
  the reference (`Database.__init__` is not guarded). `reset_instance::<T>()` drops the
  entry and logs at DEBUG.
- **The accessors.** `get_config`, `get_adapter`, `get_database`, `get_ems`,
  `get_measurement`, `get_prediction` and `get_resource_registry` are
  `Registry::get(Global::..., init)` and `Registry::get_config(ConfigInit)`; they return
  a `Handle` (`Arc<dyn Any + Send + Sync>`), and `get_as::<T>` downcasts it. The crate
  of a class registers its constructor (`Registry::register(Global, Factory)`, a
  `Factory` is `Fn(&Registry) -> PyResult<Handle>`) and, for the configuration, its
  singleton type (`register_config::<T>`), so that a call during `ConfigEOS()` finds
  the instance in setup. No crate below depends on the crates above: they agree on the
  type behind the handle. `ConfigEOS.documentation_mode()` and
  `ConfigEOS._init_config_eos` are state of the registry (`set_documentation_mode`,
  `init_config_eos`); `StartMixin.ems_start_datetime` calls a function the EMS crate
  registers (`register_ems_start`).
- **The current registry.** Free functions of the same names act on
  `coreabc::current()`, the registry of the thread (`with_registry` sets it for a
  closure); without one it is the registry of the process. Threads that share state
  share an `Arc<Registry>`.
- **Logging.** What the reference logs goes to the registry (`Registry::log`,
  `take_logs`) as level and message; the cases record loguru's records the same way.
- **Locks held while code of another crate runs.** Each is the reference's, and of the
  same kind (`tests/store_locking.rs`):
  - `CacheFileStore`'s `_store_lock` is an `RLock`: `create` holds it across the path
    hook (`config.cache.path()`) and `get_config` (which may construct the
    configuration), and the thread that holds it can come back into the store (a hook
    reading `current_store()` sees the store without the new record, as Python's `{}`).
    The records are borrowed only while no foreign code runs. `seek(0)` of `create`
    stays under the lock.
  - The per-key lock of a function of the in-memory store (cachebox's
    `threading.Lock`) is held across the function's body: a body that calls its own
    function with the same key on the same thread waits for itself, in Python too.
  - `_key_context_lock` is held across reads of the clock only.
  - `SingletonMixin._lock` (a `threading.Lock`) is held across `Singleton::blank`
    (`object.__new__`, which runs no code of the class): `blank` must not use the
    registry. Constructors (`Factory`), the EMS start, the configuration probe and the
    `Default` of class variables run without a lock of the registry, and a value the
    registry lets go (a class variable that lost the race of two first calls, an
    instance of `reset_instance`, a replaced factory, global or probe) drops after its
    lock is released, as its `Drop` may use the registry.

  The orders of the reference are kept: `delete` computes its cutoff before it waits
  for the lock, `switch_context` reads the clock under the lock, and `get_config`
  publishes the configuration before it clears the setup flag (a race of two statements
  that the test repeats; the other two are forced by threads that wait for each other's
  reads of the clock).

### `coreabc.py`

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `SingletonMixin.__new__` | `Registry::singleton_new::<T>()` | One instance per class, also for a subclass of a singleton class (its own entry); a second construction returns the first object whatever its arguments. | `core/coreabc/singleton/run_singleton_script` "plain: ...", "subclass: an instance of its own" |
| `SingletonMixin.__init__` | `Instance::mixin_init(base)` | Python calls `__init__` on every construction: a guarded `__init__` returns at once, an unguarded one (`Database.__init__`) runs its body every time. `_initialized` is set only after `super().__init__` returned. | "guarded: ...", "unguarded: the body runs every time" |
| `object.__init__(*args)` | `object_init(has_arguments)` | Arguments that reach `object.__init__` raise `TypeError: object.__init__() takes exactly one argument (the instance to initialize)` after `__new__` registered the instance; it stays registered without `_initialized`, and the next construction initializes it. State set before `super().__init__` (`CacheFileStore._store`) is set again by every construction until one succeeds. | "plain: arguments reach object.__init__ ...", "storing: state set again after a failed super().__init__" |
| an `__init__` that raises | the error of the constructor | The instance stays registered and uninitialized; a later construction runs `__init__` again. | "failing: registered, not initialized, ..." |
| `reset_instance` | `Registry::reset_instance::<T>()` | Logs `DEBUG "<name> singleton instance has been reset."` only when there was an instance. | "plain: twice the same object, reset, a new object" |
| `get_<x>(init=False)` | `Registry::get(global, false)` | `RuntimeError("<Name> access before init.")`: `Adapter`, `Config`, `Database`, `EMS`, `Measurement`, `Prediction`, `ResourceRegistry`; not in documentation mode, where the accessor creates the object. A constructor that raises leaves the global unset. | `core/coreabc/accessors/run_accessor_script` "before init, each accessor raises", "documentation mode creates without init", "a failing constructor leaves the global unset" |
| `get_config(init={...})` | `ConfigInit::Dict` | An empty dict is false (`not init`); a dict replaces `ConfigEOS._init_config_eos` as a whole, before `ConfigEOS()` runs, also in documentation mode; once the configuration exists, a later dict changes nothing. | "config init dicts: ...", "config init dict without documentation mode" |
| `get_config()` while `ConfigEOS()` runs | `register_config::<T>` | Returns the instance in setup once it has `_initialized`, else `RuntimeError("Config access before its settings are loaded.")`, whatever `init` is. A setup that raises after `_initialized` leaves the instance initialized and the global unset: the next `get_config(init=True)` returns it without running the setup again. | "the configuration in setup: before and after _initialized", "a constructor that fails during setup of the configuration" |
| `singletons_init()` | `Registry::singletons_init` | Creates the missing globals in the order configuration, adapter, database, EMS, measurement, prediction, resource registry; a call from inside it returns at once; the first error stops it, the globals before it stay. | "singletons_init: the order and what exists", "singletons_init: a recursive call returns, a failure stops it" |
| `StartMixin.ems_start_datetime` | `Registry::ems_start_datetime` | `get_ems()` without init first: `RuntimeError("EMS access before init.")`. | "mixins and ems_start_datetime" |

Deliberate changes and the case that failed: an empty init dict taken as true; adapter and
database swapped in `singletons_init`; `_initialized` set before `base` runs; documentation
mode ignored; the init dict not stored; the configuration in setup returned before
`_initialized`; no log line of `reset_instance` (each fails
`core/coreabc/accessors/run_accessor_script` or `.../singleton/run_singleton_script`);
the recursion guard of `singletons_init` dropped (the replay overflows its stack).

Threads: `SingletonMixin._lock` guards the creation of an instance and its reset, as in
Python; the accessors take no lock in Python, and two threads that create one global at
once both run its constructor (each then stores its handle: the later one wins). The
port keeps that. One thread per instance is a unit test (`threads_share_one_instance`).
Not ported: `__init__` arguments other than the ones a crate's constructor takes (Rust
types state the arguments; the `TypeError` of `object.__init__` is `object_init`).

### The in-memory store (`cache.py`, `cachebox` 6.2.11)

`CacheEnergyManagementStore` is a singleton of the registry without state of its own:
its class variables (`cache`, `last_event`, `last_key`, `last_value`, `hit_count`,
`miss_count`, `generation`) are `cache::StoreVars`, a class-variable entry of the
registry (`Registry::class_vars`), so they survive `reset_instance` as in Python. The
cache is `cachebox::LruCache` over `eos_pydantic::value::Value` keys and values. A
decorated function is `cache_energy_management(registry, qualname) -> CachedFunction`;
a call is `CachedFunction::call(registry, args, kwargs, body)`, where `body` is the
function itself. Objects whose identity is part of a key (the function, `self` of a
method, cachebox's `_KWDS_MARK`) are `cachebox::PyObject`: equal only to themselves,
hashed by a number of their own.

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `cachebox.make_key(func, *args, **kwargs)` | `cachebox::make_key` | The key is `(func, *args)`, with keywords `(func, *args, _KWDS_MARK, k1, v1, ...)` in call order: `f(1, a=1)` and `f(1, "a", 1)`, `f(1)` and `f(x=1)`, `a=1, b=2` and `b=2, a=1` are different keys. `1`, `1.0` and `True` are one key, so are `0`, `-0.0` and `False`, `2**53` and `9007199254740992.0`; `None` is a key. | `core/cache/memory/run_memory_script` "same keys: ...", "keyword arguments: ..." |
| unhashable arguments | `TypeError` | `TypeError: unhashable type: 'list'` (`dict`, ...) at the first lookup, before the function runs; also inside a tuple and as a keyword value. | "unhashable arguments raise before the function runs" |
| NaN arguments | `PyObject` stand-in in the test | A new NaN object misses, the same object hits (tuples compare by identity first). The port's `Value::Float` has no identity: a NaN float is a new object in every call and always misses (`float_nan_is_a_new_object_every_time`); a Rust caller who needs the hit keeps the key object. cachebox retires the per-key lock with `locks.pop(key, None)`, which finds the key by identity; the port retires the lock it made by `Arc` identity, so ten fresh NaNs leave no lock (`key_locks()`, `len(locks)` of the wrapper; test `fresh_float_nans_leave_no_locks` with real `Value::Float` NaNs). | "NaN: a new object misses, the same object hits", "fresh NaNs: every call misses, and no per-key lock stays behind" |
| a function that raises | the error of `body` | Nothing is stored and no event is counted; the next call runs the function again. | "errors of the function are not stored" |
| `cachebox__ignore=` | keyword `cachebox__ignore` | Removed from the keywords first; if true (`1`, `True`) the function runs without the store and no event is counted; if false (`0`, `False`) the call is cached as without it. | "cachebox__ignore bypasses the store" |
| methods | `PyObject` for `self` | Two methods on one instance, or one method on two instances, are different keys: the key starts with the undecorated function. | "methods: the function and self are part of the key" |
| `LRUCache(maxsize=100)` | `LruCache::new(100)` | Every lookup (`[]`, `get`, `in`, the lookup of a call) and every write moves the key to the back; a new key into a full cache drops the least recently used one. A write of an existing key stores the *new* key object (`1.0` after `1`), unlike a `dict`. | "LRU order: 600 calls over 150 keys, 100 entries", "item access: ..." |
| `store[key]`, `store[key] = v`, `len`, `repr` | `getitem`, `setitem`, `len`, `repr` | A missing key raises `KeyError` whose text is `repr(key)`; `repr` is `cachebox._core.LRUCache[maxsize=100]({k:v, ...})` in access order, without a space after the colon. | "item access: ..." |
| `store.clear()` | `CacheEnergyManagementStore::clear` | Empties the cache, adds 1 to `generation` and sets `last_event`, `last_key`, `last_value` to `None` and both counters to 0. | "clear: counters, last values and the generation" |
| `cache_energy_management_store_callback` | `store_callback` | Every hit and miss sets `last_event` (`EVENT_MISS = 1`, `EVENT_HIT = 2`), `last_key` and `last_value` and counts it. | every call |
| decoration | `cache_energy_management` | Creates the store (`CacheEnergyManagementStore().cache`). `reset_instance` drops the instance and keeps the class variables; the next construction is a new object. | "the singleton: reset keeps the class variables" |

Deliberate changes and the case that failed (`core/cache/memory/run_memory_script`
unless named): a written key keeps its first key object; the newest entry evicted instead
of the oldest; a lookup that does not move the key; a write that does not move the key;
no `_KWDS_MARK`; `cachebox__ignore=0` taken as true; the function left out of the key;
`clear()` without resetting `miss_count`; `KeyError` raised as `ValueError`; `last_key`
set only on a miss; no pending error for the threads that waited
(`concurrent_misses_share_the_error`); no second lookup under the key's lock
(`concurrent_misses_run_the_body_once`).

Threads: cachebox's `cached` takes a lock per key (`_Lock` with a count of waiters)
around the second lookup and the call; threads that waited for a failing call raise its
error (`pending_errors`) without calling the function, the lock is dropped when no thread
waits. The port does the same (`concurrent_misses_*`, timing-based with 6 threads and a
300 ms body). The GIL, which makes every operation of the `LRUCache` and of the class
variables atomic, is the mutex of `StoreVars`; the callback runs after the key's lock is
released, as in cachebox.

Not ported or not proven: the shallow copy of a `list`, `dict` or `set` that cachebox
returns on a hit (`postprocess_copy_mutables`) has nothing to protect in the port, whose
values are not shared mutable objects. `make_key`'s fast path (a single `int` or `str`
without keywords is the key itself) is ported but not recorded: through
`cache_energy_management` the function is always the first argument.

### The file store (`CacheFileStore`, `cache_clear`, `cache_load`, `cache_save`)

`filestore::CacheFileStore` is a singleton of the registry whose `_store` is its own (a
new instance after `reset_instance` starts empty) behind a mutex for `_store_lock`; the
reentrant calls of the reference (`set` calls `delete`, `save_store` calls
`current_store`) are internal functions on the locked records. Its folder comes
**through the registry**: the crate of the configuration registers
`config.cache.path()` with `filestore::register_cache_path(registry, hook)`; the store
calls `get_config()` and the hook. `tempfile.tempdir` is `filestore::set_tempdir`.
The file objects are `pyfile::PyFile` (`NamedTemporaryFile`, `open`, `BytesIO`,
`StringIO`), shared as `Arc<PyFile>` like the objects of the reference. Errors are
`eos_coremodel::error::PyError` (any class name, `Unported` for what is not ported).

What a file written by one is to the other: the key of a file is the same
(`sha256(key + validity)`, the validity being `Duration.in_words()` for a ttl and
`to_datetime(until, as_string="UTC")` otherwise), and `cachefilestore.json` is the same
JSON (`json.dumps(..., indent=4)`, paths as `str`, `until_datetime` in the local zone,
`ttl_duration` in seconds). The port finds a Python-written store and its files, and the
reverse, as long as the `until_datetime` texts are of the form the store writes (see
below) and the file contents are readable by the other side (pickles: see
`cache_in_file`).

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `_until_datetime_by_options` | `CacheFileStore::until_by_options` | `until_datetime` before `with_ttl` before `until_date`, each only if truthy (`0`, `""` fall through); without them the end of today. A ttl reads the clock (`to_datetime() + ttl`), a string ttl (`"2 hours"`) twice (pendulum's `Interval` from now). | `core/cache/files/run_file_script` "validity options and their precedence; ..." |
| `_generate_cache_file_key` | `file_key` | Two ttls of the same words are one key whatever their start: `create` returns an expired entry of that key. | "ttl: create keeps an expired entry, set replaces it" |
| `_search` | `search` | Records in insertion order; the first that passes the filter (`until ==`, `at <=`, `before >`, `at` = end of today without filters) and whose regenerated key matches wins. With `ttl_duration` given, its value only shows in the log: every record valid now is a candidate, ttl or not, and `until`/`at`/`before` that are truthy raise `NotImplementedError(...)`. Every candidate is logged at DEBUG with `(seek(0), read()[:10])`: the file returned by `get` is at its end, a write-only file (`w`, `wb`) or a closed one raises from the search (`UnsupportedOperation: not readable` / `read`, `ValueError: I/O operation on closed file.`), also for another key. | "create and get: ...", "validity options ...", "text and binary modes, the search log reads the file" |
| `create` | `create` | The file of the key if there is one (at position 0), else `NamedTemporaryFile(mode, delete, suffix, dir=<store folder>)`: `tmp` + 8 of `[a-z0-9_]` + suffix, `0o600`, `O_EXCL`; the mode is checked before a file exists (`invalid mode: 'q'`, `can't have text and binary mode at once`, `must have exactly one of create/read/write/append mode`, `Must have exactly one ... and at most one plus`). `file.mode` is the mode as given for text, `FileIO`'s for binary (`wb+` shows `rb+`). | "create and get: ...", "text and binary modes, ..." |
| `set` | `set` | `Key already in store: `<key>`.` unless the existing entry has a ttl and is expired; then `delete(key=<hashed key>)`, which never finds it: the old file stays on disk, open, and the record is replaced. | "ttl: create keeps an expired entry, set replaces it" |
| `delete` | `delete` | Valid before tomorrow by default. With `until_date` or `until_datetime` it always raises `ValueError: Unsupported date input type: <class 'tuple'>` (the reference passes the tuple of `_until_datetime_by_options` on), after reading the clock. A deleted file is closed, then removed if `os.path.exists`; an in-memory file only leaves the store (WARNING). | "delete: by key, by before_datetime, until (raises), in-memory and gone files" |
| `clear` | `clear` | Before the start of today by default, `compare_datetimes(...).lt`; `clear_all` also empties the `key_context_hold` states and reads no clock. Files that are gone: DEBUG `... was already deleted.`; `delete=True` files are gone after their close. | "clear: before the start of today, before a date, everything" |
| the finalizer of a file object | `Drop for PyFile` | The last reference (`Arc<PyFile>`) going, also with the store at `reset_instance`, calls `close()` once with its errors ignored: what is buffered is written, and a `NamedTemporaryFile(delete=True)` file is removed (one removed already is fine). | "the last reference to a file object closes it; delete=True removes the file" |
| `current_store` | `current_store` | An in-memory file raises `AttributeError: '_io.BytesIO' object has no attribute 'mode'`, and so does `save_store`. | "ttl: ...", "text and binary modes, ..." |
| `save_store`, `load_store` | `save_store`, `load_store` | Without a folder: ERROR `Path for cache files missing. Please configure!` and `{}`. `load_store` keeps entries whose key is in the store, reads the file as UTF-8 with universal newlines (positions of `JSONDecodeError` count `\r\n` as one), and on any error of reading or parsing logs ERROR `Error loading cache file store: <e>\nDeleting the store file <path>.` and removes it. A record of `None` is skipped; one it cannot open logs WARNING `Can not open cache file '<str(cache_file)>': <e>` (`None`, a missing `mode`, a `mode` of `None`, a missing file, a folder); records of other shapes raise (`'list' object has no attribute 'items'`, `'int' object is not subscriptable`, `string indices must be integers, not 'str'`, `KeyError: 'cache_file'` from the `except` clause, `KeyError: 'ttl_duration'`, `could not convert string to float: 'abc'`). Duplicate keys: the last one. A folder as the store file: `IsADirectoryError` from both. | "save and load: ...", "load errors: ..." |
| folders | `pyfile::mkdir_parents`, `path_exists` | `mkdir(parents=True, exist_ok=True)` without recursion; an existing file in the way: `NotADirectoryError` with the folder below it; a folder without write permission: `PermissionError` with the temporary name. `Path.exists` raises for errors other than `ENOENT`, `ENOTDIR`, `EBADF`, `ELOOP`; `os.path.exists` never. | "no store path: the temporary folder of the system; errors of the folder" |
| no configuration | `get_config()` raises | Logged as for a missing path; files go to `tempfile.gettempdir()`. | "no configuration: get_config() raises" |
| file objects | `pyfile::PyFile`: `seek`, `tell`, `read`, `write`, `truncate`, `flush`, `close`, `closed`, `name`, `mode` | The interface is the one EOS uses of a cache file plus `tell`, `flush` and the general `truncate(size)` (added so a caller can do what a Python file allows, `truncate()` at the position included); `read` reads the rest only, `seek` counts from the start only (`whence` 0), as no EOS caller does more. Offsets are Python ints in `i128`, which holds every value whose result differs. `seek` past the end and an empty write leave the contents as they are; a write past the end pads with zeros. In-memory files convert the argument before they check that they are open (`OverflowError: Python int too large to convert to C ssize_t` / `cannot fit 'int' into an index-sized integer` beyond 64 bits), files on disk check first (`seek of closed file`, then `ValueError: cannot fit 'int' into an offset-sized integer`; `truncate` `OverflowError: Python int too large to convert to C long`, after the buffers are written). The `OSError` of a call on the descriptor carries no file name (`[Errno 22] Invalid argument` for a negative offset or size). Closed messages per class: `BytesIO` and text files `I/O operation on closed file.`, `StringIO` without the stop (and its `flush` never raises), binary files `seek of closed file`, `read of closed file`, `write to closed file`, `truncate of closed file`, `flush of closed file` (a read-only one `I/O operation on closed file.`), `tell` `I/O operation on closed file`; `read` of a write-only and `write` of a read-only binary file raise `UnsupportedOperation` also when closed; `truncate` of a read-only file `UnsupportedOperation: truncate`. A `BytesIO` grows to the end plus one byte: an end past 2**63 - 1 raises `OverflowError: new buffer size too large`, and a buffer it owns that cannot grow is freed, which closes the file (`SystemError: Objects/bytesobject.c:3170: bad argument to internal function` at 2**63 - 1, `MemoryError` below); a new empty `BytesIO` shares `b""` until its first write and stays open (`Negative size passed to PyBytes_FromStringAndSize`, `byte string is too large` within 33 bytes of the limit, `MemoryError`). A `StringIO` raises `new position too large` past 2**63 - 1, `new buffer size too large` from an end of 2**62 - 2, `MemoryError` below, and stays open. A size no allocator grants is refused with `try_reserve`, never by an abort. A text file seeks to a cookie below 2**64 (a byte position; one from 2**63 is a negative `off_t`, `[Errno 22]`). | "file offsets: past the end, empty writes, beyond 2**63; tell, flush, truncate", "closed file objects: the message of each operation, backend and mode", "in-memory writes far past the end: Python's errors at each boundary" |
| write buffers | `pyfile::DiskFile` | A text file collects 8192 bytes before they go to the `BufferedRandom`, which holds less than `st_blksize` bytes: a write that does not fit flushes it, and a write of `st_blksize` bytes or more goes to the disk at once (`>=`: 4096 bytes on a fresh file are on the disk, 4095 and then 1 stay in the buffer); `seek`, `read`, `truncate`, `flush`, `close` and a text `tell` write both; a binary `tell` counts the buffer. Another reader of the path (the disk, a `load_store` of a new store) sees only what was written. The cases need `st_blksize` 4096 and the permission case an unprivileged user: the recorder refuses another host and the replay skips those calls with the reason (`host_differs`). | "write buffers: what reaches the disk before a flush", "write buffers at the block size: a write of a full block goes to the disk", "save and load: ..." |

Deliberate changes and the case that failed (`core/cache/files/run_file_script`): the ttl
key built from the end date; `until_datetime` taking no precedence; the default `at` now
instead of the end of today; `at <` instead of `<=`; `delete` with `until_datetime`
that does not raise; `clear` before now instead of the start of today; `set` that
raises for an expired ttl; `load_store` that replaces entries in the store; no
universal newlines in `load_store`; `wb+` shown as `wb+`; text read without universal
newlines; `create` without `seek(0)`; unbuffered binary writes; text pending bytes
flushed at 32 KiB; no log of the missing path; `mkdir` without the `is_dir` check;
`os.path.exists` skipped in `clear`; `read()[:11]` in the log.

Threads: `_store_lock` is the mutex of the records; the lookup and the creation of a
file are one critical section, as in Python (`threads_create_one_file`). The clock and
the files are read under it as in the reference.

Not ported or not proven:
- `until_datetime` of `cachefilestore.json` in another form than
  `YYYY-MM-DDTHH:MM:SS[.ffffff]` with `Z` or `±HH:MM`: `Unported`, marked `DATE FIELDS
  WAITING`. In that form a record is validated before it enters the store, as
  `CacheFileRecord(...)` validates it: a date or time that does not exist (`2024-02-31`,
  `24:00:00`, `23:60`, `23:59:60`, year 0) and a positive offset past 24 hours (`+25:00`,
  `+24:01`, `+23:99`) raise pydantic's `ValidationError` with pendulum's `Unable to parse
  string [...]`; pendulum takes minutes of an offset up to 99 and any negative offset
  (`+00:99`, `-99:99`), which enter the store, and `current_store` then raises
  `datetime`'s `offset must be a timedelta strictly between ...` for one of a day or
  more. A falsy `ttl_duration` other than `null` raises `Assertion failed, ` of
  `Duration._validate` (`false`, `0`, `0.0`, `[]`, `{}`) or `value is not a valid
  duration` (`""`). `float(ttl)` of a big int is correctly rounded (`int too large to
  convert to float` past the largest float), and `to_duration` of it raises
  `days=...; must have magnitude <= 999999999` or `Python int too large to convert to C
  int` as Python does. Case "stored records are validated before they enter the store:
  dates, offsets, ttls". `CacheFileRecord` is a struct (its base `PydanticBaseModel` is
  `// WAITING (configabc)`); the record is never dumped.
- A number as `cache_file` in `cachefilestore.json`: Python opens that file descriptor;
  the port logs the warning with `Unported` as the reason.
- A ttl of zero length (`with_ttl="0 seconds"`): `current_store` returns the `Duration`
  object in Python, which `save_store` cannot write; the port raises `Unported`.
- A cache file name that is not UTF-8 in `current_store`: `Unported` (Python writes the
  surrogate escapes); in texts such bytes are shown as `\udcXX`.
- `seek` of a text file to a cookie from 2**64 (it carries decoder state: `Unported`),
  `seek` with `whence`, `read(size)`, `readline` and the other methods of `io` no caller
  uses, file objects other than those four kinds, Windows. Arguments of another type
  than `int` (Python's `TypeError`) cannot be given. A disk `seek` or `truncate` to
  2**63 - 1 is not recorded: whether `lseek` and `ftruncate` take it depends on the file
  system.
- `io.UnsupportedOperation` is a class name of `eos_coremodel::error::PyError`;
  `eos_time::error::Kind` has no such kind (`// WAITING (eos-time)` is not needed while
  the store uses the error of eos-coremodel).
- Log lines of `datetimeutil` (TRACE of `to_datetime`) are not recorded: the recorder
  keeps the records of `akkudoktoreos.core.cache`, as eos-time does not log.

### The code hash and pickle of `cache_in_file` (`digest.rs`, `pickle.rs`)

`_get_func_code_hash(func)` is the MD5 (`digest::Md5`, RFC 1321) of what Python reads of
a function: its `__module__.__qualname__`, `__defaults__`, `__kwdefaults__`, the
contents of its closure cells and its code (`co_code`, `repr(co_names)`, the constants).
Rust has no bytecode, so `digest::func_code_hash` takes an explicit
`FuncDescription` (the recorder writes one for each function). A Rust caller of
`cache_in_file` passes the hash of its own code instead: any text that changes when the
behaviour of the function changes. The keys of Python and Rust functions therefore never
meet, and that is the point: a file that one wrote is never the cache of the other.

`pickle::dumps` and `pickle::loads` are the C pickler of Python 3.13 (`pickle.dump` of a
`wb+` file, protocol 4) for `None`, `bool`, `int`, `float`, `str`, `bytes`, `list`,
`tuple`, `dict`, `set`, `frozenset`. Neither recurses.

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `_get_func_code_hash`, `_update_code_digest`, `_update_value_digest` | `digest::func_code_hash(func, frames)` | Sets as `repr(sorted(map(repr, s)))`, dict keys sorted by `repr`, `'<empty cell>'` for a cell not assigned yet, `repr` of a one-name tuple with its comma. | `core/cache/digest/run_func_code_hash` "plain", "defaults", "nested", "closure", "wrapped", "lambda" |
| the recursion of `_update_value_digest` | `frames`, `RECURSION_LIMIT` | Each tuple, dict and code object is a Python frame; `RecursionError: maximum recursion depth exceeded` when one would be the 1001st frame of the thread. `frames` are the frames active where the reference calls `_get_func_code_hash` (the recorder has ten): with `frames` active, a default of `1000 - frames - 3` tuples around a scalar hashes, one more raises. The port walks with a stack of its own and drops a `CodeValue` without recursion (test `deep_defaults_need_no_stack`, 2 MiB). | `core/cache/digest/run_digest_recursion` "offset -1" to "offset 5" |
| `save_long` | `Pickler::write_int` | `BININT1` 0..=255, `BININT2` to 65535, `BININT` for 32 bits, else `LONG1`/`LONG4` with the redundant sign byte of a negative int dropped. | `core/cache/pickle/run_pickle` "leaves", "int limits", "long ints", "byte boundaries" |
| `save_str`, `save_bytes` | `Pickler::write_data` | `SHORT_*` below 256 bytes; from 64 KiB on outside of frames. | "strs", "bytes", "long bytes and str", "a long str last" |
| the memo | `Pickler::memoize` | Every `str`, `bytes`, non-empty tuple, list, dict, set and frozenset gets a `MEMOIZE`; `()` none. The Rust values have no identity: only the objects CPython keeps once (`""`, one character to U+00FF, `bytes` of at most one byte) get a `BINGET` the second time. A Python value holding one object twice pickles shorter in Python; both load the other's pickle. | "one-character strs share a memo entry", "a shared list", "a shared str", "a shared dict", "a shared tuple" |
| `batch_list_exact`, `batch_dict_exact`, `save_set` | `Pickler::save` | Batches of 1000. A list of one item is `APPEND`, a last batch of one is `MARK item APPENDS`; a dict or set whose size is a multiple of 1000 ends with an empty `MARK SETITEMS` / `MARK ADDITEMS` (the C pickler; `pickle._Pickler` differs). A dict of one item is `SETITEM`, a set of one `MARK item ADDITEMS`. | "list of 999" to "set of 1001", "one item" |
| framing | `Framer` | A frame closes at the start of the first `save` after it holds 64 KiB; one shorter than 4 bytes has no `FRAME` opcode. | "frames of a long list", "frames of a dict", "frames of strs", "a frame of exactly 64 KiB", "a pickle shorter than a frame" |
| `Py_EnterRecursiveCall` | `check_depth` | `RecursionError: maximum recursion depth exceeded while pickling an object` past 10,000 levels of C recursion, every object one and a list or dict two (4999 nested lists and 9999 nested tuples from plain Python code). Python counts the C recursion its caller uses as well (the recorder uses some: the cases stay below and past the limit; the exact limit is the test `deep_pickles_need_no_stack`, measured with `pickle.dump` from a script). | "nested lists below the limit", ..., "nested dicts past the limit" |
| `load` | `pickle::loads` | The opcodes above and `FRAME`, `PROTO` (`unsupported pickle protocol: 6`), `MARK`, `POP` (which pops a mark at the top), `POP_MARK`, `DUP`, `BINPUT`, `LONG_BINPUT`, `MEMOIZE`, `BINGET`, `LONG_BINGET`, `LIST`, `DICT`, `TUPLE`. The messages of `_pickle.c`: `Ran out of input` (`EOFError`, at an opcode), `pickle data was truncated`, `invalid load key, 'x'.` (`'\xNN'` for other bytes, also `'` and `\`), `unpickling stack underflow` / `unexpected MARK found`, `could not find MARK`, `Memo value not found at index 5`, `odd number of items for DICT`/`SETITEMS`, `LONG pickle has negative byte count`, `unhashable type: 'list'`, `UnicodeDecodeError`. Equal keys keep the first key; sets in the order of CPython's table (`py_set`); a shared object loads as equal copies, and an object changed after its `BINGET` is changed in both places. | the 57 `loads` calls of `run_pickle` and the `load of ...` calls |

Deliberate changes and the case that failed (`run_pickle` unless named): no empty dict
batch at 1000; no empty set batch; a list of one item as `APPENDS`; no frame check at
each `save`; frames of any length with `FRAME`; long data inside frames; one-character
strs to U+007F only as singletons; the sign byte of `LONG1` kept; no `BININT2`; a list
costing one level (also `deep_pickles_need_no_stack`); the underflow message without
marks; `POP` that never pops a mark; `MEMOIZE` one index off; set items in their order of
loading; `'` shown as itself in `invalid load key`; in the digest
(`run_func_code_hash`): dict keys unsorted, set items unsorted (reversed), `co_names` of
one name without its comma, `<empty cell>` without quotes. Reversing the sorted dict keys
went unnoticed, as it gives the same order for the recorded closure; keeping them
unsorted fails.

Not ported, `Unported` (calls checked to raise it): other objects (`GLOBAL`,
`STACK_GLOBAL`, `REDUCE`, `BUILD`, `NEWOBJ`, `INST`, `OBJ`, persistent ids, extensions,
`bytearray`, out-of-band buffers), the text opcodes of protocols 0 and 1 (`INT`, `LONG`,
`FLOAT`, `STRING`, `UNICODE`, `PUT`, `GET`), `APPENDS`/`SETITEMS`/`ADDITEMS` on another
container than list, dict, set (Python calls its methods: `IndexError`,
`AttributeError`), a `str` with a lone surrogate (no Rust `String`), recursive objects
(Python builds them), sets of `frozenset`s or other items whose hash eos-pydantic does
not compute (their order), values nested deeper than 20,000 levels (Python has no limit;
a `Value` drops recursively) and pickles that build more than 1 GiB
(`pickle::Limits`, `loads_with`; `weight` counts the `Value` of each object and the
bytes of its str, bytes or long int). Python shares an object a pickle references
twice; a `Value` owns its data, so the port builds a copy for every reference but the
last. Each copy, each key (built when it is set and copied into its dict) and each set
item counts against the budget before it is made, and keys and set items count for the
depth of their container (tests `every_copy_of_a_shared_object_counts`,
`keys_count_for_size_and_depth`, `deep_keys_need_no_stack`). Whether a key or set item
is hashable is checked with a stack of its own (`cachebox::unhashable_type`), not with
the recursion of `eos_pydantic::value::unhashable_type`.
Python's `pickle.dump` into a file writes the frames up to the error before it raises;
the port checks the depth first and writes nothing (`cache_in_file` deletes such a file).

What EOS pickles with `cache_in_file`: the prediction providers cache their requests
with `cache_request` (`predictionabc.py`). Covered by the port: the providers whose
request returns parsed JSON (`dict`): Bright Sky, Open-Meteo, Forecast.Solar, DVHub
online, and Solcast and PVNode (`Any`, JSON). Not covered (their pickles need `GLOBAL`,
`NEWOBJ` and `BUILD` of the class): the pydantic response models of Energy-Charts and
SMARD (`EnergyChartsElecPrice`), Tibber (`TibberGraphQLResponse`), Akkudoktor
(`AkkudoktorElecPrice`, `AkkudoktorForecast`), and the `requests.Response` of
ClearOutside; their Rust crates must store a JSON-like value instead or wait for a
pickle of models. The other pickles of EOS (`pvforecastpvlib.py`: the CEC databases,
`databaseabc.py`: records and metadata, `gridinterpolator.py`: SciPy interpolators) are
not files of `cache_in_file` and belong to the crates of those modules.

### `cache_in_file` and `CacheCommonSettings` (`cache_in_file.rs`, `cachesettings.rs`)

`cache_in_file::CacheInFile` is the decorator of one function: `CacheInFile::new(Function,
Options)` is `cache_in_file(**options)(func)` (it converts `key_context_hold` with
`to_duration`, so a bad hold fails there), and `CacheInFile::call(registry, args, kwargs,
&Control, body)` is the wrapper. A `Function` holds `__name__`, `__qualname__`, the
`Signature` (`Parameter`s with their kind and whether they have a default) and the code
hash (see the section before). The control parameters the reference pops from the keyword
arguments are `Control` (`Some` for a parameter the call gives, also `None`). The states
of `key_context_hold` (`_key_context_states`) belong to the registry
(`KeyContextStates`), as everything else of a process.

| Python | Rust form | What to know | Case (`core/cache/files/run_cached_script`) |
|---|---|---|---|
| `_cache_key_arguments`, `Signature.bind_partial` | `cache_key_arguments`, `bind_partial` | `str()` of the bound arguments in the order of the parameters (`**kwargs` a dict in the order of the call, so `a=2, b=1` and `b=1, a=2` are two keys); defaults are not filled in; arguments that do not bind (`functools.wraps` gives the wrapper the signature of what it wraps) are `{'*args': args, **kwargs}`. `ignore_params` leave the arguments and the `**kwargs` dict. Then `+ func_code_hash`, then `+ sha256(repr(key_context(...)))`. | "arguments make the key: binding, defaults, *args, **kwargs, ignore_params" |
| control parameters | `Control`, `call` | They apply to the call only; the first of `until_datetime`, `with_ttl`, `until_date` the call gives replaces all three of the decorator, also when given as `None`; `force_update` alone keeps them. A ttl key is the same for every start, so `with_ttl="2 hours"` finds the entry of `"1 hour"` while it is valid (the search of the store). | "control parameters of a call: force_update, until_datetime, with_ttl, until_date" |
| `_cache_key_arguments` | `cache_key_arguments` (fallible) | `bind_partial`, else `{"*args": args, **kwargs}`; then `dict()` of the `**kwargs` entry, which in the fallback is what the call passed under that name: `TypeError: 'int' object is not iterable` and the other errors of `dict()` before the body runs. `dict()` of an enum member or an object of another crate is `Unported`. | `core/cache/files/run_key_arguments` |
| the store | `CacheFileStore::new` at each use | `CacheFileStore()` is taken afresh for the first `get`, the `get` after a context switch, `create` and `delete`, as the reference does: a body (or another thread) that resets the singleton sends the file to the new store, and a failed write deletes it there. Between the two `get`s no code of the caller runs in the thread, so only another thread could reset the store there; no case covers that one. | "the store is taken afresh for create and delete: a body that resets the singleton" |
| reading and writing | `read_cached`, `write_result` | DEBUG `Used cache file for function: <__name__>` before the read, `seek(0)`, `pickle.load` with a `b` in the mode, else `read()`; any error: INFO `Read failed: <e>` and a new call. The body runs before the file exists (a call that raises leaves none), DEBUG `Created cache file ...`, `create`, `truncate(0)`, `pickle.dump` or `write` (a text file takes only `str`: `write() argument must be str, not int`); any error: INFO `Write failed: <e>` and `delete(key)`. The text `junk` is no pickle error of its first byte: `j` is `LONG_BINGET`, so `pickle data was truncated`; a text file returns it as the result. | "read and write failures: a text file, a call that raises, too deep, bad pickles" |
| `held_context`, `switch_context`, `report_held` | the same, private | The first change of the context applies at once; a change within the hold after a switch keeps the entry of the context in use (INFO `<__qualname__>: changed settings apply from <to_datetime(until, as_string=True)> on; ...`, once per change); going back resets the log; `force_update`, a missing entry or a failed read switch at once. `now < switched_at + hold`: exactly at its end the change applies. Each `_hold_now()` reads the clock. | "key_context and key_context_hold: ...", "key_context_hold ends at its end: ..." |
| the cap of the states | `KEY_CONTEXT_STATES_MAX` | A new argument key when 256 are kept forgets all of them; a forgotten key's next change applies at once. `clear(clear_all=True)` forgets them too. | "key_context_hold keeps the states of 256 argument keys, then forgets all" |

Deliberate changes and the case that failed (`run_cached_script`): defaults filled into the
key; keyword arguments in the order of the call; `ignore_params` not taken out of
`**kwargs`; the fallback key without `*args`; the call's expiry merged with the
decorator's; `with_ttl` before `until_datetime`; `force_update` not given to the hold;
no cap of the states; the held context not reset when the context goes back; the hold
logged every time; no switch after a failed read; no `delete` after a failed write; no
`truncate(0)` (the bytes on disk, op `store_disk`); no `seek(0)` before the read; the
context not hashed; a switch without its time; `<=` at the end of the hold; a text file
read as a pickle.

The recorder found one thing of its own: `_key_context_states` is a module global, so the
scripts of one recording shared it; each script now starts with it empty, as a new
process does.

Not ported: a decorated function that Python calls with other control values than
`bool` for `force_update` (the port takes its truth from the caller); results that
`pickle` does not port (see the section before) are a write failure (INFO `Write failed`
with the `Unported` message, then `delete(key)`) where Python writes them; a text file
that a function of a binary mode reads is a read failure with an `Unported` message. Threads: the reference takes no lock around a call, so two
threads that miss at once both run the body; the port does the same.

`cachesettings::cache_common_settings()` is the class `CacheCommonSettings`
(`subpath: Optional[Path] = "cache"`, validated as a default; `cleanup_interval: float =
300.0`, `ge=5.0`), declared on `pydantic_base_model` because its base
`SettingsBaseModel` (`config/configabc.py`) is not ported (`// WAITING (configabc)`).
`path(settings, &General)` takes what it reads of `self.config.general`:
`PosixPath('/data/cache')` for the Home Assistant add-on, else
`data_folder_path.joinpath(subpath)` (an absolute `subpath` replaces the folder, `//`
stays, a root `/` or `//` gets no second separator), `None` without either. Case
`core/cache/settings/run_cache_settings`;
deliberate changes `gt` for `ge`, the default not validated (`'cache'` a `str`), an
absolute `subpath` appended, the add-on ignored: each failed.

### Outside the parity bar (`eos-cache`, from 2026-12-13)

The cache files of `cache_in_file` are the port's own transient files: they need not be
byte-equal to Python's pickles (`cache.py` writes protocol 4) and Python need not read
them. The port reads back what it wrote, and a file it cannot read is a read failure,
which the wrapper treats as a miss (INFO `Read failed`, a new call), never a crash; the
loader stays bounded in size and depth. Not done of the review's list for that reason:
the pickle contract and its wording (protocol, equal bytes, the memo of a JSON-decoded
value, the inference from short values), pickles of class instances (the provider
models, `requests.Response`) as a tree, and the stated limits of CPython's write
boundaries and read-ahead. Not done because no call site of EOS uses it: the memory
cache's `pop`, the wrapper's `cache_clear`, the full `cache_info`, the unknown callback
event and capacity 0 (EOS uses `cache_energy_management`, `clear()` and `generation`).
Not done because only Python code builds the input: a NUL in a mode or suffix, the args
of cachebox's `KeyError`, the `OverflowError` texts of `FRAME`, `BINUNICODE8` and
`BINBYTES8` with a length of eight `FF` bytes (the port refuses them with an error of
its own: a miss). Not done as test work only: start barriers and the timing of the
thread tests, cases for surviving mutations (binary append display, the single-int key
shortcut, a true `force_update` followed by a false one), the recorder's set displays
and its `pendulum.datetime` call, and the wording corrections of the review. Not handled: a
cache path hook that itself creates the key a running `create` creates (both records are
kept, the second wins); EOS's hook, `config.cache.path()`, creates no cache entry.

### Outside the parity bar

Under the parity bar the project owner set on 2026-12-13, part 2 was written before the
bar changed and is kept as committed: it also matches Python for inputs only Python code
builds (instances from `model_construct` with values validation refuses, assignments of
such values, text and bool leases, a fold-0 or naive `now`, `tp_name` in operator
messages). Nothing of part 2 was dropped. Not ported, and not needed under the bar: the
lone-surrogate strings and the nesting limit of `json.loads` above (a typed error, no
crash), and `planninginput.py`, which was out of scope.
