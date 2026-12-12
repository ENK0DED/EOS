//! The single diode equation solved with the Lambert W function, `pvlib/singlediode.py`.
//!
//! All functions compute one element of the arrays pvlib works on.

use crate::chandrupatla::{self, Minimum};
use crate::ivtools::{lambertw_pvlib, log_lambertw};

/// The five parameters of the single diode equation for one time, what
/// `pvlib/pvsystem.py:calcparams_desoto` returns.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DiodeParameters {
    /// Light-generated current `IL` in A.
    pub photocurrent: f64,
    /// Diode saturation current `I0` in A.
    pub saturation_current: f64,
    /// Series resistance `Rs` in ohm.
    pub resistance_series: f64,
    /// Shunt resistance `Rsh` in ohm, infinite without irradiance.
    pub resistance_shunt: f64,
    /// Product of diode ideality factor, cells in series and thermal voltage, in V.
    pub n_ns_vth: f64,
}

/// Returns `pvlib/singlediode.py:_lambertw_v_from_i`: the voltage at a current.
///
/// NaN if the shunt conductance is negative or NaN.
#[must_use]
pub fn lambertw_v_from_i(current: f64, parameters: &DiodeParameters) -> f64 {
    let i = current;
    let il = parameters.photocurrent;
    let i0 = parameters.saturation_current;
    let rs = parameters.resistance_series;
    let a = parameters.n_ns_vth;
    // This transforms Gsh=1/Rsh, including ideal Rsh=np.inf into Gsh=0., which
    //  is generally more numerically stable
    let gsh = 1.0 / parameters.resistance_shunt;

    // Explicit solutions where Gsh=0
    if gsh == 0.0 {
        return a * ((il - i) / i0).ln_1p() - i * rs;
    }
    // Only compute using LambertW if there are cases with Gsh>0
    if gsh <= 0.0 || gsh.is_nan() {
        return f64::NAN;
    }

    // LambertW argument, cannot be float128, may overflow to np.inf
    let arg_w = i0 / (gsh * a) * ((-i + il + i0) / (gsh * a)).exp();

    let lambertwterm = if arg_w.is_infinite() {
        // Calculate using log(argW) in case argW is really big
        let logarg_w = i0.ln() - gsh.ln() - a.ln() + (-i + il + i0) / (gsh * a);
        log_lambertw(logarg_w)
    } else {
        lambertw_pvlib(arg_w)
    };

    // Eqn. 3 in Jain and Kapoor, 2004
    //  V = -I*(Rs + Rsh) + IL*Rsh - a*lambertwterm + I0*Rsh
    // Recast in terms of Gsh=1/Rsh for better numerical stability.
    (il + i0 - i) / gsh - i * rs - a * lambertwterm
}

/// Returns `pvlib/singlediode.py:_lambertw_i_from_v`: the current at a voltage.
///
/// NaN if the series resistance is negative or NaN.
#[must_use]
pub fn lambertw_i_from_v(voltage: f64, parameters: &DiodeParameters) -> f64 {
    let v = voltage;
    let il = parameters.photocurrent;
    let i0 = parameters.saturation_current;
    let rs = parameters.resistance_series;
    let a = parameters.n_ns_vth;
    let gsh = 1.0 / parameters.resistance_shunt;

    // Explicit solutions where Rs=0
    if rs == 0.0 {
        return il - i0 * (v / a).exp_m1() - gsh * v;
    }
    // Only compute using LambertW if there are cases with Rs>0
    // Does NOT handle possibility of overflow, github issue 298
    if rs <= 0.0 || rs.is_nan() {
        return f64::NAN;
    }

    // LambertW argument, cannot be float128, may overflow to np.inf
    let arg_w =
        rs * i0 / (a * (rs * gsh + 1.0)) * ((rs * (il + i0) + v) / (a * (rs * gsh + 1.0))).exp();

    let lambertwterm = lambertw_pvlib(arg_w);

    // Eqn. 2 in Jain and Kapoor, 2004
    //  I = -V/(Rs + Rsh) - (a/Rs)*lambertwterm + Rsh*(IL + I0)/(Rs + Rsh)
    // Recast in terms of Gsh=1/Rsh for better numerical stability.
    (il + i0 - v * gsh) / (rs * gsh + 1.0) - (a / rs) * lambertwterm
}

/// Returns `pvlib/singlediode.py:_vmp_opt`: the negative power at a voltage, what the
/// search for the maximum power point minimizes.
#[must_use]
pub fn vmp_opt(voltage: f64, parameters: &DiodeParameters) -> f64 {
    let current = lambertw_i_from_v(voltage, parameters);
    -voltage * current
}

/// Returns the search of `pvlib/singlediode.py:_lambertw` for the voltage of maximum
/// power between -1 V, 80 % of the open circuit voltage and the open circuit voltage.
#[must_use]
pub fn find_maximum_power(v_oc: f64, parameters: &DiodeParameters) -> Minimum {
    // left negative to insure strict inequality
    let init = (-1.0, 0.8 * v_oc, v_oc);
    chandrupatla::find_minimum(|voltage| vmp_opt(voltage, parameters), init, 100)
}

/// The points of an IV curve, the columns of `pvlib/pvsystem.py:singlediode`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct IvPoints {
    /// Short circuit current in A.
    pub i_sc: f64,
    /// Open circuit voltage in V.
    pub v_oc: f64,
    /// Current at the maximum power point in A.
    pub i_mp: f64,
    /// Voltage at the maximum power point in V.
    pub v_mp: f64,
    /// Power at the maximum power point in W.
    pub p_mp: f64,
    /// Current at half the open circuit voltage in A.
    pub i_x: f64,
    /// Current halfway between `v_mp` and `v_oc` in A.
    pub i_xx: f64,
}

/// Returns `pvlib/singlediode.py:_lambertw` for series of parameters, without the points
/// of the curve (`ivcurve_pnts` is `None`).
#[must_use]
pub fn lambertw(parameters: &DiodeParameters) -> IvPoints {
    // Compute short circuit current
    let i_sc = lambertw_i_from_v(0.0, parameters);

    // Compute open circuit voltage
    let mut v_oc = lambertw_v_from_i(0.0, parameters);

    // Set small elements <0 in v_oc to 0
    if (v_oc < 0.0) && (v_oc > -1e-12) {
        v_oc = 0.0;
    }

    // Find the voltage, v_mp, where the power is maximized.
    let res = find_maximum_power(v_oc, parameters);
    let v_mp = res.x;
    let p_mp = -res.f_x;

    let i_mp = lambertw_i_from_v(v_mp, parameters);

    // Find Ix and Ixx using Lambert W
    let i_x = lambertw_i_from_v(0.5 * v_oc, parameters);

    let i_xx = lambertw_i_from_v(0.5 * (v_oc + v_mp), parameters);

    IvPoints {
        i_sc,
        v_oc,
        i_mp,
        v_mp,
        p_mp,
        i_x,
        i_xx,
    }
}
