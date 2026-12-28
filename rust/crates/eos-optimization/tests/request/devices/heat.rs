//! Replay histories up to the thermal planning builder on a measured heat pump.
use super::super::{Provider, Search, context};
use super::{OptResult, grid, list, warning_values};
use eos_heatpump::heatpump::{HeatPumpElectricalSettings, HeatPumpProfile, Validated};
use eos_models::thermal::ThermalParams;
use eos_optimization::{
    grid::add_seconds,
    task::ComfortBand,
    thermal::{Estimate, HeatSource, Pump, ThermalData, ThermalInput, ThermalResolver, Zone},
};
use eos_parity::{Case, Error, Report, Value};
use eos_thermal::{
    quality::MeasurementSample,
    thermaldistribution::Distribution,
    thermalmodels::{RoomModel, RoomModelKind},
};
use eos_time::{context::with_context, datetime::DateTime};
use std::cell::RefCell;
use std::collections::BTreeMap;

struct History<'a> {
    now: &'a DateTime,
    mode: &'a str,
    captured: RefCell<Value>,
    fixture: &'a ThermalParams,
}
impl ThermalData for History<'_> {
    fn samples(
        &self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> OptResult<Vec<MeasurementSample>> {
        let mut rows = vec![];
        for minute in (0..=840).rev() {
            if self.mode == "stale" && key == "room" && minute < 6 {
                continue;
            }
            let date_time = add_seconds(self.now, -60 * minute)?;
            if !(start.timestamp()?..end.timestamp()?).contains(&date_time.timestamp()?) {
                continue;
            }
            let value = match key {
                "room" => 20.8,
                "outside" => 4.0,
                "heat" if self.mode == "sensor" && minute == 0 => -9000.0,
                "heat" => 3200.0,
                "power" if minute < 100 => 1200.0,
                "power" => 5.0,
                _ => panic!("unexpected channel {key}"),
            };
            rows.push(MeasurementSample {
                date_time,
                key: key.into(),
                value: Some(value),
                quality: Default::default(),
            });
        }
        Ok(rows)
    }
    fn presence(&self, _: &str, _: &[DateTime], _: &DateTime) -> OptResult<Vec<Estimate>> {
        unreachable!()
    }
    fn absence_band(&self, _: ComfortBand, _: &Zone) -> OptResult<ComfortBand> {
        unreachable!()
    }
    fn build(&self, input: &ThermalInput<'_>) -> OptResult<ThermalParams> {
        *self.captured.borrow_mut() = Value::map([
            ("initial_temperature_c", list(&input.initial)),
            ("delivery_temperature_c", list(&input.delivery)),
            ("outdoor_c", list(&input.outdoor)),
            ("running", input.running.into()),
        ]);
        // The resolver only forwards the built model. Its construction belongs to thermal part 2.
        Ok(self.fixture.clone())
    }
}
#[test]
fn heat_input() -> Result<(), Error> {
    let fixture = &Search::load()?.problem("heated")?.thermal[0];
    let mut report = Report::new();
    for call in &Case::load("optimization/devices/heat_input")?.calls {
        let _ = call.aliases();
        let (ctx, _files) = context(call)?;
        let value = with_context(ctx, || -> Result<Value, Error> {
            let g = grid(call)?;
            let mode = call.arg("mode")?.as_str()?;
            let profile = Validated::<HeatPumpProfile>::validate(
                &eos_coremodel::pyjson::loads(call.arg("profile")?.as_str()?).unwrap(),
            )
            .unwrap()
            .into_value();
            let history = History {
                now: &g.observation,
                mode,
                captured: RefCell::new(Value::Map(Default::default())),
                fixture,
            };
            let pump = Pump {
                profile,
                electrical: HeatPumpElectricalSettings {
                    standby_power_w: Some(5.0),
                    running_auxiliary_power_w: Some(20.0),
                    startup_energy_wh: Some(30.0),
                    extras_are_outside_cop: true,
                    ..Default::default()
                },
                defrost: None,
                curve: None,
                delivery_c: Some(20.0),
                source_c: None,
                source_key: None,
            };
            let source = HeatSource {
                id: "hp".into(),
                enabled: true,
                kind: "heat_pump".into(),
                zones: vec!["living".into()],
                pump: Some(Ok(pump)),
                min_power_w: 400.0,
                max_power_w: Some(3000.0),
                power_key: Some("power".into()),
                heat_key: (mode != "infer").then(|| "heat".into()),
                idle_threshold_w: Some(20.0),
                idle_tolerance_w: 0.0,
                prices: [0.03, 0.2, 0.1],
                protection_price: 1.0,
            };
            let zone = Zone {
                enabled: true,
                model: Some(RoomModel {
                    kind: RoomModelKind::Building,
                    room_loss_per_hour: 0.12,
                    room_mass_exchange_per_hour: 0.6,
                    mass_capacity_ratio: 4.0,
                    gain_kelvin_per_kwh: 1.8,
                }),
                distribution: Distribution::Direct,
                comfort: Some(ComfortBand {
                    min_temperature_c: 20.0,
                    target_temperature_c: 21.0,
                    max_temperature_c: 23.0,
                }),
                unoccupied: None,
                minimum: None,
                warm_coasting: false,
                target_key: None,
                target_age: 300,
                room_key: Some("room".into()),
                outdoor_key: Some("outside".into()),
                air_key: None,
                history_hours: 48,
                minimum_hours: 12,
                observation_window: None,
                presence_area: None,
            };
            let resolver = ThermalResolver {
                sources: &[source],
                zones: &BTreeMap::from([("living".into(), zone)]),
                blocks: &Vec::new(),
                age: 300,
                allow_provisional: false,
                data: Some(&history),
                timezone: Some("Europe/Berlin"),
            };
            let mut prediction = Provider {
                origin: g.origin.timestamp().unwrap() as i64,
                step: 3600,
                series: vec![("weather_temp_air".into(), vec![Some(4.0); 48])],
                error: None,
                updates: 0,
            };
            let (_, warnings) = resolver.resolve(&g, &mut prediction, true).unwrap();
            let mut output = history.captured.into_inner();
            if let Value::Map(map) = &mut output {
                map.insert("warnings", warning_values(&warnings));
            }
            Ok(output)
        })?;
        report.add(call.compare_result(value));
    }
    report.finish();
    Ok(())
}
