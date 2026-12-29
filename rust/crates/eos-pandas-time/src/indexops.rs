//! The operators of `DatetimeIndex` and `TimedeltaIndex` with scalars and with each other,
//! dispatched as Python and pandas 3.1.2 do: the left operand's method first, the
//! reflected method of the right one where the first returns `NotImplemented`
//! (`core/arrays/datetimelike.py`, `timedeltas.py`, `Index._cmp_method`), with the errors
//! of the pairs pandas refuses.
//!
//! Not ported (a typed `NotImplementedError`): two scalars (see [`crate::scalar`]), and a
//! `TimedeltaIndex` times an offset in either order, where numpy multiplies element by
//! element through the offset's `__mul__` and the error depends on the values.

use crate::error::{PdError, PdResult};
use crate::index::{DatetimeIndex, NumArray, TimedeltaIndex, day_timedelta, invalid_comparison};
use crate::offsets::Offset;
use crate::scalar::{BinOp, Scalar, UnaryOp, offset_class};
use crate::timedelta::Timedelta;
use crate::timestamp::{CmpOp, Number};
use crate::unit::NAT;

/// An operand: a scalar or an index.
#[derive(Clone, Debug)]
pub enum Operand {
    /// A scalar.
    Scalar(Scalar),
    /// A `DatetimeIndex`.
    Datetimes(DatetimeIndex),
    /// A `TimedeltaIndex`.
    Timedeltas(TimedeltaIndex),
}

/// The result of an operator on an index.
#[derive(Clone, Debug)]
pub enum IndexOutcome {
    /// A `DatetimeIndex`.
    Datetimes(DatetimeIndex),
    /// A `TimedeltaIndex`.
    Timedeltas(TimedeltaIndex),
    /// A numpy `bool` array (comparisons).
    Bools(Vec<bool>),
    /// A pandas `Index` of `int64` or `float64` (division of timedeltas).
    Index(NumArray),
    /// A Python `bool` (`offset == index` and `offset != index`).
    Bool(bool),
}

const DTA: &str = "DatetimeArray";
const TDA: &str = "TimedeltaArray";

/// `type(x).__name__` (the short name of an offset class).
fn short_name(s: &Scalar) -> &'static str {
    match s {
        Scalar::Offset(o) => offset_class(o),
        other => other.type_name(),
    }
}

/// Python's `TypeError` for an operator neither operand supports.
fn unsupported(symbol: &str, left: &str, right: &str) -> PdError {
    PdError::type_error(format!(
        "unsupported operand type(s) for {symbol}: '{left}' and '{right}'"
    ))
}

/// `integer_op_not_supported(obj)`.
fn integer_op(cls: &str) -> PdError {
    PdError::type_error(format!(
        "Addition/subtraction of integers and integer-arrays with {cls} is no longer \
         supported.  Instead of adding/subtracting `n`, use `n * obj.freq`"
    ))
}

/// `make_invalid_op(name)` of a `DatetimeArray`.
fn invalid_op(dunder: &str) -> PdError {
    PdError::type_error(format!(
        "cannot perform {dunder} with this index type: {DTA}"
    ))
}

fn dunder(op: BinOp, reflected: bool) -> String {
    let name = match op {
        BinOp::Add => "add",
        BinOp::Sub => "sub",
        BinOp::Mul => "mul",
        BinOp::TrueDiv => "truediv",
        BinOp::FloorDiv => "floordiv",
    };
    if reflected {
        format!("__r{name}__")
    } else {
        format!("__{name}__")
    }
}

/// The operator with its operands swapped (`a < b` is `b > a`).
fn reflect(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Lt => CmpOp::Gt,
        CmpOp::Le => CmpOp::Ge,
        CmpOp::Gt => CmpOp::Lt,
        CmpOp::Ge => CmpOp::Le,
        other => other,
    }
}

fn tick_timedelta(offset: &Offset) -> PdResult<Timedelta> {
    Timedelta::from_offset(offset)
}

/// `left <op> right` for the arithmetic operators, where one operand at least is an
/// index.
///
/// # Errors
///
/// What pandas raises, and `NotImplementedError` for the pairs this module does not port.
pub fn binary(left: &Operand, op: BinOp, right: &Operand) -> PdResult<IndexOutcome> {
    use Operand::{Datetimes as D, Scalar as S, Timedeltas as T};
    match (left, right) {
        (S(_), S(_)) => Err(PdError::not_implemented(
            "two scalars: see eos_pandas_time::scalar::binary",
        )),
        (D(d), S(s)) => datetimes_scalar(d, op, s, false),
        (S(s), D(d)) => datetimes_scalar(d, op, s, true),
        (T(t), S(s)) => timedeltas_scalar(t, op, s, false),
        (S(s), T(t)) => timedeltas_scalar(t, op, s, true),
        (D(a), D(b)) => match op {
            BinOp::Add => Err(PdError::type_error(format!("cannot add {DTA} and {DTA}"))),
            BinOp::Sub => a.sub_index(b).map(IndexOutcome::Timedeltas),
            _ => Err(invalid_op(&dunder(op, false))),
        },
        (D(d), T(t)) => match op {
            BinOp::Add => d.add_timedelta_index(t, false).map(IndexOutcome::Datetimes),
            BinOp::Sub => d.add_timedelta_index(t, true).map(IndexOutcome::Datetimes),
            _ => Err(invalid_op(&dunder(op, false))),
        },
        (T(t), D(d)) => match op {
            // `_add_datetime_arraylike` defers to `other + self`.
            BinOp::Add => d.add_timedelta_index(t, false).map(IndexOutcome::Datetimes),
            BinOp::Sub => Err(PdError::type_error(format!(
                "cannot subtract a datelike from a {TDA}"
            ))),
            BinOp::Mul if t.len() != d.len() => {
                Err(PdError::value("Cannot multiply with unequal lengths"))
            }
            BinOp::TrueDiv | BinOp::FloorDiv if t.len() != d.len() => {
                Err(PdError::value("Cannot divide vectors with unequal lengths"))
            }
            _ => Err(invalid_op(&dunder(op, true))),
        },
        (T(a), T(b)) => match op {
            BinOp::Add => a.add_index(b, false).map(IndexOutcome::Timedeltas),
            BinOp::Sub => a.add_index(b, true).map(IndexOutcome::Timedeltas),
            // `self._ndarray * other` defers to `other.__rmul__(self._ndarray)`, which
            // multiplies its own values first.
            BinOp::Mul => Err(PdError::new(
                "UFuncTypeError",
                format!(
                    "ufunc 'multiply' cannot use operands with types dtype('<m8[{}]') and \
                     dtype('<m8[{}]')",
                    b.unit(),
                    a.unit()
                ),
            )),
            BinOp::TrueDiv => a
                .truediv_index(b)
                .map(|v| IndexOutcome::Index(NumArray::Float64(v))),
            BinOp::FloorDiv => a.floordiv_index(b).map(IndexOutcome::Index),
        },
    }
}

/// `dti <op> s`, or `s <op> dti` (`reflected`).
fn datetimes_scalar(
    d: &DatetimeIndex,
    op: BinOp,
    s: &Scalar,
    reflected: bool,
) -> PdResult<IndexOutcome> {
    match op {
        BinOp::Add => datetimes_add(d, s, reflected).map(IndexOutcome::Datetimes),
        BinOp::Sub if !reflected => datetimes_sub(d, s),
        BinOp::Sub => {
            // `__rsub__`: `flipped = self - other`.
            match datetimes_sub(d, s)? {
                IndexOutcome::Timedeltas(t) => Ok(IndexOutcome::Timedeltas(t.neg())),
                _ => Err(PdError::type_error(format!(
                    "cannot subtract {DTA} from {}",
                    short_name(s)
                ))),
            }
        }
        _ => Err(invalid_op(&dunder(op, reflected))),
    }
}

fn datetimes_add(d: &DatetimeIndex, s: &Scalar, reflected: bool) -> PdResult<DatetimeIndex> {
    match s {
        Scalar::NaT => d.add_timedelta(None, false),
        Scalar::Timedelta(td) => d.add_timedelta(Some(td), false),
        Scalar::Offset(o) => d.add_offset(o, false),
        Scalar::Timestamp(_) => Err(PdError::type_error(format!(
            "cannot add {DTA} and Timestamp"
        ))),
        Scalar::Int(_) => Err(integer_op(DTA)),
        Scalar::Float(_) if reflected => Err(unsupported("+", "float", DTA)),
        Scalar::Float(_) => Err(unsupported("+", DTA, "float")),
    }
}

fn datetimes_sub(d: &DatetimeIndex, s: &Scalar) -> PdResult<IndexOutcome> {
    match s {
        Scalar::NaT => Ok(IndexOutcome::Timedeltas(TimedeltaIndex::new(
            vec![NAT; d.len()],
            d.reso(),
        ))),
        Scalar::Timedelta(td) => d.add_timedelta(Some(td), true).map(IndexOutcome::Datetimes),
        Scalar::Offset(o) => d.add_offset(o, true).map(IndexOutcome::Datetimes),
        Scalar::Timestamp(ts) => d.sub_timestamp(Some(ts)).map(IndexOutcome::Timedeltas),
        Scalar::Int(_) => Err(integer_op(DTA)),
        Scalar::Float(_) => Err(unsupported("-", DTA, "float")),
    }
}

/// `tdi <op> s`, or `s <op> tdi` (`reflected`).
fn timedeltas_scalar(
    t: &TimedeltaIndex,
    op: BinOp,
    s: &Scalar,
    reflected: bool,
) -> PdResult<IndexOutcome> {
    match op {
        BinOp::Add => timedeltas_add(t, s, reflected),
        BinOp::Sub if !reflected => timedeltas_sub(t, s),
        // `__rsub__`: `(-self) + other`.
        BinOp::Sub => timedeltas_add(&t.neg(), s, false),
        BinOp::Mul => match s {
            Scalar::Int(i) => t.mul(Number::Int(*i)).map(IndexOutcome::Timedeltas),
            Scalar::Float(f) => t.mul(Number::Float(*f)).map(IndexOutcome::Timedeltas),
            Scalar::NaT | Scalar::Timestamp(_) => {
                Err(unsupported("*", "numpy.ndarray", s.type_name()))
            }
            Scalar::Timedelta(td) => Err(PdError::new(
                "UFuncTypeError",
                format!(
                    "ufunc 'multiply' cannot use operands with types dtype('<m8[{}]') and \
                     dtype('<m8[{}]')",
                    t.unit(),
                    td.unit()
                ),
            )),
            Scalar::Offset(_) => Err(PdError::not_implemented(
                "a TimedeltaIndex times an offset is not ported",
            )),
        },
        BinOp::TrueDiv | BinOp::FloorDiv => {
            let floor = op == BinOp::FloorDiv;
            let td = match s {
                Scalar::Timedelta(td) => Some(td.clone()),
                Scalar::Offset(o @ Offset::Tick(..)) => Some(tick_timedelta(o)?),
                _ => None,
            };
            if let Some(td) = td {
                return Ok(IndexOutcome::Index(match (floor, reflected) {
                    (false, false) => NumArray::Float64(t.truediv_timedelta(Some(&td))),
                    (false, true) => NumArray::Float64(t.rtruediv_timedelta(&td)),
                    (true, false) => t.floordiv_timedelta(Some(&td)),
                    (true, true) => t.rfloordiv_timedelta(&td),
                }));
            }
            if reflected {
                return Err(PdError::type_error(format!(
                    "Cannot divide {} by {TDA}",
                    short_name(s)
                )));
            }
            let symbol = if floor { "//" } else { "/" };
            let number = match s {
                Scalar::Int(i) => Number::Int(*i),
                Scalar::Float(f) => Number::Float(*f),
                other => return Err(unsupported(symbol, "numpy.ndarray", other.type_name())),
            };
            if floor {
                t.floordiv_number(number).map(IndexOutcome::Timedeltas)
            } else {
                t.div_number(number).map(IndexOutcome::Timedeltas)
            }
        }
    }
}

fn timedeltas_add(t: &TimedeltaIndex, s: &Scalar, reflected: bool) -> PdResult<IndexOutcome> {
    match s {
        Scalar::NaT => t.add_timedelta(None, false).map(IndexOutcome::Timedeltas),
        Scalar::Timedelta(td) => t
            .add_timedelta(Some(td), false)
            .map(IndexOutcome::Timedeltas),
        Scalar::Offset(Offset::Day(n)) => t
            .add_timedelta(Some(&day_timedelta(*n)?), false)
            .map(IndexOutcome::Timedeltas),
        Scalar::Offset(o) => t.add_offset(o, false).map(IndexOutcome::Timedeltas),
        Scalar::Timestamp(ts) => t.add_timestamp(Some(ts)).map(IndexOutcome::Datetimes),
        Scalar::Int(_) => Err(integer_op(TDA)),
        Scalar::Float(_) if reflected => Err(unsupported("+", "float", TDA)),
        Scalar::Float(_) => Err(unsupported("+", TDA, "float")),
    }
}

fn timedeltas_sub(t: &TimedeltaIndex, s: &Scalar) -> PdResult<IndexOutcome> {
    match s {
        Scalar::NaT => t.add_timedelta(None, false).map(IndexOutcome::Timedeltas),
        Scalar::Timedelta(td) => t
            .add_timedelta(Some(td), true)
            .map(IndexOutcome::Timedeltas),
        Scalar::Offset(Offset::Day(n)) => t
            .add_timedelta(Some(&day_timedelta(*n)?), true)
            .map(IndexOutcome::Timedeltas),
        Scalar::Offset(o) => t.add_offset(o, true).map(IndexOutcome::Timedeltas),
        Scalar::Timestamp(_) => Err(PdError::type_error(format!(
            "cannot subtract a datelike from a {TDA}"
        ))),
        Scalar::Int(_) => Err(integer_op(TDA)),
        Scalar::Float(_) => Err(unsupported("-", TDA, "float")),
    }
}

/// `left <op> right` for the comparisons, where one operand at least is an index.
///
/// # Errors
///
/// What pandas raises (`ValueError` for indexes of different lengths, `TypeError` for an
/// ordering of values it cannot compare, the `ValueError` of `bool()` of an array where
/// a `Tick` computes `!=`), and `NotImplementedError` for two scalars.
pub fn compare(left: &Operand, op: CmpOp, right: &Operand) -> PdResult<IndexOutcome> {
    use Operand::{Datetimes as D, Scalar as S, Timedeltas as T};
    let len = |o: &Operand| match o {
        D(d) => Some(d.len()),
        T(t) => Some(t.len()),
        S(_) => None,
    };
    if let (Some(a), Some(b)) = (len(left), len(right))
        && a != b
    {
        return Err(PdError::value("Lengths must match to compare"));
    }
    match (left, right) {
        (S(_), S(_)) => Err(PdError::not_implemented(
            "two scalars: see eos_pandas_time::scalar::compare",
        )),
        (S(Scalar::Offset(o)), index) => offset_compare(o, op, index),
        (S(s), index) => compare(index, reflect(op), &S(s.clone())),
        (D(d), S(s)) => datetimes_compare(d, op, s).map(IndexOutcome::Bools),
        (T(t), S(s)) => timedeltas_compare(t, op, s).map(IndexOutcome::Bools),
        (D(a), D(b)) => a.compare_index(b, op).map(IndexOutcome::Bools),
        (T(a), T(b)) => a.compare_index(b, op).map(IndexOutcome::Bools),
        (D(d), T(_)) => invalid_comparison(op, d.len(), &d.dtype()?, TDA).map(IndexOutcome::Bools),
        (T(t), D(_)) => invalid_comparison(op, t.len(), &t.dtype(), DTA).map(IndexOutcome::Bools),
    }
}

/// `offset <op> index`: `BaseOffset.__eq__` gives a Python bool (an index is no
/// offset), `Tick.__eq__` compares its `Timedelta`, `Tick.__ne__` is `not self == other`,
/// and the orderings are the index's reflected ones.
fn offset_compare(o: &Offset, op: CmpOp, index: &Operand) -> PdResult<IndexOutcome> {
    let tick = matches!(o, Offset::Tick(..));
    match op {
        CmpOp::Eq | CmpOp::Ne if !tick => Ok(IndexOutcome::Bool(op == CmpOp::Ne)),
        CmpOp::Eq => compare(
            index,
            op,
            &Operand::Scalar(Scalar::Timedelta(tick_timedelta(o)?)),
        ),
        CmpOp::Ne => {
            let IndexOutcome::Bools(equal) = compare(
                index,
                CmpOp::Eq,
                &Operand::Scalar(Scalar::Timedelta(tick_timedelta(o)?)),
            )?
            else {
                return Err(PdError::not_implemented("Tick != index without an array"));
            };
            match equal.as_slice() {
                [only] => Ok(IndexOutcome::Bool(!only)),
                [] => Err(PdError::value(
                    "The truth value of an empty array is ambiguous. Use `array.size > 0` to \
                     check that an array is not empty.",
                )),
                _ => Err(PdError::value(
                    "The truth value of an array with more than one element is ambiguous. Use \
                     a.any() or a.all()",
                )),
            }
        }
        _ => compare(
            index,
            reflect(op),
            &Operand::Scalar(Scalar::Offset(o.clone())),
        ),
    }
}

fn datetimes_compare(d: &DatetimeIndex, op: CmpOp, s: &Scalar) -> PdResult<Vec<bool>> {
    match s {
        Scalar::NaT => d.compare_scalar(None, op),
        Scalar::Timestamp(ts) => d.compare_scalar(Some(ts), op),
        other => invalid_comparison(op, d.len(), &d.dtype()?, short_name(other)),
    }
}

fn timedeltas_compare(t: &TimedeltaIndex, op: CmpOp, s: &Scalar) -> PdResult<Vec<bool>> {
    match s {
        Scalar::NaT => Ok(t.compare_scalar(None, op)),
        Scalar::Timedelta(td) => Ok(t.compare_scalar(Some(td), op)),
        Scalar::Offset(o @ Offset::Tick(..)) => Ok(t.compare_scalar(Some(&tick_timedelta(o)?), op)),
        other => invalid_comparison(op, t.len(), &t.dtype(), short_name(other)),
    }
}

/// `-index` and `abs(index)`.
///
/// # Errors
///
/// `TypeError` for a `DatetimeIndex`, `NotImplementedError` for a scalar.
pub fn unary(op: UnaryOp, value: &Operand) -> PdResult<IndexOutcome> {
    match (value, op) {
        (Operand::Timedeltas(t), UnaryOp::Neg) => Ok(IndexOutcome::Timedeltas(t.neg())),
        (Operand::Timedeltas(t), UnaryOp::Abs) => Ok(IndexOutcome::Timedeltas(t.abs())),
        (Operand::Datetimes(_), UnaryOp::Neg) => Err(PdError::type_error(format!(
            "bad operand type for unary -: '{DTA}'"
        ))),
        (Operand::Datetimes(_), UnaryOp::Abs) => Err(PdError::type_error(format!(
            "bad operand type for abs(): '{DTA}'"
        ))),
        (Operand::Scalar(_), _) => Err(PdError::not_implemented(
            "a scalar: see eos_pandas_time::scalar::unary",
        )),
    }
}
