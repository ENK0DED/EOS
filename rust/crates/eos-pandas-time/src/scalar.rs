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

/// `DateOffset + timedelta64`: `relativedelta` refuses the `datetime.timedelta`.
fn date_offset_and_timedelta() -> PdError {
    PdError::type_error("unsupported operand type(s) for +: 'DateOffset' and 'datetime.timedelta'")
}

/// `Timedelta(np.timedelta64(n, "D"))`, which `Day` adds to a timedelta: `D` is no
/// supported unit, so the value is cast to seconds.
fn day_timedelta(n: i64) -> PdResult<Timedelta> {
    let seconds = n.checked_mul(86_400).ok_or_else(|| {
        PdError::not_implemented(format!(
            "Day({n}) is beyond a timedelta64 in seconds: the error is not ported"
        ))
    })?;
    Timedelta::from_value_and_reso(seconds, Reso::S)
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

/// `_wrap_timedelta_result`: a timedelta quotient of a tick becomes a tick again.
fn tick_quotient(result: PdResult<Option<Timedelta>>) -> PdResult<Outcome> {
    match result? {
        Some(delta) => delta_to_tick(&delta).map(Outcome::Offset),
        None => Ok(Outcome::NaT),
    }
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

/// `left <op> right`.
///
/// # Errors
///
/// The `TypeError` Python raises where neither operand supports the pair, the errors of
/// the operation that runs, and `NotImplementedError` for arithmetic of two numbers.
pub fn binary(left: &Scalar, op: BinOp, right: &Scalar) -> PdResult<Outcome> {
    use BinOp::{Add, Mul, Sub};
    if left.is_number() && right.is_number() {
        return Err(PdError::not_implemented(
            "arithmetic of two Python numbers is not ported",
        ));
    }
    match (left, right) {
        (Scalar::NaT, _) => nat_left(left, op, right),
        (_, Scalar::NaT) => nat_right(left, op, right),
        (Scalar::Timestamp(a), _) => match (op, right) {
            (Add, Scalar::Timedelta(b)) => timestamp(a.add_timedelta(b)),
            (Sub, Scalar::Timedelta(b)) => timestamp(a.sub_timedelta(b)),
            (Add, Scalar::Offset(o)) => timestamp(o.add_to(Some(a))),
            (Sub, Scalar::Offset(o)) => timestamp(o.subtract_from(Some(a))),
            (Sub, Scalar::Timestamp(b)) => timedelta(a.sub_timestamp(b)),
            (Add | Sub, Scalar::Int(_)) => Err(integer_with_timestamp()),
            _ => Err(unsupported(left, op, right)),
        },
        (Scalar::Timedelta(a), _) => timedelta_left(a, left, op, right),
        (Scalar::Offset(o), _) => offset_left(o, left, op, right),
        (Scalar::Int(k), _) => match (op, right) {
            (Add, Scalar::Timestamp(_)) => Err(integer_with_timestamp()),
            (Mul, Scalar::Timedelta(b)) => timedelta(b.mul(Number::Int(*k))),
            (Mul, Scalar::Offset(o)) => o.mul_int(*k).map(Outcome::Offset),
            _ => Err(unsupported(left, op, right)),
        },
        (Scalar::Float(x), _) => match (op, right) {
            (Mul, Scalar::Timedelta(b)) => timedelta(b.mul(Number::Float(*x))),
            // `Timedelta.__radd__` and `__rsub__` take `nan` for `NaT`.
            (Add | Sub, Scalar::Timedelta(_)) if x.is_nan() => Ok(Outcome::NaT),
            (Mul, Scalar::Offset(o @ Offset::Tick(..))) => o.mul_float(*x).map(Outcome::Offset),
            _ => Err(unsupported(left, op, right)),
        },
    }
}

/// `NaT <op> right` (`NaTType.__add__`, ...).
fn nat_left(left: &Scalar, op: BinOp, right: &Scalar) -> PdResult<Outcome> {
    match (op, right) {
        (BinOp::Add | BinOp::Sub, Scalar::Float(_)) => Err(unsupported(left, op, right)),
        (BinOp::Add | BinOp::Sub, _) => Ok(Outcome::NaT),
        (BinOp::Mul | BinOp::TrueDiv | BinOp::FloorDiv, Scalar::Int(_) | Scalar::Float(_)) => {
            Ok(Outcome::NaT)
        }
        (BinOp::TrueDiv, Scalar::Timedelta(_) | Scalar::NaT | Scalar::Offset(Offset::Tick(..)))
        | (BinOp::FloorDiv, Scalar::Timedelta(_) | Scalar::NaT) => Ok(Outcome::Float(f64::NAN)),
        _ => Err(unsupported(left, op, right)),
    }
}

/// `left <op> NaT` for a `left` other than `NaT`.
fn nat_right(left: &Scalar, op: BinOp, right: &Scalar) -> PdResult<Outcome> {
    match (left, op) {
        // `BaseOffset._add_dispatch`: `NaT` in, `NaT` out.
        (Scalar::Offset(o), BinOp::Add) => timestamp(o.add_to(None)),
        (Scalar::Timedelta(a), BinOp::TrueDiv) => a.truediv(None).map(Outcome::Float),
        (Scalar::Timedelta(a), BinOp::FloorDiv) => quotient(a.floordiv(None)),
        (Scalar::Timestamp(_) | Scalar::Timedelta(_), BinOp::Add | BinOp::Sub)
        | (Scalar::Int(_), BinOp::Add | BinOp::Sub | BinOp::Mul)
        | (Scalar::Float(_), BinOp::Mul) => Ok(Outcome::NaT),
        (Scalar::Offset(Offset::Tick(..)), BinOp::TrueDiv) => Ok(Outcome::Float(f64::NAN)),
        // `NaT` is a `datetime`.
        (Scalar::Offset(_), BinOp::Sub) => Err(cannot_subtract_datetime()),
        _ => Err(unsupported(left, op, right)),
    }
}

/// `timedelta <op> right` for a `right` other than `NaT`.
fn timedelta_left(a: &Timedelta, left: &Scalar, op: BinOp, right: &Scalar) -> PdResult<Outcome> {
    match (op, right) {
        (BinOp::Add, Scalar::Timedelta(b)) => present_timedelta(a.add(b)),
        (BinOp::Sub, Scalar::Timedelta(b)) => present_timedelta(a.sub(b)),
        // `_validate_ops_compat` takes `nan` for `NaT`.
        (BinOp::Add | BinOp::Sub, Scalar::Float(x)) if x.is_nan() => Ok(Outcome::NaT),
        // `Timestamp.__radd__`.
        (BinOp::Add, Scalar::Timestamp(b)) => timestamp(b.add_timedelta(a)),
        (BinOp::Add, Scalar::Offset(o @ Offset::Tick(..))) => {
            present_timedelta(a.add(&o.as_timedelta()?))
        }
        (BinOp::Sub, Scalar::Offset(o @ Offset::Tick(..))) => {
            present_timedelta(a.sub(&o.as_timedelta()?))
        }
        // `Day.__radd__` and `Day.__rsub__`: `td + np.timedelta64(±n, "D")`.
        (BinOp::Add, Scalar::Offset(Offset::Day(n))) => {
            present_timedelta(a.add(&day_timedelta(*n)?))
        }
        (BinOp::Sub, Scalar::Offset(Offset::Day(n))) => {
            present_timedelta(a.add(&day_timedelta(Offset::Day(*n).neg()?.n())?))
        }
        (BinOp::Mul, Scalar::Int(_) | Scalar::Float(_)) => {
            timedelta(a.mul(right.number().unwrap_or(Number::Int(0))))
        }
        (BinOp::TrueDiv, Scalar::Timedelta(b)) => a.truediv(Some(b)).map(Outcome::Float),
        (BinOp::TrueDiv, Scalar::Offset(o @ Offset::Tick(..))) => {
            a.truediv(Some(&o.as_timedelta()?)).map(Outcome::Float)
        }
        (BinOp::TrueDiv, Scalar::Int(_) | Scalar::Float(_)) => {
            timedelta(a.div_number(right.number().unwrap_or(Number::Int(0))))
        }
        (BinOp::FloorDiv, Scalar::Timedelta(b)) => quotient(a.floordiv(Some(b))),
        (BinOp::FloorDiv, Scalar::Offset(o @ Offset::Tick(..))) => {
            quotient(a.floordiv(Some(&o.as_timedelta()?)))
        }
        (BinOp::FloorDiv, Scalar::Int(_) | Scalar::Float(_)) => {
            timedelta(a.floordiv_number(right.number().unwrap_or(Number::Int(0))))
        }
        _ => Err(unsupported(left, op, right)),
    }
}

/// `offset <op> right` for a `right` other than `NaT`.
fn offset_left(o: &Offset, left: &Scalar, op: BinOp, right: &Scalar) -> PdResult<Outcome> {
    match (op, right) {
        (BinOp::Add, Scalar::Timestamp(ts)) => timestamp(o.add_to(Some(ts))),
        (BinOp::Sub, Scalar::Timestamp(_)) => Err(cannot_subtract_datetime()),
        (BinOp::Mul, Scalar::Int(k)) => o.mul_int(*k).map(Outcome::Offset),
        (BinOp::Mul, Scalar::Float(x)) if matches!(o, Offset::Tick(..)) => {
            o.mul_float(*x).map(Outcome::Offset)
        }
        (BinOp::Mul, Scalar::Offset(other)) => Err(PdError::type_error(format!(
            "Cannot multiply {} with {}.",
            offset_class(o),
            offset_class(other)
        ))),
        _ => match o {
            Offset::Tick(..) => tick_left(o, left, op, right),
            Offset::Day(n) => day_left(*n, o, left, op, right),
            Offset::DateOffset { .. } => match (op, right) {
                (BinOp::Add | BinOp::Sub, Scalar::Offset(Offset::Day(_))) => {
                    Err(date_offset_and_timedelta())
                }
                (BinOp::Sub, Scalar::Offset(other @ Offset::DateOffset { .. })) => {
                    same_class_difference(o, other)
                }
                _ => Err(unsupported(left, op, right)),
            },
        },
    }
}

/// `tick <op> right` beyond the operations every offset shares.
fn tick_left(o: &Offset, left: &Scalar, op: BinOp, right: &Scalar) -> PdResult<Outcome> {
    match (op, right) {
        (BinOp::Add, Scalar::Offset(other @ Offset::Tick(..))) => {
            o.add_tick(other).map(Outcome::Offset)
        }
        (BinOp::Sub, Scalar::Offset(other @ Offset::Tick(b, _))) => match o {
            Offset::Tick(a, _) if a == b => same_class_difference(o, other),
            // `other.__rsub__(self)`: `(-other) + self`.
            _ => other.neg()?.add_tick(o).map(Outcome::Offset),
        },
        // `Tick._add_timedelta`: `other + self._as_pd_timedelta`.
        (BinOp::Add, Scalar::Timedelta(b)) => present_timedelta(b.add(&o.as_timedelta()?)),
        // `Timedelta.__rsub__`.
        (BinOp::Sub, Scalar::Timedelta(b)) => present_timedelta(o.as_timedelta()?.sub(b)),
        // `Day.__radd__` and `Day.__rsub__`: `np.timedelta64(±n, "D") + Timedelta(tick)`.
        (BinOp::Add, Scalar::Offset(Offset::Day(n))) => {
            present_timedelta(day_timedelta(*n)?.add(&o.as_timedelta()?))
        }
        (BinOp::Sub, Scalar::Offset(Offset::Day(n))) => {
            present_timedelta(day_timedelta(Offset::Day(*n).neg()?.n())?.add(&o.as_timedelta()?))
        }
        (BinOp::TrueDiv, Scalar::Timedelta(b)) => {
            o.as_timedelta()?.truediv(Some(b)).map(Outcome::Float)
        }
        (BinOp::TrueDiv, Scalar::Offset(other @ Offset::Tick(..))) => o
            .as_timedelta()?
            .truediv(Some(&other.as_timedelta()?))
            .map(Outcome::Float),
        (BinOp::TrueDiv, Scalar::Int(_) | Scalar::Float(_)) => tick_quotient(
            o.as_timedelta()?
                .div_number(right.number().unwrap_or(Number::Int(0))),
        ),
        // `Timedelta.__rfloordiv__`.
        (BinOp::FloorDiv, Scalar::Timedelta(b)) => quotient(o.as_timedelta()?.floordiv(Some(b))),
        _ => Err(unsupported(left, op, right)),
    }
}

/// `Day(n) <op> right` beyond the operations every offset shares.
fn day_left(n: i64, o: &Offset, left: &Scalar, op: BinOp, right: &Scalar) -> PdResult<Outcome> {
    match (op, right) {
        // `Day._add_timedelta`.
        (BinOp::Add, Scalar::Offset(Offset::Day(m))) => Ok(Outcome::Offset(Offset::Day(offset_n(
            &BigInt::from(n).add(&BigInt::from(*m)),
        )?))),
        (BinOp::Sub, Scalar::Offset(other @ Offset::Day(_))) => same_class_difference(o, other),
        (BinOp::Add, Scalar::Timedelta(b)) => present_timedelta(b.add(&day_timedelta(n)?)),
        (BinOp::Add, Scalar::Offset(tick @ Offset::Tick(..))) => {
            present_timedelta(day_timedelta(n)?.add(&tick.as_timedelta()?))
        }
        (BinOp::Add, Scalar::Offset(Offset::DateOffset { .. })) => Err(date_offset_and_timedelta()),
        _ => Err(unsupported(left, op, right)),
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
        // `BaseOffset.__eq__`: `self._params == other._params`.
        (Scalar::Offset(a), Scalar::Offset(b)) => offset_params(a) == offset_params(b),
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

/// `offset._params`: the class, and the int hashes of `n` and the keyword `days`.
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
