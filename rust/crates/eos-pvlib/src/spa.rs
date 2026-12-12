//! The NREL solar position algorithm, `pvlib/spa.py`, as its numpy code path computes it.
//!
//! pvlib runs these functions on whole arrays of times. Each function here computes one
//! element with the operations and the order of the Python source, so the result is the
//! one of the array code: `x**2` of an array is `x * x`, every other power is `pow` of the
//! C library, sums over the coefficient tables run from the first row to the last.
//!
//! Reference: I. Reda and A. Andreas, Solar position algorithm for solar radiation
//! applications, Solar Energy 76 (2004).

use crate::npmath::{degrees, flag, power_array, radians, remainder};

/// `pvlib/spa.py:L0`: coefficients of the heliocentric longitude.
const L0: [[f64; 3]; 64] = [
    [175347046.0, 0.0, 0.0],
    [3341656.0, 4.6692568, 6283.07585],
    [34894.0, 4.6261, 12566.1517],
    [3497.0, 2.7441, 5753.3849],
    [3418.0, 2.8289, 3.5231],
    [3136.0, 3.6277, 77713.7715],
    [2676.0, 4.4181, 7860.4194],
    [2343.0, 6.1352, 3930.2097],
    [1324.0, 0.7425, 11506.7698],
    [1273.0, 2.0371, 529.691],
    [1199.0, 1.1096, 1577.3435],
    [990.0, 5.233, 5884.927],
    [902.0, 2.045, 26.298],
    [857.0, 3.508, 398.149],
    [780.0, 1.179, 5223.694],
    [753.0, 2.533, 5507.553],
    [505.0, 4.583, 18849.228],
    [492.0, 4.205, 775.523],
    [357.0, 2.92, 0.067],
    [317.0, 5.849, 11790.629],
    [284.0, 1.899, 796.298],
    [271.0, 0.315, 10977.079],
    [243.0, 0.345, 5486.778],
    [206.0, 4.806, 2544.314],
    [205.0, 1.869, 5573.143],
    [202.0, 2.458, 6069.777],
    [156.0, 0.833, 213.299],
    [132.0, 3.411, 2942.463],
    [126.0, 1.083, 20.775],
    [115.0, 0.645, 0.98],
    [103.0, 0.636, 4694.003],
    [102.0, 0.976, 15720.839],
    [102.0, 4.267, 7.114],
    [99.0, 6.21, 2146.17],
    [98.0, 0.68, 155.42],
    [86.0, 5.98, 161000.69],
    [85.0, 1.3, 6275.96],
    [85.0, 3.67, 71430.7],
    [80.0, 1.81, 17260.15],
    [79.0, 3.04, 12036.46],
    [75.0, 1.76, 5088.63],
    [74.0, 3.5, 3154.69],
    [74.0, 4.68, 801.82],
    [70.0, 0.83, 9437.76],
    [62.0, 3.98, 8827.39],
    [61.0, 1.82, 7084.9],
    [57.0, 2.78, 6286.6],
    [56.0, 4.39, 14143.5],
    [56.0, 3.47, 6279.55],
    [52.0, 0.19, 12139.55],
    [52.0, 1.33, 1748.02],
    [51.0, 0.28, 5856.48],
    [49.0, 0.49, 1194.45],
    [41.0, 5.37, 8429.24],
    [41.0, 2.4, 19651.05],
    [39.0, 6.17, 10447.39],
    [37.0, 6.04, 10213.29],
    [37.0, 2.57, 1059.38],
    [36.0, 1.71, 2352.87],
    [36.0, 1.78, 6812.77],
    [33.0, 0.59, 17789.85],
    [30.0, 0.44, 83996.85],
    [30.0, 2.74, 1349.87],
    [25.0, 3.16, 4690.48],
];

/// `pvlib/spa.py:L1`: coefficients of the heliocentric longitude.
const L1: [[f64; 3]; 34] = [
    [628331966747.0, 0.0, 0.0],
    [206059.0, 2.678235, 6283.07585],
    [4303.0, 2.6351, 12566.1517],
    [425.0, 1.59, 3.523],
    [119.0, 5.796, 26.298],
    [109.0, 2.966, 1577.344],
    [93.0, 2.59, 18849.23],
    [72.0, 1.14, 529.69],
    [68.0, 1.87, 398.15],
    [67.0, 4.41, 5507.55],
    [59.0, 2.89, 5223.69],
    [56.0, 2.17, 155.42],
    [45.0, 0.4, 796.3],
    [36.0, 0.47, 775.52],
    [29.0, 2.65, 7.11],
    [21.0, 5.34, 0.98],
    [19.0, 1.85, 5486.78],
    [19.0, 4.97, 213.3],
    [17.0, 2.99, 6275.96],
    [16.0, 0.03, 2544.31],
    [16.0, 1.43, 2146.17],
    [15.0, 1.21, 10977.08],
    [12.0, 2.83, 1748.02],
    [12.0, 3.26, 5088.63],
    [12.0, 5.27, 1194.45],
    [12.0, 2.08, 4694.0],
    [11.0, 0.77, 553.57],
    [10.0, 1.3, 6286.6],
    [10.0, 4.24, 1349.87],
    [9.0, 2.7, 242.73],
    [9.0, 5.64, 951.72],
    [8.0, 5.3, 2352.87],
    [6.0, 2.65, 9437.76],
    [6.0, 4.67, 4690.48],
];

/// `pvlib/spa.py:L2`: coefficients of the heliocentric longitude.
const L2: [[f64; 3]; 20] = [
    [52919.0, 0.0, 0.0],
    [8720.0, 1.0721, 6283.0758],
    [309.0, 0.867, 12566.152],
    [27.0, 0.05, 3.52],
    [16.0, 5.19, 26.3],
    [16.0, 3.68, 155.42],
    [10.0, 0.76, 18849.23],
    [9.0, 2.06, 77713.77],
    [7.0, 0.83, 775.52],
    [5.0, 4.66, 1577.34],
    [4.0, 1.03, 7.11],
    [4.0, 3.44, 5573.14],
    [3.0, 5.14, 796.3],
    [3.0, 6.05, 5507.55],
    [3.0, 1.19, 242.73],
    [3.0, 6.12, 529.69],
    [3.0, 0.31, 398.15],
    [3.0, 2.28, 553.57],
    [2.0, 4.38, 5223.69],
    [2.0, 3.75, 0.98],
];

/// `pvlib/spa.py:L3`: coefficients of the heliocentric longitude.
const L3: [[f64; 3]; 7] = [
    [289.0, 5.844, 6283.076],
    [35.0, 0.0, 0.0],
    [17.0, 5.49, 12566.15],
    [3.0, 5.2, 155.42],
    [1.0, 4.72, 3.52],
    [1.0, 5.3, 18849.23],
    [1.0, 5.97, 242.73],
];

/// `pvlib/spa.py:L4`: coefficients of the heliocentric longitude.
#[expect(
    clippy::approx_constant,
    reason = "a coefficient of the algorithm, not pi"
)]
const L4: [[f64; 3]; 3] = [
    [114.0, 3.142, 0.0],
    [8.0, 4.13, 6283.08],
    [1.0, 3.84, 12566.15],
];

/// `pvlib/spa.py:L5`: coefficients of the heliocentric longitude.
#[expect(
    clippy::approx_constant,
    reason = "a coefficient of the algorithm, not pi"
)]
const L5: [[f64; 3]; 1] = [[1.0, 3.14, 0.0]];

/// `pvlib/spa.py:B0`: coefficients of the heliocentric latitude.
const B0: [[f64; 3]; 5] = [
    [280.0, 3.199, 84334.662],
    [102.0, 5.422, 5507.553],
    [80.0, 3.88, 5223.69],
    [44.0, 3.7, 2352.87],
    [32.0, 4.0, 1577.34],
];

/// `pvlib/spa.py:B1`: coefficients of the heliocentric latitude.
const B1: [[f64; 3]; 2] = [[9.0, 3.9, 5507.55], [6.0, 1.73, 5223.69]];

/// `pvlib/spa.py:R0`: coefficients of the heliocentric radius.
const R0: [[f64; 3]; 40] = [
    [100013989.0, 0.0, 0.0],
    [1670700.0, 3.0984635, 6283.07585],
    [13956.0, 3.05525, 12566.1517],
    [3084.0, 5.1985, 77713.7715],
    [1628.0, 1.1739, 5753.3849],
    [1576.0, 2.8469, 7860.4194],
    [925.0, 5.453, 11506.77],
    [542.0, 4.564, 3930.21],
    [472.0, 3.661, 5884.927],
    [346.0, 0.964, 5507.553],
    [329.0, 5.9, 5223.694],
    [307.0, 0.299, 5573.143],
    [243.0, 4.273, 11790.629],
    [212.0, 5.847, 1577.344],
    [186.0, 5.022, 10977.079],
    [175.0, 3.012, 18849.228],
    [110.0, 5.055, 5486.778],
    [98.0, 0.89, 6069.78],
    [86.0, 5.69, 15720.84],
    [86.0, 1.27, 161000.69],
    [65.0, 0.27, 17260.15],
    [63.0, 0.92, 529.69],
    [57.0, 2.01, 83996.85],
    [56.0, 5.24, 71430.7],
    [49.0, 3.25, 2544.31],
    [47.0, 2.58, 775.52],
    [45.0, 5.54, 9437.76],
    [43.0, 6.01, 6275.96],
    [39.0, 5.36, 4694.0],
    [38.0, 2.39, 8827.39],
    [37.0, 0.83, 19651.05],
    [37.0, 4.9, 12139.55],
    [36.0, 1.67, 12036.46],
    [35.0, 1.84, 2942.46],
    [33.0, 0.24, 7084.9],
    [32.0, 0.18, 5088.63],
    [32.0, 1.78, 398.15],
    [28.0, 1.21, 6286.6],
    [28.0, 1.9, 6279.55],
    [26.0, 4.59, 10447.39],
];

/// `pvlib/spa.py:R1`: coefficients of the heliocentric radius.
#[expect(
    clippy::approx_constant,
    reason = "a coefficient of the algorithm, not pi"
)]
const R1: [[f64; 3]; 10] = [
    [103019.0, 1.10749, 6283.07585],
    [1721.0, 1.0644, 12566.1517],
    [702.0, 3.142, 0.0],
    [32.0, 1.02, 18849.23],
    [31.0, 2.84, 5507.55],
    [25.0, 1.32, 5223.69],
    [18.0, 1.42, 1577.34],
    [10.0, 5.91, 10977.08],
    [9.0, 1.42, 6275.96],
    [9.0, 0.27, 5486.78],
];

/// `pvlib/spa.py:R2`: coefficients of the heliocentric radius.
#[expect(
    clippy::approx_constant,
    reason = "a coefficient of the algorithm, not pi"
)]
const R2: [[f64; 3]; 6] = [
    [4359.0, 5.7846, 6283.0758],
    [124.0, 5.579, 12566.152],
    [12.0, 3.14, 0.0],
    [9.0, 3.63, 77713.77],
    [6.0, 1.87, 5573.14],
    [3.0, 5.47, 18849.23],
];

/// `pvlib/spa.py:R3`: coefficients of the heliocentric radius.
const R3: [[f64; 3]; 2] = [[145.0, 4.273, 6283.076], [7.0, 3.92, 12566.15]];

/// `pvlib/spa.py:R4`: coefficients of the heliocentric radius.
const R4: [[f64; 3]; 1] = [[4.0, 2.56, 6283.08]];

/// `pvlib/spa.py:NUTATION_ABCD_ARRAY`: coefficients of the nutation in longitude and obliquity.
const NUTATION_ABCD_ARRAY: [[f64; 4]; 63] = [
    [-171996.0, -174.2, 92025.0, 8.9],
    [-13187.0, -1.6, 5736.0, -3.1],
    [-2274.0, -0.2, 977.0, -0.5],
    [2062.0, 0.2, -895.0, 0.5],
    [1426.0, -3.4, 54.0, -0.1],
    [712.0, 0.1, -7.0, 0.0],
    [-517.0, 1.2, 224.0, -0.6],
    [-386.0, -0.4, 200.0, 0.0],
    [-301.0, 0.0, 129.0, -0.1],
    [217.0, -0.5, -95.0, 0.3],
    [-158.0, 0.0, 0.0, 0.0],
    [129.0, 0.1, -70.0, 0.0],
    [123.0, 0.0, -53.0, 0.0],
    [63.0, 0.0, 0.0, 0.0],
    [63.0, 0.1, -33.0, 0.0],
    [-59.0, 0.0, 26.0, 0.0],
    [-58.0, -0.1, 32.0, 0.0],
    [-51.0, 0.0, 27.0, 0.0],
    [48.0, 0.0, 0.0, 0.0],
    [46.0, 0.0, -24.0, 0.0],
    [-38.0, 0.0, 16.0, 0.0],
    [-31.0, 0.0, 13.0, 0.0],
    [29.0, 0.0, 0.0, 0.0],
    [29.0, 0.0, -12.0, 0.0],
    [26.0, 0.0, 0.0, 0.0],
    [-22.0, 0.0, 0.0, 0.0],
    [21.0, 0.0, -10.0, 0.0],
    [17.0, -0.1, 0.0, 0.0],
    [16.0, 0.0, -8.0, 0.0],
    [-16.0, 0.1, 7.0, 0.0],
    [-15.0, 0.0, 9.0, 0.0],
    [-13.0, 0.0, 7.0, 0.0],
    [-12.0, 0.0, 6.0, 0.0],
    [11.0, 0.0, 0.0, 0.0],
    [-10.0, 0.0, 5.0, 0.0],
    [-8.0, 0.0, 3.0, 0.0],
    [7.0, 0.0, -3.0, 0.0],
    [-7.0, 0.0, 0.0, 0.0],
    [-7.0, 0.0, 3.0, 0.0],
    [-7.0, 0.0, 3.0, 0.0],
    [6.0, 0.0, 0.0, 0.0],
    [6.0, 0.0, -3.0, 0.0],
    [6.0, 0.0, -3.0, 0.0],
    [-6.0, 0.0, 3.0, 0.0],
    [-6.0, 0.0, 3.0, 0.0],
    [5.0, 0.0, 0.0, 0.0],
    [-5.0, 0.0, 3.0, 0.0],
    [-5.0, 0.0, 3.0, 0.0],
    [-5.0, 0.0, 3.0, 0.0],
    [4.0, 0.0, 0.0, 0.0],
    [4.0, 0.0, 0.0, 0.0],
    [4.0, 0.0, 0.0, 0.0],
    [-4.0, 0.0, 0.0, 0.0],
    [-4.0, 0.0, 0.0, 0.0],
    [-4.0, 0.0, 0.0, 0.0],
    [3.0, 0.0, 0.0, 0.0],
    [-3.0, 0.0, 0.0, 0.0],
    [-3.0, 0.0, 0.0, 0.0],
    [-3.0, 0.0, 0.0, 0.0],
    [-3.0, 0.0, 0.0, 0.0],
    [-3.0, 0.0, 0.0, 0.0],
    [-3.0, 0.0, 0.0, 0.0],
    [-3.0, 0.0, 0.0, 0.0],
];

/// `pvlib/spa.py:NUTATION_YTERM_ARRAY`: coefficients of the arguments of the nutation terms.
const NUTATION_YTERM_ARRAY: [[f64; 5]; 63] = [
    [0.0, 0.0, 0.0, 0.0, 1.0],
    [-2.0, 0.0, 0.0, 2.0, 2.0],
    [0.0, 0.0, 0.0, 2.0, 2.0],
    [0.0, 0.0, 0.0, 0.0, 2.0],
    [0.0, 1.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0, 0.0],
    [-2.0, 1.0, 0.0, 2.0, 2.0],
    [0.0, 0.0, 0.0, 2.0, 1.0],
    [0.0, 0.0, 1.0, 2.0, 2.0],
    [-2.0, -1.0, 0.0, 2.0, 2.0],
    [-2.0, 0.0, 1.0, 0.0, 0.0],
    [-2.0, 0.0, 0.0, 2.0, 1.0],
    [0.0, 0.0, -1.0, 2.0, 2.0],
    [2.0, 0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0, 1.0],
    [2.0, 0.0, -1.0, 2.0, 2.0],
    [0.0, 0.0, -1.0, 0.0, 1.0],
    [0.0, 0.0, 1.0, 2.0, 1.0],
    [-2.0, 0.0, 2.0, 0.0, 0.0],
    [0.0, 0.0, -2.0, 2.0, 1.0],
    [2.0, 0.0, 0.0, 2.0, 2.0],
    [0.0, 0.0, 2.0, 2.0, 2.0],
    [0.0, 0.0, 2.0, 0.0, 0.0],
    [-2.0, 0.0, 1.0, 2.0, 2.0],
    [0.0, 0.0, 0.0, 2.0, 0.0],
    [-2.0, 0.0, 0.0, 2.0, 0.0],
    [0.0, 0.0, -1.0, 2.0, 1.0],
    [0.0, 2.0, 0.0, 0.0, 0.0],
    [2.0, 0.0, -1.0, 0.0, 1.0],
    [-2.0, 2.0, 0.0, 2.0, 2.0],
    [0.0, 1.0, 0.0, 0.0, 1.0],
    [-2.0, 0.0, 1.0, 0.0, 1.0],
    [0.0, -1.0, 0.0, 0.0, 1.0],
    [0.0, 0.0, 2.0, -2.0, 0.0],
    [2.0, 0.0, -1.0, 2.0, 1.0],
    [2.0, 0.0, 1.0, 2.0, 2.0],
    [0.0, 1.0, 0.0, 2.0, 2.0],
    [-2.0, 1.0, 1.0, 0.0, 0.0],
    [0.0, -1.0, 0.0, 2.0, 2.0],
    [2.0, 0.0, 0.0, 2.0, 1.0],
    [2.0, 0.0, 1.0, 0.0, 0.0],
    [-2.0, 0.0, 2.0, 2.0, 2.0],
    [-2.0, 0.0, 1.0, 2.0, 1.0],
    [2.0, 0.0, -2.0, 0.0, 1.0],
    [2.0, 0.0, 0.0, 0.0, 1.0],
    [0.0, -1.0, 1.0, 0.0, 0.0],
    [-2.0, -1.0, 0.0, 2.0, 1.0],
    [-2.0, 0.0, 0.0, 0.0, 1.0],
    [0.0, 0.0, 2.0, 2.0, 1.0],
    [-2.0, 0.0, 2.0, 0.0, 1.0],
    [-2.0, 1.0, 0.0, 2.0, 1.0],
    [0.0, 0.0, 1.0, -2.0, 0.0],
    [-1.0, 0.0, 1.0, 0.0, 0.0],
    [-2.0, 1.0, 0.0, 0.0, 0.0],
    [1.0, 0.0, 0.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 2.0, 0.0],
    [0.0, 0.0, -2.0, 2.0, 2.0],
    [-1.0, -1.0, 1.0, 0.0, 0.0],
    [0.0, 1.0, 1.0, 0.0, 0.0],
    [0.0, -1.0, 1.0, 2.0, 2.0],
    [2.0, -1.0, -1.0, 2.0, 2.0],
    [0.0, 0.0, 3.0, 2.0, 2.0],
    [2.0, -1.0, 0.0, 2.0, 2.0],
];

/// Returns `pvlib/spa.py:julian_day`: the Julian day of a time in seconds since 1970 UTC.
#[must_use]
pub fn julian_day(unixtime: f64) -> f64 {
    unixtime * 1.0 / 86400.0 + 2_440_587.5
}

/// Returns `pvlib/spa.py:julian_ephemeris_day`.
#[must_use]
pub fn julian_ephemeris_day(julian_day: f64, delta_t: f64) -> f64 {
    julian_day + delta_t * 1.0 / 86400.0
}

/// Returns `pvlib/spa.py:julian_century`.
#[must_use]
pub fn julian_century(julian_day: f64) -> f64 {
    (julian_day - 2_451_545.0) * 1.0 / 36525.0
}

/// Returns `pvlib/spa.py:julian_ephemeris_century`.
#[must_use]
pub fn julian_ephemeris_century(julian_ephemeris_day: f64) -> f64 {
    (julian_ephemeris_day - 2_451_545.0) * 1.0 / 36525.0
}

/// Returns `pvlib/spa.py:julian_ephemeris_millennium`.
#[must_use]
pub fn julian_ephemeris_millennium(julian_ephemeris_century: f64) -> f64 {
    julian_ephemeris_century * 1.0 / 10.0
}

/// Returns `pvlib/spa.py:sum_mult_cos_add_mult`: the sum of `a * cos(b + c * x)` over the
/// rows of a table, from the first row to the last, starting at 0.
fn sum_mult_cos_add_mult(table: &[[f64; 3]], x: f64) -> f64 {
    let mut sum = 0.0;
    for row in table {
        sum += row[0] * (row[1] + row[2] * x).cos();
    }
    sum
}

/// Returns `pvlib/spa.py:heliocentric_longitude` in degrees, 0 to 360.
#[must_use]
pub fn heliocentric_longitude(jme: f64) -> f64 {
    let l0 = sum_mult_cos_add_mult(&L0, jme);
    let l1 = sum_mult_cos_add_mult(&L1, jme);
    let l2 = sum_mult_cos_add_mult(&L2, jme);
    let l3 = sum_mult_cos_add_mult(&L3, jme);
    let l4 = sum_mult_cos_add_mult(&L4, jme);
    let l5 = sum_mult_cos_add_mult(&L5, jme);
    let l_rad = (l0
        + l1 * jme
        + l2 * (jme * jme)
        + l3 * power_array(jme, 3.0)
        + l4 * power_array(jme, 4.0)
        + l5 * power_array(jme, 5.0))
        / 100_000_000.0;
    remainder(degrees(l_rad), 360.0)
}

/// Returns `pvlib/spa.py:heliocentric_latitude` in degrees.
#[must_use]
pub fn heliocentric_latitude(jme: f64) -> f64 {
    let b0 = sum_mult_cos_add_mult(&B0, jme);
    let b1 = sum_mult_cos_add_mult(&B1, jme);
    let b_rad = (b0 + b1 * jme) / 100_000_000.0;
    degrees(b_rad)
}

/// Returns `pvlib/spa.py:heliocentric_radius_vector`: the distance of the earth from the
/// sun in astronomical units.
#[must_use]
pub fn heliocentric_radius_vector(jme: f64) -> f64 {
    let r0 = sum_mult_cos_add_mult(&R0, jme);
    let r1 = sum_mult_cos_add_mult(&R1, jme);
    let r2 = sum_mult_cos_add_mult(&R2, jme);
    let r3 = sum_mult_cos_add_mult(&R3, jme);
    let r4 = sum_mult_cos_add_mult(&R4, jme);
    (r0 + r1 * jme + r2 * (jme * jme) + r3 * power_array(jme, 3.0) + r4 * power_array(jme, 4.0))
        / 100_000_000.0
}

/// Returns `pvlib/spa.py:geocentric_longitude`.
#[must_use]
pub fn geocentric_longitude(heliocentric_longitude: f64) -> f64 {
    let theta = heliocentric_longitude + 180.0;
    remainder(theta, 360.0)
}

/// Returns `pvlib/spa.py:geocentric_latitude`.
#[must_use]
pub fn geocentric_latitude(heliocentric_latitude: f64) -> f64 {
    -heliocentric_latitude
}

/// Returns `pvlib/spa.py:mean_elongation` (of the moon from the sun).
#[must_use]
pub fn mean_elongation(jce: f64) -> f64 {
    297.85036 + 445_267.111_480 * jce - 0.001_914_2 * (jce * jce)
        + power_array(jce, 3.0) / 189_474.0
}

/// Returns `pvlib/spa.py:mean_anomaly_sun`.
#[must_use]
pub fn mean_anomaly_sun(jce: f64) -> f64 {
    357.52772 + 35_999.050_34 * jce - 0.000_160_3 * (jce * jce) - power_array(jce, 3.0) / 300_000.0
}

/// Returns `pvlib/spa.py:mean_anomaly_moon`.
#[must_use]
pub fn mean_anomaly_moon(jce: f64) -> f64 {
    134.96298 + 477_198.867_398 * jce + 0.008_697_2 * (jce * jce) + power_array(jce, 3.0) / 56250.0
}

/// Returns `pvlib/spa.py:moon_argument_latitude`.
#[must_use]
pub fn moon_argument_latitude(jce: f64) -> f64 {
    93.27191 + 483_202.017_538 * jce - 0.003_682_5 * (jce * jce) + power_array(jce, 3.0) / 327_270.0
}

/// Returns `pvlib/spa.py:moon_ascending_longitude`.
#[must_use]
pub fn moon_ascending_longitude(jce: f64) -> f64 {
    125.04452 - 1_934.136_261 * jce + 0.002_070_8 * (jce * jce) + power_array(jce, 3.0) / 450_000.0
}

/// Returns `pvlib/spa.py:longitude_obliquity_nutation`: the nutation in longitude and in
/// obliquity, in degrees.
#[must_use]
pub fn longitude_obliquity_nutation(
    jce: f64,
    x0: f64,
    x1: f64,
    x2: f64,
    x3: f64,
    x4: f64,
) -> (f64, f64) {
    let mut delta_psi_sum = 0.0;
    let mut delta_eps_sum = 0.0;
    for (abcd, yterm) in NUTATION_ABCD_ARRAY.iter().zip(&NUTATION_YTERM_ARRAY) {
        let arg =
            radians(yterm[0] * x0 + yterm[1] * x1 + yterm[2] * x2 + yterm[3] * x3 + yterm[4] * x4);
        delta_psi_sum += (abcd[0] + abcd[1] * jce) * arg.sin();
        delta_eps_sum += (abcd[2] + abcd[3] * jce) * arg.cos();
    }
    let delta_psi = delta_psi_sum * 1.0 / 36_000_000.0;
    let delta_eps = delta_eps_sum * 1.0 / 36_000_000.0;
    (delta_psi, delta_eps)
}

/// Returns `pvlib/spa.py:mean_ecliptic_obliquity` in arc seconds.
#[must_use]
pub fn mean_ecliptic_obliquity(jme: f64) -> f64 {
    let u = 1.0 * jme / 10.0;
    84381.448 - 4680.93 * u - 1.55 * (u * u) + 1999.25 * power_array(u, 3.0)
        - 51.38 * power_array(u, 4.0)
        - 249.67 * power_array(u, 5.0)
        - 39.05 * power_array(u, 6.0)
        + 7.12 * power_array(u, 7.0)
        + 27.87 * power_array(u, 8.0)
        + 5.79 * power_array(u, 9.0)
        + 2.45 * power_array(u, 10.0)
}

/// Returns `pvlib/spa.py:true_ecliptic_obliquity` in degrees.
#[must_use]
pub fn true_ecliptic_obliquity(mean_ecliptic_obliquity: f64, obliquity_nutation: f64) -> f64 {
    mean_ecliptic_obliquity * 1.0 / 3600.0 + obliquity_nutation
}

/// Returns `pvlib/spa.py:aberration_correction`.
#[must_use]
pub fn aberration_correction(earth_radius_vector: f64) -> f64 {
    -20.4898 / (3600.0 * earth_radius_vector)
}

/// Returns `pvlib/spa.py:apparent_sun_longitude`.
#[must_use]
pub fn apparent_sun_longitude(
    geocentric_longitude: f64,
    longitude_nutation: f64,
    aberration_correction: f64,
) -> f64 {
    geocentric_longitude + longitude_nutation + aberration_correction
}

/// Returns `pvlib/spa.py:mean_sidereal_time` in degrees, 0 to 360.
#[must_use]
pub fn mean_sidereal_time(julian_day: f64, julian_century: f64) -> f64 {
    let v0 = 280.460_618_37
        + 360.985_647_366_29 * (julian_day - 2_451_545.0)
        + 0.000_387_933 * (julian_century * julian_century)
        - power_array(julian_century, 3.0) / 38_710_000.0;
    remainder(v0, 360.0)
}

/// Returns `pvlib/spa.py:apparent_sidereal_time`.
#[must_use]
pub fn apparent_sidereal_time(
    mean_sidereal_time: f64,
    longitude_nutation: f64,
    true_ecliptic_obliquity: f64,
) -> f64 {
    mean_sidereal_time + longitude_nutation * radians(true_ecliptic_obliquity).cos()
}

/// Returns `pvlib/spa.py:geocentric_sun_right_ascension` in degrees, 0 to 360.
#[must_use]
pub fn geocentric_sun_right_ascension(
    apparent_sun_longitude: f64,
    true_ecliptic_obliquity: f64,
    geocentric_latitude: f64,
) -> f64 {
    let true_ecliptic_obliquity_rad = radians(true_ecliptic_obliquity);
    let apparent_sun_longitude_rad = radians(apparent_sun_longitude);
    let num = apparent_sun_longitude_rad.sin() * true_ecliptic_obliquity_rad.cos()
        - radians(geocentric_latitude).tan() * true_ecliptic_obliquity_rad.sin();
    let alpha = degrees(num.atan2(apparent_sun_longitude_rad.cos()));
    remainder(alpha, 360.0)
}

/// Returns `pvlib/spa.py:geocentric_sun_declination` in degrees.
#[must_use]
pub fn geocentric_sun_declination(
    apparent_sun_longitude: f64,
    true_ecliptic_obliquity: f64,
    geocentric_latitude: f64,
) -> f64 {
    let geocentric_latitude_rad = radians(geocentric_latitude);
    let true_ecliptic_obliquity_rad = radians(true_ecliptic_obliquity);
    degrees(
        (geocentric_latitude_rad.sin() * true_ecliptic_obliquity_rad.cos()
            + geocentric_latitude_rad.cos()
                * true_ecliptic_obliquity_rad.sin()
                * radians(apparent_sun_longitude).sin())
        .asin(),
    )
}

/// Returns `pvlib/spa.py:local_hour_angle`, measured westward from south, 0 to 360.
#[must_use]
pub fn local_hour_angle(
    apparent_sidereal_time: f64,
    observer_longitude: f64,
    sun_right_ascension: f64,
) -> f64 {
    let h = apparent_sidereal_time + observer_longitude - sun_right_ascension;
    remainder(h, 360.0)
}

/// Returns `pvlib/spa.py:equatorial_horizontal_parallax`.
#[must_use]
pub fn equatorial_horizontal_parallax(earth_radius_vector: f64) -> f64 {
    8.794 / (3600.0 * earth_radius_vector)
}

/// Returns `pvlib/spa.py:uterm`.
#[must_use]
pub fn uterm(observer_latitude: f64) -> f64 {
    (0.996_647_19 * radians(observer_latitude).tan()).atan()
}

/// Returns `pvlib/spa.py:xterm`.
#[must_use]
pub fn xterm(u: f64, observer_latitude: f64, observer_elevation: f64) -> f64 {
    u.cos() + observer_elevation / 6_378_140.0 * radians(observer_latitude).cos()
}

/// Returns `pvlib/spa.py:yterm`.
#[must_use]
pub fn yterm(u: f64, observer_latitude: f64, observer_elevation: f64) -> f64 {
    0.996_647_19 * u.sin() + observer_elevation / 6_378_140.0 * radians(observer_latitude).sin()
}

/// Returns `pvlib/spa.py:parallax_sun_right_ascension`.
#[must_use]
pub fn parallax_sun_right_ascension(
    xterm: f64,
    equatorial_horizontal_parallax: f64,
    local_hour_angle: f64,
    geocentric_sun_declination: f64,
) -> f64 {
    let equatorial_horizontal_parallax_rad = radians(equatorial_horizontal_parallax);
    let local_hour_angle_rad = radians(local_hour_angle);
    let num = -xterm * equatorial_horizontal_parallax_rad.sin() * local_hour_angle_rad.sin();
    let denom = radians(geocentric_sun_declination).cos()
        - xterm * equatorial_horizontal_parallax_rad.sin() * local_hour_angle_rad.cos();
    degrees(num.atan2(denom))
}

/// Returns `pvlib/spa.py:topocentric_sun_declination`.
#[must_use]
pub fn topocentric_sun_declination(
    geocentric_sun_declination: f64,
    xterm: f64,
    yterm: f64,
    equatorial_horizontal_parallax: f64,
    parallax_sun_right_ascension: f64,
    local_hour_angle: f64,
) -> f64 {
    let geocentric_sun_declination_rad = radians(geocentric_sun_declination);
    let equatorial_horizontal_parallax_rad = radians(equatorial_horizontal_parallax);
    let num = (geocentric_sun_declination_rad.sin()
        - yterm * equatorial_horizontal_parallax_rad.sin())
        * radians(parallax_sun_right_ascension).cos();
    let denom = geocentric_sun_declination_rad.cos()
        - xterm * equatorial_horizontal_parallax_rad.sin() * radians(local_hour_angle).cos();
    degrees(num.atan2(denom))
}

/// Returns `pvlib/spa.py:topocentric_elevation_angle_without_atmosphere`.
#[must_use]
pub fn topocentric_elevation_angle_without_atmosphere(
    observer_latitude: f64,
    topocentric_sun_declination: f64,
    topocentric_local_hour_angle: f64,
) -> f64 {
    let observer_latitude_rad = radians(observer_latitude);
    let topocentric_sun_declination_rad = radians(topocentric_sun_declination);
    degrees(
        (observer_latitude_rad.sin() * topocentric_sun_declination_rad.sin()
            + observer_latitude_rad.cos()
                * topocentric_sun_declination_rad.cos()
                * radians(topocentric_local_hour_angle).cos())
        .asin(),
    )
}

/// Returns `pvlib/spa.py:atmospheric_refraction_correction`.
///
/// The pressure is in millibar. Below the horizon the correction is multiplied by 0, not
/// set to 0: where the tangent is 0 the result is NaN.
#[must_use]
pub fn atmospheric_refraction_correction(
    local_pressure: f64,
    local_temp: f64,
    topocentric_elevation_angle_wo_atmosphere: f64,
    atmos_refract: f64,
) -> f64 {
    let e0 = topocentric_elevation_angle_wo_atmosphere;
    let switch = e0 >= -(0.26667 + atmos_refract);
    ((local_pressure / 1010.0) * (283.0 / (273.0 + local_temp)) * 1.02
        / (60.0 * radians(e0 + 10.3 / (e0 + 5.11)).tan()))
        * flag(switch)
}

/// Returns `pvlib/spa.py:topocentric_astronomers_azimuth`, 0 to 360.
#[must_use]
pub fn topocentric_astronomers_azimuth(
    topocentric_local_hour_angle: f64,
    topocentric_sun_declination: f64,
    observer_latitude: f64,
) -> f64 {
    let topocentric_local_hour_angle_rad = radians(topocentric_local_hour_angle);
    let observer_latitude_rad = radians(observer_latitude);
    let num = topocentric_local_hour_angle_rad.sin();
    let denom = topocentric_local_hour_angle_rad.cos() * observer_latitude_rad.sin()
        - radians(topocentric_sun_declination).tan() * observer_latitude_rad.cos();
    let gamma = degrees(num.atan2(denom));
    remainder(gamma, 360.0)
}

/// Returns `pvlib/spa.py:topocentric_azimuth_angle`, clockwise from north, 0 to 360.
#[must_use]
pub fn topocentric_azimuth_angle(topocentric_astronomers_azimuth: f64) -> f64 {
    let phi = topocentric_astronomers_azimuth + 180.0;
    remainder(phi, 360.0)
}

/// Returns `pvlib/spa.py:sun_mean_longitude`.
#[must_use]
pub fn sun_mean_longitude(jme: f64) -> f64 {
    280.466_456_7
        + 360_007.698_277_9 * jme
        + 0.030_320_28 * (jme * jme)
        + power_array(jme, 3.0) / 49931.0
        - power_array(jme, 4.0) / 15300.0
        - power_array(jme, 5.0) / 2_000_000.0
}

/// Returns `pvlib/spa.py:equation_of_time` in minutes.
#[must_use]
pub fn equation_of_time(
    sun_mean_longitude: f64,
    geocentric_sun_right_ascension: f64,
    longitude_nutation: f64,
    true_ecliptic_obliquity: f64,
) -> f64 {
    let mut e = sun_mean_longitude - 0.005_718_3 - geocentric_sun_right_ascension
        + longitude_nutation * radians(true_ecliptic_obliquity).cos();
    // limit between 0 and 360
    e = remainder(e, 360.0);
    // convert to minutes
    e *= 4.0;
    let greater = e > 20.0;
    let less = e < -20.0;
    let other = (-20.0..=20.0).contains(&e);
    flag(greater) * (e - 1440.0) + flag(less) * (e + 1440.0) + flag(other) * e
}

/// The solar position at one time, the six results of `pvlib/spa.py:solar_position`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolarPosition {
    /// Zenith angle with refraction, degrees.
    pub apparent_zenith: f64,
    /// Zenith angle without refraction, degrees.
    pub zenith: f64,
    /// Elevation with refraction, degrees.
    pub apparent_elevation: f64,
    /// Elevation without refraction, degrees.
    pub elevation: f64,
    /// Azimuth clockwise from north, degrees.
    pub azimuth: f64,
    /// Equation of time, minutes.
    pub equation_of_time: f64,
}

/// The terms of the solar position that only depend on the time, not on the observer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geocentric {
    /// Distance of the earth from the sun, astronomical units.
    pub radius_vector: f64,
    /// Nutation in longitude, degrees.
    pub longitude_nutation: f64,
    /// True obliquity of the ecliptic, degrees.
    pub true_ecliptic_obliquity: f64,
    /// Apparent sidereal time at Greenwich, degrees.
    pub apparent_sidereal_time: f64,
    /// Right ascension of the sun, degrees.
    pub right_ascension: f64,
    /// Declination of the sun, degrees.
    pub declination: f64,
    /// Equation of time, minutes.
    pub equation_of_time: f64,
}

/// Returns the geocentric part of `pvlib/spa.py:solar_position_numpy` for one time.
///
/// `delta_t` is the difference between terrestrial time and UT1 in seconds.
#[must_use]
pub fn geocentric(unixtime: f64, delta_t: f64) -> Geocentric {
    let jd = julian_day(unixtime);
    let jde = julian_ephemeris_day(jd, delta_t);
    let jc = julian_century(jd);
    let jce = julian_ephemeris_century(jde);
    let jme = julian_ephemeris_millennium(jce);
    let r = heliocentric_radius_vector(jme);
    let l = heliocentric_longitude(jme);
    let b = heliocentric_latitude(jme);
    let theta = geocentric_longitude(l);
    let beta = geocentric_latitude(b);
    let x0 = mean_elongation(jce);
    let x1 = mean_anomaly_sun(jce);
    let x2 = mean_anomaly_moon(jce);
    let x3 = moon_argument_latitude(jce);
    let x4 = moon_ascending_longitude(jce);
    let (delta_psi, delta_epsilon) = longitude_obliquity_nutation(jce, x0, x1, x2, x3, x4);
    let epsilon0 = mean_ecliptic_obliquity(jme);
    let epsilon = true_ecliptic_obliquity(epsilon0, delta_epsilon);
    let delta_tau = aberration_correction(r);
    let lamd = apparent_sun_longitude(theta, delta_psi, delta_tau);
    let v0 = mean_sidereal_time(jd, jc);
    let v = apparent_sidereal_time(v0, delta_psi, epsilon);
    let alpha = geocentric_sun_right_ascension(lamd, epsilon, beta);
    let delta = geocentric_sun_declination(lamd, epsilon, beta);
    let m = sun_mean_longitude(jme);
    let eot = equation_of_time(m, alpha, delta_psi, epsilon);
    Geocentric {
        radius_vector: r,
        longitude_nutation: delta_psi,
        true_ecliptic_obliquity: epsilon,
        apparent_sidereal_time: v,
        right_ascension: alpha,
        declination: delta,
        equation_of_time: eot,
    }
}

/// The observer of [`solar_position`]: what `pvlib/spa.py:solar_position_numpy` takes as
/// scalars.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Observer {
    /// Latitude in degrees, north positive.
    pub latitude: f64,
    /// Longitude in degrees, east positive.
    pub longitude: f64,
    /// Elevation above sea level in metres.
    pub elevation: f64,
    /// Air pressure in millibar.
    pub pressure: f64,
    /// Difference between terrestrial time and UT1 in seconds.
    pub delta_t: f64,
    /// Atmospheric refraction at sunrise and sunset in degrees.
    pub atmos_refract: f64,
}

/// Returns `pvlib/spa.py:solar_position` (numpy code path) for one time.
///
/// `unixtime` is in seconds since 1970 UTC, `temperature` in degrees Celsius: the value at
/// this time where the reference passes a series, else the yearly average.
#[must_use]
pub fn solar_position(unixtime: f64, observer: &Observer, temperature: f64) -> SolarPosition {
    let lat = observer.latitude;
    let geo = geocentric(unixtime, observer.delta_t);
    let h = local_hour_angle(
        geo.apparent_sidereal_time,
        observer.longitude,
        geo.right_ascension,
    );
    let xi = equatorial_horizontal_parallax(geo.radius_vector);
    let u = uterm(lat);
    let x = xterm(u, lat, observer.elevation);
    let y = yterm(u, lat, observer.elevation);
    let delta_alpha = parallax_sun_right_ascension(x, xi, h, geo.declination);
    let delta_prime = topocentric_sun_declination(geo.declination, x, y, xi, delta_alpha, h);
    let h_prime = h - delta_alpha;
    let e0 = topocentric_elevation_angle_without_atmosphere(lat, delta_prime, h_prime);
    let delta_e = atmospheric_refraction_correction(
        observer.pressure,
        temperature,
        e0,
        observer.atmos_refract,
    );
    let e = e0 + delta_e;
    let theta = 90.0 - e;
    let theta0 = 90.0 - e0;
    let gamma = topocentric_astronomers_azimuth(h_prime, delta_prime, lat);
    let phi = topocentric_azimuth_angle(gamma);
    SolarPosition {
        apparent_zenith: theta,
        zenith: theta0,
        apparent_elevation: e,
        elevation: e0,
        azimuth: phi,
        equation_of_time: geo.equation_of_time,
    }
}
