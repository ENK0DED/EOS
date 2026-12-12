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

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `np.interp(x, xp, fp)` | `np::interp_array` for an array `x`, `np::interp` for one number | A port of numpy's `arr_interp` with its own search for the interval (`binary_search_with_guess`), not a lookup of "the largest `j` with `xp[j] <= x`". For ascending points without NaN the two are the same: `fp[j]` exactly at a knot, else `slope * (x - xp[j]) + fp[j]` with `slope = (fp[j+1] - fp[j]) / (xp[j+1] - xp[j])`, constant outside the points, a NaN result computed again from the other end, with one point `fp[0]` even for a NaN `x`, and of repeated `xp` the last value. numpy checks neither the order nor NaN. Of the constructors of the reference, `StorageParams` checks neither for its efficiency curves, and `ThermalParams` refuses operating heats that descend (`[2, 1]`: `Operating points must ascend in heat and be nonnegative.`, `thermal.py:207`) but takes a NaN, which no comparison refuses (`[NaN, 1]` passes). For such points the result is what numpy's comparisons give in their order. Up to 4 points it searches from the left; from 5 points on it starts at the interval of the `x` before, so an array must be interpolated in one call and not value by value. | `numpy_interp`, `numpy_interp_any_points` ("unsorted efficiency curve of seven points": 101 values in one call differ from a call per value; with the four points of "unsorted efficiency curve" they do not), `models/storage/dense_curve` "seven points ..." |
| `np.clip(x, lo, hi)` | `np::clip`, not `x.clamp(lo, hi)` (denied) | `lo` if `x < lo`, then `hi` if the result is `> hi`. NaN stays NaN, a NaN bound gives NaN, `-0.0` is kept, reversed bounds give `hi` (`clamp` panics). | `numpy_clip`, `numpy_clip_scalar` |
| `np.linspace(a, b, n)` | `np::linspace` | `i * step + a` with `step = (b - a) / (n - 1)`, and the last value is `b` itself. Not `a + i * step` accumulated, and the formula can miss `b` by an ulp. | `numpy_linspace` |
| `np.argsort(a, kind="stable")`, `kind="mergesort"`, also in compiled code | `np::argsort_stable` | Equal values keep their order, zeros of both signs are equal, NaN last (`objective.py:452`, `search/warmstart.py:148`). Never `total_cmp`: it orders `-0.0` before `0.0`. An argsort without `kind` is not stable; none is used today. | `numpy_argsort_stable`, `njit_argsort_mergesort` |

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
  survives, and which one belongs to numpy's sort.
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
  loops. Keep the element order of the result (row-major) and the operand order of each
  element operation. Reductions over a broadcast result follow the rules above.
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
- Element types: a `float32` or `int32` array computes in that type. All arrays of the
  kernels are `float64`, `int64` and `bool`; check with `dtype` where an array comes from
  pandas or JSON.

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
   numbers with full mantissas, sweeps as arrays.
2. Replay bit for bit with `eos-parity`. A tolerance needs a reason in the test.
3. Break the port on purpose (swap operands, `mul_add`, drop a branch) and see a case
   fail. Smooth inputs like `0.95` and `5000.0` hide most rounding differences.

## Device models and simulation kernel

Rules found while porting `devices/models/storage.py`, `devices/models/thermal.py` and
`optimization/kernel/`. The cases are named with their folder under `parity/golden/`.

### Failures

| Python | Rust form | What to know | Case |
|---|---|---|---|
| `ZeroDivisionError` in compiled code | `py::true_div(a, b)?`, `eos_models::Error::ZeroDivision` | The message is `division by zero`. | `kernel/core/run_plan` "stalled: the battery discharges from slot 2 on" |
| `ZeroDivisionError` of Python floats outside compiled code | `eos_models::Error::FloatDivisionByZero` | The message is `float division by zero`: another text for the same exception type. Which one a call gives depends on where the division runs. Only a division of two Python floats raises: with a numpy scalar on either side the result is numpy's (`inf` or NaN and a warning), and what follows fails in another way or not at all. A step of `np.float64(0)` W raises `OverflowError: cannot convert float infinity to integer` where the float `0.0` raises `ZeroDivisionError`. The port takes the Python float: find out which type the reference has at the division (the settings deliver floats). | `kernel/problem/kernel_arrays` "stepless", `models/storage/levels_with_steps` "step 0.0 W fails" |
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
| `repr(x)`, `str(x)`, `f"{x}"` of a float | `pyfmt::float_repr(x)` | Python switches to an exponent below `1e-4` and from `1e16` on (`1e+16`, `1e-05`). Rust's `Display` (`{}`) never does (`10000000000000000`, `0.00001`); its `Debug` (`{:?}`) switches at the same two places but writes `1e16` and `1e-5`. `nan`, `inf`, `-inf`, `-0.0` as Python writes them. | `pyfmt/float_repr` "special values", "powers of ten" |
| the digits of `repr(x)` | `pyfmt::float_repr(x)` | Both languages write the shortest digits that give the float back. Where two such texts exist, Python takes the one nearest to the exact value of the float (a half goes to the even digit) and Rust's formatter does not always: `1004307895972510.2` in Python, `...510.3` in Rust. 5 of the 1200 values of "random magnitudes" differ. | `pyfmt/float_repr` "ties of the last digit: ...", "random magnitudes" |
| `f"{x:.1f}"` and other fixed decimals | `pyfmt::float_fixed(x, decimals)` | Rounds the exact value of the float, like Rust's `{:.1}`; large values are written out in full (`1.5e300` has 301 digits). | `pyfmt/float_fixed` |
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
  (`kernel/problem/scenarios`), its random plans once (`kernel/simulate/plans`); every
  other case names the scenario and the position of the plan, and the Rust test builds
  both from those two cases (`rust/crates/eos-kernel/tests/support/mod.rs`).
