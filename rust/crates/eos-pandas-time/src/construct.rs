//! The index constructors of pandas 3.1.1 for a list of objects: `pd.DatetimeIndex(list,
//! tz=...)` (`DatetimeArray._from_sequence_not_strict` with `_sequence_to_dt64`) and
//! `pd.Index(list)` (`sanitize_array` with `lib.maybe_convert_objects`), which keeps an
//! object index unless the values infer a `datetime64`, `str`, `bool`, `int64` or
//! `float64` dtype.

use crate::error::{PdError, PdResult};
use crate::index::DatetimeIndex;
use crate::todatetime::{Element, array_to_datetime, array_to_datetime_with_tz};
use crate::unit::{NAT, Reso};
use crate::zone::{TzArg, Zone, maybe_get_tz, tz_compare};

/// The values of an `Index` by the dtype pandas infers.
#[derive(Clone, Debug)]
pub enum IndexData {
    /// `object`: the elements as given.
    Objects(Vec<Element>),
    /// `str` (`StringDtype(na_value=nan)`): `None` for a missing value.
    Strs(Vec<Option<String>>),
    /// `bool`.
    Bools(Vec<bool>),
    /// `int64`.
    Ints(Vec<i64>),
    /// `float64` (`NaN` for a missing value).
    Floats(Vec<f64>),
    /// `datetime64[unit]` or `datetime64[unit, tz]`: a `DatetimeIndex`.
    Datetimes(DatetimeIndex),
}

/// `pd.DatetimeIndex(data, tz=tz)` of a list: `tz` is `None` when not passed and
/// `Some(TzArg::None)` for an explicit `tz=None`, which refuses aware values.
///
/// A list of ints only is taken as nanoseconds since the epoch (UTC where `tz` is given);
/// with a zone the elements go through `array_to_datetime_with_tz`, which takes naive
/// values as wall times in `tz`; without one through `array_to_datetime`, whose zone
/// found in the values becomes the zone of the index.
///
/// # Errors
///
/// What pandas raises: the errors of `maybe_get_tz` and of the conversions, and the
/// `ValueError` of aware values with `tz=None`. `NotImplementedError`, before anything
/// else, for a `Timestamp` outside the years 1 to 9999 with a zone: pandas stores a
/// surrogate year for UTC and raises "year 10000 is out of range" for other zones.
pub fn datetime_index(data: &[Element], tz: Option<&TzArg>) -> PdResult<DatetimeIndex> {
    let zoned = tz.is_some_and(|arg| !matches!(arg, TzArg::None));
    let beyond =
        |e: &Element| matches!(e, Element::Timestamp(t) if !(1..=9999).contains(&t.year()));
    if zoned && data.iter().any(beyond) {
        return Err(PdError::not_implemented(
            "DatetimeIndex(..., tz=...) of a Timestamp outside the years 1 to 9999 is not \
             ported: pandas stores a surrogate year for UTC and raises for other zones",
        ));
    }
    let explicit_tz_none = matches!(tz, Some(TzArg::None));
    let tz = match tz {
        None => None,
        Some(arg) => maybe_get_tz(arg)?,
    };
    let (values, reso, tz) = if infers_integer(data) {
        // `data.astype(np.int64)` viewed as `M8[ns]`: an int beyond int64 overflows.
        let ints = data
            .iter()
            .map(|e| match e {
                Element::Int(i) => Ok(*i),
                Element::BigInt(b) => b
                    .to_i64()
                    .ok_or_else(|| PdError::overflow("Python int too large to convert to C long")),
                _ => Ok(NAT),
            })
            .collect::<PdResult<_>>()?;
        (ints, Reso::Ns, tz)
    } else if let Some(zone) = tz {
        let (values, reso) = array_to_datetime_with_tz(data, &zone, None, &mut false)?;
        (values, reso, Some(zone))
    } else {
        array_to_datetime(data, "raise", false, None, None)?
    };
    if tz.is_some() && explicit_tz_none {
        return Err(PdError::value(
            "Passed data is timezone-aware, incompatible with 'tz=None'. Use \
             obj.tz_localize(None) instead.",
        ));
    }
    Ok(DatetimeIndex::new(values, reso, tz))
}

/// `lib.infer_dtype(data, skipna=False) == "integer"`: a list of ints only.
fn infers_integer(data: &[Element]) -> bool {
    !data.is_empty()
        && data
            .iter()
            .all(|e| matches!(e, Element::Int(_) | Element::BigInt(_)))
}

/// `pd.Index(data)` of a list: `maybe_convert_objects(..., convert_non_numeric=True,
/// dtype_if_all_nat=np.dtype("M8[s]"))` of its object array, or an object index for an
/// empty list (`np.array([], dtype=object)`, whose numbers are not converted).
///
/// # Errors
///
/// The errors of `DatetimeIndex(objects)` but `OutOfBoundsDatetime`, which keeps the
/// objects.
pub fn index(data: &[Element]) -> PdResult<IndexData> {
    maybe_convert_objects(data, !data.is_empty())
}

/// What the loop of `maybe_convert_objects` has seen.
#[derive(Default)]
struct Seen {
    null: bool,
    nat: bool,
    nan: bool,
    bool_: bool,
    float: bool,
    int: bool,
    object: bool,
    datetime: bool,
    datetimetz: bool,
    str_: bool,
}

impl Seen {
    fn numeric(&self) -> bool {
        self.float || self.int
    }

    fn is_bool(&self) -> bool {
        self.bool_
            && !(self.datetime || self.datetimetz || self.nat || self.numeric() || self.object)
            && !(self.nan || self.null)
    }
}

/// `lib.maybe_convert_objects(objects, convert_numeric=convert_numeric,
/// convert_non_numeric=True, dtype_if_all_nat=np.dtype("M8[s]"))`.
///
/// # Errors
///
/// See [`index`].
pub fn maybe_convert_objects(objects: &[Element], convert_numeric: bool) -> PdResult<IndexData> {
    let mut seen = Seen::default();
    let mut floats = Vec::with_capacity(objects.len());
    let mut ints = Vec::with_capacity(objects.len());
    let mut bools = Vec::with_capacity(objects.len());
    for val in objects {
        match val {
            Element::None => {
                seen.null = true;
                floats.push(f64::NAN);
            }
            Element::NaT => seen.nat = true,
            Element::Float(f) if f.is_nan() => {
                seen.nan = true;
                floats.push(*f);
            }
            Element::Bool(b) => {
                seen.bool_ = true;
                bools.push(*b);
                if !convert_numeric {
                    break;
                }
            }
            Element::Float(f) => {
                seen.float = true;
                floats.push(*f);
                if !convert_numeric {
                    break;
                }
            }
            Element::Int(i) => {
                seen.int = true;
                #[allow(clippy::cast_precision_loss)]
                floats.push(*i as f64);
                if !seen.null {
                    ints.push(*i);
                }
                if !convert_numeric {
                    break;
                }
            }
            Element::DateTime(_) | Element::Timestamp(_) => {
                if tzinfo(val).is_some() {
                    seen.datetimetz = true;
                } else {
                    // `convert_to_tsobject(val, None, None, 0, 0)` raises
                    // `OutOfBoundsDatetime` for no `datetime` and no `Timestamp`.
                    seen.datetime = true;
                }
                break;
            }
            Element::Str(_) => {
                seen.str_ = true;
                break;
            }
            Element::Date(_) => {
                seen.object = true;
                break;
            }
            Element::BigInt(_) => {
                return Err(PdError::not_implemented(
                    "an int beyond int64 in Index(...) is not ported: pandas makes a uint64 \
                     or an object index of it",
                ));
            }
        }
    }

    if seen.datetimetz {
        if is_datetime_with_singletz_array(objects)
            && let Some(index) = datetime_index_or_oob(objects)?
        {
            return Ok(IndexData::Datetimes(index));
        }
        seen.object = true;
    } else if seen.datetime {
        if is_datetime_or_datetime64_array(objects)
            && let Some(index) = datetime_index_or_oob(objects)?
        {
            return Ok(IndexData::Datetimes(index));
        }
        seen.object = true;
    } else if seen.str_ {
        if let Some(strs) = string_array(objects) {
            return Ok(IndexData::Strs(strs));
        }
        seen.object = true;
    } else if seen.nat {
        if !seen.object && !seen.numeric() && !seen.bool_ {
            return Ok(IndexData::Datetimes(DatetimeIndex::new(
                vec![NAT; objects.len()],
                Reso::S,
                None,
            )));
        }
        seen.object = true;
    }

    if !convert_numeric {
        return Ok(IndexData::Objects(objects.to_vec()));
    }
    if seen.bool_ {
        if seen.is_bool() {
            return Ok(IndexData::Bools(bools));
        }
        seen.object = true;
    }
    if !seen.object {
        if seen.null || seen.nan {
            if seen.float || seen.int || seen.nan {
                return Ok(IndexData::Floats(floats));
            }
        } else if seen.float {
            return Ok(IndexData::Floats(floats));
        } else if seen.int {
            return Ok(IndexData::Ints(ints));
        }
    }
    Ok(IndexData::Objects(objects.to_vec()))
}

/// `DatetimeIndex(objects)`, `None` where it raises `OutOfBoundsDatetime`.
fn datetime_index_or_oob(objects: &[Element]) -> PdResult<Option<DatetimeIndex>> {
    match datetime_index(objects, None) {
        Ok(index) => Ok(Some(index)),
        Err(err) if err.class == "OutOfBoundsDatetime" => Ok(None),
        Err(err) => Err(err),
    }
}

/// `getattr(val, "tzinfo", None)`.
fn tzinfo(val: &Element) -> Option<Zone> {
    match val {
        Element::DateTime(d) => d.dt.tz.clone().map(Zone::Py),
        Element::Timestamp(t) => t.tz().cloned(),
        _ => None,
    }
}

/// `val is not NaT and val is not None and not util.is_nan(val)`.
fn is_present(val: &Element) -> bool {
    !matches!(val, Element::NaT | Element::None) && !matches!(val, Element::Float(f) if f.is_nan())
}

/// `is_datetime_with_singletz_array(values)`: the `tzinfo` of every present value compares
/// equal to that of the first.
fn is_datetime_with_singletz_array(values: &[Element]) -> bool {
    let Some(first) = values.iter().position(is_present) else {
        return false;
    };
    let base_tz = tzinfo(&values[first]);
    values[first..]
        .iter()
        .filter(|v| is_present(v))
        .all(|v| tz_compare(base_tz.as_ref(), tzinfo(v).as_ref()))
}

/// `is_datetime_or_datetime64_array(values)` (skipping nulls): every value is a naive
/// `datetime` or `None`, `NaN` or `NaT`, and one is no `None` or `NaN`.
fn is_datetime_or_datetime64_array(values: &[Element]) -> bool {
    let mut all_generic_na = true;
    for val in values {
        let typed =
            matches!(val, Element::DateTime(_) | Element::Timestamp(_)) && tzinfo(val).is_none();
        let null = !is_present(val);
        if !matches!(val, Element::None) && !matches!(val, Element::Float(f) if f.is_nan()) {
            all_generic_na = false;
        }
        if !typed && !null {
            return false;
        }
    }
    !values.is_empty() && !all_generic_na
}

/// `is_string_array(values, skipna=True)`: the strings, `None` for `None` and `NaN`, where
/// every value is one of these.
fn string_array(values: &[Element]) -> Option<Vec<Option<String>>> {
    let mut out = Vec::with_capacity(values.len());
    for val in values {
        match val {
            Element::Str(s) => out.push(Some(s.clone())),
            Element::None => out.push(None),
            Element::Float(f) if f.is_nan() => out.push(None),
            _ => return None,
        }
    }
    Some(out)
}
