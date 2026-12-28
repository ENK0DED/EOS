//! Replays optimizationdevices.py on the packaged device profiles.
use super::super::{encode_datetime, py};
use super::{Appliance, context, datetime, list, names, number, warning_values};
use eos_devsettings::{
    common::{float_of, instance},
    devicemeasurement::MeasurementSource,
    profileadapter::EosProfileStore,
};
use eos_optimization::devices::{ResourceKey, ResourceRegistry};
use eos_optimization::grid::{GridSizes, TimeGrid, add_seconds, build_time_grid};
use eos_optimization::requestdevices::{
    DeviceResolver, Devices, ElectricDevices, Measurements, Observations, Reading,
};
use eos_optimization::task::ThermalDeviceInfo;
use eos_optimization::thermal::{
    Blocks, Estimate, at_shared_comfort_price, blocked, check_blocks, periods_of, slot_presence,
    under_weight, wall_blocks,
};
use eos_optimization::{Error as OptError, Result as OptResult};
use eos_parity::{Call, Case, Error, Report, Value};
use eos_profile::profilestore::ProfileStore;
use eos_pydantic::{
    model::model_validate_json,
    value::{Dict, Value as Py},
};
use eos_time::context::with_context;
use eos_time::datetime::DateTime;
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

#[derive(Default)]
struct Store(BTreeMap<String, Vec<Reading>>);
impl MeasurementSource for Store {
    fn latest_reading(&self, _: &str) -> Result<Option<f64>, String> {
        Ok(None)
    }
}
impl Measurements for Store {
    fn history(&self, key: &str, start: &DateTime, end: &DateTime) -> OptResult<Vec<Reading>> {
        let rows = self.0.get(key).ok_or_else(|| OptError::key(key))?;
        let mut selected = vec![];
        for (dt, v) in rows {
            if (start.timestamp()?..end.timestamp()?).contains(&dt.timestamp()?) {
                selected.push((dt.clone(), *v));
            }
        }
        Ok(selected)
    }
}
fn profiles() -> Arc<EosProfileStore> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/akkudoktoreos");
    Arc::new(EosProfileStore::new(Arc::new(ProfileStore::new(
        root.join("absent"),
        root,
    ))))
}
fn appliances(doc: &Json) -> Vec<Appliance> {
    doc["home_appliances"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(id, v)| Appliance {
            id: id.clone(),
            daily: false,
            deadline: None,
            strict: false,
            cycles: v["num_cycles"].as_i64().unwrap_or(1),
            gap: v["min_cycle_gap_h"].as_i64().unwrap_or(0),
            hours: v["duration_h"].as_i64().unwrap_or(3),
            wh: v["consumption_wh"].as_i64().unwrap(),
        })
        .collect()
}
fn devices<'a>(
    doc: &Json,
    appliances: &'a [Appliance],
    store: &Arc<EosProfileStore>,
) -> OptResult<Devices<'a>> {
    let class = eos_optimization::devices::devices_common_settings(
        store.clone(),
        store.clone(),
        Arc::new(|_| {}),
    );
    let value = model_validate_json(&class, &doc.to_string(), None)?;
    let schedules = appliances
        .iter()
        .map(|a| a as &dyn eos_appliance::appliancescheduling::ApplianceSettings)
        .collect::<Vec<_>>();
    Devices::from_settings(
        instance(&value).unwrap(),
        store.clone(),
        store.clone(),
        &schedules,
    )
}

fn device_value(d: &ElectricDevices<'_>) -> Value {
    Value::map([
        (
            "ids",
            Value::list([
                names(&d.battery_ids),
                names(&d.vehicle_ids),
                names(&d.inverter_ids),
                names(&d.appliance_ids),
            ]),
        ),
        (
            "storage",
            Value::list(d.batteries.iter().chain(&d.vehicles).map(|s| {
                Value::list([
                    s.capacity_wh.into(),
                    s.initial_soc_pct.into(),
                    s.min_soc_pct.into(),
                    s.max_soc_pct.into(),
                    s.full_charge_hold_slots.into(),
                    s.available.clone().map_or(Value::Null, Value::list),
                    s.discharge_floor_pct.as_deref().map_or(Value::Null, list),
                ])
            })),
        ),
        (
            "vehicles",
            Value::list(d.vehicle_targets.iter().map(|t| {
                t.as_ref().map_or(Value::Null, |x| {
                    Value::list([
                        x.target_soc_pct.into(),
                        x.deadline_slot.map_or(Value::Null, Value::Int),
                        Value::list(x.value_steps.iter().map(|&(a, b)| Value::list([a, b]))),
                    ])
                })
            })),
        ),
        (
            "full",
            Value::list(d.full_charge_targets.iter().map(|t| {
                t.as_ref().map_or(Value::Null, |x| {
                    Value::list([
                        Value::Float(x.target_soc_pct),
                        x.deadline_slot.into(),
                        x.hold_slots.into(),
                    ])
                })
            })),
        ),
        (
            "reserve",
            Value::list(d.reserve_targets.iter().map(|r| {
                r.as_ref()
                    .map_or(Value::Null, |x| list(&x.required_percent))
            })),
        ),
        (
            "inverters",
            Value::list(d.inverters.iter().map(|i| {
                Value::list([
                    i.battery_index
                        .map_or(Value::Null, |n| Value::Int(n as i64)),
                    i.max_power_w.into(),
                ])
            })),
        ),
        ("rates", list(&d.charge_rates)),
        ("load_margin_wh", list(&d.load_margin_wh)),
        (
            "pv_charge_limit",
            Value::list(
                d.battery_settings
                    .iter()
                    .map(|b| b.adapter_supports_pv_charge_limit),
            ),
        ),
        (
            "peak_shaving",
            Value::list(d.batteries.iter().map(|s| s.peak_shaving)),
        ),
        (
            "appliances",
            Value::list(d.appliance_inputs.iter().map(|a| {
                Value::list([
                    list(&a.model.run_energy_wh),
                    list(&a.model.pinned_load),
                    Value::list(a.runs.iter().map(|r| Value::list(r.allowed_starts.clone()))),
                ])
            })),
        ),
        ("warnings", warning_values(&d.warnings)),
    ])
}

fn grid(call: &Call) -> Result<TimeGrid, Error> {
    let start = datetime(call.arg("start")?)?;
    Ok(build_time_grid(
        &GridSizes {
            interval_seconds: 3600,
            horizon_hours: 24,
            tail_horizon_hours: 0,
            prediction_hours: Some(48),
        },
        &start,
        &add_seconds(&start, 1200).unwrap(),
    )
    .unwrap())
}
fn replay(call: &Call, profiles: &Arc<EosProfileStore>) -> Result<OptResult<Value>, Error> {
    let grid = grid(call)?;
    let document: Json = serde_json::from_str(call.arg("document")?.as_str()?).unwrap();
    let apps = appliances(&document);
    let mut devices = match devices(&document, &apps, profiles) {
        Ok(d) => d,
        Err(e) => return Ok(Err(e)),
    };
    let date = |name| -> Result<Option<DateTime>, Error> {
        Ok(match call.arg(name)? {
            Value::Null => None,
            t => Some(add_seconds(&grid.start, t.as_i64()?).unwrap()),
        })
    };
    for v in &mut devices.vehicles {
        v.charge_start = date("charge")?;
        v.deadline = date("deadline")?;
    }
    let mut store = Store::default();
    for (key, rows) in call.arg("history")?.as_map()?.iter() {
        let mut readings = vec![];
        for row in rows.as_list()? {
            let pair = row.as_list()?;
            let mut value = match pair[1] {
                Value::Int(i) => Some(i as f64),
                _ => pair[1].as_optional_f64()?,
            };
            if key.ends_with("run_started_at") {
                value = value.map(|s| {
                    if s == 0.0 {
                        s
                    } else {
                        grid.observation.timestamp().unwrap() + s
                    }
                });
            }
            readings.push((
                add_seconds(&grid.observation, pair[0].as_i64()?).unwrap(),
                value,
            ));
        }
        store.0.insert(key.clone(), readings);
    }
    let mut obs = Observations::default();
    for (key, v) in call.arg("soc")?.as_map()?.iter() {
        obs.soc.insert(key.clone(), v.as_f64()?);
    }
    for (key, v) in call.arg("plug")?.as_map()?.iter() {
        obs.vehicle_available.insert(
            key.clone(),
            v.as_list()?
                .iter()
                .map(Value::as_bool)
                .collect::<Result<_, _>>()?,
        );
    }
    let mut resolver = DeviceResolver {
        grid: &grid,
        runtime: &obs,
        measurements: &store,
        max_age_seconds: 600,
        prices: Some(&[0.0003; 24]),
        log: &mut vec![],
    };
    let (resolved, messages) = eos_log::capture(eos_log::Level::Error, || {
        resolver.resolve(&devices, &[]).map(|d| device_value(&d))
    });
    let future = store.0.get("washer.run_started_at").is_some_and(|rows| {
        rows.iter()
            .any(|(_, start)| start.unwrap() > grid.observation.timestamp().unwrap())
    });
    let invalid = messages
        .iter()
        .filter(|entry| {
            entry.message.starts_with("Invalid run start ")
                && entry.message.ends_with(
                    " in 'washer.run_started_at' for home appliance 'washer'; planned as not running.",
                )
        })
        .count();
    assert_eq!(invalid, usize::from(future));
    Ok(resolved)
}
fn thermal(call: &Call) -> Result<OptResult<Value>, Error> {
    let g = grid(call)?;
    let mut blocks = Blocks::new();
    for (id, v) in call.arg("blocks")?.as_map()?.iter() {
        let mut periods = vec![];
        for row in v.as_list()? {
            let pair = row.as_list()?;
            periods.push((
                add_seconds(&g.start, pair[0].as_i64()?).unwrap(),
                add_seconds(&g.start, pair[1].as_i64()?).unwrap(),
            ));
        }
        blocks.push((id.clone(), periods));
    }
    let mut rows = vec![];
    for v in call.arg("rows")?.as_list()? {
        let r = v.as_list()?;
        rows.push(Estimate {
            source: r[0].as_str()?.into(),
            probability: r[1].as_optional_f64()?,
            provisional: r[2].as_bool()?,
        });
    }
    let allow = call.arg("allow")?.as_bool()?;
    Ok(check_blocks(&blocks, &["hp"]).and_then(|()| {
        let mask = blocked(&g, periods_of(&blocks, "hp"))?;
        let p = slot_presence(&g, &rows, 1, allow)?;
        Ok(Value::list([
            mask.map_or(Value::Null, Value::list),
            Value::list(p.iter().map(|s| number(s.raw))),
            Value::list(p.iter().map(|s| s.effective)),
            Value::list(p.iter().map(|s| s.away)),
            Value::list(
                p.iter()
                    .map(|s| Value::list(under_weight(s.effective, [0.03, 0.2, 0.1]))),
            ),
        ]))
    }))
}

/// `thermal_blocks`: the blocks of the resolver for the site zone; `hp` is enabled.
fn thermal_blocks(call: &Call) -> Result<OptResult<Value>, Error> {
    let mut blocks = Blocks::new();
    for entry in call.arg("blocks")?.as_list()? {
        let [id, rows] = entry.as_list()? else {
            return Err(Error::Value("a heat source and its blocks".into()));
        };
        let mut periods = vec![];
        for row in rows.as_list()? {
            let [start, end] = row.as_list()? else {
                return Err(Error::Value("a block is a start and an end".into()));
            };
            periods.push((datetime(start)?, datetime(end)?));
        }
        blocks.push((id.as_str()?.to_owned(), periods));
    }
    let zone = match call.arg("timezone")? {
        Value::Null => None,
        zone => Some(zone.as_str()?),
    };
    let resolved = wall_blocks(&blocks, zone).and_then(|walls| {
        check_blocks(&walls, &["hp"])?;
        Ok(walls)
    });
    let walls = match resolved {
        Ok(walls) => walls,
        Err(error) => return Ok(Err(error)),
    };
    let mut result = vec![];
    for (id, periods) in &walls {
        let mut rows = vec![];
        for (start, end) in periods {
            rows.push(Value::list([
                encode_datetime(start).map_err(py)?,
                encode_datetime(end).map_err(py)?,
            ]));
        }
        result.push(Value::list([Value::from(id.as_str()), Value::List(rows)]));
    }
    Ok(Ok(Value::List(result)))
}

#[test]
fn shared_comfort_price_cases() -> Result<(), Error> {
    let mut search = super::Search::load()?;
    let unit = search.problem("heated")?.thermal[0].clone();
    let mut report = Report::new();
    for call in &Case::load("optimization/devices/at_shared_comfort_price")?.calls {
        // A device that keeps its weights returns the array it was given.
        let _ = call.aliases();
        let prices = call.arg("prices")?.as_list()?;
        let presence = call.arg("presence")?.as_list()?;
        let weights = call.arg("weights")?.as_list()?;
        let mut devices = vec![];
        for (number, ((price, present), weight)) in
            prices.iter().zip(presence).zip(weights).enumerate()
        {
            let params = unit
                .clone()
                .with_under_weight(weight.to_ndarray_f64()?)
                .map_err(|e| Error::Value(e.to_string()))?;
            devices.push(ThermalDeviceInfo {
                source_id: format!("hp{number}"),
                zone_id: format!("zone{number}"),
                params,
                bands: vec![],
                comfort_eur_per_kh: price.as_f64()?,
                protection_eur_per_kh: 1.0,
                presence_probability: None,
                presence_comfort_weight: present.as_bool()?.then(|| vec![1.0; unit.slots()]),
            });
        }
        let outcome = at_shared_comfort_price(devices).map(|devices| {
            Value::list(devices.iter().map(|info| {
                let weight = info.params.under_weight();
                Value::Array(eos_parity::Array::from_f64(
                    weight.shape(),
                    weight.as_slice(),
                ))
            }))
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

fn registry(call: &Call) -> Result<OptResult<Value>, Error> {
    let mut reg = ResourceRegistry::new(call.arg("keep")?.as_bool()?, call.arg("size")?.as_i64()?);
    let key = ResourceKey {
        resource_id: "bat".into(),
        actuator_id: None,
    };
    let other = ResourceKey {
        actuator_id: Some("a".into()),
        ..key.clone()
    };
    let now = eos_time::datetimeutil::from_timestamp(
        eos_time::timedelta::Num::Int(0),
        &eos_time::tz::TzArg::Local,
    )
    .unwrap();
    for value in [1.0, 2.0, 3.0] {
        let status = Py::Dict(Dict::from_str_pairs(vec![
            ("type".into(), "FRBCStorageStatus".into()),
            ("present_fill_level".into(), Py::Float(value)),
        ]));
        reg.update_status(key.clone(), &status, &now).unwrap();
    }
    let level = |v: &Py| {
        number(float_of(
            instance(v).unwrap().get("present_fill_level").unwrap(),
        ))
    };
    Ok(reg.status_history(&key).map(|rows| {
        Value::list([
            reg.status_exists(&other).into(),
            level(reg.status_latest(&key).unwrap()),
            Value::list(rows.iter().map(|(_, v)| level(v))),
        ])
    }))
}

#[test]
fn device_cases() -> Result<(), Error> {
    let store = profiles();
    let mut report = Report::new();
    for file in [
        "optimization/devices/resolve",
        "optimization/devices/thermal",
        "optimization/devices/thermal_blocks",
        "optimization/devices/registry",
    ] {
        for call in &Case::load(file)?.calls {
            let _ = call.aliases();
            let (ctx, _files) = context(call)?;
            let result = with_context(ctx, || match file {
                "optimization/devices/resolve" => replay(call, &store),
                "optimization/devices/thermal" => thermal(call),
                "optimization/devices/thermal_blocks" => thermal_blocks(call),
                _ => registry(call),
            })?;
            report.add(call.compare_outcome(result));
        }
    }
    report.finish();
    Ok(())
}

mod comfort;
mod heat;
mod rest;

#[test]
fn configured_groups() {
    let store = profiles();
    let settings = eos_optimization::devices::devices_common_settings(
        store.clone(),
        store.clone(),
        Arc::new(|_| {}),
    );
    let validate = |input| model_validate_json(&settings, input, None);
    for bad in [
        r#"{"batteries":{"key":{"device_id":"other"}}}"#,
        r#"{"max_inverters":-1}"#,
        r#"{"home_appliances":null}"#,
    ] {
        assert!(matches!(
            validate(bad),
            Err(eos_pydantic::model::Error::Validation(_))
        ));
    }
    let valid = validate(
        r#"{"batteries":{"b":{}},"electric_vehicles":{"ev":{}},"home_appliances":{"washer":{}}}"#,
    )
    .unwrap();
    let m = instance(&valid).unwrap();
    let Py::List(keys) = eos_coremodel::pydantic::getattr(m, "measurement_keys").unwrap() else {
        panic!()
    };
    let keys = keys.iter().map(Py::str).collect::<Vec<_>>();
    assert_eq!(
        &keys[keys.len() - 2..],
        ["washer.cycles_completed", "washer.run_started_at"]
    );
    assert!(keys.contains(&"b-soc-factor".to_string()));
    let valid=validate(r#"{"batteries":{"b":{"battery_profile":"generic-lfp"}},"electric_vehicles":{"ev":{"battery_profile":"generic-lfp"}}}"#).unwrap();
    let groups =
        Devices::from_settings(instance(&valid).unwrap(), store.clone(), store, &[]).unwrap();
    assert_eq!(
        groups.devices_using_profile("battery", "generic-lfp"),
        ["b", "ev"]
    );
    let (errors, _) = groups.check_device_profiles().unwrap();
    assert_eq!(errors.len(), 2);
}

#[test]
fn live_scheduling_fields() {
    use eos_optimization::appliances::ApplianceSchedule;
    use eos_pydantic_time::objects::from_datetime;
    use eos_time::datetimeutil::from_timestamp;
    use eos_time::timedelta::Num;
    use eos_time::tz::TzArg;
    use eos_timewindow_model::configabc::models;
    let store = profiles();
    let settings = eos_optimization::devices::devices_common_settings(
        store.clone(),
        store.clone(),
        Arc::new(|_| {}),
    );
    let Py::Model(mut devices) = model_validate_json(
        &settings,
        r#"{"batteries":{"b":{}},"electric_vehicles":{"ev":{}},"home_appliances":{"washer":{"schedule_mode":"DAILY","deadline_policy":"STRICT"}}}"#,
        None,
    ).unwrap() else { panic!() };
    // These are independently validated models until the configuration package
    // includes the date and window fields in its device declarations.
    let set =
        |devices: &mut eos_pydantic::value::ModelInstance, group: &str, key: &str, value: Py| {
            let (_, Py::Dict(items)) = devices.dict.iter_mut().find(|(k, _)| k == group).unwrap()
            else {
                panic!()
            };
            let id = items.iter().next().unwrap().0.clone();
            let Some(Py::Model(device)) = items.get_mut(&id) else {
                panic!()
            };
            device.set_dict(key, value);
        };
    let windows = models();
    set(
        &mut devices,
        "batteries",
        "reserve_soc_time_windows",
        model_validate_json(
            &windows.value_time_window_sequence,
            r#"{"windows":[{"start_time":"18:00","duration":"4 hours","value":35}]}"#,
            None,
        )
        .unwrap(),
    );
    set(
        &mut devices,
        "home_appliances",
        "time_windows",
        model_validate_json(
            &windows.time_window_sequence,
            r#"{"windows":[{"start_time":"06:00","duration":"15 hours"}]}"#,
            None,
        )
        .unwrap(),
    );
    set(&mut devices, "home_appliances", "cycle_time_windows", model_validate_json(
        &windows.cycle_time_window_sequence,
        r#"{"windows":[{"start_time":"07:00","duration":"5 hours","value":0},{"start_time":"16:00","duration":"5 hours","value":1}]}"#, None,
    ).unwrap());
    let start = from_timestamp(Num::Int(1_788_000_000), &TzArg::Name("UTC".into())).unwrap();
    let end = add_seconds(&start, 86400).unwrap();
    for (group, earliest, deadline) in [
        (
            "electric_vehicles",
            "charge_start_datetime",
            "min_soc_deadline_datetime",
        ),
        (
            "home_appliances",
            "earliest_start_datetime",
            "deadline_datetime",
        ),
    ] {
        set(&mut devices, group, earliest, from_datetime(start.clone()));
        set(&mut devices, group, deadline, from_datetime(end.clone()));
    }
    let appliances = ApplianceSchedule::from_devices(&devices).unwrap();
    let groups = Devices::from_settings(
        &devices,
        store.clone(),
        store,
        &ApplianceSchedule::as_settings(&appliances),
    )
    .unwrap();
    assert_eq!(
        groups.batteries[0].windows.as_ref().unwrap().windows[0].value,
        Some(35.)
    );
    let vehicle = &groups.vehicles[0];
    let load = groups.appliances[0].settings;
    assert!(matches!(
        load.schedule_mode(),
        eos_appliance::appliancescheduling::ScheduleMode::Daily
    ));
    assert!(matches!(
        load.deadline_policy(),
        eos_appliance::appliancescheduling::DeadlinePolicy::Strict
    ));
    assert_eq!(load.effective_num_cycles().unwrap().to_i64(), Some(2));
    assert_eq!(load.time_windows().unwrap().len(), 1);
    assert_eq!(load.cycle_time_windows().unwrap().len(), 2);
    for dt in [
        vehicle.charge_start.as_ref(),
        load.earliest_start_datetime(),
    ] {
        assert_eq!(
            dt.unwrap().int_timestamp().unwrap(),
            start.int_timestamp().unwrap()
        );
    }
    for dt in [vehicle.deadline.as_ref(), load.deadline_datetime()] {
        assert_eq!(
            dt.unwrap().int_timestamp().unwrap(),
            end.int_timestamp().unwrap()
        );
    }
}
