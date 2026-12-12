//! PV module models, `pvlib/pvsystem.py`.

use crate::npmath::power_array;
use crate::singlediode::{self, DiodeParameters, IvPoints};

/// Returns `pvlib/pvsystem.py:pvwatts_dc` with the reference temperature of 25 degrees
/// Celsius and without the correction of Marion (`k` is `None`): the DC power in the
/// unit of `pdc0`.
///
/// `gamma_pdc` is the temperature coefficient in 1/K.
#[must_use]
pub fn pvwatts_dc(effective_irradiance: f64, temp_cell: f64, pdc0: f64, gamma_pdc: f64) -> f64 {
    let temp_ref = 25.0;
    effective_irradiance * 0.001 * pdc0 * (1.0 + gamma_pdc * (temp_cell - temp_ref))
}

/// `scipy.constants.value('Boltzmann constant in eV/K')` of the scipy of the reference.
pub const BOLTZMANN_EV_PER_K: f64 = 8.617_333_262_145_179e-5;

/// The parameters of a module of the CEC database that `calcparams_cec` reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CecModule {
    /// Temperature coefficient of the short circuit current in A/K.
    pub alpha_sc: f64,
    /// Product of diode ideality factor, cells in series and thermal voltage at
    /// reference conditions in V.
    pub a_ref: f64,
    /// Light-generated current at reference conditions in A.
    pub i_l_ref: f64,
    /// Diode saturation current at reference conditions in A.
    pub i_o_ref: f64,
    /// Shunt resistance at reference conditions in ohm.
    pub r_sh_ref: f64,
    /// Series resistance in ohm.
    pub r_s: f64,
    /// Adjustment of the temperature coefficient of the short circuit current in percent.
    pub adjust: f64,
}

/// Returns `pvlib/pvsystem.py:calcparams_desoto` for series of irradiance and cell
/// temperature, with the defaults of the function: band gap 1.121 eV with a temperature
/// dependence of -0.0002677 1/K, reference irradiance 1000 W/m² and temperature 25 °C.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of the pvlib function"
)]
pub fn calcparams_desoto(
    effective_irradiance: f64,
    temp_cell: f64,
    alpha_sc: f64,
    a_ref: f64,
    i_l_ref: f64,
    i_o_ref: f64,
    r_sh_ref: f64,
    r_s: f64,
) -> DiodeParameters {
    let eg_ref = 1.121;
    let d_eg_d_t = -0.000_267_7;
    let irrad_ref = 1000.0;
    let temp_ref = 25.0;

    // Boltzmann constant in eV/K: pvlib's comment says 8.617332478e-05, its code takes
    // scipy.constants, 8.617333262145179e-05 (CODATA 2018).
    let k = BOLTZMANN_EV_PER_K;

    // reference temperature
    let tref_k = temp_ref + 273.15;
    let tcell_k = temp_cell + 273.15;

    let e_g = eg_ref * (1.0 + d_eg_d_t * (tcell_k - tref_k));

    let n_ns_vth = a_ref * (tcell_k / tref_k);

    let il = effective_irradiance / irrad_ref * (i_l_ref + alpha_sc * (tcell_k - tref_k));
    let i0 = (i_o_ref * power_array(tcell_k / tref_k, 3.0))
        * (eg_ref / (k * tref_k) - (e_g / (k * tcell_k))).exp();
    // Note that the equation for Rsh differs from [1]. In [1] Rsh is given as
    // Rsh = Rsh_ref * (S_ref / S) where S is broadband irradiance reaching
    // the module's cells.
    let rsh = r_sh_ref * (irrad_ref / effective_irradiance);

    DiodeParameters {
        photocurrent: il,
        saturation_current: i0,
        resistance_series: r_s,
        resistance_shunt: rsh,
        n_ns_vth,
    }
}

/// Returns `pvlib/pvsystem.py:calcparams_cec` with the defaults of the function.
#[must_use]
pub fn calcparams_cec(
    effective_irradiance: f64,
    temp_cell: f64,
    module: &CecModule,
) -> DiodeParameters {
    calcparams_desoto(
        effective_irradiance,
        temp_cell,
        module.alpha_sc * (1.0 - module.adjust / 100.0),
        module.a_ref,
        module.i_l_ref,
        module.i_o_ref,
        module.r_sh_ref,
        module.r_s,
    )
}

/// Returns `pvlib/pvsystem.py:singlediode` with the method `lambertw` for series of
/// parameters.
#[must_use]
pub fn singlediode(parameters: &DiodeParameters) -> IvPoints {
    singlediode::lambertw(parameters)
}

/// Returns `pvlib/pvsystem.py:scale_voltage_current_power`: the points of a module scaled
/// to `voltage` modules in a string and `current` strings.
#[must_use]
pub fn scale_voltage_current_power(data: &IvPoints, voltage: f64, current: f64) -> IvPoints {
    IvPoints {
        i_sc: data.i_sc * current,
        v_oc: data.v_oc * voltage,
        i_mp: data.i_mp * current,
        v_mp: data.v_mp * voltage,
        p_mp: data.p_mp * voltage * current,
        i_x: data.i_x * current,
        i_xx: data.i_xx * current,
    }
}
