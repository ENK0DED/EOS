//! The cache of `pd.to_datetime` (pandas 3.1.2 `core/tools/datetimes.py`: `should_cache`,
//! `_maybe_cache`, `_convert_and_box_cache`, and `Series.map` with a `Series`): above 50
//! values of objects that repeat, pandas converts the unique values and maps every value
//! to the conversion of its unique value by a lookup in the index of the unique values.
//!
//! The unique values are those of the container: `np.array(list)` for a list (numpy's
//! dtype: numbers become one numeric dtype and, next to strings, strings), the objects
//! themselves for an array, an `Index` or a `Series`, made unique by Python's `==` and
//! `hash()` (`unique`). The lookup goes by the dtype pandas infers for the index of the
//! unique values (for an `Index` the object dtype it keeps): a list and an array are
//! converted to that dtype first (`Series(arg, dtype=...)`), a `Series` is looked up as
//! `Index.get_indexer` reads its values. A value the lookup does not find is `NaT`: a
//! string of a list that ends in NUL, whose unique value numpy stored without it.
//!
//! A `float("nan")` is taken for one object (`np.nan`, and the `NaN` of `json`), as the
//! `set` of `should_cache` sees it; distinct `NaN` objects, which that `set` keeps apart,
//! are not modelled (`PORTING.md`). Numeric arrays are not cached: their conversion goes
//! value by value, so the cache gives the same values and errors.

use std::collections::HashMap;

use eos_time::datetime::Naive;
use eos_time::pyint::BigInt;

use crate::construct::{IndexData, maybe_convert_objects};
use crate::dts::ymd_to_days;
use crate::error::{PdError, PdResult};
use crate::index::DatetimeIndex;
use crate::timestamp::{HashKey, Timestamp};
use crate::todatetime::{
    Element, Options, Values, array_to_datetime, array_to_datetime_with_tz, convert_listlike,
    format_is_iso,
};
use crate::unit::{NAT, convert_reso};
use crate::zone::Zone;

/// The container of the values given to `to_datetime`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Container {
    /// A `list` or `tuple`.
    List,
    /// A numpy array of objects.
    Array,
    /// An `Index` of objects.
    Index,
    /// A `Series` of objects (or of the `str` dtype, read as objects).
    Series,
}

/// `_maybe_cache` with the mapping back: the converted values where the cache is used,
/// `None` where pandas converts all of them.
///
/// # Errors
///
/// The errors of the conversion of the unique values, of the conversion of the values
/// to the dtype of the cache index, and of the zones' `utcoffset`.
pub(crate) fn convert_cached(
    container: Container,
    elements: &[Element],
    opts: &Options,
) -> PdResult<Option<DatetimeIndex>> {
    if !should_cache(elements, opts)? {
        return Ok(None);
    }
    // numpy's dtype of a list with an int beyond int64 (uint64, float64 or object) is not
    // ported. For an array, an `Index` and a `Series` `maybe_convert_objects` refuses
    // such an int in the index of the unique values or in the lookup, after the
    // conversion of the unique values and its errors.
    if container == Container::List && elements.iter().any(|e| matches!(e, Element::BigInt(_))) {
        return Err(PdError::not_implemented(
            "the cache of to_datetime over a list with an int beyond int64 is not ported",
        ));
    }
    let arr = match container {
        Container::List => np_array(elements),
        _ => NpArray::Objects(elements.to_vec()),
    };
    let (uniques, _) = unique(&arr)?;
    if uniques.len() == elements.len() {
        return Ok(None);
    }
    let cache_dates = match convert_listlike(&uniques.values(), opts) {
        Ok(index) => index,
        // `to_datetime` catches the `OutOfBoundsDatetime` of `_maybe_cache` of a list or an
        // array and goes on without the cache where errors are coerced.
        Err(err)
            if matches!(container, Container::List | Container::Array)
                && err.class == "OutOfBoundsDatetime"
                && opts.errors != "raise" =>
        {
            return Ok(None);
        }
        Err(err) => return Err(err),
    };
    let index = match container {
        // `Index.unique()` keeps the object dtype.
        Container::Index => IndexData::Objects(uniques.objects()),
        _ => uniques.index()?,
    };
    let (index, kept) = drop_duplicated(index)?;
    let positions = match container {
        Container::List | Container::Array => lookup_converted(&index, &arr, elements)?,
        Container::Index => lookup_objects_of(&index, elements)?,
        Container::Series => lookup_series(&index, elements)?,
    };
    // `kept[k]` is the position of the index's `k`-th value among the converted unique
    // values; a position the lookup gives outside them is an error, not a panic.
    let converted = |k: usize| {
        kept.get(k)
            .and_then(|&j| cache_dates.values().get(j).copied())
            .ok_or_else(|| PdError::new("IndexError", "the cache index is longer than its values"))
    };
    let values = positions
        .iter()
        .map(|p| p.map_or(Ok(NAT), converted))
        .collect::<PdResult<_>>()?;
    Ok(Some(DatetimeIndex::new(
        values,
        cache_dates.reso(),
        cache_dates.tz().cloned(),
    )))
}

/// `should_cache(arg, format=format, unit=unit)`: more than 50 values, and at most 70 %
/// distinct ones among the first tenth (the first 500 above 5,000 values), counted by
/// `len(set(...))`.
///
/// # Errors
///
/// The errors of the zones' `utcoffset` in `hash()`.
fn should_cache(elements: &[Element], opts: &Options) -> PdResult<bool> {
    if opts.unit.is_some() || opts.format.as_deref().is_some_and(format_is_iso) {
        return Ok(false);
    }
    let n = elements.len();
    if n <= 50 {
        return Ok(false);
    }
    let check_count = if n <= 5000 { n / 10 } else { 500 };
    #[allow(clippy::cast_precision_loss)]
    let limit = check_count as f64 * 0.7;
    #[allow(clippy::cast_precision_loss)]
    let distinct = set_len(&elements[..check_count])? as f64;
    Ok(distinct <= limit)
}

/// `len(set(elements))`: Python's `set` keeps its entries' hashes and compares an element
/// only with the entries of its hash, so two equal timestamps of unequal hashes are two
/// entries, whatever the table's layout.
///
/// # Errors
///
/// The errors of the zones' `utcoffset` in `hash()`.
fn set_len(elements: &[Element]) -> PdResult<usize> {
    let mut entries: HashMap<Bucket, Vec<&Element>> = HashMap::new();
    let mut len = 0;
    for e in elements {
        let held = entries.entry(bucket(e)?).or_default();
        let mut found = false;
        for entry in held.iter() {
            if py_eq(entry, e)? {
                found = true;
                break;
            }
        }
        if !found {
            held.push(e);
            len += 1;
        }
    }
    Ok(len)
}

// ---------------------------------------------------------------- numpy

/// A numpy array by dtype.
#[derive(Clone, Debug)]
enum NpArray {
    /// `object`.
    Objects(Vec<Element>),
    /// `<U`: the strings numpy made.
    Strs(Vec<String>),
    /// `float64`.
    Floats(Vec<f64>),
    /// `int64`.
    Ints(Vec<i64>),
    /// `bool`.
    Bools(Vec<bool>),
}

impl NpArray {
    fn len(&self) -> usize {
        match self {
            NpArray::Objects(v) => v.len(),
            NpArray::Strs(v) => v.len(),
            NpArray::Floats(v) => v.len(),
            NpArray::Ints(v) => v.len(),
            NpArray::Bools(v) => v.len(),
        }
    }

    /// The values `_convert_listlike_datetimes` reads (`ensure_object` of strings).
    fn values(&self) -> Values {
        match self {
            NpArray::Objects(v) => Values::Objects(v.clone()),
            NpArray::Strs(v) => Values::Objects(v.iter().cloned().map(Element::Str).collect()),
            NpArray::Floats(v) => Values::Floats(v.clone()),
            NpArray::Ints(v) => Values::Ints(v.clone()),
            NpArray::Bools(v) => Values::Bools(v.clone()),
        }
    }

    /// The elements as Python objects (`tolist()`).
    fn objects(&self) -> Vec<Element> {
        match self {
            NpArray::Objects(v) => v.clone(),
            NpArray::Strs(v) => v.iter().cloned().map(Element::Str).collect(),
            NpArray::Floats(v) => v.iter().map(|&f| Element::Float(f)).collect(),
            NpArray::Ints(v) => v.iter().map(|&i| Element::Int(i)).collect(),
            NpArray::Bools(v) => v.iter().map(|&b| Element::Bool(b)).collect(),
        }
    }

    /// `Index(values)`: the dtype pandas infers (`maybe_convert_objects` without
    /// converting numbers for objects, `str` for `<U`).
    fn index(&self) -> PdResult<IndexData> {
        Ok(match self {
            NpArray::Objects(v) => maybe_convert_objects(v, false)?,
            NpArray::Strs(v) => IndexData::Strs(v.iter().cloned().map(Some).collect()),
            NpArray::Floats(v) => IndexData::Floats(v.clone()),
            NpArray::Ints(v) => IndexData::Ints(v.clone()),
            NpArray::Bools(v) => IndexData::Bools(v.clone()),
        })
    }
}

/// `np.array(list)`: objects next to `None`, `NaT` or a date-time, strings next to a
/// string (numbers written as `str()` writes them, NULs at the end of a string dropped:
/// numpy's fixed-width strings are padded with them), else the widest numeric dtype.
fn np_array(elements: &[Element]) -> NpArray {
    let any = |f: fn(&Element) -> bool| elements.iter().any(f);
    if any(|e| {
        matches!(
            e,
            Element::None
                | Element::NaT
                | Element::DateTime(_)
                | Element::Date(_)
                | Element::Timestamp(_)
        )
    }) {
        return NpArray::Objects(elements.to_vec());
    }
    if any(|e| matches!(e, Element::Str(_))) {
        // A `<U` element is read back without the NULs that end it.
        return NpArray::Strs(
            elements
                .iter()
                .map(|e| match e {
                    Element::Str(s) => s.trim_end_matches('\0').to_owned(),
                    other => number_str(other),
                })
                .collect(),
        );
    }
    if any(|e| matches!(e, Element::Float(_))) {
        return NpArray::Floats(elements.iter().map(number_f64).collect());
    }
    if any(|e| matches!(e, Element::Int(_))) {
        return NpArray::Ints(
            elements
                .iter()
                .map(|e| match e {
                    Element::Int(i) => *i,
                    Element::Bool(b) => i64::from(*b),
                    _ => 0,
                })
                .collect(),
        );
    }
    NpArray::Bools(
        elements
            .iter()
            .map(|e| matches!(e, Element::Bool(true)))
            .collect(),
    )
}

/// `str()` of a number (numpy's text of it in a `<U` array is the same).
fn number_str(e: &Element) -> String {
    match e {
        Element::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Element::Int(i) => i.to_string(),
        Element::Float(f) => eos_numeric::pyfmt::float_repr(*f),
        _ => String::new(),
    }
}

/// `float()` of a number.
fn number_f64(e: &Element) -> f64 {
    match e {
        Element::Bool(b) => f64::from(u8::from(*b)),
        #[allow(clippy::cast_precision_loss)]
        Element::Int(i) => *i as f64,
        Element::Float(f) => *f,
        _ => f64::NAN,
    }
}

/// `pd.unique(arr)`: the unique values in the order they come, and the position of each
/// value's unique value. Objects go by Python's `==` and `hash()`, `NaN` equal to `NaN`;
/// floats by value, `NaN` equal to `NaN` and `-0.0` to `0.0`.
fn unique(arr: &NpArray) -> PdResult<(NpArray, Vec<usize>)> {
    fn by_key<T: Clone, K: std::hash::Hash + Eq>(
        values: &[T],
        key: impl Fn(&T) -> K,
    ) -> (Vec<T>, Vec<usize>) {
        let mut seen: HashMap<K, usize> = HashMap::new();
        let mut uniques = Vec::new();
        let mut codes = Vec::with_capacity(values.len());
        for v in values {
            let code = *seen.entry(key(v)).or_insert_with(|| {
                uniques.push(v.clone());
                uniques.len() - 1
            });
            codes.push(code);
        }
        (uniques, codes)
    }
    Ok(match arr {
        NpArray::Objects(v) => {
            let mut table = ObjectTable::default();
            let mut codes = Vec::with_capacity(v.len());
            for e in v {
                codes.push(table.insert(e)?);
            }
            (NpArray::Objects(table.uniques), codes)
        }
        NpArray::Strs(v) => {
            let (u, c) = by_key(v, Clone::clone);
            (NpArray::Strs(u), c)
        }
        NpArray::Floats(v) => {
            let (u, c) = by_key(v, |f| float_key(*f));
            (NpArray::Floats(u), c)
        }
        NpArray::Ints(v) => {
            let (u, c) = by_key(v, |i| *i);
            (NpArray::Ints(u), c)
        }
        NpArray::Bools(v) => {
            let (u, c) = by_key(v, |b| *b);
            (NpArray::Bools(u), c)
        }
    })
}

/// The key of a float in pandas' float hash table: `NaN` one key, `-0.0` that of `0.0`.
fn float_key(f: f64) -> u64 {
    if f.is_nan() {
        f64::NAN.to_bits()
    } else if f == 0.0 {
        0
    } else {
        f.to_bits()
    }
}

// ---------------------------------------------------------------- Python equality

/// What `hash()` of an element is computed from, or a stand-in where equal elements have
/// equal hashes: two elements can be equal only if their buckets are.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Bucket {
    None,
    NaT,
    NaN,
    /// An int, a bool or a float with no fraction.
    Number(i128),
    /// An int or a float with no fraction beyond `i128`.
    Big(BigInt),
    /// Another float, by its bits.
    Float(u64),
    Str(String),
    Date(i64, u32, u32),
    /// `hash()` of a `datetime` or a `Timestamp`.
    Datetime(HashKey),
}

fn bucket(e: &Element) -> PdResult<Bucket> {
    Ok(match e {
        Element::None => Bucket::None,
        Element::NaT => Bucket::NaT,
        Element::Float(f) if f.is_nan() => Bucket::NaN,
        Element::Bool(b) => Bucket::Number(i128::from(*b)),
        Element::Int(i) => Bucket::Number(i128::from(*i)),
        Element::BigInt(b) => b
            .to_i128()
            .map_or_else(|| Bucket::Big(b.clone()), Bucket::Number),
        Element::Float(f) => match float_integer(*f) {
            Some(i) => Bucket::Number(i),
            None if f.is_finite() && f.trunc() == *f => Bucket::Big(BigInt::from_f64(*f)?),
            None => Bucket::Float(f.to_bits()),
        },
        Element::Str(s) => Bucket::Str(s.clone()),
        Element::Date(d) => Bucket::Date(d.year, d.month, d.day),
        Element::DateTime(d) => {
            let zone = d.dt.tz.clone().map(Zone::Py);
            Bucket::Datetime(datetime_hash_key(&d.dt.n, zone.as_ref())?)
        }
        Element::Timestamp(t) => Bucket::Datetime(t.hash_key()?),
    })
}

/// The value of a float with no fraction, within `i128`.
fn float_integer(f: f64) -> Option<i128> {
    if !(f.is_finite() && f.trunc() == f) {
        return None;
    }
    BigInt::from_f64(f).ok()?.to_i128()
}

/// The key of `datetime.__hash__`, as [`Timestamp::hash_key`] computes it: the fields of
/// a naive value, the UTC microseconds of an aware one with the offset of `fold=0`.
fn datetime_hash_key(naive: &Naive, zone: Option<&Zone>) -> PdResult<HashKey> {
    let Some(zone) = zone else {
        return Ok(HashKey::Naive(*naive));
    };
    let offset = zone.utcoffset(naive, 0)?;
    let days = ymd_to_days(
        naive.year,
        naive.month.cast_signed(),
        naive.day.cast_signed(),
    )
    .unwrap_or(0);
    let local_us = (i128::from(days) * 86_400
        + i128::from(naive.hour) * 3600
        + i128::from(naive.minute) * 60
        + i128::from(naive.second))
        * 1_000_000
        + i128::from(naive.microsecond);
    Ok(HashKey::Aware(local_us - offset.total_microseconds()))
}

/// A `datetime` as `datetime.__eq__` reads it: the fields, the fold and the zone.
struct PyDt<'a> {
    naive: Naive,
    fold: u8,
    zone: Option<std::borrow::Cow<'a, Zone>>,
}

impl PyDt<'_> {
    fn offset(&self, fold: u8) -> PdResult<Option<i128>> {
        self.zone
            .as_ref()
            .map(|z| {
                z.utcoffset(&self.naive, fold)
                    .map(|o| o.total_microseconds())
            })
            .transpose()
    }

    fn wall_us(&self) -> i128 {
        let n = &self.naive;
        let days = ymd_to_days(n.year, n.month.cast_signed(), n.day.cast_signed()).unwrap_or(0);
        (i128::from(days) * 86_400
            + i128::from(n.hour) * 3600
            + i128::from(n.minute) * 60
            + i128::from(n.second))
            * 1_000_000
            + i128::from(n.microsecond)
    }
}

/// `a is b` of two zone objects.
fn zone_is(a: &Zone, b: &Zone) -> bool {
    match (a, b) {
        (Zone::Py(x), Zone::Py(y)) => x.is(y),
        _ => false,
    }
}

/// `datetime.__eq__` of CPython: the fields where both are naive or share the zone
/// object, else the offsets or the UTC instants, unequal where one value's offset
/// depends on its fold (PEP 495).
fn datetime_eq(a: &PyDt<'_>, b: &PyDt<'_>) -> PdResult<bool> {
    let same_zone = match (&a.zone, &b.zone) {
        (None, None) => true,
        (Some(x), Some(y)) => zone_is(x, y),
        _ => false,
    };
    if same_zone {
        return Ok(a.naive == b.naive);
    }
    let (Some(oa), Some(ob)) = (a.offset(a.fold)?, b.offset(b.fold)?) else {
        return Ok(false);
    };
    let equal = if oa == ob {
        a.naive == b.naive
    } else {
        a.wall_us() - oa == b.wall_us() - ob
    };
    if !equal {
        return Ok(false);
    }
    // `pep495_eq_exception`.
    for (dt, offset) in [(a, oa), (b, ob)] {
        if dt.offset(1 - dt.fold.min(1))? != Some(offset) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn element_dt(e: &Element) -> Option<PyDt<'_>> {
    match e {
        Element::DateTime(d) => Some(PyDt {
            naive: d.dt.n,
            fold: d.dt.fold,
            zone: d
                .dt
                .tz
                .clone()
                .map(|t| std::borrow::Cow::Owned(Zone::Py(t))),
        }),
        _ => None,
    }
}

/// `ts.to_pydatetime()`: the fields, the fold and the zone object of a timestamp.
fn timestamp_dt(t: &Timestamp) -> Option<PyDt<'_>> {
    let naive = Naive {
        year: t.year(),
        month: u32::try_from(t.month()).ok()?,
        day: u32::try_from(t.day()).ok()?,
        hour: u32::try_from(t.hour()).ok()?,
        minute: u32::try_from(t.minute()).ok()?,
        second: u32::try_from(t.second()).ok()?,
        microsecond: u32::try_from(t.microsecond()).ok()?,
    };
    Some(PyDt {
        naive,
        fold: t.fold(),
        zone: t.tz().map(std::borrow::Cow::Borrowed),
    })
}

/// Whether the object hash table takes two elements for one: `a is b` or `a == b`
/// (`NaN` equal to `NaN`), for elements of one bucket.
fn py_eq(a: &Element, b: &Element) -> PdResult<bool> {
    Ok(match (a, b) {
        (Element::None, Element::None) | (Element::NaT, Element::NaT) => true,
        (Element::Float(x), Element::Float(y)) if x.is_nan() && y.is_nan() => true,
        (
            Element::Bool(_) | Element::Int(_) | Element::BigInt(_) | Element::Float(_),
            Element::Bool(_) | Element::Int(_) | Element::BigInt(_) | Element::Float(_),
        ) => number_eq(a, b),
        (Element::Str(x), Element::Str(y)) => x == y,
        (Element::Date(x), Element::Date(y)) => {
            (x.year, x.month, x.day) == (y.year, y.month, y.day)
        }
        (Element::DateTime(_), Element::DateTime(_)) => match (element_dt(a), element_dt(b)) {
            (Some(x), Some(y)) => datetime_eq(&x, &y)?,
            _ => false,
        },
        (Element::Timestamp(x), Element::Timestamp(y)) => x == y,
        (Element::Timestamp(t), Element::DateTime(_))
        | (Element::DateTime(_), Element::Timestamp(t)) => {
            // `Timestamp.__richcmp__`: `to_pydatetime()` compared as a `datetime` where
            // the nanoseconds are zero; a `datetime` never equals one with nanoseconds.
            let other = if matches!(a, Element::DateTime(_)) {
                a
            } else {
                b
            };
            match (t.nanosecond(), timestamp_dt(t), element_dt(other)) {
                (0, Some(x), Some(y)) => datetime_eq(&x, &y)?,
                _ => false,
            }
        }
        _ => false,
    })
}

/// `==` of two Python numbers: exact, an int and a float equal where the float has no
/// fraction and the same value.
fn number_eq(a: &Element, b: &Element) -> bool {
    let int = |e: &Element| match e {
        Element::Bool(v) => Some(BigInt::from(i64::from(*v))),
        Element::Int(v) => Some(BigInt::from(*v)),
        Element::BigInt(v) => Some(v.clone()),
        Element::Float(f) if f.is_finite() && f.trunc() == *f => BigInt::from_f64(*f).ok(),
        _ => None,
    };
    match (a, b) {
        (Element::Float(x), Element::Float(y)) => x == y,
        _ => match (int(a), int(b)) {
            (Some(x), Some(y)) => x == y,
            _ => false,
        },
    }
}

/// pandas' `PyObjectHashTable`: the unique elements in the order they come.
///
/// Its khash table keeps no hashes: two equal objects with unequal hashes are taken for
/// one where the probe of the second meets the slot of the first, so the result depends
/// on the size of the table and on the other keys' hashes (those of strings on the
/// process's hash seed). Only timestamps can be such a pair: two beyond `datetime` in
/// two units (`hash(self._value)`), and an aware one with `fold=1` next to the same
/// instant in another zone. The table refuses them.
#[derive(Default)]
struct ObjectTable {
    uniques: Vec<Element>,
    buckets: HashMap<Bucket, Vec<usize>>,
    /// The bucket of each timestamp's instant (aware or naive, nanoseconds).
    instants: HashMap<(bool, i128), Bucket>,
}

impl ObjectTable {
    /// A table of `keys` at their positions, equal keys kept apart (the lookup finds the
    /// first).
    ///
    /// # Errors
    ///
    /// As [`ObjectTable::insert`].
    fn from_keys(keys: Vec<Element>) -> PdResult<ObjectTable> {
        let mut table = ObjectTable::default();
        for (position, key) in keys.into_iter().enumerate() {
            let bucket = table.checked_bucket(&key)?;
            table.buckets.entry(bucket).or_default().push(position);
            table.uniques.push(key);
        }
        Ok(table)
    }

    /// The position of `e`'s unique element, added where there is none.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for a timestamp equal to one of the table with another
    /// hash; the errors of the zones' `utcoffset`.
    fn insert(&mut self, e: &Element) -> PdResult<usize> {
        if let Some(found) = self.find(e)? {
            return Ok(found);
        }
        let bucket = self.checked_bucket(e)?;
        let position = self.uniques.len();
        self.uniques.push(e.clone());
        self.buckets.entry(bucket).or_default().push(position);
        Ok(position)
    }

    /// The position of the first unique element equal to `e`.
    ///
    /// # Errors
    ///
    /// As [`ObjectTable::insert`].
    fn find(&self, e: &Element) -> PdResult<Option<usize>> {
        let bucket = bucket(e)?;
        if let Element::Timestamp(t) = e {
            Self::refuse_other_hash(self.instants.get(&instant(t)), &bucket)?;
        }
        if let Some(candidates) = self.buckets.get(&bucket) {
            for &k in candidates {
                if py_eq(&self.uniques[k], e)? {
                    return Ok(Some(k));
                }
            }
        }
        Ok(None)
    }

    /// The bucket of a key about to be added, its instant noted for a timestamp.
    fn checked_bucket(&mut self, e: &Element) -> PdResult<Bucket> {
        let bucket = bucket(e)?;
        if let Element::Timestamp(t) = e {
            let noted = self
                .instants
                .entry(instant(t))
                .or_insert_with(|| bucket.clone());
            Self::refuse_other_hash(Some(noted), &bucket)?;
        }
        Ok(bucket)
    }

    fn refuse_other_hash(noted: Option<&Bucket>, bucket: &Bucket) -> PdResult<()> {
        match noted {
            Some(other) if other != bucket => Err(PdError::not_implemented(
                "the cache of to_datetime with two equal timestamps of unequal hashes is \
                 not ported: pandas' result depends on the slots of its hash table",
            )),
            _ => Ok(()),
        }
    }
}

/// What `Timestamp.__eq__` compares: the instant, and whether it is aware.
fn instant(t: &Timestamp) -> (bool, i128) {
    (t.tz().is_some(), t.instant_nanoseconds())
}

// ---------------------------------------------------------------- the cache index

/// `cache_array[~cache_array.index.duplicated()]`: the index without its repeated values
/// and, for each value kept, its position among the unique values.
fn drop_duplicated(index: IndexData) -> PdResult<(IndexData, Vec<usize>)> {
    fn first<K: std::hash::Hash + Eq>(keys: impl Iterator<Item = K>) -> Vec<usize> {
        let mut seen = std::collections::HashSet::new();
        keys.enumerate()
            .filter_map(|(i, k)| seen.insert(k).then_some(i))
            .collect()
    }
    let kept = match &index {
        IndexData::Datetimes(d) => first(d.values().iter().copied()),
        IndexData::Strs(v) => first(v.iter().cloned()),
        IndexData::Floats(v) => first(v.iter().map(|f| float_key(*f))),
        IndexData::Ints(v) => first(v.iter().copied()),
        IndexData::Bools(v) => first(v.iter().copied()),
        IndexData::Objects(v) => (0..v.len()).collect(),
    };
    let pick = |n: usize| kept.len() < n;
    let index = match index {
        IndexData::Datetimes(d) if pick(d.len()) => IndexData::Datetimes(DatetimeIndex::new(
            kept.iter().map(|&i| d.values()[i]).collect(),
            d.reso(),
            d.tz().cloned(),
        )),
        IndexData::Strs(v) if pick(v.len()) => {
            IndexData::Strs(kept.iter().map(|&i| v[i].clone()).collect())
        }
        other => other,
    };
    Ok((index, kept))
}

/// `Series(arg, dtype=index.dtype).map(cache)` of a list or an array: the values
/// converted to the dtype of the index, then looked up.
fn lookup_converted(
    index: &IndexData,
    arr: &NpArray,
    elements: &[Element],
) -> PdResult<Vec<Option<usize>>> {
    Ok(match index {
        IndexData::Datetimes(d) => {
            let converted = to_dtype_of(d, elements)?;
            lookup_datetimes(d, &converted)?
        }
        IndexData::Strs(keys) => {
            let table = positions(keys.iter().cloned());
            elements
                .iter()
                .map(|e| table.get(&ensure_str(e)).copied())
                .collect()
        }
        IndexData::Objects(_) => lookup_objects_of(index, elements)?,
        // A numeric index comes from a numeric array, whose values are found as numpy
        // made them.
        _ => {
            let (_, codes) = unique(arr)?;
            codes.into_iter().map(Some).collect()
        }
    })
}

/// `Series(list, dtype="str")`: `str()` of each value, `None` and `NaN` missing.
fn ensure_str(e: &Element) -> Option<String> {
    match e {
        Element::None => None,
        Element::Float(f) if f.is_nan() => None,
        Element::Str(s) => Some(s.clone()),
        other => Some(number_str(other)),
    }
}

/// The values as `Series(arg, dtype=d.dtype)` converts them:
/// `DatetimeArray._from_sequence(arg, dtype=...)` in the unit and the zone of `d`.
fn to_dtype_of(d: &DatetimeIndex, elements: &[Element]) -> PdResult<DatetimeIndex> {
    Ok(match d.tz() {
        Some(zone) => {
            let (values, reso) =
                array_to_datetime_with_tz(elements, zone, Some(d.reso()), &mut false)?;
            DatetimeIndex::new(values, reso, Some(zone.clone()))
        }
        None => {
            let (values, reso, tz) =
                array_to_datetime(elements, "raise", false, Some(d.reso()), None)?;
            DatetimeIndex::new(values, reso, tz)
        }
    })
}

/// `DatetimeIndex.get_indexer(target)` of two indexes of datetimes: the int64 values in
/// the finer unit of the two.
fn lookup_datetimes(index: &DatetimeIndex, target: &DatetimeIndex) -> PdResult<Vec<Option<usize>>> {
    let reso = index.reso().max(target.reso());
    let scaled = |d: &DatetimeIndex| -> PdResult<Vec<i64>> {
        d.values()
            .iter()
            .map(|&v| {
                if v == NAT {
                    Ok(NAT)
                } else {
                    convert_reso(v, d.reso(), reso, false)
                }
            })
            .collect()
    };
    let table = positions(scaled(index)?.into_iter());
    Ok(scaled(target)?
        .iter()
        .map(|v| table.get(v).copied())
        .collect())
}

/// The first position of each key.
fn positions<K: std::hash::Hash + Eq>(keys: impl Iterator<Item = K>) -> HashMap<K, usize> {
    let mut table = HashMap::new();
    for (i, k) in keys.enumerate() {
        table.entry(k).or_insert(i);
    }
    table
}

/// `Index.get_indexer(target)` of an object index: the target as `ensure_index` infers
/// it, a `DatetimeIndex` boxed back into `Timestamp`s (`astype(object)`), looked up by
/// Python's `==` and `hash()`.
fn lookup_objects_of(index: &IndexData, elements: &[Element]) -> PdResult<Vec<Option<usize>>> {
    let IndexData::Objects(keys) = index else {
        return Ok(vec![None; elements.len()]);
    };
    let table = ObjectTable::from_keys(keys.clone())?;
    let target = boxed(maybe_convert_objects(elements, false)?)?;
    target.iter().map(|e| table.find(e)).collect()
}

/// The elements of an inferred index as `astype(object)` gives them.
fn boxed(data: IndexData) -> PdResult<Vec<Element>> {
    Ok(match data {
        IndexData::Datetimes(d) => (0..d.len())
            .map(|i| Ok(d.get(i)?.map_or(Element::NaT, Element::Timestamp)))
            .collect::<PdResult<_>>()?,
        IndexData::Strs(v) => v
            .into_iter()
            .map(|s| s.map_or(Element::Float(f64::NAN), Element::Str))
            .collect(),
        IndexData::Objects(v) => v,
        IndexData::Bools(v) => v.into_iter().map(Element::Bool).collect(),
        IndexData::Ints(v) => v.into_iter().map(Element::Int).collect(),
        IndexData::Floats(v) => v.into_iter().map(Element::Float).collect(),
    })
}

/// `arg.map(cache)` of a `Series`: `cache.index.get_indexer(arg._values)`, the target
/// inferred by `ensure_index`; an index and a target of datetimes go by their values,
/// otherwise both are boxed as objects (`_find_common_type_compat`).
fn lookup_series(index: &IndexData, elements: &[Element]) -> PdResult<Vec<Option<usize>>> {
    let target = maybe_convert_objects(elements, false)?;
    match (index, &target) {
        (IndexData::Datetimes(d), IndexData::Datetimes(t)) => lookup_datetimes(d, t),
        (IndexData::Strs(keys), IndexData::Strs(values)) => {
            let table = positions(keys.iter().cloned());
            Ok(values.iter().map(|v| table.get(v).copied()).collect())
        }
        _ => {
            let table = ObjectTable::from_keys(boxed(index.clone())?)?;
            boxed(target)?.iter().map(|e| table.find(e)).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sample_set_takes_an_int_beyond_int64_for_the_float_of_its_value() -> PdResult<()> {
        let two_to = |n: i32| (0..n).fold(1.0, |x: f64, _| x * 2.0);
        let int_of = |x: f64| BigInt::from_f64(x).map(Element::BigInt);
        // `len({2**64, 2.0**64, 2**130, 2.0**130, 5, 5.0, 2**200, float(2**200),
        // 2**200 + 1, True, 1})` is 6.
        let elements = [
            int_of(two_to(64))?,
            Element::Float(two_to(64)),
            int_of(two_to(130))?,
            Element::Float(two_to(130)),
            Element::Int(5),
            Element::Float(5.0),
            int_of(two_to(200))?,
            Element::Float(two_to(200)),
            Element::BigInt(BigInt::from_f64(two_to(200))?.add(&BigInt::from(1))),
            Element::Bool(true),
            Element::Int(1),
        ];
        assert_eq!(set_len(&elements)?, 6);
        Ok(())
    }
}
