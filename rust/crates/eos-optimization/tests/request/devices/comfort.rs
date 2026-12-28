//! Replay every keyword to build_thermal_device after target and presence adjustment.
use super::super::{Provider, context};
use super::{OptResult, Py, grid, list, model_validate_json};
use eos_core::pathlib::{Fs, PyPath};
use eos_devsettings::{common::instance, heatsourcesettings::heat_source_settings};
use eos_heatpump::heatpump::{FromInstance, PackageFolder};
use eos_models::thermal::ThermalParams;
use eos_optimization::{
    grid::add_seconds,
    live_thermal,
    task::ComfortBand,
    thermal::{Estimate, HeatSource, ThermalData, ThermalInput, ThermalResolver, Zone},
};
use eos_parity::{Case, Error, Report, Value};
use eos_thermal::{quality::MeasurementSample, thermalsettings::thermal_zone_settings};
use eos_time::{context::with_context, datetime::DateTime};
use std::{cell::RefCell, collections::BTreeMap, sync::Arc};

struct History<'a> {
    now: &'a DateTime,
    target: f64,
    estimates: &'a [Value],
    captured: RefCell<Value>,
}

fn fields(model: &impl FromInstance) -> Value {
    Value::map(model.fields().into_iter().map(|(key, value)| {
        (
            key,
            match value {
                Py::None => Value::Null,
                Py::Float(x) => Value::Float(x),
                Py::Bool(b) => Value::Bool(b),
                Py::Str(s) => Value::Str(s),
                _ => panic!("unexpected {key} {value:?}"),
            },
        )
    }))
}

impl ThermalData for History<'_> {
    fn samples(
        &self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> OptResult<Vec<MeasurementSample>> {
        let value = match key {
            "target" => self.target,
            "room" => 20.8,
            "outside" => 4.0,
            "heat" => 3200.0,
            "power" => 1200.0,
            _ => panic!("{key}"),
        };
        let mut rows = vec![];
        for minute in (0..=840).rev().step_by(5) {
            let date_time = add_seconds(self.now, -60 * minute)?;
            if (start.timestamp()?..end.timestamp()?).contains(&date_time.timestamp()?) {
                rows.push(MeasurementSample {
                    date_time,
                    key: key.into(),
                    value: Some(value),
                    quality: Default::default(),
                });
            }
        }
        Ok(rows)
    }
    fn presence(
        &self,
        area: &str,
        starts: &[DateTime],
        first_end: &DateTime,
    ) -> OptResult<Vec<Estimate>> {
        assert_eq!(area, "home");
        assert_eq!(starts.len(), self.estimates.len());
        assert_eq!(starts[0].timestamp()?, self.now.timestamp()?);
        assert_eq!(first_end.timestamp()?, self.now.timestamp()? + 600.);
        Ok(self
            .estimates
            .iter()
            .map(|v| {
                let row = v.as_list().unwrap();
                Estimate {
                    source: row[0].as_str().unwrap().into(),
                    probability: row[1].as_optional_f64().unwrap(),
                    provisional: row[2].as_bool().unwrap(),
                }
            })
            .collect())
    }
    fn absence_band(&self, occupied: ComfortBand, zone: &Zone) -> OptResult<ComfortBand> {
        live_thermal::absence_band(occupied, zone)
    }
    fn build(&self, input: &ThermalInput<'_>) -> OptResult<ThermalParams> {
        *self.captured.borrow_mut() = Value::map([
            ("outdoor_c", list(&input.outdoor)),
            (
                "comfort_bands",
                Value::list(input.bands.iter().map(|b| {
                    list(&[
                        b.min_temperature_c,
                        b.target_temperature_c,
                        b.max_temperature_c,
                    ])
                })),
            ),
            ("comfort_shortfall_c", input.shortfall.unwrap().into()),
            ("initial_temperature_c", list(&input.initial)),
            ("delivery_temperature_c", list(&input.delivery)),
            ("slot_seconds", (input.grid.interval_seconds as f64).into()),
            (
                "first_slot_fraction",
                input.grid.first_slot_fraction()?.into(),
            ),
            ("electrical", fields(&input.pump.electrical)),
            ("initial_running", input.running.into()),
            (
                "source_temperature_c",
                list(&vec![input.source_c.unwrap(); input.outdoor.len()]),
            ),
            ("relative_humidity", list(input.humidity.as_ref().unwrap())),
            ("blocked", Value::list(input.blocked.clone().unwrap())),
            ("defrost", fields(input.pump.defrost.as_ref().unwrap())),
            ("protection_min_c", list(&input.protection)),
            (
                "reference_room_c",
                input.reference.as_deref().map_or(Value::Null, list),
            ),
            (
                "max_electric_power_w",
                input.source.max_power_w.unwrap().into(),
            ),
            (
                "under_weight",
                Value::list(input.weights.as_ref().unwrap().iter().map(|w| list(w))),
            ),
            ("name", input.source.id.clone().into()),
        ]);
        live_thermal::build(input)
    }
}

#[test]
fn presence_weighted_inputs() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("optimization/comfort/device")?.calls {
        let _ = call.aliases();
        let (ctx, _files) = context(call)?;
        let value = with_context(ctx, || -> Result<Value, Error> {
            let g = grid(call)?;
            let settings = model_validate_json(
                &heat_source_settings(Arc::new(|_| {})),
                call.arg("source")?.as_str()?,
                None,
            )
            .unwrap();
            let files = PackageFolder::new(Fs::new("."), PyPath::new("."));
            let source = HeatSource::from_settings(instance(&settings).unwrap(), &files).unwrap();
            let building =
                model_validate_json(thermal_zone_settings(), call.arg("zone")?.as_str()?, None)
                    .unwrap();
            let zone = Zone::from_settings(instance(&building).unwrap(), true).unwrap();
            let history = History {
                now: &g.observation,
                target: call.arg("target")?.as_f64()?,
                estimates: call.arg("estimates")?.as_list()?,
                captured: RefCell::new(Value::Null),
            };
            let blocks = vec![(
                add_seconds(&g.observation, 3000).unwrap(),
                add_seconds(&g.start, 10800).unwrap(),
            )];
            let resolver = ThermalResolver {
                sources: &[source],
                zones: &BTreeMap::from([("living".into(), zone)]),
                blocks: &vec![("hp".into(), blocks)],
                age: 300,
                allow_provisional: false,
                data: Some(&history),
                timezone: Some("Europe/Berlin"),
            };
            let mut prediction = Provider {
                origin: g.origin.timestamp().unwrap() as i64,
                step: 3600,
                series: vec![
                    ("weather_temp_air".into(), vec![Some(4.); 48]),
                    ("weather_relative_humidity".into(), vec![Some(63.); 48]),
                ],
                error: None,
                updates: 0,
            };
            let (devices, _) = resolver.resolve(&g, &mut prediction, false).unwrap();
            let mut output = history.captured.into_inner();
            if let Value::Map(map) = &mut output {
                map.insert(
                    "presence_probability",
                    Value::list(
                        devices[0]
                            .presence_probability
                            .as_ref()
                            .unwrap()
                            .iter()
                            .map(|p| p.unwrap()),
                    ),
                );
                map.insert(
                    "presence_comfort_weight",
                    list(devices[0].presence_comfort_weight.as_ref().unwrap()),
                );
            }
            Ok(output)
        })?;
        report.add(call.compare_result(value));
    }
    report.finish();
    Ok(())
}
