//! Replays `pvlib/spa`: the solar position algorithm.

mod common;

use common::{Recorded, array, columns, float, floats};
use eos_parity::{Array, Case, Error, Report, Value};
use eos_pvlib::spa;

#[test]
fn terms() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/spa/spa_terms")?.calls {
        let delta_t = float(call, "delta_t")?;
        let names = [
            "julian_day",
            "julian_ephemeris_millennium",
            "heliocentric_radius_vector",
            "heliocentric_longitude",
            "heliocentric_latitude",
            "mean_elongation",
            "mean_anomaly_sun",
            "mean_anomaly_moon",
            "moon_argument_latitude",
            "moon_ascending_longitude",
            "longitude_nutation",
            "obliquity_nutation",
            "mean_ecliptic_obliquity",
            "true_ecliptic_obliquity",
            "apparent_sun_longitude",
            "mean_sidereal_time",
            "apparent_sidereal_time",
            "geocentric_sun_right_ascension",
            "geocentric_sun_declination",
            "sun_mean_longitude",
            "equation_of_time",
        ];
        let mut values: Vec<Vec<f64>> = vec![Vec::new(); names.len()];
        for unixtime in floats(call, "unixtime")? {
            let jd = spa::julian_day(unixtime);
            let jde = spa::julian_ephemeris_day(jd, delta_t);
            let jc = spa::julian_century(jd);
            let jce = spa::julian_ephemeris_century(jde);
            let jme = spa::julian_ephemeris_millennium(jce);
            let radius = spa::heliocentric_radius_vector(jme);
            let longitude = spa::heliocentric_longitude(jme);
            let latitude = spa::heliocentric_latitude(jme);
            let theta = spa::geocentric_longitude(longitude);
            let beta = spa::geocentric_latitude(latitude);
            let x0 = spa::mean_elongation(jce);
            let x1 = spa::mean_anomaly_sun(jce);
            let x2 = spa::mean_anomaly_moon(jce);
            let x3 = spa::moon_argument_latitude(jce);
            let x4 = spa::moon_ascending_longitude(jce);
            let (delta_psi, delta_epsilon) =
                spa::longitude_obliquity_nutation(jce, x0, x1, x2, x3, x4);
            let epsilon0 = spa::mean_ecliptic_obliquity(jme);
            let epsilon = spa::true_ecliptic_obliquity(epsilon0, delta_epsilon);
            let delta_tau = spa::aberration_correction(radius);
            let lamd = spa::apparent_sun_longitude(theta, delta_psi, delta_tau);
            let v0 = spa::mean_sidereal_time(jd, jc);
            let v = spa::apparent_sidereal_time(v0, delta_psi, epsilon);
            let alpha = spa::geocentric_sun_right_ascension(lamd, epsilon, beta);
            let delta = spa::geocentric_sun_declination(lamd, epsilon, beta);
            let mean_longitude = spa::sun_mean_longitude(jme);
            let eot = spa::equation_of_time(mean_longitude, alpha, delta_psi, epsilon);
            let row = [
                jd,
                jme,
                radius,
                longitude,
                latitude,
                x0,
                x1,
                x2,
                x3,
                x4,
                delta_psi,
                delta_epsilon,
                epsilon0,
                epsilon,
                lamd,
                v0,
                v,
                alpha,
                delta,
                mean_longitude,
                eot,
            ];
            for (column, value) in values.iter_mut().zip(row) {
                column.push(value);
            }
            // The composed function returns the same terms.
            let geocentric = spa::geocentric(unixtime, delta_t);
            assert_eq!(geocentric.radius_vector.to_bits(), radius.to_bits());
            assert_eq!(geocentric.apparent_sidereal_time.to_bits(), v.to_bits());
            assert_eq!(geocentric.right_ascension.to_bits(), alpha.to_bits());
            assert_eq!(geocentric.declination.to_bits(), delta.to_bits());
            assert_eq!(geocentric.equation_of_time.to_bits(), eot.to_bits());
        }
        let actual = columns(
            names
                .iter()
                .zip(&values)
                .map(|(name, column)| (*name, &column[..])),
        );
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn solar_position() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/spa/solar_position")?.calls {
        let observer = spa::Observer {
            latitude: float(call, "lat")?,
            longitude: float(call, "lon")?,
            elevation: float(call, "elev")?,
            pressure: float(call, "pressure")?,
            delta_t: float(call, "delta_t")?,
            atmos_refract: float(call, "atmos_refract")?,
        };
        let temperature = Recorded::read(call.arg("temp")?)?;
        let unixtime = floats(call, "unixtime")?;
        let mut rows = vec![Vec::new(); 6];
        for (index, &time) in unixtime.iter().enumerate() {
            let position = spa::solar_position(time, &observer, temperature.numeric().at(index));
            rows[0].push(position.apparent_zenith);
            rows[1].push(position.zenith);
            rows[2].push(position.apparent_elevation);
            rows[3].push(position.elevation);
            rows[4].push(position.azimuth);
            rows[5].push(position.equation_of_time);
        }
        let actual = Value::Array(Array::from_f64(&[6, unixtime.len()], &rows.concat()));
        report.add(call.compare_result(actual));
    }
    report.finish();
    let _ = array(&[]);
    Ok(())
}

#[test]
fn functions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/spa/spa_function")?.calls {
        let arguments = call.arg("arguments")?.as_list()?;
        let actual: Vec<f64> = match call.arg("name")?.as_str()? {
            "heliocentric_longitude" => arguments[0]
                .to_f64s()?
                .into_iter()
                .map(spa::heliocentric_longitude)
                .collect(),
            "heliocentric_radius_vector" => arguments[0]
                .to_f64s()?
                .into_iter()
                .map(spa::heliocentric_radius_vector)
                .collect(),
            "atmospheric_refraction_correction" => {
                let pressure = arguments[0].as_f64()?;
                let temperature = arguments[1].as_f64()?;
                let refraction = arguments[3].as_f64()?;
                arguments[2]
                    .to_f64s()?
                    .into_iter()
                    .map(|elevation| {
                        spa::atmospheric_refraction_correction(
                            pressure,
                            temperature,
                            elevation,
                            refraction,
                        )
                    })
                    .collect()
            }
            name => panic!("no port of pvlib.spa.{name}"),
        };
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}
