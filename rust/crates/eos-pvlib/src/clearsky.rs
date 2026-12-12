//! The Ineichen clear sky model and the Linke turbidity it takes, `pvlib/clearsky.py`.

use eos_numeric::np;

use crate::npmath::{Element, cosd, fmax_at, fmin_at};
use crate::times;

/// The irradiance under a clear sky, the columns of `pvlib/clearsky.py:ineichen`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClearSky {
    /// Global horizontal irradiance in W/m².
    pub ghi: f64,
    /// Direct normal irradiance in W/m².
    pub dni: f64,
    /// Diffuse horizontal irradiance in W/m².
    pub dhi: f64,
}

/// Returns `pvlib/clearsky.py:ineichen` without the enhancement of Perez, for series of
/// sun position, air mass, turbidity and extraterrestrial radiation and an altitude in m:
/// the values at `element` of the series. `np.fmax` and `np.fmin` of series depend on the
/// position of an element (see [`Element`]).
#[must_use]
pub fn ineichen(
    apparent_zenith: f64,
    airmass_absolute: f64,
    linke_turbidity: f64,
    altitude: f64,
    dni_extra: f64,
    element: Element,
) -> ClearSky {
    // ghi is calculated using either the equations in [1] by setting
    // perez_enhancement=False (default behavior) or using the model
    // in [2] by setting perez_enhancement=True.

    // The NaN handling is a little subtle. The AM input is likely to
    // have NaNs that we'll want to map to 0s in the output. However, we
    // want NaNs in other inputs to propagate through to the output. This
    // is accomplished by judicious use and placement of np.maximum,
    // np.minimum, and np.fmax

    // use max so that nighttime values will result in 0s instead of
    // negatives. propagates nans.
    let cos_zenith = np::maximum(cosd(apparent_zenith), 0.0);

    let tl = linke_turbidity;

    let fh1 = (-altitude / 8000.0).exp();
    let fh2 = (-altitude / 1250.0).exp();
    let cg1 = 5.09e-05 * altitude + 0.868;
    let cg2 = 3.92e-05 * altitude + 0.0387;

    let ghi = (-cg2 * airmass_absolute * (fh1 + fh2 * (tl - 1.0))).exp();

    // use fmax to map airmass nans to 0s. multiply and divide by tl to
    // reinsert tl nans
    let ghi = cg1 * dni_extra * cos_zenith * tl / tl * fmax_at(ghi, 0.0, element);

    // From [1] (Following [2] leads to 0.664 + 0.16268 / fh1)
    // See https://github.com/pvlib/pvlib-python/pull/808
    let b = 0.664 + 0.163 / fh1;
    // BncI = "normal beam clear sky radiation"
    let bnci = b * (-0.09 * airmass_absolute * (tl - 1.0)).exp();
    let bnci = dni_extra * fmax_at(bnci, 0.0, element);

    // "empirical correction" SE 73, 157 & SE 73, 312.
    let bnci_2 = (1.0 - (0.1 - 0.2 * (-tl).exp()) / (0.1 + 0.882 / fh1)) / cos_zenith;
    let bnci_2 = ghi * fmin_at(fmax_at(bnci_2, 0.0, element), 1e20, element);

    let dni = np::minimum(bnci, bnci_2);

    let dhi = ghi - dni * cos_zenith;

    ClearSky { ghi, dni, dhi }
}

/// Returns `pvlib/clearsky.py:_calendar_month_middles`: the days of the year in the
/// middle of each month, with the December before and the January after.
#[must_use]
pub fn calendar_month_middles(leap: bool) -> [f64; 14] {
    let mut mdays = [
        31.0, 28.0, 31.0, 30.0, 31.0, 30.0, 31.0, 31.0, 30.0, 31.0, 30.0, 31.0,
    ];
    let mut ydays = 365.0;
    if leap {
        mdays[1] += 1.0;
        ydays = 366.0;
    }
    let mut middles = [0.0; 14];
    middles[0] = -31.0 / 2.0; // Dec last year
    let mut cumulated = 0.0;
    for (month, days) in mdays.iter().enumerate() {
        cumulated += days;
        middles[month + 1] = cumulated - days / 2.0; // this year
    }
    middles[13] = ydays + 31.0 / 2.0; // Jan next year
    middles
}

/// Returns `pvlib/clearsky.py:_interpolate_turbidity`: the monthly values `lts` of the
/// Linke turbidity file (20 times the turbidity), interpolated to a day of the year in
/// UTC.
#[must_use]
pub fn interpolate_turbidity(lts: &[u8; 12], dayofyear: i64, is_leap_year: bool) -> f64 {
    // Data covers 1 year. Assume that data corresponds to the value at the
    // middle of each month. This means that we need to add previous Dec and
    // next Jan to the array so that the interpolation will work for
    // Jan 1 - Jan 15 and Dec 16 - Dec 31.
    let mut lts_concat = [0.0; 14];
    lts_concat[0] = f64::from(lts[11]);
    for (month, value) in lts.iter().enumerate() {
        lts_concat[month + 1] = f64::from(*value);
    }
    lts_concat[13] = f64::from(lts[0]);

    // handle leap years: pvlib interpolates for both calendars and selects by year
    let days = calendar_month_middles(is_leap_year);
    #[expect(clippy::cast_precision_loss, reason = "a day of the year")]
    np::interp(dayofyear as f64, &days, &lts_concat)
}

/// Returns `pvlib/clearsky.py:lookup_linke_turbidity` with interpolation between the
/// months, for a time stamp in nanoseconds since 1970 UTC: day of the year and leap year
/// of its date in UTC.
///
/// `lts` are the twelve values of `LinkeTurbidities.h5` at the grid cell of the location
/// (row [`crate::tools::degrees_to_index`] of the latitude, column of the longitude).
#[must_use]
pub fn lookup_linke_turbidity(lts: &[u8; 12], nanoseconds: i64) -> f64 {
    let linke_turbidity = interpolate_turbidity(
        lts,
        times::day_of_year(nanoseconds),
        times::is_leap_year(nanoseconds),
    );
    linke_turbidity / 20.0
}
