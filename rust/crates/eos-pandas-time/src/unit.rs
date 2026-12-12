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

/// `_commastring(astr)` of `numpy/_core/_internal.py` up to its first error: the
/// `ValueError` 'format number N of "astr" is not recognized' where an item is not
/// followed by a separator, `Ok(())` where every item is recognized.
fn commastring(astr: &str) -> PdResult<()> {
    let space = crate::todatetime::PY_SPACE;
    let format_re = regex::Regex::new(
        r"^[<>|=]?( *[(]?[ ,0-9]*[)]? *)[<>|=]?[A-Za-z0-9.?]*(?:\[[a-zA-Z0-9,.]+\])?",
    )
    .map_err(|e| PdError::not_implemented(format!("format_re: {e}")))?;
    let sep_re = regex::Regex::new(&format!("^{space}*,{space}*"))
        .map_err(|e| PdError::not_implemented(format!("sep_re: {e}")))?;
    let space_re = regex::Regex::new(&format!("^{space}+$"))
        .map_err(|e| PdError::not_implemented(format!("space_re: {e}")))?;
    let not_recognized =
        |n: usize| PdError::value(format!("format number {n} of \"{astr}\" is not recognized"));
    let mut start = 0;
    let mut items = 0;
    while start < astr.len() {
        // The pattern can match the empty string, so it always matches.
        start += format_re.find(&astr[start..]).map_or(0, |m| m.end());
        if start < astr.len() {
            if space_re.is_match(&astr[start..]) {
                start = astr.len();
            } else {
                let sep = sep_re
                    .find(&astr[start..])
                    .ok_or_else(|| not_recognized(items + 1))?;
                start += sep.end();
            }
        }
        items += 1;
    }
    Ok(())
}

/// `get_unit_from_dtype(np.dtype(f"{prefix}[{unit}]"))` for the prefix `M8` or `m8`.
///
/// numpy reads a dtype string with a comma outside square brackets as a list of formats
/// (`_commastring`) before it looks at datetime metadata.
///
/// # Errors
///
/// The `ValueError` of `_commastring`, `NotImplementedError` where every item of such
/// a list is recognized (numpy makes a structured dtype, on which pandas' unit lookup
/// reads outside the metadata and crashes), then the errors of [`datetime64_unit`].
pub fn dtype_unit(prefix: &str, unit: &str) -> PdResult<NpyUnit> {
    let astr = format!("{prefix}[{unit}]");
    if has_comma_outside_brackets(&astr) {
        commastring(&astr)?;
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
    let metastr = format!("[{unit}]");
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
