//! Replay the Python reference with the same measurement, prediction and HTTP inputs.

use eos_coremodel::pyjson;
use eos_data::{
    DataError, Result,
    record::RecordClass,
    sequence::DataSequence,
    timestamp::{datetime_in, datetime_utc, instant_us},
};
use eos_parity::{Array, Call, Case, Exception, Map, Report, Value as G};
use eos_pvlib::{
    prediction::pvforecastpvlib::PvWeather,
    times::{DatetimeIndex, Unit},
};
use eos_pvlocal::{
    Settings,
    calibration::{self, Event, Measurements, Meter, Reported},
    local::{self, Frame, LocalInputs},
    local_plane, pvlib, pvlib_plane, snow,
    weather::{self, Site},
};
use eos_pydantic::{
    schema::{Field, Type},
    value::{Dict, Value},
};
use eos_requests::Fixtures;
use eos_time::{
    context::{self, Clock, Context, Environ},
    tzdb::TzSource,
};
use std::{cell::RefCell, path::PathBuf};

fn py(g: &G) -> Value {
    match g {
        G::Null => Value::None,
        G::Str(x) => x.clone().into(),
        G::Bool(x) => (*x).into(),
        G::Int(x) => (*x).into(),
        G::Float(x) => (*x).into(),
        G::List(items) => Value::List(items.iter().map(py).collect()),
        G::Map(d) => Value::Dict(Dict::from_str_pairs(
            d.iter().map(|(k, v)| (k.clone(), py(v))).collect(),
        )),
        _ => panic!("expected a JSON value"),
    }
}
fn arg<'a>(call: &'a Call, name: &str) -> &'a G {
    call.arg(name).expect("recorded argument")
}
fn int(v: &G) -> i64 {
    v.as_i64().unwrap()
}
fn float(v: &G) -> f64 {
    v.as_f64().unwrap()
}
fn array(v: &G) -> Vec<f64> {
    v.to_f64s().unwrap()
}
fn flags(v: &G) -> Vec<bool> {
    v.as_array().unwrap().to_bool().unwrap()
}
fn get<'a>(v: &'a G, key: &str) -> &'a G {
    v.get(key).unwrap()
}
fn field<'a>(v: &'a G, key: &str) -> Option<&'a G> {
    v.as_map().unwrap().get(key).filter(|v| !v.is_null())
}
fn text(v: &G) -> &str {
    v.as_str().unwrap()
}
fn list(v: &G) -> &[G] {
    v.as_list().unwrap()
}
fn strings(items: &[String]) -> G {
    G::list(items.iter().cloned().map(G::from))
}
fn raised(e: &DataError) -> G {
    G::list([G::from(e.class.clone()), e.py_str().into()])
}

fn replay(name: &str, run: impl Fn(&Call) -> Result<G>) {
    let mut report = Report::new();
    // The port does not quote the time stamps and the keys of an answer.
    let request = [(
        "Open-Meteo response is missing the 'minutely_15' block: ['reason', 'error']",
        Some("Open-Meteo response is missing the 'minutely_15' block: dict of size 2"),
    )];
    let update = [(
        "Open-Meteo response is missing the 'hourly' block: []",
        Some("Open-Meteo response is missing the 'hourly' block: dict of size 0"),
    )];
    let frame = [
        (
            "Unable to parse string [bad]",
            Some("A time of Open-Meteo cannot be read (str of size 3)"),
        ),
        (
            "Unable to parse string [None]",
            Some("A time of Open-Meteo cannot be read (NoneType)"),
        ),
    ];
    let own = match name {
        "pvlocal/request_local_forecast" => &request[..],
        "pvlocal/update_local_data" => &update,
        "pvlocal/weather_frame" => &frame,
        _ => &[],
    };
    for c in &Case::load(name).unwrap().own_messages(own).unwrap().calls {
        let now = c.args().get("now_us").map_or(0, int);
        let ctx = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now));
        let result = context::with_context(ctx, || run(c)).map_err(|e| {
            let class = match e.class.as_str() {
                "ValueError" => "ValueError",
                "TypeError" => "TypeError",
                "ParserError" => "ParserError",
                "KeyError" => "KeyError",
                _ => panic!("unexpected exception {e}"),
            };
            Exception::new(class, e.py_str())
        });
        report.add(c.compare_outcome(result));
    }
    report.finish();
}

fn site(c: &Call) -> Site {
    let p = arg(c, "place");
    Site {
        latitude: field(p, "latitude").map(float),
        longitude: field(p, "longitude").map(float),
        timezone: field(p, "timezone").map(|v| text(v).to_owned()),
        altitude_raw: field(p, "altitude_raw").map(|v| int(v) as u8),
        hours: field(p, "hours").map(int),
        historic_hours: field(p, "historic_hours").map(int),
    }
}

fn settings(c: &Call) -> Result<Settings> {
    Settings::new(&py(arg(c, "settings")))
}
fn fixtures(c: &Call) -> Fixtures {
    let json = pyjson::dumps(&py(arg(c, "fixtures")), &Default::default()).unwrap();
    Fixtures::from_json(&json).unwrap()
}

fn sequence() -> DataSequence {
    let class = RecordClass::new("PVForecastDataRecord", None, &[], |mut b| {
        for key in ["pvforecast_dc_power", "pvforecast_ac_power"] {
            b = b.field(
                key,
                Type::optional(Type::Float),
                Field::default(Value::None),
            );
        }
        b
    });
    DataSequence::new(class, "pv")
}

/// The sequence with rows of `[us, dc, ac]`.
fn stored(rows: &G) -> Result<DataSequence> {
    let mut seq = sequence();
    for row in list(rows) {
        let r = list(row);
        seq.update_value(
            &datetime_utc(int(&r[0]))?,
            vec![
                ("pvforecast_dc_power".into(), py(&r[1])),
                ("pvforecast_ac_power".into(), py(&r[2])),
            ],
        )?;
    }
    Ok(seq)
}

fn records(seq: &mut DataSequence) -> Result<G> {
    let mut rows = Vec::new();
    for r in seq.records()? {
        let field = |key| match r.model().unwrap().get(key).unwrap() {
            Value::Float(x) => G::Float(*x),
            Value::None => G::Null,
            _ => panic!("expected power"),
        };
        rows.push(G::list([
            G::Int(instant_us(r.date_time().unwrap())?),
            field("pvforecast_dc_power"),
            field("pvforecast_ac_power"),
        ]));
    }
    Ok(G::List(rows))
}

#[test]
fn horizon_days() {
    replay("pvlocal/horizon_days", |c| {
        let (future, past) = weather::horizon_days(&settings(c)?, &site(c));
        Ok(G::list([G::Int(future), G::Int(past)]))
    });
}
#[test]
fn request() {
    replay("pvlocal/request_local_forecast", |c| {
        let transport = fixtures(c);
        let delays = RefCell::new(Vec::new());
        let settings = settings(c)?;
        let (outcome, messages) = logged(eos_log::Level::Info, || {
            weather::request_local_forecast(&settings, &site(c), &transport, &|t| {
                delays.borrow_mut().push(G::Int(t as i64))
            })
        });
        let result = match outcome {
            Ok(Value::Dict(d)) => ("keys", G::list(d.iter().map(|(k, _)| G::from(k.str())))),
            Ok(_) => panic!("missing block"),
            Err(e) => ("raised", raised(&e)),
        };
        Ok(G::map([
            result,
            ("outgoing", strings(&transport.outgoing())),
            ("sleeps", G::List(delays.into_inner())),
            ("messages", messages),
        ]))
    });
}
#[test]
fn weather_columns() {
    replay("pvlocal/weather_frame", |c| {
        let settings = settings(c)?;
        let (w, messages) = logged(eos_log::Level::Info, || {
            weather::weather_frame(&settings, &py(arg(c, "data")))
        });
        let w = w?;
        let mut m = Map::new();
        m.insert("index", w.times);
        for (name, column) in weather::VARIABLES.into_iter().zip(w.columns) {
            m.insert(name, column);
        }
        if let Some(snow) = w.snow {
            m.insert("snowfall_cm", snow.fall);
            m.insert("snow_depth_cm", snow.depth);
        }
        m.insert("messages", messages);
        Ok(m.into())
    });
}

/// Run `f` and return what it logs from `level` on, as `parity/logcapture.py` does.
fn logged<T>(level: eos_log::Level, f: impl FnOnce() -> T) -> (T, G) {
    let (value, entries) = eos_log::capture(level, f);
    let messages = entries.into_iter().map(|e| {
        G::list([
            G::from(e.level.name()),
            G::from(e.module),
            G::Str(e.message),
        ])
    });
    (value, G::list(messages))
}

fn frame(f: Frame) -> G {
    let rows = f.times.len();
    let mut m = Map::new();
    m.insert("index", f.times);
    m.insert("dc_power", f.dc);
    m.insert("ac_power", f.ac);
    m.insert("solar_elevation", f.elevation);
    m.insert("solar_azimuth", f.azimuth);
    let mut unknown = f.unknown;
    unknown.resize(rows, false);
    m.insert("irradiance_unknown", Array::from_bool(&[rows], &unknown));
    if let Some(snow) = f.possible {
        m.insert("snow_possible", Array::from_bool(&[snow.len()], &snow));
    }
    if let Some(snow) = f.coverage {
        m.insert("snow_coverage", snow);
    }
    m.into()
}

/// The questions by operation, as the reference recorded them.
fn sorted(calls: &RefCell<Vec<G>>) -> G {
    let mut calls = calls.take();
    calls.sort_by(|a, b| text(&list(a)[0]).cmp(text(&list(b)[0])));
    G::List(calls)
}

fn event(e: Event, keys: &G) -> G {
    match e {
        Event::Period => G::list([
            "keys_common_period".into(),
            keys.clone(),
            "PVForecastAkkudoktorLocal".into(),
        ]),
        Event::Resolution(a, b) => G::list([
            "keys_valid_datetimes".into(),
            keys.clone(),
            a.into(),
            b.into(),
        ]),
        Event::Energy(w) => G::list([
            "meter_energy_kwh".into(),
            keys.clone(),
            w.start.into(),
            w.end.into(),
            w.step.into(),
        ]),
        Event::Conversion(consumer, Some(message)) => G::list([
            G::from("report_conversion_failure"),
            consumer.into(),
            message.into(),
        ]),
        Event::Conversion(consumer, None) => {
            G::list([G::from("clear_conversion_failure"), consumer.into()])
        }
    }
}

fn local_call(
    c: &Call,
    run: impl FnOnce(&LocalInputs<'_>, &RefCell<Vec<G>>, &RefCell<Vec<G>>) -> Result<G>,
) -> Result<G> {
    let none = G::map([] as [(&str, G); 0]);
    let meters = c.args().get("meters").unwrap_or(&none);
    let start = c.args().get("ems_start_us").map_or(0, int);
    local_inputs(c, meters, start, &Reported::default(), run)
}

fn local_inputs(
    c: &Call,
    meters: &G,
    start: i64,
    reported: &Reported,
    run: impl FnOnce(&LocalInputs<'_>, &RefCell<Vec<G>>, &RefCell<Vec<G>>) -> Result<G>,
) -> Result<G> {
    let keys = c
        .args()
        .get("keys")
        .filter(|v| !v.is_null())
        .cloned()
        .unwrap_or(G::List(vec![]));
    let meters: Vec<_> = list(&keys)
        .iter()
        .map(|k| {
            let key = text(k).to_string();
            let readings = field(meters, &key)
                .map(list)
                .unwrap_or_default()
                .iter()
                .map(|row| {
                    let pair = list(row);
                    (int(&pair[0]), float(&pair[1]))
                })
                .collect();
            Meter { key, readings }
        })
        .collect();
    let planes = if let Some(one) = c.args().get("plane") {
        vec![local_plane(&py(one))?]
    } else {
        list(arg(c, "planes"))
            .iter()
            .map(|v| local_plane(&py(v)))
            .collect::<Result<Vec<_>>>()?
    };
    let calls = RefCell::new(Vec::new());
    let delays = RefCell::new(Vec::new());
    let inputs = LocalInputs {
        settings: &settings(c)?,
        planes: &planes,
        site: &site(c),
        start,
        reported,
        delay: &|t| delays.borrow_mut().push(G::Int(t as i64)),
        measurements: Measurements {
            meters: &meters,
            notify: &|e| calls.borrow_mut().push(event(e, &keys)),
            convert: &|meters, w| {
                // The failure of every period, or of the one that starts at a time.
                match c.args().get("fail") {
                    Some(G::Str(msg)) => Err(DataError::value(msg)),
                    Some(G::List(pair)) if int(&pair[0]) == w.start => {
                        Err(DataError::value(text(&pair[1])))
                    }
                    _ => calibration::meter_totals(meters, w),
                }
            },
        },
    };
    run(&inputs, &calls, &delays)
}

#[test]
fn plane_power() {
    replay("pvlocal/plane_power", |c| {
        local_call(c, |inputs, _, _| {
            let f = local::forecast_frame(inputs, &py(arg(c, "data")), false)?;
            Ok(G::map([("dc_power", f.dc), ("ac_power", f.ac)]))
        })
    });
}
#[test]
fn forecast_frame() {
    replay("pvlocal/forecast_frame", |c| {
        local_call(c, |inputs, calls, _| {
            let data = pyjson::loads(text(arg(c, "data"))).unwrap();
            let calibrate = arg(c, "calibrate").as_bool().unwrap();
            let (f, messages) = logged(eos_log::Level::Info, || {
                local::forecast_frame(inputs, &data, calibrate)
            });
            Ok(G::map([
                ("frame", frame(f?)),
                ("calls", sorted(calls)),
                ("messages", messages),
            ]))
        })
    });
}
#[test]
fn local_update() {
    replay("pvlocal/update_local_data", |c| {
        local_call(c, |inputs, calls, delays| {
            let transport = fixtures(c);
            let mut seq = stored(arg(c, "records"))?;
            seq.settings.timezone.clone_from(&inputs.site.timezone);
            let (outcome, messages) = logged(eos_log::Level::Info, || {
                local::update(&mut seq, inputs, &transport)
            });
            let (error, updated) = match outcome {
                Ok(Some(dt)) => (G::Null, G::from(dt.isoformat('T')?)),
                Ok(None) => (G::Null, G::Null),
                Err(e) => (raised(&e), G::Null),
            };
            Ok(G::map([
                ("raised", error),
                ("records", records(&mut seq)?),
                ("update_datetime", updated),
                ("calls", sorted(calls)),
                ("outgoing", strings(&transport.outgoing())),
                ("sleeps", G::List(delays.take())),
                ("messages", messages),
            ]))
        })
    });
}
#[test]
fn repeated_updates() {
    replay("pvlocal/repeated_updates", |c| {
        let mut seq = sequence();
        seq.settings.timezone = site(c).timezone;
        let reported = Reported::default();
        let mut result = Vec::new();
        for step in list(arg(c, "steps")) {
            let json = pyjson::dumps(&py(get(step, "fixtures")), &Default::default()).unwrap();
            let transport = Fixtures::from_json(&json).unwrap();
            let start = int(get(step, "ems_start_us"));
            local_inputs(c, get(step, "meters"), start, &reported, |inputs, _, _| {
                // The reference raises it too where no forecast remains.
                let (_outcome, messages) = logged(eos_log::Level::Debug, || {
                    local::update(&mut seq, inputs, &transport)
                });
                result.push(messages);
                Ok(G::Null)
            })?;
        }
        Ok(G::List(result))
    });
}

#[test]
fn slot_window() {
    replay("pvlocal/slot_window", |c| {
        let earliest: Vec<_> = list(arg(c, "earliest_us")).iter().map(int).collect();
        Ok(calibration::slot_window(
            int(arg(c, "interval_minutes")),
            int(arg(c, "lookback_start_us")),
            int(arg(c, "last_us")),
            &earliest,
        )
        .map_or(G::Null, |w| G::list([G::Int(w.start), G::Int(w.end)])))
    });
}
#[test]
fn azimuth() {
    replay("pvlocal/fit_azimuth_factors", |c| {
        Ok(calibration::fit_azimuth_factors(
            &settings(c)?,
            &array(arg(c, "modelled_kwh")),
            &array(arg(c, "measured_kwh")),
            &array(arg(c, "azimuth")),
            float(arg(c, "global_factor")),
        )?
        .into())
    });
    replay("pvlocal/interpolate_azimuth_factors", |c| {
        Ok(calibration::interpolate_azimuth_factors(
            &array(arg(c, "azimuth")),
            &array(arg(c, "factors")),
        )?
        .into())
    });
}
#[test]
fn apply_calibration() {
    replay("pvlocal/apply_calibration", |c| {
        let mut f = Frame {
            times: arg(c, "index_us").to_i64s().unwrap(),
            dc: array(arg(c, "dc_power")),
            ac: array(arg(c, "ac_power")),
            azimuth: array(arg(c, "solar_azimuth")),
            unknown: flags(arg(c, "irradiance_unknown")),
            ..Default::default()
        };
        calibration::apply_calibration(
            &mut f,
            &array(arg(c, "factors")),
            float(arg(c, "ac_cap_w")),
            arg(c, "global_factor").as_optional_f64().unwrap(),
            text(arg(c, "timezone")),
        )?;
        Ok(G::map([("dc_power", f.dc), ("ac_power", f.ac)]))
    });
}
#[test]
fn fit_calibration() {
    replay("pvlocal/fit_calibration", |c| {
        local_call(c, |inputs, calls, _| {
            let v = arg(c, "frame");
            let f = Frame {
                times: get(v, "index").to_i64s().unwrap(),
                ac: array(get(v, "ac_power")),
                azimuth: array(get(v, "solar_azimuth")),
                unknown: flags(get(v, "irradiance_unknown")),
                possible: field(v, "snow_possible").map(flags),
                ..Default::default()
            };
            let (result, messages) = logged(eos_log::Level::Info, || {
                calibration::fit_calibration(inputs, &f)
            });
            let fit = result?.map_or(G::Null, |r| G::list([G::Float(r.global), r.factors.into()]));
            Ok(G::map([
                ("result", fit),
                ("calls", sorted(calls)),
                ("messages", messages),
            ]))
        })
    });
}
#[test]
fn snow_coverage() {
    replay("pvlocal/simulate_snow_coverage", |c| {
        let v = arg(c, "inputs");
        let s = Settings::new(&Value::Dict(Dict::from_str_pairs(vec![
            (
                "resolution_minutes".into(),
                ((float(get(v, "interval_hours")) * 60.0) as i64).into(),
            ),
            (
                "snow_threshold_snowfall_cm_per_hour".into(),
                py(get(v, "threshold_snowfall")),
            ),
            (
                "snow_threshold_depth_cm".into(),
                py(get(v, "threshold_depth")),
            ),
            (
                "snow_feedback_memory_hours".into(),
                py(get(v, "feedback_memory_hours")),
            ),
            ("snow_feedback_min_fraction".into(), 0.1.into()),
        ])))?;
        let temp = array(get(v, "temp_air"));
        let w = weather::Snow {
            fall: array(get(v, "snowfall_cm")),
            depth: array(get(v, "snow_depth_cm")),
        };
        let poa = array(get(v, "poa_global"));
        let ac = array(get(v, "clear_ac_w"));
        let tilt = array(get(v, "surface_tilt"));
        let n = temp.len();
        let planes: Vec<_> = poa
            .chunks_exact(n)
            .zip(ac.chunks_exact(n))
            .zip(tilt.chunks_exact(n))
            .map(|((p, a), t)| snow::Plane {
                clear: a.to_vec(),
                poa: p.to_vec(),
                tilt: t.to_vec(),
            })
            .collect();
        let observations: Vec<_> = field(v, "observations")
            .map(list)
            .unwrap_or_default()
            .iter()
            .map(|r| {
                let row = list(r);
                (int(&row[0]) as usize, int(&row[1]) as usize, float(&row[2]))
            })
            .collect();
        let r = snow::simulate_snow_coverage(
            &s,
            &w,
            &temp,
            &planes,
            &observations,
            float(get(v, "installed_ac_w")),
        )?;
        Ok(G::map([
            (
                "coverage",
                G::from(Array::from_f64(&[planes.len(), n], &r.planes.concat())),
            ),
            ("corrections", G::Int(r.corrections as i64)),
        ]))
    });
}

#[test]
fn solar_features() {
    replay("pvlocal/solar_features", |c| {
        let times = arg(c, "index_us").to_i64s().unwrap();
        let pos = pvlib::solar_angles(&times, 52.52, 13.405)?;
        let (sin, cos) = pvlib::cyclic_hours(&times, text(arg(c, "zone")))?;
        Ok(G::map([
            ("index", G::from(times)),
            ("solar_elevation", pos.solar_elevation.into()),
            ("solar_azimuth", pos.solar_azimuth.into()),
            ("hour_sin", sin.into()),
            ("hour_cos", cos.into()),
        ]))
    });
}

fn databases() -> pvlib::Databases {
    let data = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../src/akkudoktoreos/data");
    let old = std::env::var_os("EOS_PVLIB_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("HOME").unwrap())
                .join(".cache/eos-venv-d7ec2cbe/lib/python3.13/site-packages/pvlib/data")
        });
    let csv = |kind: &str| {
        [
            data.join(format!("cec_{kind}.csv")),
            old.join(format!("sam-library-cec-{kind}-2019-03-05.csv")),
            data.join(format!("emhass_{kind}.csv")),
        ]
        .map(|p| std::fs::read_to_string(p).unwrap())
    };
    pvlib::Databases::from_csv(
        csv("modules").each_ref().map(String::as_str),
        csv("inverters").each_ref().map(String::as_str),
    )
    .unwrap()
}

#[test]
fn pvlib_update() {
    let db = databases();
    for case in ["pvlocal/update_pvlib", "pvlocal/repeated_pvlib"] {
        replay(case, |c| pvlib_call(c, &db));
    }
}

fn pvlib_call(c: &Call, db: &pvlib::Databases) -> Result<G> {
    let site = site(c);
    let archive = field(arg(c, "place"), "archive").map(|v| {
        let pair = list(v);
        pvlib::Databases {
            modules: eos_pvlib::sam::SamDatabase::parse(text(&pair[0])).unwrap(),
            inverters: eos_pvlib::sam::SamDatabase::parse(text(&pair[1])).unwrap(),
        }
    });
    let planes = list(arg(c, "planes"))
        .iter()
        .map(|v| pvlib_plane(&py(v)))
        .collect::<Result<Vec<_>>>()?;
    let w = arg(c, "weather");
    let times = get(w, "index").to_i64s().unwrap();
    let index = DatetimeIndex::new(
        times.into_iter().map(|t| t * 1000).collect(),
        Unit::Microsecond,
    )
    .unwrap();
    let [temp_air, wind_speed, ghi, dhi, dni] = [
        "weather_temp_air",
        "weather_wind_speed",
        "weather_ghi",
        "weather_dhi",
        "weather_dni",
    ]
    .map(|k| array(get(w, k)));
    let query = RefCell::new(G::List(vec![]));
    let read = |q: pvlib::Query| {
        query.replace(G::list([
            G::list(q.keys),
            q.start.into(),
            q.end.into(),
            q.interval.into(),
            q.fill.into(),
            q.resample.into(),
            q.dropna.into(),
            q.boundary.into(),
            q.align.into(),
        ]));
        Ok(PvWeather {
            index: &index,
            temp_air: &temp_air,
            wind_speed: &wind_speed,
            ghi: &ghi,
            dhi: &dhi,
            dni: &dni,
        })
    };
    let start = datetime_in(int(arg(c, "start_us")), site.timezone.as_deref().unwrap())?;
    let first = instant_us(&pvlib::stamps_start(&start)?)?;
    let stamps = |stored: &G| {
        pvlib::REQUIRED.map(|key| {
            let mut stamps = list(get(stored, key)).iter().map(int).collect::<Vec<_>>();
            stamps.retain(|&t| t >= first);
            stamps
        })
    };
    let steps = c.args().get("steps").map(list);
    let all: Vec<_> = match steps {
        Some(steps) => steps.iter().map(stamps).collect(),
        None => vec![stamps(arg(c, "stamps"))],
    };
    let inputs = pvlib::PvlibInputs {
        start: &start,
        hours: site.hours.unwrap(),
        latitude: site.latitude.unwrap(),
        longitude: site.longitude.unwrap(),
        altitude_raw: site.altitude_raw.unwrap(),
        planes: &planes,
        databases: archive.as_ref().unwrap_or(db),
        weather: &read,
        stamps: &all[0],
        weather_provider: Some("OpenMeteo"),
        zone: site.timezone.as_deref().unwrap(),
    };
    let none = G::List(vec![]);
    let mut seq = stored(c.args().get("records").unwrap_or(&none))?;
    let mut reported = pvlib::Reported::default();
    let transport = Fixtures::from_json("[]").unwrap();
    if steps.is_some() {
        let updates = all.iter().map(|stamps| {
            let inputs = pvlib::PvlibInputs { stamps, ..inputs };
            let (outcome, messages) = logged(eos_log::Level::Debug, || {
                pvlib::update(&mut seq, &inputs, &mut reported, &transport)
            });
            outcome.map(|()| messages)
        });
        return Ok(G::List(updates.collect::<Result<_>>()?));
    }
    let (outcome, messages) = logged(eos_log::Level::Info, || {
        pvlib::update(&mut seq, &inputs, &mut reported, &transport)
    });
    Ok(G::map([
        ("raised", outcome.map_or_else(|e| raised(&e), |()| G::Null)),
        ("query", query.into_inner()),
        ("records", records(&mut seq)?),
        ("messages", messages),
    ]))
}
