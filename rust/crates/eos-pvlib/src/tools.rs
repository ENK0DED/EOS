//! Helpers of pvlib that are not numerics, `pvlib/tools.py`, and the calendar terms the
//! reference takes from its pandas index.

/// Returns the day of the year (1 to 366) in UTC of a time in seconds since 1970 UTC:
/// `pvlib/tools.py:_pandas_to_doy`, the `dayofyear` of the index converted to UTC.
#[must_use]
pub fn day_of_year(unixtime: f64) -> i64 {
    let (year, _, _, day_of_year) = civil(unixtime);
    let _ = year;
    day_of_year
}

/// Returns whether the year of a time in seconds since 1970 UTC is a leap year: the
/// `is_leap_year` of the index converted to UTC.
#[must_use]
pub fn is_leap_year(unixtime: f64) -> bool {
    leap(civil(unixtime).0)
}

/// Returns whether a year of the Gregorian calendar is a leap year.
fn leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

/// Returns year, month (1 to 12), day of the month and day of the year of a time in
/// seconds since 1970 UTC, in the proleptic Gregorian calendar.
#[must_use]
pub fn civil(unixtime: f64) -> (i64, i64, i64, i64) {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "days since 1970 of a time pandas can hold fit 64 bits"
    )]
    let days = (unixtime / 86400.0).floor() as i64;
    // Days from civil, after Howard Hinnant: eras of 400 years that start on March 1st.
    let shifted = days + 719_468;
    let era = if shifted >= 0 {
        shifted
    } else {
        shifted - 146_096
    } / 146_097;
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36524 - day_of_era / 146_096) / 365;
    let day_of_march_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_march_year + 2) / 153;
    let day = day_of_march_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a month is 1 to 12"
    )]
    let day_of_year = before[(month - 1) as usize] + day + i64::from(month > 2 && leap(year));
    (year, month, day, day_of_year)
}

/// Returns a float formatted like `'%g' % value` of Python: six significant digits
/// without trailing zeros, with an exponent below 1e-4 and from 1e6.
#[must_use]
pub fn format_g(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    // Six significant digits, correctly rounded, as mantissa and decimal exponent.
    let scientific = format!("{value:.5e}");
    let (mantissa, exponent) = scientific.split_once('e').expect("an exponent");
    let exponent: i32 = exponent.parse().expect("a whole exponent");
    let (sign, mantissa) = match mantissa.strip_prefix('-') {
        Some(rest) => ("-", rest),
        None => ("", mantissa),
    };
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let strip = |text: String| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text
        }
    };
    if (-4..6).contains(&exponent) {
        let text = if exponent < 0 {
            let zeros = "0".repeat(usize::try_from(-exponent - 1).expect("not negative"));
            format!("0.{zeros}{digits}")
        } else {
            let whole = usize::try_from(exponent).expect("not negative") + 1;
            format!("{}.{}", &digits[..whole], &digits[whole..])
        };
        format!("{sign}{}", strip(text))
    } else {
        let text = strip(format!("{}.{}", &digits[..1], &digits[1..]));
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        format!("{sign}{text}e{exponent_sign}{:02}", exponent.abs())
    }
}

/// The errors of [`degrees_to_index`]: the `ValueError`s of
/// `pvlib/tools.py:_degrees_to_index`.
#[derive(Debug, Clone, PartialEq)]
pub enum OutOfRange {
    /// The coordinate is more than half a grid cell outside its range.
    Degrees {
        /// The coordinate in degrees.
        degrees: f64,
        /// First bound of the range as pvlib prints it (90 or -180).
        inputmin: f64,
        /// Second bound of the range as pvlib prints it (-90 or 180).
        inputmax: f64,
    },
    /// The coordinate is NaN: `int(np.around(index))` raises.
    NotANumber,
}

impl std::fmt::Display for OutOfRange {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Degrees {
                degrees,
                inputmin,
                inputmax,
            } => write!(
                formatter,
                "Input, {}, is out of range ({}, {}).",
                format_g(*degrees),
                format_g(*inputmin),
                format_g(*inputmax)
            ),
            Self::NotANumber => formatter.write_str("cannot convert float NaN to integer"),
        }
    }
}

impl std::error::Error for OutOfRange {}

/// The axes of the grids `pvlib/tools.py:_degrees_to_index` knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Coordinate {
    /// 2160 rows from 90 degrees north to 90 degrees south.
    Latitude,
    /// 4320 columns from 180 degrees west to 180 degrees east.
    Longitude,
}

/// Returns `pvlib/tools.py:_degrees_to_index`: the row or column of a coordinate in the
/// Linke turbidity and altitude grids of pvlib (5 arc minutes per cell).
///
/// # Errors
///
/// If the coordinate is more than half a cell outside its range.
pub fn degrees_to_index(degrees: f64, coordinate: Coordinate) -> Result<usize, OutOfRange> {
    // Assign inputmin, inputmax, and outputmax based on degree type.
    let (inputmin, inputmax, outputmax) = match coordinate {
        Coordinate::Latitude => (90.0, -90.0, 2160.0),
        Coordinate::Longitude => (-180.0, 180.0, 4320.0),
    };
    let inputrange: f64 = inputmax - inputmin;
    let scale = outputmax / inputrange; // number of indices per degree
    let center = inputmin + 1.0 / scale / 2.0; // shift to center of index
    let outputmax = outputmax - 1.0; // shift index to zero indexing
    let index = (degrees - center) * scale;
    let error = OutOfRange::Degrees {
        degrees,
        inputmin,
        inputmax,
    };

    // If the index is still out of bounds after rounding, raise an error.
    // 0.500001 is used in comparisons instead of 0.5 to allow for a small
    // margin of error which can occur when dealing with floating point numbers.
    let index = if index > outputmax {
        if index - outputmax <= 0.500_001 {
            outputmax
        } else {
            return Err(error);
        }
    } else if index < 0.0 {
        if -index <= 0.500_001 {
            0.0
        } else {
            return Err(error);
        }
    } else {
        // np.around rounds halves to the even neighbour.
        index.round_ties_even()
    };
    if index.is_nan() {
        // int(np.around(nan)) raises a ValueError of its own in Python.
        return Err(OutOfRange::NotANumber);
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "the index is a whole number between 0 and 4319"
    )]
    Ok(index as usize)
}
