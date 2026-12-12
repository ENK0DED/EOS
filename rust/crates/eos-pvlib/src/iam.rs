//! Incidence angle modifiers, `pvlib/iam.py`.

use eos_numeric::np;

use crate::npmath::{cosd, power_scalar, radians};

/// Returns `pvlib/iam.py:ashrae` with the default `b` of 0.05 for an angle of incidence in
/// degrees.
#[must_use]
pub fn ashrae(aoi: f64) -> f64 {
    let b = 0.05;
    let iam = 1.0 - b * (1.0 / radians(aoi).cos() - 1.0);
    let aoi_gte_90 = !aoi.is_nan() && aoi.abs() >= 90.0;
    let iam = if aoi_gte_90 { 0.0 } else { iam };
    np::maximum(0.0, iam)
}

/// Returns `pvlib/iam.py:physical` with its defaults: glass with a refractive index of
/// 1.526, an extinction coefficient of 4 per metre and a thickness of 2 mm, no coating.
#[must_use]
pub fn physical(aoi: f64) -> f64 {
    let n = 1.526;
    let k = 4.0;
    let l = 0.002;
    let (n1, n3) = (1.0, n);
    // no AR coating
    let n2 = n;
    let _ = n3;

    // incidence angle
    let costheta = np::maximum(0.0, cosd(aoi)); // always >= 0
    let sintheta = (1.0 - costheta * costheta).sqrt(); // always >= 0
    let n1costheta1 = n1 * costheta;
    let n2costheta1 = n2 * costheta;

    // refraction angle of first interface
    let sintheta = n1 / n2 * sintheta;
    let costheta = (1.0 - sintheta * sintheta).sqrt();
    let n1costheta2 = n1 * costheta;
    let n2costheta2 = n2 * costheta;

    // reflectance of s-, p-polarized, and normal light by the first interface
    let rho12_s = (n1costheta1 - n2costheta2) / (n1costheta1 + n2costheta2);
    let rho12_s = rho12_s * rho12_s;
    let rho12_p = (n1costheta2 - n2costheta1) / (n1costheta2 + n2costheta1);
    let rho12_p = rho12_p * rho12_p;
    // Python floats: the square is pow of the C library.
    let rho12_0 = power_scalar((n1 - n2) / (n1 + n2), 2.0);

    // transmittance through the first interface
    let mut tau_s = 1.0 - rho12_s;
    let mut tau_p = 1.0 - rho12_p;
    let mut tau_0 = 1.0 - rho12_0;

    // transmittance after absorption in the glass
    tau_s *= (-k * l / costheta).exp();
    tau_p *= (-k * l / costheta).exp();

    tau_0 *= (-k * l).exp();

    // incidence angle modifier
    (tau_s + tau_p) / 2.0 / tau_0
}
