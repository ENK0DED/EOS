//! Replays the golden cases of `parity/targets/predictionoverview.py`: the overview of the
//! coming days from stand-ins for the stored series, the plan and the price model.

use std::collections::HashMap;

use eos_coremodel::pyjson;
use eos_data::{
    DataError, Result as DataResult,
    series::{Column, Series},
    timestamp::{datetime_utc, instant_us, parse_datetime},
};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_predictionrest::overview::{
    Battery, HeatInterval, HeatPlan, Plan, Settings, Slots, Source, Zone, build, stamp,
};
use eos_pydantic::value::Value;
use eos_time::datetime::DateTime;
use serde_json::Value as Json;

const HOUR_US: i64 = 3_600_000_000;

fn list(value: &Json) -> &[Json] {
    value.as_array().map_or(&[], Vec::as_slice)
}

fn entries(value: &Json) -> impl Iterator<Item = (&String, &Json)> {
    value.as_object().expect("an object").iter()
}

fn text(value: &Json) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn texts(value: &Json) -> Vec<String> {
    list(value).iter().filter_map(text).collect()
}

fn float(value: &Json) -> f64 {
    value.as_f64().unwrap_or(f64::NAN)
}

/// Times in microseconds and values of a series.
fn series(value: &Json) -> Vec<(i64, f64)> {
    let times: Vec<_> = match value.get("times") {
        Some(times) => list(times).iter().map(|t| t.as_i64().unwrap()).collect(),
        None => (0..)
            .map(|i| value["start"].as_i64().unwrap() + i * value["step"].as_i64().unwrap())
            .take(list(&value["values"]).len())
            .collect(),
    };
    times
        .into_iter()
        .map(|time| time * 1_000_000)
        .zip(list(&value["values"]).iter().map(float))
        .collect()
}

struct Stored<'a> {
    given: &'a Json,
    warnings: i64,
}

impl Stored<'_> {
    fn read(&self, store: &str, key: &str, start: &DateTime, end: &DateTime) -> Option<Series> {
        let bounds = instant_us(start).unwrap()..instant_us(end).unwrap();
        let (index, values) = series(self.given[store].get(key)?)
            .into_iter()
            .filter(|(time, _)| bounds.contains(time))
            .unzip();
        Some(Series::new(None, index, Column::Float(values)))
    }
}

impl Source for Stored<'_> {
    fn prediction(
        &mut self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Option<Series>> {
        Ok(self.read("prediction", key, start, end))
    }

    fn measurement(
        &mut self,
        key: &str,
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Option<Series>> {
        Ok(self.read("measurement", key, start, end))
    }

    fn meters(
        &mut self,
        keys: &[String],
        start: &DateTime,
        end: &DateTime,
    ) -> DataResult<Vec<Vec<f64>>> {
        let (start, end) = (instant_us(start)?, instant_us(end)?);
        let hours = usize::try_from((end - start) / HOUR_US).unwrap();
        keys.iter()
            .map(|key| {
                let mut energy = vec![f64::NAN; hours];
                match self.given["meters"].get(key) {
                    Some(Json::Null) => return Err(DataError::value("no energy meter")),
                    Some(meter) => {
                        for (time, value) in series(meter) {
                            let slot = usize::try_from(
                                eos_numeric::py::floor_div_int(time - start, HOUR_US).unwrap(),
                            );
                            if let Some(slot) = slot.ok().and_then(|i| energy.get_mut(i)) {
                                *slot = value;
                            }
                        }
                    }
                    None => {}
                }
                Ok(energy)
            })
            .collect()
    }

    fn price_band(&mut self) -> std::io::Result<Option<String>> {
        Ok(text(&self.given["band"]))
    }

    // The reference asks for both only where the answer shows them (`_pv`, `_heat`).
    fn learning(&mut self) -> Option<Value> {
        assert!(
            self.given["prediction"]
                .get("pvforecast_ac_power")
                .is_some()
        );
        value(&self.given["learning"])
    }

    fn absences(&mut self) -> Option<Value> {
        assert_ne!(entries(&self.given["settings"]["heat_sources"]).count(), 0);
        value(&self.given["absences"])
    }

    fn warn(&mut self, _: &str) {
        self.warnings += 1;
    }
}

fn settings(given: &Json) -> Settings {
    Settings {
        timezone: text(&given["timezone"]).unwrap_or_else(|| "UTC".into()),
        providers: entries(&given["providers"])
            .filter_map(|(name, provider)| Some((name.clone(), text(provider)?)))
            .collect(),
        pv_meters: texts(&given["pv_meters"]),
        load_meters: texts(&given["load_meters"]),
        plane_names: list(&given["planes"])
            .iter()
            .filter_map(|plane| Some((text(&plane["measurement_key"])?, text(&plane["name"])?)))
            .collect(),
        batteries: entries(&given["batteries"])
            .map(|(id, battery)| Battery {
                id: id.clone(),
                soc_key: text(&battery["measurement_key_soc_factor"]).unwrap(),
                min_soc: battery["min_soc_percentage"].as_f64(),
                max_soc: battery["max_soc_percentage"].as_f64(),
            })
            .collect(),
        heat_sources: entries(&given["heat_sources"])
            .map(|(id, source)| (id.clone(), text(&source["electric_power_measurement_key"])))
            .collect(),
        zones: entries(&given["zones"])
            .map(|(id, zone)| Zone {
                id: id.clone(),
                presence_area: text(&zone["presence_area_id"]),
                room_key: text(&zone["room_temperature_measurement_key"]),
                outdoor_key: text(&zone["outdoor_temperature_measurement_key"]),
            })
            .collect(),
    }
}

fn seconds(value: &Json) -> i64 {
    stamp(&datetime_utc(value.as_i64().unwrap() * 1_000_000).unwrap()).unwrap()
}

fn slots(given: &Json) -> Slots {
    Slots {
        index: list(&given["times"]).iter().map(seconds).collect(),
        columns: entries(&given["columns"])
            .map(|(name, values)| (name.clone(), list(values).iter().map(float).collect()))
            .collect::<HashMap<_, _>>(),
    }
}

fn plan(given: &Json) -> Option<Plan> {
    given.as_object()?;
    Some(Plan {
        generated_at: stamp(&parse_datetime(given["generated_at"].as_str()?).unwrap()).unwrap(),
        total_costs: float(&given["total_costs_amt"]),
        solution: slots(&given["solution"]),
        prediction: slots(&given["prediction"]),
        warnings: list(&given["warnings"])
            .iter()
            .map(|warning| (text(&warning[0]).unwrap(), text(&warning[1]).unwrap()))
            .collect(),
        heat: list(&given["heat"])
            .iter()
            .map(|heat| HeatPlan {
                zone_id: text(&heat["zone_id"]).unwrap(),
                plan_id: text(&heat["plan_id"]).unwrap(),
                intervals: list(&heat["intervals"])
                    .iter()
                    .map(|interval| HeatInterval {
                        start: seconds(&interval[0]),
                        target_c: float(&interval[1]),
                        defrost_probability: interval[2].as_f64(),
                        defrost_extra_w: interval[3].as_f64(),
                    })
                    .collect(),
            })
            .collect(),
    })
}

/// The JSON data of a value as a golden value; a tuple is a list in JSON.
fn encode(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(flag) => Golden::Bool(*flag),
        Value::Int(int) => Golden::Int(int.as_i64().unwrap()),
        Value::Float(float) => Golden::Float(*float),
        Value::Str(text) => Golden::Str(text.clone()),
        Value::List(items) | Value::Tuple(items) => {
            Golden::List(items.iter().map(encode).collect())
        }
        Value::Dict(dict) => Golden::map(dict.iter().map(|(k, v)| (k.str(), encode(v)))),
        other => panic!("no JSON: {}", other.repr()),
    }
}

/// A JSON value of the scenario, `None` for null.
fn value(given: &Json) -> Option<Value> {
    (!given.is_null()).then(|| pyjson::loads(&given.to_string()).unwrap())
}

fn replay(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    let case = Case::load(name)?;
    for call in &case.calls {
        let given: Json = serde_json::from_str(call.arg("scenario")?.as_str()?).unwrap();
        let mut stored = Stored {
            given: &given,
            warnings: 0,
        };
        let days = |name: &str| usize::try_from(given[name].as_u64().unwrap()).unwrap();
        let answer = build(
            &settings(&given["settings"]),
            &parse_datetime(given["now"].as_str().unwrap()).unwrap(),
            days("past_days"),
            days("future_days"),
            &mut stored,
            plan(&given["plan"]).as_ref(),
        )
        .unwrap();
        report.add(call.compare_result(Golden::map([
            ("overview", encode(&answer)),
            ("warnings", Golden::Int(stored.warnings)),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn days() -> Result<(), Error> {
    replay("predictionoverview/days/prediction_overview")
}

#[test]
fn sections() -> Result<(), Error> {
    replay("predictionoverview/sections/prediction_overview")
}

#[test]
fn prices() -> Result<(), Error> {
    replay("predictionoverview/prices/prediction_overview")
}

#[test]
fn plans() -> Result<(), Error> {
    replay("predictionoverview/plans/prediction_overview")
}

#[test]
fn heat() -> Result<(), Error> {
    replay("predictionoverview/heat/prediction_overview")
}
