//! Extraterrestrial radiation, transposition to the plane of the array and the DISC model,
//! `pvlib/irradiance.py`.
//!
//! All functions compute one time step. Angles are in degrees, irradiances in W/m².

use eos_numeric::np;

use crate::atmosphere::{self, AirmassModel};
use crate::npmath::{cosd, degrees, digitize, power_array, radians, sind};
use crate::pystr;
use crate::solarposition::calculate_simple_day_angle;

/// The default solar constant of `pvlib/irradiance.py:get_extra_radiation`, W/m².
pub const SOLAR_CONSTANT: f64 = 1366.1;

/// Returns `pvlib/irradiance.py:get_extra_radiation` with the method `spencer`: the
/// extraterrestrial radiation on the day of the year the reference takes from its index in
/// UTC ([`crate::times::day_of_year`]).
#[must_use]
pub fn get_extra_radiation(dayofyear: i64, solar_constant: f64) -> f64 {
    #[expect(clippy::cast_precision_loss, reason = "a day of the year")]
    let b = calculate_simple_day_angle(dayofyear as f64, 1.0);
    let r_over_r0_sqrd = 1.00011
        + 0.034_221 * b.cos()
        + 0.00128 * b.sin()
        + 0.000_719 * (2.0 * b).cos()
        + 7.7e-05 * (2.0 * b).sin();
    solar_constant * r_over_r0_sqrd
}

/// Returns `pvlib/irradiance.py:aoi_projection`: the cosine of the angle between the sun
/// and the normal of a surface, limited to -1..1.
#[must_use]
pub fn aoi_projection(
    surface_tilt: f64,
    surface_azimuth: f64,
    solar_zenith: f64,
    solar_azimuth: f64,
) -> f64 {
    let projection = cosd(surface_tilt) * cosd(solar_zenith)
        + sind(surface_tilt) * sind(solar_zenith) * cosd(solar_azimuth - surface_azimuth);
    // GH 1185
    np::clip(projection, -1.0, 1.0)
}

/// Returns `pvlib/irradiance.py:aoi`: the angle of incidence of the sun on a surface.
#[must_use]
pub fn aoi(surface_tilt: f64, surface_azimuth: f64, solar_zenith: f64, solar_azimuth: f64) -> f64 {
    let projection = aoi_projection(surface_tilt, surface_azimuth, solar_zenith, solar_azimuth);
    degrees(projection.acos())
}

/// Returns `pvlib/irradiance.py:get_ground_diffuse` for a given albedo.
#[must_use]
pub fn get_ground_diffuse(surface_tilt: f64, ghi: f64, albedo: f64) -> f64 {
    ghi * albedo * (1.0 - radians(surface_tilt).cos()) * 0.5
}

/// Returns `pvlib/irradiance.py:isotropic`.
#[must_use]
pub fn isotropic(surface_tilt: f64, dhi: f64) -> f64 {
    dhi * (1.0 + cosd(surface_tilt)) * 0.5
}

/// Returns `pvlib/irradiance.py:klucher` for series of `dhi` and `ghi`: where their ratio
/// is NaN (no global irradiance) the model is the isotropic one.
#[must_use]
pub fn klucher(
    surface_tilt: f64,
    surface_azimuth: f64,
    dhi: f64,
    ghi: f64,
    solar_zenith: f64,
    solar_azimuth: f64,
) -> f64 {
    // zenith angle with respect to panel normal.
    let cos_tt = aoi_projection(surface_tilt, surface_azimuth, solar_zenith, solar_azimuth);
    let cos_tt = np::maximum(cos_tt, 0.0); // GH 526

    let ratio = dhi / ghi;
    let mut f = 1.0 - (ratio * ratio);
    if f.is_nan() {
        f = 0.0;
    }

    let term1 = 0.5 * (1.0 + cosd(surface_tilt));
    let term2 = 1.0 + f * power_array(sind(0.5 * surface_tilt), 3.0);
    let term3 = 1.0 + f * (cos_tt * cos_tt) * power_array(sind(solar_zenith), 3.0);

    dhi * term1 * term2 * term3
}

/// Returns `pvlib/irradiance.py:haydavies`.
#[must_use]
pub fn haydavies(
    surface_tilt: f64,
    surface_azimuth: f64,
    dhi: f64,
    dni: f64,
    dni_extra: f64,
    solar_zenith: f64,
    solar_azimuth: f64,
) -> f64 {
    let cos_tt = aoi_projection(surface_tilt, surface_azimuth, solar_zenith, solar_azimuth);
    let cos_tt = np::maximum(cos_tt, 0.0); // GH 526
    let cos_solar_zenith = cosd(solar_zenith);
    let rb = cos_tt / np::maximum(cos_solar_zenith, 0.01745); // GH 432

    // Anisotropy Index
    let ai = dni / dni_extra;

    // these are the () and [] sub-terms of the second term of eqn 7
    let term1 = 1.0 - ai;
    let term2 = 0.5 * (1.0 + cosd(surface_tilt));

    let poa_isotropic = np::maximum(dhi * term1 * term2, 0.0);
    let poa_circumsolar = np::maximum(dhi * (ai * rb), 0.0);
    poa_isotropic + poa_circumsolar
}

/// Returns `pvlib/irradiance.py:reindl`.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of the pvlib function"
)]
pub fn reindl(
    surface_tilt: f64,
    surface_azimuth: f64,
    dhi: f64,
    dni: f64,
    ghi: f64,
    dni_extra: f64,
    solar_zenith: f64,
    solar_azimuth: f64,
) -> f64 {
    let cos_tt = aoi_projection(surface_tilt, surface_azimuth, solar_zenith, solar_azimuth);
    let cos_tt = np::maximum(cos_tt, 0.0); // GH 526

    // do not apply cos(zen) limit here (needed for HB below)
    let cos_solar_zenith = cosd(solar_zenith);

    // ratio of titled and horizontal beam irradiance
    let rb = cos_tt / np::maximum(cos_solar_zenith, 0.01745); // GH 432

    // Anisotropy Index
    let ai = dni / dni_extra;

    // DNI projected onto horizontal
    let hb = dni * cos_solar_zenith;
    let hb = np::maximum(hb, 0.0);

    let svf = (1.0 + cosd(surface_tilt)) / 2.0;

    let hb_to_ghi = if ghi == 0.0 { 0.0 } else { hb / ghi };
    let h = hb_to_ghi.sqrt() * power_array(sind(surface_tilt / 2.0), 3.0);

    let term1 = (1.0 - ai) * svf;
    let term2 = ai * rb;
    let term3 = term1 * h;

    dhi * (term1 + term2 + term3)
}

/// Returns `pvlib/irradiance.py:king`.
#[must_use]
pub fn king(surface_tilt: f64, dhi: f64, ghi: f64, solar_zenith: f64) -> f64 {
    let poa_sky_diffuse = dhi * (1.0 + cosd(surface_tilt)) / 2.0
        + ghi * (0.012 * solar_zenith - 0.04) * (1.0 - cosd(surface_tilt)) / 2.0;
    np::maximum(poa_sky_diffuse, 0.0)
}

/// The coefficients `allsitescomposite1990` of
/// `pvlib/irradiance.py:_get_perez_coefficients`, one row per clearness bin.
const PEREZ_ALLSITESCOMPOSITE1990: [[f64; 6]; 8] = [
    [-0.0080, 0.5880, -0.0620, -0.0600, 0.0720, -0.0220],
    [0.1300, 0.6830, -0.1510, -0.0190, 0.0660, -0.0290],
    [0.3300, 0.4870, -0.2210, 0.0550, -0.0640, -0.0260],
    [0.5680, 0.1870, -0.2950, 0.1090, -0.1520, -0.0140],
    [0.8730, -0.3920, -0.3620, 0.2260, -0.4620, 0.0010],
    [1.1320, -1.2370, -0.4120, 0.2880, -0.8230, 0.0560],
    [1.0600, -1.6000, -0.3590, 0.2640, -1.1270, 0.1310],
    [0.6780, -0.3270, -0.2500, 0.1560, -1.3770, 0.2510],
];

/// The upper edges of the clearness bins of the Perez model.
const PEREZ_BINS: [f64; 8] = [0., 1.065, 1.23, 1.5, 1.95, 2.8, 4.5, 6.2];

/// Returns `pvlib/irradiance.py:perez` with the default coefficients
/// `allsitescomposite1990`.
///
/// 0 where the air mass is NaN (sun below the horizon).
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of the pvlib function"
)]
pub fn perez(
    surface_tilt: f64,
    surface_azimuth: f64,
    dhi: f64,
    dni: f64,
    dni_extra: f64,
    solar_zenith: f64,
    solar_azimuth: f64,
    airmass: f64,
) -> f64 {
    let kappa = 1.041; // for solar_zenith in radians
    let z = radians(solar_zenith); // convert to radians

    // delta is the sky's "brightness"
    let delta = dhi * airmass / dni_extra;

    // epsilon is the sky's "clearness"
    let eps =
        ((dhi + dni) / dhi + kappa * power_array(z, 3.0)) / (1.0 + kappa * power_array(z, 3.0));

    // Perez et al define clearness bins according to the following rules.
    // 1 = overcast ... 8 = clear. An invalid eps gives NaN coefficients.
    let ebin = if eps.is_nan() {
        0
    } else {
        digitize(eps, &PEREZ_BINS)
    };
    let nans = [f64::NAN; 6];
    let coefficients = if ebin == 0 {
        &nans
    } else {
        &PEREZ_ALLSITESCOMPOSITE1990[ebin - 1]
    };

    let f1 = coefficients[0] + coefficients[1] * delta + coefficients[2] * z;
    let f1 = np::maximum(f1, 0.0);

    let f2 = coefficients[3] + coefficients[4] * delta + coefficients[5] * z;

    let a = aoi_projection(surface_tilt, surface_azimuth, solar_zenith, solar_azimuth);
    let a = np::maximum(a, 0.0);

    let b = cosd(solar_zenith);
    let b = np::maximum(b, cosd(85.0));

    // Calculate Diffuse POA from sky dome
    let term1 = 0.5 * (1.0 - f1) * (1.0 + cosd(surface_tilt));
    let term2 = f1 * a / b;
    let term3 = f2 * sind(surface_tilt);

    let poa_sky_diffuse = np::maximum(dhi * (term1 + term2 + term3), 0.0);

    if airmass.is_nan() {
        0.0
    } else {
        poa_sky_diffuse
    }
}

/// The sky diffuse models of `pvlib/irradiance.py:get_sky_diffuse` that the reference
/// offers (`TRANSPOSITION_MODELS` of `prediction/pvforecastakkudoktorlocal.py`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkyDiffuseModel {
    /// `isotropic`.
    Isotropic,
    /// `klucher`.
    Klucher,
    /// `haydavies`, the default of `ModelChain`.
    HayDavies,
    /// `reindl`.
    Reindl,
    /// `king`.
    King,
    /// `perez` with the coefficients `allsitescomposite1990`.
    Perez,
}

/// The `ValueError` of `pvlib/irradiance.py:get_sky_diffuse` for a model it does not know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidModel(pub String);

impl std::fmt::Display for InvalidModel {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "invalid model selection {}", self.0)
    }
}

impl std::error::Error for InvalidModel {}

impl eos_numeric::PyException for InvalidModel {
    fn class_name(&self) -> &'static str {
        "ValueError"
    }
}

impl SkyDiffuseModel {
    /// Returns the model of a name, compared in lower case as pvlib does.
    ///
    /// # Errors
    ///
    /// For a name that is not one of the six models. pvlib also knows `perez-driesse`,
    /// which the reference does not offer; it is not ported and rejected here.
    pub fn from_name(name: &str) -> Result<Self, InvalidModel> {
        let lower = pystr::lower(name);
        match lower.as_str() {
            "isotropic" => Ok(Self::Isotropic),
            "klucher" => Ok(Self::Klucher),
            "haydavies" => Ok(Self::HayDavies),
            "reindl" => Ok(Self::Reindl),
            "king" => Ok(Self::King),
            "perez" => Ok(Self::Perez),
            _ => Err(InvalidModel(lower)),
        }
    }
}

/// The irradiance of one time step on the horizontal and towards the sun.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Irradiance {
    /// Direct normal irradiance.
    pub dni: f64,
    /// Global horizontal irradiance.
    pub ghi: f64,
    /// Diffuse horizontal irradiance.
    pub dhi: f64,
}

/// Returns `pvlib/irradiance.py:get_sky_diffuse` for one of the ported models.
///
/// `dni_extra` and `airmass` are always given: the reference passes both, pvlib computes
/// the air mass itself only if it is missing.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of the pvlib function"
)]
pub fn get_sky_diffuse(
    surface_tilt: f64,
    surface_azimuth: f64,
    solar_zenith: f64,
    solar_azimuth: f64,
    irradiance: Irradiance,
    dni_extra: f64,
    airmass: f64,
    model: SkyDiffuseModel,
) -> f64 {
    let Irradiance { dni, ghi, dhi } = irradiance;
    match model {
        SkyDiffuseModel::Isotropic => isotropic(surface_tilt, dhi),
        SkyDiffuseModel::Klucher => klucher(
            surface_tilt,
            surface_azimuth,
            dhi,
            ghi,
            solar_zenith,
            solar_azimuth,
        ),
        SkyDiffuseModel::HayDavies => haydavies(
            surface_tilt,
            surface_azimuth,
            dhi,
            dni,
            dni_extra,
            solar_zenith,
            solar_azimuth,
        ),
        SkyDiffuseModel::Reindl => reindl(
            surface_tilt,
            surface_azimuth,
            dhi,
            dni,
            ghi,
            dni_extra,
            solar_zenith,
            solar_azimuth,
        ),
        SkyDiffuseModel::King => king(surface_tilt, dhi, ghi, solar_zenith),
        SkyDiffuseModel::Perez => perez(
            surface_tilt,
            surface_azimuth,
            dhi,
            dni,
            dni_extra,
            solar_zenith,
            solar_azimuth,
            airmass,
        ),
    }
}

/// The irradiance in the plane of the array, the columns of
/// `pvlib/irradiance.py:poa_components`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoaComponents {
    /// Total in-plane irradiance.
    pub poa_global: f64,
    /// In-plane beam irradiance.
    pub poa_direct: f64,
    /// In-plane diffuse irradiance, sky and ground.
    pub poa_diffuse: f64,
    /// In-plane diffuse irradiance from the sky.
    pub poa_sky_diffuse: f64,
    /// In-plane diffuse irradiance reflected from the ground.
    pub poa_ground_diffuse: f64,
}

/// Returns `pvlib/irradiance.py:poa_components`.
#[must_use]
pub fn poa_components(
    aoi: f64,
    dni: f64,
    poa_sky_diffuse: f64,
    poa_ground_diffuse: f64,
) -> PoaComponents {
    let poa_direct = np::maximum(dni * radians(aoi).cos(), 0.0);
    let poa_diffuse = poa_sky_diffuse + poa_ground_diffuse;
    let poa_global = poa_direct + poa_diffuse;
    PoaComponents {
        poa_global,
        poa_direct,
        poa_diffuse,
        poa_sky_diffuse,
        poa_ground_diffuse,
    }
}

/// Returns `pvlib/irradiance.py:get_total_irradiance` for one of the ported sky models.
#[must_use]
#[expect(
    clippy::too_many_arguments,
    reason = "the arguments of the pvlib function"
)]
pub fn get_total_irradiance(
    surface_tilt: f64,
    surface_azimuth: f64,
    solar_zenith: f64,
    solar_azimuth: f64,
    irradiance: Irradiance,
    dni_extra: f64,
    airmass: f64,
    albedo: f64,
    model: SkyDiffuseModel,
) -> PoaComponents {
    let poa_sky_diffuse = get_sky_diffuse(
        surface_tilt,
        surface_azimuth,
        solar_zenith,
        solar_azimuth,
        irradiance,
        dni_extra,
        airmass,
        model,
    );
    let poa_ground_diffuse = get_ground_diffuse(surface_tilt, irradiance.ghi, albedo);
    let aoi_ = aoi(surface_tilt, surface_azimuth, solar_zenith, solar_azimuth);
    poa_components(aoi_, irradiance.dni, poa_sky_diffuse, poa_ground_diffuse)
}

/// Returns `pvlib/irradiance.py:clearness_index`.
#[must_use]
pub fn clearness_index(
    ghi: f64,
    solar_zenith: f64,
    extra_radiation: f64,
    min_cos_zenith: f64,
    max_clearness_index: f64,
) -> f64 {
    let cos_zenith = cosd(solar_zenith);
    let i0h = extra_radiation * np::maximum(cos_zenith, min_cos_zenith);
    let kt = ghi / i0h;
    let kt = np::maximum(kt, 0.0);
    np::minimum(kt, max_clearness_index)
}

/// The columns of `pvlib/irradiance.py:disc`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Disc {
    /// The modelled direct normal irradiance.
    pub dni: f64,
    /// Clearness index.
    pub kt: f64,
    /// The air mass the model used, at most 12.
    pub airmass: f64,
}

/// Returns `pvlib/irradiance.py:_disc_kn`: the direct normal transmittance and the air
/// mass limited to `max_airmass`.
#[must_use]
pub fn disc_kn(clearness_index: f64, airmass: f64, max_airmass: f64) -> (f64, f64) {
    // short names for equations
    let kt = clearness_index;
    let am = np::minimum(airmass, max_airmass); // GH 450

    let is_cloudy = kt <= 0.6;
    // Use Horner's method to compute polynomials efficiently
    let a = if is_cloudy {
        0.512 + kt * (-1.56 + kt * (2.286 - 2.222 * kt))
    } else {
        -5.743 + kt * (21.77 + kt * (-27.49 + 11.56 * kt))
    };
    let b = if is_cloudy {
        0.37 + 0.962 * kt
    } else {
        41.4 + kt * (-118.5 + kt * (66.05 + 31.9 * kt))
    };
    let c = if is_cloudy {
        -0.28 + kt * (0.932 - 2.048 * kt)
    } else {
        -47.01 + kt * (184.2 + kt * (-222.0 + 73.81 * kt))
    };

    let delta_kn = a + b * (c * am).exp();

    let knc = 0.866 + am * (-0.122 + am * (0.0121 + am * (-0.000_653 + 1.4e-05 * am)));
    let kn = knc - delta_kn;
    (kn, am)
}

/// Returns `pvlib/irradiance.py:disc` with its default limits (`min_cos_zenith` 0.065,
/// `max_zenith` 87, `max_airmass` 12) for a pressure in pascal.
#[must_use]
pub fn disc(ghi: f64, solar_zenith: f64, dayofyear: i64, pressure: f64) -> Disc {
    // this is the I0 calculation from the reference
    // SSC uses solar constant = 1367.0 (checked 2018 08 15)
    let i0 = get_extra_radiation(dayofyear, 1370.0);

    let kt = clearness_index(ghi, solar_zenith, i0, 0.065, 1.0);

    let am = atmosphere::get_relative_airmass(solar_zenith, AirmassModel::Kasten1966);
    let am = atmosphere::get_absolute_airmass(am, pressure);

    let (kn, am) = disc_kn(kt, am, 12.0);
    let dni = kn * i0;

    let bad_values = (solar_zenith > 87.0) || (ghi < 0.0) || (dni < 0.0);
    let dni = if bad_values { 0.0 } else { dni };

    Disc {
        dni,
        kt,
        airmass: am,
    }
}
