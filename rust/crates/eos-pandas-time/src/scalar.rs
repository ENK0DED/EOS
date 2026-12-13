//! The binary operators between the pandas scalars, `NaT` and Python numbers: `+`, `-`,
//! `*`, `/`, `//`, the comparisons and `hash()`, with Python's dispatch to the reflected
//! method (`__radd__`, ...) and its `TypeError` where neither side handles the pair.
//!
//! The methods of [`Timestamp`], [`Timedelta`] and [`Offset`] port each operation of a
//! pair that pandas supports; [`binary`], [`compare`] and [`py_hash`] decide, as Python
//! does, which of them runs for two operands of any kind, `NaT` included on either side.
//! Arithmetic of two numbers is plain Python and not ported.

use crate::error::{PdError, PdResult};
use crate::offsets::{Offset, delta_to_tick, offset_n};
use crate::timedelta::{TdHashKey, Timedelta};
use crate::timestamp::{CmpOp, HashKey, Number, Timestamp, int_hash};
use crate::unit::{NAT, Reso};
use eos_time::datetime::Naive;
use eos_time::pyint::BigInt;

/// An operand: a pandas scalar, `NaT` or a Python number.
#[derive(Clone, Debug)]
pub enum Scalar {
    /// `pd.NaT`.
    NaT,
    /// A `Timestamp`.
    Timestamp(Timestamp),
    /// A `Timedelta`.
    Timedelta(Timedelta),
    /// An offset.
    Offset(Offset),
    /// A Python `int` within `int64`.
    Int(i64),
    /// A Python `float`.
    Float(f64),
}

/// The arithmetic operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    /// `+`.
    Add,
    /// `-`.
    Sub,
    /// `*`.
    Mul,
    /// `/`.
    TrueDiv,
    /// `//`.
    FloorDiv,
}

impl BinOp {
    /// The operator as Python writes it in its `TypeError`.
    pub fn symbol(self) -> &'static str {
        match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::TrueDiv => "/",
            BinOp::FloorDiv => "//",
        }
    }
}

/// The unary operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnaryOp {
    /// `-x`.
    Neg,
    /// `abs(x)`.
    Abs,
}

/// The result of an operation.
#[derive(Clone, Debug)]
pub enum Outcome {
    /// `NaT`.
    NaT,
    /// A `Timestamp`.
    Timestamp(Timestamp),
    /// A `Timedelta`.
    Timedelta(Timedelta),
    /// An offset.
    Offset(Offset),
    /// An int (`Timedelta // Timedelta` can leave `int64`).
    Int(i128),
    /// A float (`nan` for a division by `NaT`).
    Float(f64),
}

/// What `hash()` of an operand is computed from: two operands have the same hash if and
/// only if their keys are equal.
///
/// Python hashes a naive `datetime` by its bytes and an offset by a tuple that holds a
/// string, with a seed that differs per process; such a key is not a number. An offset's
/// key holds the int hashes of its fields, as the tuple hash does, so `Day(-1)` and
/// `Day(-2)` collide (`hash(-1) == hash(-2)`) as they do in Python.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PyHash {
    /// The value of the hash: of an int, `NaT`, a float, a value hashed through its
    /// `_value`, and of a timedelta or an aware `datetime` (CPython's tuple hash of the
    /// days, seconds and microseconds, which does not depend on the seed).
    Int(i64),
    /// `datetime.__hash__` of a naive value.
    Naive(Naive),
    /// `hash(offset._params)`: the class name and the int hashes of `n` and `days`.
    Params(&'static str, i64, Option<i64>),
}

/// CPython's `tuplehash` (xxHash) of a tuple whose items hash to `lanes`, 64-bit.
pub fn tuple_hash(lanes: &[i64]) -> i64 {
    const P1: u64 = 11_400_714_785_074_694_791;
    const P2: u64 = 14_029_467_366_897_019_727;
    const P5: u64 = 2_870_177_450_012_600_261;
    let mut acc = P5;
    for &lane in lanes {
        acc = acc.wrapping_add(lane.cast_unsigned().wrapping_mul(P2));
        acc = acc.rotate_left(31);
        acc = acc.wrapping_mul(P1);
    }
    acc = acc.wrapping_add((lanes.len() as u64) ^ (P5 ^ 3_527_539));
    if acc == u64::MAX {
        return 1_546_275_796;
    }
    acc.cast_signed()
}

/// `timedelta.__hash__`: the tuple hash of `(days, seconds, microseconds)` of the
/// normalized timedelta of `us` microseconds.
fn delta_hash(us: i128) -> i64 {
    let days = us.div_euclid(86_400_000_000);
    let rest = us.rem_euclid(86_400_000_000);
    let field = |v: i128| int_hash(i64::try_from(v).unwrap_or(0));
    tuple_hash(&[
        field(days),
        field(rest / 1_000_000),
        field(rest % 1_000_000),
    ])
}

impl Scalar {
    /// `type(x).__name__` as Python's operator errors give it (`tp_name`: the full dotted
    /// name of a Cython class).
    pub fn type_name(&self) -> &'static str {
        match self {
            Scalar::NaT => "NaTType",
            Scalar::Timestamp(_) => "Timestamp",
            Scalar::Timedelta(_) => "Timedelta",
            Scalar::Offset(offset) => offset_tp_name(offset),
            Scalar::Int(_) => "int",
            Scalar::Float(_) => "float",
        }
    }

    fn number(&self) -> Option<Number> {
        match self {
            Scalar::Int(i) => Some(Number::Int(*i)),
            Scalar::Float(f) => Some(Number::Float(*f)),
            _ => None,
        }
    }

    fn is_number(&self) -> bool {
        self.number().is_some()
    }
}

fn offset_tp_name(offset: &Offset) -> &'static str {
    match offset {
        Offset::Tick(unit, _) => match unit.name() {
            "Hour" => "pandas._libs.tslibs.offsets.Hour",
            "Minute" => "pandas._libs.tslibs.offsets.Minute",
            "Second" => "pandas._libs.tslibs.offsets.Second",
            "Milli" => "pandas._libs.tslibs.offsets.Milli",
            "Micro" => "pandas._libs.tslibs.offsets.Micro",
            _ => "pandas._libs.tslibs.offsets.Nano",
        },
        Offset::Day(_) => "pandas._libs.tslibs.offsets.Day",
        Offset::DateOffset { .. } => "DateOffset",
    }
}

/// `type(offset).__name__`.
pub(crate) fn offset_class(offset: &Offset) -> &'static str {
    match offset {
        Offset::Tick(unit, _) => unit.name(),
        Offset::Day(_) => "Day",
        Offset::DateOffset { .. } => "DateOffset",
    }
}

fn unsupported(left: &Scalar, op: BinOp, right: &Scalar) -> PdError {
    PdError::type_error(format!(
        "unsupported operand type(s) for {}: '{}' and '{}'",
        op.symbol(),
        left.type_name(),
        right.type_name()
    ))
}

fn integer_with_timestamp() -> PdError {
    PdError::type_error(
        "Addition/subtraction of integers and integer-arrays with Timestamp is no longer \
         supported.  Instead of adding/subtracting `n`, use `n * obj.freq`",
    )
}

fn cannot_subtract_datetime() -> PdError {
    PdError::type_error("Cannot subtract datetime from offset.")
}

/// What `Day` adds: `np.timedelta64(n, "D")`, as `Timedelta(...)` reads it.
enum DayDelta {
    /// `np.timedelta64(NPY_NAT, "D")` is `NaT`.
    NaT,
    /// The day count in seconds (`D` is no unit of `Timedelta`).
    Delta(Timedelta),
    /// `n * 86400` leaves `int64`: `Timedelta(...)` raises `OutOfBoundsTimedelta`, which
    /// the binary methods of `Timedelta` take for `NotImplemented`.
    Beyond,
}

fn day_delta(n: i64) -> PdResult<DayDelta> {
    if n == NAT {
        return Ok(DayDelta::NaT);
    }
    match n.checked_mul(86_400) {
        Some(seconds) => Timedelta::from_value_and_reso(seconds, Reso::S).map(DayDelta::Delta),
        None => Ok(DayDelta::Beyond),
    }
}

/// `other + np.timedelta64(n, "D")` for a `Timedelta` (`Day._add_timedelta`):
/// `Timedelta.__add__`, and where it refuses the day count, NumPy's `TypeError`.
fn timedelta_plus_days(b: &Timedelta, n: i64) -> PdResult<Outcome> {
    match day_delta(n)? {
        DayDelta::NaT => Ok(Outcome::NaT),
        DayDelta::Delta(days) => present_timedelta(b.add(&days)),
        DayDelta::Beyond => Err(PdError::type_error(
            "unsupported operand type(s) for +: 'Timedelta' and 'int'",
        )),
    }
}

/// `tick + np.timedelta64(n, "D")` (`Day._add_timedelta`): `Tick.__add__`, whose
/// `_add_timedelta` converts the tick before `Timedelta.__radd__` reads the day count.
fn tick_plus_days(tick: &Offset, n: i64) -> PdResult<Outcome> {
    let result = tick.as_timedelta().and_then(|delta| match day_delta(n)? {
        DayDelta::NaT => Ok(Outcome::NaT),
        DayDelta::Delta(days) => present_timedelta(days.add(&delta)),
        DayDelta::Beyond => Err(PdError::type_error(
            "unsupported operand type(s) for +: 'numpy.timedelta64' and 'Timedelta'",
        )),
    });
    add_overflow(tick, || Ok(format!("{n} days")), result)
}

/// `DateOffset + np.timedelta64(n, "D")`: NumPy hands `relativedelta` the value of
/// `td64.item()`, a `datetime.timedelta` within its range of days, an int beyond, and
/// `None` for `NaT`, and both refuse.
fn date_offset_plus_days(n: i64) -> PdError {
    let item = if n == NAT {
        "NoneType"
    } else if n.unsigned_abs() <= 999_999_999 {
        "datetime.timedelta"
    } else {
        "int"
    };
    PdError::type_error(format!(
        "unsupported operand type(s) for +: 'DateOffset' and '{item}'"
    ))
}

/// The `except OverflowError` of `Tick.__add__` around `_add_dispatch`.
fn add_overflow(
    tick: &Offset,
    other: impl FnOnce() -> PdResult<String>,
    result: PdResult<Outcome>,
) -> PdResult<Outcome> {
    match result {
        Err(error) if error.is_overflow_error() => Err(PdError::overflow(format!(
            "the add operation between {} and {} will overflow",
            tick.repr(),
            other()?
        ))
        .from_cause(error)),
        result => result,
    }
}

fn timestamp(result: PdResult<Option<Timestamp>>) -> PdResult<Outcome> {
    result.map(|t| t.map_or(Outcome::NaT, Outcome::Timestamp))
}

fn timedelta(result: PdResult<Option<Timedelta>>) -> PdResult<Outcome> {
    result.map(|t| t.map_or(Outcome::NaT, Outcome::Timedelta))
}

fn present_timedelta(result: PdResult<Timedelta>) -> PdResult<Outcome> {
    result.map(Outcome::Timedelta)
}

fn quotient(result: PdResult<Option<i128>>) -> PdResult<Outcome> {
    result.map(|q| q.map_or(Outcome::Float(f64::NAN), Outcome::Int))
}

/// `type(self)(self.n - other.n, **self.kwds)` of `BaseOffset.__sub__`.
fn same_class_difference(left: &Offset, right: &Offset) -> PdResult<Outcome> {
    let n = offset_n(&BigInt::from(left.n()).add(&BigInt::from(right.n()).neg()))?;
    Ok(Outcome::Offset(match left {
        Offset::Tick(unit, _) => Offset::Tick(*unit, n),
        Offset::Day(_) => Offset::Day(n),
        Offset::DateOffset { days, .. } => Offset::DateOffset { n, days: *days },
    }))
}

/// The result of one Python operator method: `None` for `NotImplemented`.
type Slot = PdResult<Option<Outcome>>;

/// `left <op> right`.
///
/// Python's dispatch: the method of `left` (`__add__`, ...), where it returns
/// `NotImplemented` the reflected method of `right` (`__radd__`, ...) unless both have
/// the same type, and the `TypeError` where neither handles the pair. An error of the
/// first method ends the operation.
///
/// # Errors
///
/// The `TypeError` Python raises where neither operand supports the pair, the errors of
/// the operation that runs, and `NotImplementedError` for arithmetic of two numbers.
pub fn binary(left: &Scalar, op: BinOp, right: &Scalar) -> PdResult<Outcome> {
    if left.is_number() && right.is_number() {
        return Err(PdError::not_implemented(
            "arithmetic of two Python numbers is not ported",
        ));
    }
    if let Some(result) = method(left, op, right, false)? {
        return Ok(result);
    }
    if left.type_name() != right.type_name()
        && let Some(result) = method(right, op, left, true)?
    {
        return Ok(result);
    }
    Err(unsupported(left, op, right))
}

/// `type(this).__op__(this, other)`, or the reflected `__rop__` where `reflected`.
fn method(this: &Scalar, op: BinOp, other: &Scalar, reflected: bool) -> Slot {
    match this {
        Scalar::NaT => Ok(nat_method(op, other, reflected)),
        Scalar::Timestamp(a) => timestamp_method(a, op, other, reflected),
        Scalar::Timedelta(a) => timedelta_method(a, op, other, reflected),
        Scalar::Offset(o) => offset_method(o, op, other, reflected),
        // `int` and `float` return `NotImplemented` for every pandas operand.
        Scalar::Int(_) | Scalar::Float(_) => Ok(None),
    }
}

/// The methods of `NaTType`: a `datetime` for `+` and `-` (`__rsub__` is `__sub__`),
/// `_nat_divide_op` and `_nat_rdivide_op` for the divisions. A tick is no `timedelta`,
/// so `NaT` leaves it to the tick's methods.
fn nat_method(op: BinOp, other: &Scalar, reflected: bool) -> Option<Outcome> {
    use Scalar as S;
    let answers = match (op, reflected) {
        (BinOp::Add | BinOp::Sub, _) => matches!(
            other,
            S::Timestamp(_) | S::Timedelta(_) | S::NaT | S::Int(_)
        ),
        (BinOp::Mul, _) => other.is_number(),
        (BinOp::TrueDiv | BinOp::FloorDiv, false) => {
            if other.is_number() {
                return Some(Outcome::NaT);
            }
            matches!(other, S::Timedelta(_) | S::NaT)
        }
        (BinOp::TrueDiv | BinOp::FloorDiv, true) => {
            return matches!(other, S::Timedelta(_)).then_some(Outcome::Float(f64::NAN));
        }
    };
    answers.then_some(match op {
        BinOp::TrueDiv | BinOp::FloorDiv => Outcome::Float(f64::NAN),
        _ => Outcome::NaT,
    })
}

/// `_Timestamp.__add__`, `__radd__` and `__sub__`: a tick is converted as a `Timedelta`
/// (`ts - tick` is `ts + (-tick)`); the other offsets are left to their own methods.
fn timestamp_method(a: &Timestamp, op: BinOp, other: &Scalar, reflected: bool) -> Slot {
    let result = match (op, reflected, other) {
        (BinOp::Add, _, Scalar::Timedelta(b)) => timestamp(a.add_timedelta(b)),
        (BinOp::Add, _, Scalar::Offset(o @ Offset::Tick(..))) => timestamp(o.add_to(Some(a))),
        (BinOp::Add, _, Scalar::Int(_)) | (BinOp::Sub, false, Scalar::Int(_)) => {
            Err(integer_with_timestamp())
        }
        (BinOp::Sub, false, Scalar::NaT) => Ok(Outcome::NaT),
        (BinOp::Sub, false, Scalar::Timedelta(b)) => timestamp(a.sub_timedelta(b)),
        (BinOp::Sub, false, Scalar::Offset(o @ Offset::Tick(..))) => {
            timestamp(o.subtract_from(Some(a)))
        }
        (BinOp::Sub, false, Scalar::Timestamp(b)) => timedelta(a.sub_timestamp(b)),
        _ => return Ok(None),
    };
    result.map(Some)
}

/// The binary methods of `Timedelta`: `_binary_op_method_timedeltalike` for `+` and
/// `-` (a tick whose conversion raises a `ValueError` is `NotImplemented`), `__mul__`,
/// and the divisions, which convert a tick without that fallback.
fn timedelta_method(a: &Timedelta, op: BinOp, other: &Scalar, reflected: bool) -> Slot {
    match op {
        BinOp::Add | BinOp::Sub => {
            let b = match other {
                // `checknull_with_nat` takes `nan` for `NaT`.
                Scalar::NaT => return Ok(Some(Outcome::NaT)),
                Scalar::Float(x) if x.is_nan() => return Ok(Some(Outcome::NaT)),
                Scalar::Timedelta(b) => b.clone(),
                Scalar::Offset(o @ Offset::Tick(..)) => match o.as_timedelta() {
                    Ok(b) => b,
                    Err(error) if error.is_value_error() => return Ok(None),
                    Err(error) => return Err(error),
                },
                _ => return Ok(None),
            };
            let result = match (op, reflected) {
                (BinOp::Add, _) => a.add(&b),
                (_, false) => a.sub(&b),
                (_, true) => b.sub(a),
            };
            present_timedelta(result).map(Some)
        }
        BinOp::Mul => match other.number() {
            Some(k) => timedelta(a.mul(k)).map(Some),
            None => Ok(None),
        },
        BinOp::TrueDiv | BinOp::FloorDiv => {
            // `_should_cast_to_timedelta`: a timedelta, a tick or `NaT`.
            let b = match other {
                Scalar::NaT => None,
                Scalar::Timedelta(b) => Some(b.clone()),
                Scalar::Offset(o @ Offset::Tick(..)) => Some(o.as_timedelta()?),
                Scalar::Int(_) | Scalar::Float(_) if !reflected => {
                    let k = other.number().unwrap_or(Number::Int(0));
                    return match op {
                        BinOp::TrueDiv => timedelta(a.div_number(k)).map(Some),
                        _ => timedelta(a.floordiv_number(k)).map(Some),
                    };
                }
                _ => return Ok(None),
            };
            let (num, den) = match (&b, reflected) {
                (Some(b), true) => (b, Some(a)),
                (b, _) => (a, b.as_ref()),
            };
            let result = match (op, &b) {
                (_, None) if reflected => Ok(Outcome::Float(f64::NAN)),
                (BinOp::TrueDiv, _) => num.truediv(den).map(Outcome::Float),
                _ => quotient(num.floordiv(den)),
            };
            result.map(Some)
        }
    }
}

/// The binary methods of the offsets (`BaseOffset`, `Tick`, `Day`): `__radd__` and
/// `__rmul__` are `__add__` and `__mul__`, `__rsub__` is `(-self).__add__(other)`, and
/// a tick divides as its `Timedelta`, which it converts first.
fn offset_method(o: &Offset, op: BinOp, other: &Scalar, reflected: bool) -> Slot {
    match op {
        BinOp::Add => offset_add(o, other),
        BinOp::Sub if !reflected => match other {
            Scalar::Timestamp(_) | Scalar::NaT => Err(cannot_subtract_datetime()),
            Scalar::Offset(p) if offset_tp_name(o) == offset_tp_name(p) => {
                same_class_difference(o, p).map(Some)
            }
            _ => Ok(None),
        },
        BinOp::Sub => offset_add(&o.neg()?, other),
        BinOp::Mul => match other {
            Scalar::Int(k) => o.mul_int(*k).map(|p| Some(Outcome::Offset(p))),
            Scalar::Float(x) if matches!(o, Offset::Tick(..)) => {
                o.mul_float(*x).map(|p| Some(Outcome::Offset(p)))
            }
            Scalar::Offset(p) => Err(PdError::type_error(format!(
                "Cannot multiply {} with {}.",
                offset_class(o),
                offset_class(p)
            ))),
            _ => Ok(None),
        },
        BinOp::TrueDiv if matches!(o, Offset::Tick(..)) => {
            let delta = o.as_timedelta()?;
            // `_wrap_timedelta_result`: a timedelta quotient becomes a tick again.
            match timedelta_method(&delta, op, other, reflected)? {
                Some(Outcome::Timedelta(quotient)) => {
                    delta_to_tick(&quotient).map(|p| Some(Outcome::Offset(p)))
                }
                result => Ok(result),
            }
        }
        BinOp::TrueDiv | BinOp::FloorDiv => Ok(None),
    }
}

/// `offset.__add__(other)`.
fn offset_add(o: &Offset, other: &Scalar) -> Slot {
    match o {
        Offset::Tick(..) => {
            if let Scalar::Offset(tick @ Offset::Tick(..)) = other {
                return o.add_tick(tick).map(|p| Some(Outcome::Offset(p)));
            }
            // `_add_dispatch`, inside the `try` that rewrites an `OverflowError`.
            let result = match other {
                Scalar::NaT => Ok(Outcome::NaT),
                // `_add_datetime`: `other + self._as_pd_timedelta`.
                Scalar::Timestamp(ts) => timestamp(o.add_to(Some(ts))),
                // `_add_timedelta`: `other + self._as_pd_timedelta`.
                Scalar::Timedelta(b) => present_timedelta(o.as_timedelta().and_then(|d| b.add(&d))),
                // `_add_timedelta` declines `Day` (`Day.__radd__` adds) and `DateOffset`.
                _ => return Ok(None),
            };
            let other_str = || match other {
                Scalar::Timestamp(ts) => ts.str(),
                Scalar::Timedelta(b) => Ok(b.str()),
                _ => Ok("NaT".to_owned()),
            };
            add_overflow(o, other_str, result).map(Some)
        }
        Offset::Day(n) => match other {
            Scalar::NaT => Ok(Some(Outcome::NaT)),
            Scalar::Timestamp(ts) => timestamp(o.add_to(Some(ts))).map(Some),
            // `_add_timedelta`: `other + np.timedelta64(self._n, "D")`.
            Scalar::Timedelta(b) => timedelta_plus_days(b, *n).map(Some),
            Scalar::Offset(Offset::Day(m)) => Ok(Some(Outcome::Offset(Offset::Day(offset_n(
                &BigInt::from(*n).add(&BigInt::from(*m)),
            )?)))),
            Scalar::Offset(tick @ Offset::Tick(..)) => tick_plus_days(tick, *n).map(Some),
            Scalar::Offset(Offset::DateOffset { .. }) => Err(date_offset_plus_days(*n)),
            _ => Ok(None),
        },
        Offset::DateOffset { .. } => match other {
            Scalar::NaT => Ok(Some(Outcome::NaT)),
            Scalar::Timestamp(ts) => timestamp(o.add_to(Some(ts))).map(Some),
            // `_add_timedelta` of `BaseOffset` declines.
            _ => Ok(None),
        },
    }
}

/// The length of a timedelta or tick operand, for the comparisons of `Timedelta`.
fn duration(value: &Scalar) -> PdResult<Option<Timedelta>> {
    Ok(match value {
        Scalar::Timedelta(td) => Some(td.clone()),
        Scalar::Offset(o @ Offset::Tick(..)) => Some(o.as_timedelta()?),
        _ => None,
    })
}

/// `left == right`.
fn equal(left: &Scalar, right: &Scalar) -> PdResult<bool> {
    Ok(match (left, right) {
        (Scalar::NaT, _) => false,
        (Scalar::Offset(o @ Offset::Tick(..)), _) => {
            // `self._as_pd_timedelta == other`.
            let delta = o.as_timedelta()?;
            match right {
                Scalar::NaT => false,
                _ => duration(right)?.is_some_and(|b| delta.compare(Some(&b), CmpOp::Eq)),
            }
        }
        (_, Scalar::NaT) => false,
        (Scalar::Timedelta(a), _) => {
            duration(right)?.is_some_and(|b| a.compare(Some(&b), CmpOp::Eq))
        }
        // `BaseOffset.__eq__`: `self._params == other._params`, the class and the values of
        // `n` and the keyword `days` (a tick on the left is compared above).
        (Scalar::Offset(a), Scalar::Offset(b)) => a == b,
        (Scalar::Offset(_), Scalar::Timedelta(_)) => false,
        _ => false,
    })
}

/// `left <op> right` for one of the comparisons.
///
/// # Errors
///
/// The `TypeError` of an ordering between kinds that do not compare (`'<' not supported
/// between instances of ...`), and between a naive and an aware timestamp.
pub fn compare(left: &Scalar, op: CmpOp, right: &Scalar) -> PdResult<bool> {
    if left.is_number() && right.is_number() {
        return Err(PdError::not_implemented(
            "comparisons of two Python numbers are not ported",
        ));
    }
    // `_Timestamp.__richcmp__` and `_Timedelta.__richcmp__`, for every operator.
    match (left, right) {
        (Scalar::Timestamp(a), Scalar::Timestamp(b)) => return a.compare(Some(b), op),
        (Scalar::Timestamp(a), Scalar::NaT) => return a.compare(None, op),
        (Scalar::Timedelta(a), Scalar::Timedelta(b)) => return Ok(a.compare(Some(b), op)),
        (Scalar::Timedelta(a), Scalar::NaT) => return Ok(a.compare(None, op)),
        _ => {}
    }
    // `Tick.__eq__`, `__lt__`, ... compare `self._as_pd_timedelta`, and a tick on the
    // right runs its reflected method where the left operand returns `NotImplemented`
    // (`NaT`, a timestamp, a number, the ordering of another offset);
    // `Timedelta.__richcmp__` converts it as well. So the conversion of a tick raises
    // for every comparison but `BaseOffset.__eq__` and `__ne__`, which compare
    // `_params` without it.
    if let Scalar::Offset(o @ Offset::Tick(..)) = left {
        o.as_timedelta()?;
    }
    if let Scalar::Offset(o @ Offset::Tick(..)) = right {
        let by_params = matches!(
            left,
            Scalar::Offset(Offset::Day(_) | Offset::DateOffset { .. })
        ) && matches!(op, CmpOp::Eq | CmpOp::Ne);
        if !by_params {
            o.as_timedelta()?;
        }
    }
    match op {
        CmpOp::Eq => return equal(left, right),
        CmpOp::Ne => return equal(left, right).map(|eq| !eq),
        _ => {}
    }
    let refused = || {
        let symbol = match op {
            CmpOp::Lt => "<",
            CmpOp::Le => "<=",
            CmpOp::Gt => ">",
            _ => ">=",
        };
        PdError::type_error(format!(
            "'{symbol}' not supported between instances of '{}' and '{}'",
            left.type_name(),
            right.type_name()
        ))
    };
    match (left, right) {
        (
            Scalar::NaT,
            Scalar::Timestamp(_)
            | Scalar::Timedelta(_)
            | Scalar::NaT
            | Scalar::Offset(Offset::Tick(..)),
        ) => Ok(false),
        _ => {
            let (Some(a), b) = (duration(left)?, right) else {
                return Err(refused());
            };
            match b {
                Scalar::NaT => Ok(false),
                _ => match duration(b)? {
                    Some(b) => Ok(a.compare(Some(&b), op)),
                    None => Err(refused()),
                },
            }
        }
    }
}

/// `hash(offset._params)`: the class, and the int hashes of `n` and the keyword `days`.
fn offset_params(offset: &Offset) -> PyHash {
    match offset {
        Offset::Tick(_, n) | Offset::Day(n) => {
            PyHash::Params(offset_class(offset), int_hash(*n), None)
        }
        Offset::DateOffset { n, days } => {
            PyHash::Params("DateOffset", int_hash(*n), Some(int_hash(*days)))
        }
    }
}

/// `frexp`: the mantissa in `[0.5, 1)` and the exponent of a finite, nonzero float.
fn frexp(value: f64) -> (f64, i64) {
    let bits = value.to_bits();
    let exponent = i64::try_from((bits >> 52) & 0x7ff).unwrap_or(0);
    if exponent == 0 {
        // Subnormal: scale by 2**54 into the normal range.
        let (mantissa, e) = frexp(value * 18_014_398_509_481_984.0);
        return (mantissa, e - 54);
    }
    let mantissa = f64::from_bits((bits & !(0x7ff_u64 << 52)) | (1022_u64 << 52));
    (mantissa, exponent - 1022)
}

/// `_Py_HashDouble` of a float that is not `nan`.
fn float_hash(value: f64) -> i64 {
    const BITS: u32 = 61;
    const MODULUS: u64 = (1 << BITS) - 1;
    if value.is_infinite() {
        return if value > 0.0 { 314_159 } else { -314_159 };
    }
    if value == 0.0 {
        return 0;
    }
    let (mut m, mut e) = frexp(value);
    let sign: i64 = if m < 0.0 {
        m = -m;
        -1
    } else {
        1
    };
    let mut x: u64 = 0;
    while m != 0.0 {
        x = ((x << 28) & MODULUS) | (x >> (BITS - 28));
        m *= 268_435_456.0;
        e -= 28;
        // `(Py_uhash_t)m`: the whole part, below 2**28.
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let y = m as u64;
        #[allow(clippy::cast_precision_loss)]
        let whole = y as f64;
        m -= whole;
        x += y;
        if x >= MODULUS {
            x -= MODULUS;
        }
    }
    let bits = i64::from(BITS);
    let e = if e >= 0 {
        e % bits
    } else {
        bits - 1 - ((-1 - e) % bits)
    };
    let e = u32::try_from(e).unwrap_or(0);
    x = ((x << e) & MODULUS) | (x >> (BITS - e));
    let hash = i64::try_from(x).unwrap_or(0) * sign;
    if hash == -1 { -2 } else { hash }
}

/// Microseconds from 0001-01-01 to 1970-01-01 (`date(1970, 1, 1).toordinal()` days, as
/// the delta `datetime.__hash__` builds from the ordinal).
const EPOCH_ORDINAL_US: i128 = 719_163 * 86_400_000_000;

/// The key of `hash(value)`.
///
/// # Errors
///
/// The errors of a zone's `utcoffset` for an aware timestamp, and `NotImplementedError`
/// for `nan`, whose hash is the address of the object.
pub fn py_hash(value: &Scalar) -> PdResult<PyHash> {
    Ok(match value {
        // `NaTType.__hash__` returns `NPY_NAT`.
        Scalar::NaT => PyHash::Int(NAT),
        Scalar::Int(k) => PyHash::Int(int_hash(*k)),
        Scalar::Float(x) if x.is_nan() => {
            return Err(PdError::not_implemented(
                "hash(nan) is the address of the object: not ported",
            ));
        }
        Scalar::Float(x) => PyHash::Int(float_hash(*x)),
        Scalar::Timestamp(ts) => match ts.hash_key()? {
            HashKey::Int(h) => PyHash::Int(h),
            HashKey::Naive(naive) => PyHash::Naive(naive),
            HashKey::Aware(us) => PyHash::Int(delta_hash(us + EPOCH_ORDINAL_US)),
        },
        Scalar::Timedelta(td) => match td.hash_key() {
            TdHashKey::Int(h) => PyHash::Int(h),
            TdHashKey::Delta(days, seconds, us) => PyHash::Int(tuple_hash(&[
                int_hash(days),
                int_hash(seconds),
                int_hash(us),
            ])),
        },
        Scalar::Offset(offset) => offset_params(offset),
    })
}

/// `-value` or `abs(value)`.
///
/// # Errors
///
/// `TypeError("bad operand type for unary -: '...'")` (or `abs()`) for a timestamp, an
/// offset under `abs` and `abs(NaT)`, the overflow errors of the negation, and
/// `NotImplementedError` for a number.
pub fn unary(op: UnaryOp, value: &Scalar) -> PdResult<Outcome> {
    let refused = || {
        PdError::type_error(match op {
            UnaryOp::Neg => format!("bad operand type for unary -: '{}'", value.type_name()),
            UnaryOp::Abs => format!("bad operand type for abs(): '{}'", value.type_name()),
        })
    };
    match (op, value) {
        (_, Scalar::Int(_) | Scalar::Float(_)) => Err(PdError::not_implemented(
            "unary operators of Python numbers are not ported",
        )),
        (UnaryOp::Neg, Scalar::NaT) => Ok(Outcome::NaT),
        (UnaryOp::Neg, Scalar::Timedelta(td)) => td.neg().map(Outcome::Timedelta),
        (UnaryOp::Abs, Scalar::Timedelta(td)) => td.abs().map(Outcome::Timedelta),
        (UnaryOp::Neg, Scalar::Offset(o)) => o.neg().map(Outcome::Offset),
        _ => Err(refused()),
    }
}
