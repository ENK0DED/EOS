//! Inverter models, `pvlib/inverter.py`.

use eos_numeric::np;

/// The parameters of the Sandia inverter model, as the CEC inverter database holds them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SandiaInverter {
    /// AC power rating, W.
    pub paco: f64,
    /// DC power at which the AC rating is reached, W.
    pub pdco: f64,
    /// DC voltage at which the AC rating is reached, V.
    pub vdco: f64,
    /// DC power needed to start the inversion, W.
    pub pso: f64,
    /// Curvature of the relation between AC and DC power, 1/W.
    pub c0: f64,
    /// Variation of `pdco` with the DC voltage, 1/V.
    pub c1: f64,
    /// Variation of `pso` with the DC voltage, 1/V.
    pub c2: f64,
    /// Variation of `c0` with the DC voltage, 1/V.
    pub c3: f64,
    /// AC power consumed at night, W.
    pub pnt: f64,
}

/// Returns `pvlib/inverter.py:sandia` for a series of DC powers: the AC power in W.
///
/// Below the start power `pso` the result is the night consumption `-|pnt|`. A NaN DC
/// power gives NaN.
#[must_use]
pub fn sandia(v_dc: f64, p_dc: f64, inverter: &SandiaInverter) -> f64 {
    let SandiaInverter {
        paco,
        pdco,
        vdco,
        pso,
        c0,
        c1,
        c2,
        c3,
        pnt,
    } = *inverter;

    // pvlib/inverter.py:_sandia_eff
    let a = pdco * (1.0 + c1 * (v_dc - vdco));
    let b = pso * (1.0 + c2 * (v_dc - vdco));
    let c = c0 * (1.0 + c3 * (v_dc - vdco));
    let power_ac = (paco / (a - b) - c * (a - b)) * (p_dc - b) + c * ((p_dc - b) * (p_dc - b));

    // pvlib/inverter.py:_sandia_limits
    let power_ac = np::minimum(paco, power_ac);
    let min_ac_power = -pnt.abs();
    let below_limit = p_dc < pso;
    if below_limit { min_ac_power } else { power_ac }
}

/// Returns `pvlib/inverter.py:pvwatts` for an array of DC powers with the default
/// reference efficiency of 0.9637.
///
/// `pdc0` is the DC input limit of the inverter in W, `eta_inv_nom` its nominal
/// efficiency.
#[must_use]
pub fn pvwatts(pdc: f64, pdc0: f64, eta_inv_nom: f64) -> f64 {
    let eta_inv_ref = 0.9637;
    let pac0 = eta_inv_nom * pdc0;
    let zeta = pdc / pdc0;

    // arrays to help avoid divide by 0 for scalar and array
    let pdc_neq_0 = pdc != 0.0;

    // eta < 0 if zeta < 0.006. power_ac is forced to be >= 0 below. GH 541
    // In some published versions of [1] the parentheses are missing
    let quotient = if pdc_neq_0 { 0.0059 / zeta } else { 0.0 };
    let eta = eta_inv_nom / eta_inv_ref * (-0.0162 * zeta - quotient + 0.9858);

    let power_ac = eta * pdc;
    let power_ac = np::minimum(pac0, power_ac);
    np::maximum(0.0, power_ac) // GH 541
}
