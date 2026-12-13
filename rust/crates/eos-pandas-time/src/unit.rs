//! Units of datetime64 and timedelta64 values: `NPY_DATETIMEUNIT` and pandas' supported
//! resolutions (`dtypes.pyx`, `np_datetime.pyx`).

use crate::error::{PdError, PdResult};
use eos_time::pyint::{floor_div, modulo};

/// The value that stands for `NaT` in every unit: `NPY_NAT`, the smallest `int64`.
pub const NAT: i64 = i64::MIN;

/// `NPY_DATETIMEUNIT` in the order of numpy (coarse to fine), and the generic unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NpyUnit {
    /// `Y`.
    Year,
    /// `M`.
    Month,
    /// `W`.
    Week,
    /// `D`.
    Day,
    /// `h`.
    Hour,
    /// `m`.
    Minute,
    /// `s`.
    Second,
    /// `ms`.
    Milli,
    /// `us`.
    Micro,
    /// `ns`.
    Nano,
    /// `ps`.
    Pico,
    /// `fs`.
    Femto,
    /// `as`.
    Atto,
    /// `NPY_FR_GENERIC`: no unit.
    Generic,
}

/// A resolution pandas supports for `Timestamp`, `Timedelta` and their arrays.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reso {
    /// Seconds.
    S,
    /// Milliseconds.
    Ms,
    /// Microseconds.
    Us,
    /// Nanoseconds.
    Ns,
}

impl Reso {
    /// All supported resolutions, coarse to fine.
    pub const ALL: [Reso; 4] = [Reso::S, Reso::Ms, Reso::Us, Reso::Ns];

    /// `npy_unit_to_abbrev`: `s`, `ms`, `us` or `ns`.
    pub fn abbrev(self) -> &'static str {
        match self {
            Reso::S => "s",
            Reso::Ms => "ms",
            Reso::Us => "us",
            Reso::Ns => "ns",
        }
    }

    /// `npy_unit_to_attrname`.
    pub fn attrname(self) -> &'static str {
        match self {
            Reso::S => "second",
            Reso::Ms => "millisecond",
            Reso::Us => "microsecond",
            Reso::Ns => "nanosecond",
        }
    }

    /// The resolution of an abbreviation `s`, `ms`, `us` or `ns`.
    pub fn from_abbrev(abbrev: &str) -> Option<Reso> {
        Some(match abbrev {
            "s" => Reso::S,
            "ms" => Reso::Ms,
            "us" => Reso::Us,
            "ns" => Reso::Ns,
            _ => return None,
        })
    }

    /// The nanoseconds in one unit of the resolution.
    pub fn nanos_per_unit(self) -> i64 {
        match self {
            Reso::S => 1_000_000_000,
            Reso::Ms => 1_000_000,
            Reso::Us => 1000,
            Reso::Ns => 1,
        }
    }

    /// The `NPY_DATETIMEUNIT` of the resolution.
    pub fn npy(self) -> NpyUnit {
        match self {
            Reso::S => NpyUnit::Second,
            Reso::Ms => NpyUnit::Milli,
            Reso::Us => NpyUnit::Micro,
            Reso::Ns => NpyUnit::Nano,
        }
    }

    /// Units per second (`periods_per_second`).
    pub fn per_second(self) -> i64 {
        match self {
            Reso::S => 1,
            Reso::Ms => 1_000,
            Reso::Us => 1_000_000,
            Reso::Ns => 1_000_000_000,
        }
    }

    /// Units per day (`periods_per_day`).
    pub fn per_day(self) -> i64 {
        self.per_second() * 86_400
    }

    /// Nanoseconds per unit.
    pub fn nanos(self) -> i64 {
        1_000_000_000 / self.per_second()
    }

    /// The factor from the coarser `self` to `finer` (`get_conversion_factor`).
    pub fn factor_to(self, finer: Reso) -> i64 {
        finer.per_second() / self.per_second()
    }
}

impl NpyUnit {
    /// `abbrev_to_npy_unit` (`None` stands for Python's `None`: the generic unit).
    ///
    /// # Errors
    ///
    /// `ValueError("Unrecognized unit {abbrev}")`.
    pub fn from_abbrev(abbrev: Option<&str>) -> PdResult<NpyUnit> {
        let Some(abbrev) = abbrev else {
            return Ok(NpyUnit::Generic);
        };
        Ok(match abbrev {
            "Y" => NpyUnit::Year,
            "M" => NpyUnit::Month,
            "W" => NpyUnit::Week,
            "D" | "d" => NpyUnit::Day,
            "h" => NpyUnit::Hour,
            "m" => NpyUnit::Minute,
            "s" => NpyUnit::Second,
            "ms" => NpyUnit::Milli,
            "us" => NpyUnit::Micro,
            "ns" => NpyUnit::Nano,
            "ps" => NpyUnit::Pico,
            "fs" => NpyUnit::Femto,
            "as" => NpyUnit::Atto,
            _ => return Err(PdError::value(format!("Unrecognized unit {abbrev}"))),
        })
    }

    /// `npy_unit_to_abbrev`.
    pub fn abbrev(self) -> &'static str {
        match self {
            NpyUnit::Year => "Y",
            NpyUnit::Month => "M",
            NpyUnit::Week => "W",
            NpyUnit::Day => "D",
            NpyUnit::Hour => "h",
            NpyUnit::Minute => "m",
            NpyUnit::Second => "s",
            NpyUnit::Milli => "ms",
            NpyUnit::Micro => "us",
            NpyUnit::Nano | NpyUnit::Generic => "ns",
            NpyUnit::Pico => "ps",
            NpyUnit::Femto => "fs",
            NpyUnit::Atto => "as",
        }
    }

    /// `get_supported_reso`: the nearest supported resolution (generic: ns).
    pub fn supported(self) -> Reso {
        match self {
            NpyUnit::Generic => Reso::Ns,
            NpyUnit::Milli => Reso::Ms,
            NpyUnit::Micro => Reso::Us,
            u if u <= NpyUnit::Second => Reso::S,
            _ => Reso::Ns,
        }
    }

    /// `get_default_reso`: microseconds or nanoseconds.
    pub fn default_reso(self) -> Reso {
        match self {
            NpyUnit::Nano | NpyUnit::Pico | NpyUnit::Femto | NpyUnit::Atto | NpyUnit::Generic => {
                Reso::Ns
            }
            _ => Reso::Us,
        }
    }
}

/// Python's `divmod` of `int64` values (Cython without `cdivision`) for the constant
/// divisors of this crate (`d > 0`; a zero divisor panics, so it is not public).
pub(crate) fn floor_divmod(n: i64, d: i64) -> (i64, i64) {
    (floor_div(n, d), modulo(n, d))
}

/// `convert_reso(value, from_reso, to_reso, round_ok)`.
///
/// # Errors
///
/// `ValueError("Cannot losslessly convert units")` for a lossy conversion without
/// `round_ok`, `OverflowError("result would overflow")` for one out of the `int64` range.
pub fn convert_reso(value: i64, from: Reso, to: Reso, round_ok: bool) -> PdResult<i64> {
    if from == to {
        Ok(value)
    } else if to < from {
        let (div, rem) = floor_divmod(value, to.factor_to(from));
        if rem > 0 && !round_ok {
            return Err(PdError::value("Cannot losslessly convert units"));
        }
        Ok(div)
    } else {
        let mult = from.factor_to(to);
        let limit = i64::MAX / mult;
        if value > limit || value < -limit {
            return Err(PdError::overflow("result would overflow"));
        }
        Ok(value * mult)
    }
}

/// The bytes C's `isspace` accepts, which `strtol` skips.
fn c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// C's `strtol(text + start, &end, 10)`: `None` where no digit follows (end = start),
/// else the end and the value, saturated to `i64` as on a 64-bit `long`.
fn strtol(b: &[u8], start: usize) -> Option<(usize, i64)> {
    let mut i = start;
    while i < b.len() && c_space(b[i]) {
        i += 1;
    }
    let negative = match b.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let digits = i;
    let mut value: i128 = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        value = (value * 10 + i128::from(b[i] - b'0')).min(i128::from(u64::MAX));
        i += 1;
    }
    if i == digits {
        return None;
    }
    let value = if negative { -value } else { value };
    let value = i64::try_from(value).unwrap_or(if negative { i64::MIN } else { i64::MAX });
    Some((i, value))
}

/// `parse_datetime_unit_from_string`.
fn metadata_unit(text: &[u8]) -> Option<NpyUnit> {
    Some(match text {
        b"Y" => NpyUnit::Year,
        b"M" => NpyUnit::Month,
        b"W" => NpyUnit::Week,
        b"D" => NpyUnit::Day,
        b"h" => NpyUnit::Hour,
        b"m" => NpyUnit::Minute,
        b"s" => NpyUnit::Second,
        b"ms" => NpyUnit::Milli,
        b"us" | b"\xce\xbcs" => NpyUnit::Micro,
        b"ns" => NpyUnit::Nano,
        b"ps" => NpyUnit::Pico,
        b"fs" => NpyUnit::Femto,
        b"as" => NpyUnit::Atto,
        b"generic" => NpyUnit::Generic,
        _ => return None,
    })
}

/// The unit after `self`, for the divisors of seconds and finer.
fn finer(unit: NpyUnit, steps: usize) -> NpyUnit {
    const ORDER: [NpyUnit; 7] = [
        NpyUnit::Second,
        NpyUnit::Milli,
        NpyUnit::Micro,
        NpyUnit::Nano,
        NpyUnit::Pico,
        NpyUnit::Femto,
        NpyUnit::Atto,
    ];
    let at = ORDER.iter().position(|u| *u == unit).unwrap_or(0);
    ORDER.get(at + steps).copied().unwrap_or(NpyUnit::Atto)
}

/// `convert_datetime_divisor_to_multiple`: the base unit of `[{unit}/{den}]`.
fn divisor_unit(base: NpyUnit, den: i32, shown: &str) -> PdResult<NpyUnit> {
    use NpyUnit::{Day, Hour, Milli, Minute, Month, Second, Week, Year};
    if base == NpyUnit::Generic {
        return Err(PdError::value("Can't use 'den' divisor with generic units"));
    }
    if den == 0 {
        // numpy divides by the divisor in C: the process dies of SIGFPE.
        return Err(PdError::not_implemented(format!(
            "numpy crashes (SIGFPE) on the divisor 0 in datetime metadata \"{shown}\""
        )));
    }
    // `_multiples_table`; a week tries a fourth entry 0 (of the unit `Y`) that every
    // divisor divides.
    let (totry, units): (&[i64], Vec<NpyUnit>) = match base {
        Year => (&[12, 52, 365], vec![Month, Week, Day]),
        Month => (&[4, 30, 720], vec![Week, Day, Hour]),
        Week => (&[7, 168, 10_080, 0], vec![Day, Hour, Minute, Year]),
        Day => (&[24, 1440, 86_400], vec![Hour, Minute, Second]),
        Hour => (&[60, 3600], vec![Minute, Second]),
        Minute => (&[60, 60_000], vec![Second, Milli]),
        NpyUnit::Atto => (&[], Vec::new()),
        NpyUnit::Femto => (&[1000], vec![finer(base, 1)]),
        _ => (&[1000, 1_000_000], vec![finer(base, 1), finer(base, 2)]),
    };
    totry
        .iter()
        .zip(units)
        .find(|(t, _)| **t % i64::from(den) == 0)
        .map(|(_, unit)| unit)
        .ok_or_else(|| {
            PdError::value(format!(
                "divisor ({den}) is not a multiple of a lower-unit in datetime metadata \"{shown}\""
            ))
        })
}

/// `_check_for_commastring` of numpy's `descriptor.c`: a comma outside square brackets
/// (the string `{prefix}[{unit}]` never starts with a digit or `()`).
fn has_comma_outside_brackets(text: &str) -> bool {
    let mut depth: i64 = 0;
    for b in text.bytes() {
        match b {
            b',' if depth == 0 => return true,
            b'[' => depth += 1,
            b']' => depth -= 1,
            _ => {}
        }
    }
    false
}

/// `_commastring(astr)` of `numpy/_core/_internal.py`: the items of a comma-separated
/// dtype string, each the dtype text with its byte order (`'<'`, `'='` and `'|'` dropped:
/// little-endian is native here), and whether it is a list (a separator was read).
///
/// # Errors
///
/// Its `ValueError`s 'format number N of "astr" is not recognized' where an item is not
/// followed by a separator, and "inconsistent byte-order specification ..." for an item
/// with two byte orders; `NotImplementedError` for an item with a repeat count, which
/// `_commastring` reads with `ast.literal_eval` (and a `DeprecationWarning` for one in
/// parentheses).
fn commastring(astr: &str) -> PdResult<(Vec<String>, bool)> {
    let space = crate::todatetime::PY_SPACE;
    let format_re = regex::Regex::new(
        r"^(?P<order1>[<>|=]?)(?P<repeats> *[(]?[ ,0-9]*[)]? *)(?P<order2>[<>|=]?)(?P<dtype>[A-Za-z0-9.?]*(?:\[[a-zA-Z0-9,.]+\])?)",
    )
    .map_err(|e| PdError::not_implemented(format!("format_re: {e}")))?;
    let sep_re = regex::Regex::new(&format!("^{space}*,{space}*"))
        .map_err(|e| PdError::not_implemented(format!("sep_re: {e}")))?;
    let space_re = regex::Regex::new(&format!("^{space}+$"))
        .map_err(|e| PdError::not_implemented(format!("space_re: {e}")))?;
    let not_recognized =
        |n: usize| PdError::value(format!("format number {n} of \"{astr}\" is not recognized"));
    // `_convorder`: `'='` is the native order, little-endian here.
    let convorder = |order: &str| {
        if order == "=" {
            "<".to_owned()
        } else {
            order.to_owned()
        }
    };
    let mut items = Vec::new();
    let mut is_list = false;
    let mut start = 0;
    while start < astr.len() {
        // The pattern can match the empty string, so it always matches.
        let Some(caps) = format_re.captures(&astr[start..]) else {
            return Err(not_recognized(items.len() + 1));
        };
        let group = |name: &str| caps.name(name).map_or("", |m| m.as_str());
        let (order1, repeats, order2, dtype) = (
            group("order1"),
            group("repeats"),
            group("order2"),
            group("dtype"),
        );
        start += caps.get(0).map_or(0, |m| m.end());
        if start < astr.len() {
            if space_re.is_match(&astr[start..]) {
                start = astr.len();
            } else {
                let sep = sep_re
                    .find(&astr[start..])
                    .ok_or_else(|| not_recognized(items.len() + 1))?;
                start += sep.end();
                is_list = true;
            }
        }
        let order = if order2.is_empty() {
            order1.to_owned()
        } else if order1.is_empty() {
            order2.to_owned()
        } else {
            let (o1, o2) = (convorder(order1), convorder(order2));
            if o1 != o2 {
                return Err(PdError::value(format!(
                    "inconsistent byte-order specification {o1} and {o2}"
                )));
            }
            o1
        };
        let order = if matches!(order.as_str(), "|" | "=" | "<") {
            ""
        } else {
            order.as_str()
        };
        if !repeats.is_empty() {
            return Err(PdError::not_implemented(format!(
                "the repeat count {repeats:?} of a comma-separated dtype (\"{astr}\") is not ported"
            )));
        }
        items.push(format!("{order}{dtype}"));
    }
    Ok((items, is_list))
}

/// The keys of `np.sctypeDict` (numpy 2.4.6 on x86-64 Linux) that are strings.
const TYPE_DICT: &[&str] = &[
    "a",
    "bool",
    "bool_",
    "byte",
    "bytes",
    "bytes_",
    "cdouble",
    "clongdouble",
    "complex",
    "complex128",
    "complex256",
    "complex64",
    "csingle",
    "datetime64",
    "double",
    "float",
    "float128",
    "float16",
    "float32",
    "float64",
    "half",
    "int",
    "int16",
    "int32",
    "int64",
    "int8",
    "int_",
    "intc",
    "intp",
    "long",
    "longdouble",
    "longlong",
    "object",
    "object_",
    "short",
    "single",
    "str",
    "str_",
    "timedelta64",
    "ubyte",
    "uint",
    "uint16",
    "uint32",
    "uint64",
    "uint8",
    "uintc",
    "uintp",
    "ulong",
    "ulonglong",
    "unicode",
    "ushort",
    "void",
];

/// The type characters `PyArray_DescrFromType` takes (numpy 2.4.6).
const TYPE_CHARS: &str = "?BDFGHILMNOPQSTUVbcdefghilmnpq";

/// The aliases numpy 2.0 removed, which `_convert_from_str` names in its error.
const REMOVED_ALIASES: &[&str] = &[
    "int0", "uint0", "void0", "object0", "str0", "bytes0", "bool8",
];

/// `PyArray_TypestrConvert(itemsize, kind)` on x86-64 Linux (with `float128`) for the
/// kinds other than `S`, `a`, `U` and `V`: whether it gives a type.
fn typestr_converts(itemsize: i64, kind: u8) -> bool {
    match kind {
        b'b' => itemsize == 1,
        b'i' | b'u' => matches!(itemsize, 1 | 2 | 4 | 8),
        b'f' => matches!(itemsize, 2 | 4 | 8 | 16),
        b'c' => matches!(itemsize, 8 | 16 | 32),
        b'O' => matches!(itemsize, 4 | 8),
        b'M' | b'm' => itemsize == 8,
        _ => false,
    }
}

/// `_check_for_commastring`: a digit first (or after a byte order), `()` first (or after
/// a byte order), or a comma outside square brackets.
fn is_commastring(text: &str) -> bool {
    let b = text.as_bytes();
    let byteorder = |c: u8| matches!(c, b'<' | b'>' | b'=' | b'|');
    b.first().is_some_and(u8::is_ascii_digit)
        || (b.len() > 1 && byteorder(b[0]) && b[1].is_ascii_digit())
        || b.starts_with(b"()")
        || (b.len() > 3 && byteorder(b[0]) && b[1..].starts_with(b"()"))
        || has_comma_outside_brackets(text)
}

/// The length of the prefix `is_datetime_typestr` finds: `M8` and `m8`, `datetime64`,
/// `timedelta64`.
fn datetime_typestr_prefix(text: &str) -> Option<usize> {
    if text.starts_with("M8") || text.starts_with("m8") {
        Some(2)
    } else if text.starts_with("datetime64") {
        Some(10)
    } else if text.starts_with("timedelta64") {
        Some(11)
    } else {
        None
    }
}

/// `np.dtype(text)` of one item of a comma-separated dtype string (`_convert_from_str`):
/// whether numpy makes a dtype of it.
///
/// # Errors
///
/// `TypeError` "data type '...' not understood", the `TypeError` of a removed alias and
/// those of datetime metadata (after the `DeprecationWarning` of the alias `a`);
/// `NotImplementedError` for an item that is itself a comma-separated string.
fn check_dtype_str(obj: &str) -> PdResult<()> {
    let fail = || {
        PdError::type_error(format!(
            "data type {} not understood",
            eos_time::pystr::repr(obj)
        ))
    };
    let deprecated_a = || {
        crate::warn::warn(
            "DeprecationWarning",
            "Data type alias 'a' was deprecated in NumPy 2.0. Use the 'S' alias instead.",
        );
    };
    if obj.is_empty() {
        return Err(fail());
    }
    if is_commastring(obj) {
        return Err(PdError::not_implemented(format!(
            "the dtype string {obj:?} inside a comma-separated dtype is not ported"
        )));
    }
    let typ = obj.strip_prefix(['<', '>', '=', '|']).unwrap_or(obj);
    if typ.is_empty() {
        return Err(fail());
    }
    if let Some(prefix) = datetime_typestr_prefix(typ) {
        metastr_unit(&typ[prefix..])?;
        return Ok(());
    }
    let b = typ.as_bytes();
    let found = if let [only] = b {
        TYPE_CHARS.as_bytes().contains(only)
    } else {
        // `strtol(type + 1, &typeend, 10)`: an item holds no white space or sign.
        let digits = b[1..].iter().take_while(|c| c.is_ascii_digit()).count();
        let value = b[1..=digits]
            .iter()
            .try_fold(0_i64, |v, &d| {
                v.checked_mul(10)?.checked_add(i64::from(d - b'0'))
            })
            .unwrap_or(i64::MAX);
        if value > i64::from(i32::MAX) {
            return Err(fail());
        }
        if digits > 0 && 1 + digits == b.len() {
            match b[0] {
                b'S' | b'V' => return Ok(()),
                b'a' => {
                    deprecated_a();
                    return Ok(());
                }
                b'U' if value > i64::from(i32::MAX / 4) => return Err(fail()),
                b'U' => return Ok(()),
                kind => value != 0 && typestr_converts(value, kind),
            }
        } else {
            false
        }
    };
    if found {
        return Ok(());
    }
    // The lookup of the whole text in `typeDict`.
    if TYPE_DICT.contains(&obj) {
        if typ == "a" {
            deprecated_a();
        }
        return Ok(());
    }
    if REMOVED_ALIASES.contains(&typ) {
        return Err(PdError::type_error(format!(
            "Alias {} was removed in NumPy 2.0. Use a name without a digit at the end.",
            eos_time::pystr::repr(obj)
        )));
    }
    Err(fail())
}

/// `get_unit_from_dtype(np.dtype(f"{prefix}[{unit}]"))` for the prefix `M8` or `m8`.
///
/// numpy reads a dtype string with a comma outside square brackets as a list of formats
/// (`_commastring`) before it looks at datetime metadata.
///
/// # Errors
///
/// The errors of `_commastring`, then those of `np.dtype` of each item in order
/// (`_convert_from_list`), `NotImplementedError` where numpy makes the structured dtype
/// (on which pandas' unit lookup reads outside the metadata and crashes); else the
/// errors of [`datetime64_unit`].
pub fn dtype_unit(prefix: &str, unit: &str) -> PdResult<NpyUnit> {
    let astr = format!("{prefix}[{unit}]");
    if has_comma_outside_brackets(&astr) {
        let (items, is_list) = commastring(&astr)?;
        if !is_list {
            return Err(PdError::not_implemented(format!(
                "the comma-separated dtype \"{astr}\" of one item is not ported"
            )));
        }
        // `_convert_from_list` leaves out an empty last item.
        let n = items.len() - usize::from(items.last().is_some_and(String::is_empty));
        if n == 0 {
            return Err(PdError::value("Expected at least one field name"));
        }
        for item in &items[..n] {
            check_dtype_str(item)?;
        }
        return Err(PdError::not_implemented(format!(
            "numpy reads \"{astr}\" as a structured dtype, on which pandas crashes"
        )));
    }
    datetime64_unit(unit)
}

/// `get_unit_from_dtype(np.dtype(f"M8[{unit}]"))`: the base unit of numpy's datetime
/// metadata (`parse_datetime_metadata_from_metastr`), with the multiplier (`"3s"` is
/// seconds) and the divisor (`"s/1000"` is milliseconds).
///
/// # Errors
///
/// numpy's `TypeError`s "Invalid datetime metadata string ..." and "Invalid datetime
/// unit in metadata string ...", its `ValueError`s of the divisor, and
/// `NotImplementedError` for a zero divisor, on which numpy crashes.
pub fn datetime64_unit(unit: &str) -> PdResult<NpyUnit> {
    metastr_unit(&format!("[{unit}]"))
}

/// `parse_datetime_metadata_from_metastr(metastr)`: the empty string is generic, else
/// `[...]` as [`datetime64_unit`] reads it.
///
/// # Errors
///
/// As [`datetime64_unit`].
fn metastr_unit(metastr: &str) -> PdResult<NpyUnit> {
    if metastr.is_empty() {
        return Ok(NpyUnit::Generic);
    }
    // numpy formats the string with `%s`, which stops at a NUL.
    let shown = metastr.split('\0').next().unwrap_or_default().to_owned();
    let b = metastr.as_bytes();
    let bad = |pos: usize| {
        PdError::type_error(if pos == 0 {
            format!("Invalid datetime metadata string \"{shown}\"")
        } else {
            format!("Invalid datetime metadata string \"{shown}\" at position {pos}")
        })
    };
    if b.len() < 3 {
        return Err(bad(0));
    }
    // `*substr++ != '['` has moved past the first character.
    if b[0] != b'[' {
        return Err(bad(1));
    }
    let mut end = 1;
    while end < b.len() && b[end] != b']' {
        end += 1;
    }
    if end == b.len() || end == 1 {
        return Err(bad(end));
    }
    // `parse_datetime_extended_unit_from_string` on `b[1..end]`.
    let mut at = 1;
    if let Some((num_end, num)) = strtol(b, at) {
        if num > i64::from(i32::MAX) || num < 0 {
            return Err(bad(at));
        }
        at = num_end;
    }
    let mut unit_end = at;
    while unit_end < end && b[unit_end] != b'/' {
        unit_end += 1;
    }
    if unit_end == at {
        return Err(bad(at));
    }
    let base = metadata_unit(&b[at..unit_end]).ok_or_else(|| {
        PdError::type_error(format!(
            "Invalid datetime unit in metadata string \"{shown}\""
        ))
    })?;
    let mut base_unit = base;
    if unit_end < end {
        let den_start = unit_end + 1;
        match strtol(b, den_start) {
            Some((den_end, den)) if b.get(den_end) == Some(&b']') => {
                // `(int)strtol(...)`.
                #[allow(clippy::cast_possible_truncation)]
                let den = den as i32;
                if den != 1 {
                    base_unit = divisor_unit(base, den, &shown)?;
                }
                end = den_end;
            }
            _ => return Err(bad(den_start)),
        }
    }
    if end + 1 != b.len() {
        return Err(bad(end + 1));
    }
    Ok(base_unit)
}
