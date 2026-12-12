//! Single-axis tracking, `pvlib/tracking.py`, with the projection of the sun onto the
//! tracker of `pvlib/shading.py`.

use eos_numeric::np;

use crate::irradiance;
use crate::npmath::{acosd, cosd, degrees, remainder, sind};

/// Returns `pvlib/shading.py:projected_solar_zenith_angle`: the rotation in degrees that
/// turns a tracker towards the sun.
#[must_use]
pub fn projected_solar_zenith_angle(
    solar_zenith: f64,
    solar_azimuth: f64,
    axis_tilt: f64,
    axis_azimuth: f64,
) -> f64 {
    // Avoid recalculating these values
    let sind_solar_zenith = sind(solar_zenith);
    let cosd_axis_azimuth = cosd(axis_azimuth);
    let sind_axis_azimuth = sind(axis_azimuth);
    let sind_axis_tilt = sind(axis_tilt);

    // Sun's x, y, z coords
    let sx = sind_solar_zenith * sind(solar_azimuth);
    let sy = sind_solar_zenith * cosd(solar_azimuth);
    let sz = cosd(solar_zenith);
    // Eq. (4); sx', sz' values from sun coordinates projected onto surface
    let sx_prime = sx * cosd_axis_azimuth - sy * sind_axis_azimuth;
    let sz_prime = sx * sind_axis_azimuth * sind_axis_tilt
        + sy * sind_axis_tilt * cosd_axis_azimuth
        + sz * cosd(axis_tilt);
    // Eq. (5); angle between sun's beam and surface
    degrees(sx_prime.atan2(sz_prime))
}

/// Returns `pvlib/tracking.py:calc_surface_orientation`: tilt and azimuth of a tracker
/// surface rotated by `tracker_theta` degrees.
#[must_use]
pub fn calc_surface_orientation(
    tracker_theta: f64,
    axis_tilt: f64,
    axis_azimuth: f64,
) -> (f64, f64) {
    // from [1], Eq. 1
    let surface_tilt = acosd(cosd(tracker_theta) * cosd(axis_tilt));

    // for surface azimuth deviate from [1] to allow for negative tilt.
    // unit normal to rotated tracker surface, pvlib/tracking.py:_unit_normal
    let (c_a, s_a) = (cosd(-axis_azimuth), sind(-axis_azimuth));
    let (_, s_t) = (cosd(-axis_tilt), sind(-axis_tilt));
    let c_th = cosd(tracker_theta);
    let s_th = sind(tracker_theta);
    let x = s_a * s_t * c_th + c_a * s_th;
    let y = s_a * s_th - c_a * s_t * c_th;

    // project unit_normal to x-y plane to calculate azimuth
    let surface_azimuth = degrees(x.atan2(y));

    let surface_azimuth = if surface_tilt == 0.0 {
        axis_azimuth - 90.0
    } else {
        surface_azimuth
    };
    // constrain angles to [0, 360)
    let surface_azimuth = remainder(surface_azimuth, 360.0);
    (surface_tilt, surface_azimuth)
}

/// The columns of `pvlib/tracking.py:singleaxis` for one time. All are NaN while the sun
/// is below the horizon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tracking {
    /// Rotation of the tracker in degrees, 0 is horizontal.
    pub tracker_theta: f64,
    /// Angle of incidence of the sun on the surface.
    pub aoi: f64,
    /// Azimuth of the surface, clockwise from north.
    pub surface_azimuth: f64,
    /// Tilt of the surface from horizontal.
    pub surface_tilt: f64,
}

/// Returns `pvlib/tracking.py:singleaxis` without backtracking and with rotation limits
/// of `-max_angle..max_angle`, for series of solar positions.
#[must_use]
pub fn singleaxis(
    apparent_zenith: f64,
    solar_azimuth: f64,
    axis_tilt: f64,
    axis_azimuth: f64,
    max_angle: f64,
) -> Tracking {
    let mut omega_ideal =
        projected_solar_zenith_angle(apparent_zenith, solar_azimuth, axis_tilt, axis_azimuth);

    // filter for sun above panel horizon
    let zen_gt_90 = apparent_zenith > 90.0;
    if zen_gt_90 {
        omega_ideal = f64::NAN;
    }

    let tracker_theta = omega_ideal;

    // Clip tracker_theta between the minimum and maximum angles.
    let min_angle = -max_angle;
    let tracker_theta = np::clip(tracker_theta, min_angle, max_angle);

    // Calculate auxiliary angles
    let (surface_tilt, surface_azimuth) =
        calc_surface_orientation(tracker_theta, axis_tilt, axis_azimuth);
    let aoi = irradiance::aoi(
        surface_tilt,
        surface_azimuth,
        apparent_zenith,
        solar_azimuth,
    );

    // filter for sun below horizon
    if zen_gt_90 {
        Tracking {
            tracker_theta: f64::NAN,
            aoi: f64::NAN,
            surface_azimuth: f64::NAN,
            surface_tilt: f64::NAN,
        }
    } else {
        Tracking {
            tracker_theta,
            aoi,
            surface_azimuth,
            surface_tilt,
        }
    }
}
