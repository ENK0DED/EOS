//! Cell temperature, `pvlib/temperature.py`.

/// A parameter set of the SAPM temperature model,
/// `pvlib/temperature.py:TEMPERATURE_MODEL_PARAMETERS["sapm"]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SapmParameters {
    /// Upper limit of the module temperature at low wind and high irradiance.
    pub a: f64,
    /// Rate at which the module temperature drops with wind speed.
    pub b: f64,
    /// Temperature difference between cell and module back at 1000 W/m².
    pub delta_t: f64,
}

/// `open_rack_glass_glass`: what the reference uses for the mounting place `free`.
pub const OPEN_RACK_GLASS_GLASS: SapmParameters = SapmParameters {
    a: -3.47,
    b: -0.0594,
    delta_t: 3.0,
};

/// `close_mount_glass_glass`: what the reference uses for the mounting place `building`.
pub const CLOSE_MOUNT_GLASS_GLASS: SapmParameters = SapmParameters {
    a: -2.98,
    b: -0.0471,
    delta_t: 1.0,
};

/// Returns `pvlib/temperature.py:sapm_module`: the temperature of the module back.
#[must_use]
pub fn sapm_module(poa_global: f64, temp_air: f64, wind_speed: f64, a: f64, b: f64) -> f64 {
    poa_global * (a + b * wind_speed).exp() + temp_air
}

/// Returns `pvlib/temperature.py:sapm_cell_from_module` with the reference irradiance of
/// 1000 W/m².
#[must_use]
pub fn sapm_cell_from_module(module_temperature: f64, poa_global: f64, delta_t: f64) -> f64 {
    module_temperature + (poa_global / 1000.0) * delta_t
}

/// Returns `pvlib/temperature.py:sapm_cell`: the cell temperature in degrees Celsius.
#[must_use]
pub fn sapm_cell(
    poa_global: f64,
    temp_air: f64,
    wind_speed: f64,
    parameters: &SapmParameters,
) -> f64 {
    let module_temperature =
        sapm_module(poa_global, temp_air, wind_speed, parameters.a, parameters.b);
    sapm_cell_from_module(module_temperature, poa_global, parameters.delta_t)
}
