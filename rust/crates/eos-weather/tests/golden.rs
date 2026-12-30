//! Replay `parity/targets/weather.py` with the real sequence, file cache and fixture transport.

use eos_cache::{
    coreabc::{ConfigInit, Global, Registry},
    filestore,
};
use eos_coremodel::pyjson;
use eos_data::{DataError, sequence::DataSequence};
use eos_parity::{Array, Call, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::value::Value;
use eos_requests::{Fixture, Fixtures};
use eos_time::{
    context::{Clock, Context, Environ, with_context},
    datetimeutil::{Formatted, Input, to_datetime},
    tzdb::TzSource,
};
use eos_weather::{
    weather,
    weatherabc::{FIELDS, SkyData, WeatherInputs, record_class},
    weatherbrightsky, weatherclearoutside, weatheropenmeteo,
};
use std::{cell::Cell, sync::Arc};

fn records(seq: &mut DataSequence) -> Golden {
    let rows = seq.records().expect("memory store");
    let mut result = Map::new();
    result.insert(
        "time",
        Golden::list(
            rows.iter()
                .map(|r| Golden::Int(r.date_time().unwrap().int_timestamp().unwrap())),
        ),
    );
    for &(key, _) in FIELDS {
        let mut nulls = vec![];
        let mut numbers = vec![];
        let mut strings = vec![];
        for (i, row) in rows.iter().enumerate() {
            match row.model().unwrap().get(key).expect("weather field") {
                Value::None => nulls.push(Golden::Int(i as i64)),
                Value::Float(x) => numbers.push(*x),
                Value::Str(s) => strings.push(Golden::Str(s.clone())),
                other => panic!("invalid {key}: {other:?}"),
            }
        }
        if nulls.len() == rows.len() {
            continue;
        }
        if !nulls.is_empty() {
            result.insert(format!("{key}_nulls"), Golden::list(nulls));
        }
        if !strings.is_empty() {
            result.insert(key, Golden::list(strings));
        } else {
            result.insert(key, Array::from_f64(&[numbers.len()], &numbers));
        }
    }
    Golden::Map(result)
}

/// The message without the parts of the page the reference puts in it.
fn short(msg: String) -> Golden {
    let msg = if let Some((head, _)) = msg.split_once("Table is") {
        head.to_owned()
    } else if let Some((_, tail)) = msg.split_once("of 'ul'") {
        tail.to_owned()
    } else {
        msg
    };
    Golden::Str(msg)
}

fn error(e: DataError) -> Golden {
    let msg = short(e.py_str());
    Golden::list([Golden::Str(e.class), msg])
}

fn run(call: &Call, id: &str) -> Result<Golden, Error> {
    let registry = Registry::new();
    let root = std::env::temp_dir().join(format!("eos-weather-{}-{id}", std::process::id()));
    std::fs::create_dir(&root).expect("new test cache");
    registry.register(Global::Config, Arc::new(|_| Ok(Arc::new(()))));
    registry.get_config(&ConfigInit::Bool(true)).unwrap();
    let path = root.clone();
    filestore::register_cache_path(&registry, Arc::new(move |_| Ok(Some(path.clone()))));
    let transport = Fixtures::new(vec![Fixture::reply(
        "GET",
        call.arg("url")?.as_str()?,
        call.arg("status")?.as_usize()? as u16,
        &call.arg("body")?.as_array()?.to_u8()?,
    )]);
    let timezone = "Europe/Berlin";
    let Formatted::Value(start) = to_datetime(
        &Input::Str(call.arg("start")?.as_str()?.into()),
        &Input::None,
        &Input::Str(timezone.into()),
        false,
        false,
    )
    .unwrap() else {
        panic!("missing start")
    };
    let updated = Cell::new(None);
    let mut inputs = WeatherInputs {
        latitude: call.arg("latitude")?.as_optional_f64()?,
        longitude: call.arg("longitude")?.as_optional_f64()?,
        timezone: Some(timezone),
        start,
        hours: call.arg("hours")?.as_optional_usize()?.map(|n| n as i64),
        registry: &registry,
        force_update: false,
        update_datetime: &updated,
        sky: Some(SkyData {
            altitude: call.arg("altitude")?.as_usize()? as u8,
            turbidity: call
                .arg("turbidity")?
                .as_list()?
                .iter()
                .map(|n| n.as_usize().unwrap() as u8)
                .collect::<Vec<_>>()
                .try_into()
                .unwrap(),
        }),
    };
    let class = record_class();
    let mut seq = DataSequence::new(class.clone(), id);
    seq.settings.timezone = Some(timezone.into());
    let seed = call.arg("seed")?.as_array()?.to_u8()?;
    let Value::List(rows) = pyjson::loads(std::str::from_utf8(&seed).unwrap()).unwrap() else {
        panic!("seed")
    };
    for row in rows {
        seq.insert_by_datetime(class.validate(&row).unwrap())
            .unwrap();
    }
    let mut errors = vec![];
    let mut messages = vec![];
    for force in call.arg("forces")?.as_list()? {
        inputs.force_update = force.as_bool()?;
        let (result, entries) = eos_log::capture(eos_log::Level::Info, || match id {
            weatherbrightsky::PROVIDER_ID => {
                weatherbrightsky::update(&mut seq, &inputs, &transport)
            }
            weatheropenmeteo::PROVIDER_ID => {
                weatheropenmeteo::update(&mut seq, &inputs, &transport)
            }
            weatherclearoutside::PROVIDER_ID => {
                weatherclearoutside::update(&mut seq, &inputs, &transport)
            }
            _ => panic!("unknown provider"),
        });
        messages.push(Golden::list(entries.into_iter().map(|e| {
            Golden::list([
                Golden::from(e.level.name()),
                Golden::from(e.module),
                short(e.message),
            ])
        })));
        errors.push(result.err().map_or(Golden::Null, error));
    }
    assert!(
        transport.unanswered().is_empty(),
        "{:?}",
        transport.unanswered()
    );
    let selected = match call.arg("selected")? {
        Golden::Null => None,
        s => Some(s.as_str()?),
    };
    drop(registry);
    std::fs::remove_dir_all(root).unwrap();
    Ok(Golden::map([
        ("id", Golden::from(id)),
        ("enabled", Golden::Bool(weather::enabled(id, selected))),
        (
            "outgoing",
            Golden::list(transport.outgoing().into_iter().map(Golden::Str)),
        ),
        ("errors", Golden::list(errors)),
        ("messages", Golden::list(messages)),
        ("updated", Golden::Bool(updated.take().is_some())),
        ("records", records(&mut seq)),
    ]))
}

fn replay(name: &str, id: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        assert_eq!(id, call.arg("name")?.as_str()?);
        let ctx = Context::new(
            TzSource::Bundled,
            Environ::tz("UTC"),
            Clock::Frozen(call.arg("now")?.as_i64()?),
        );
        let result = with_context(ctx, || run(call, id))?;
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn providers() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("weather/weather_provider_ids")?.calls {
        report.add(
            call.compare_result(Golden::list(
                weather::weather_provider_ids()
                    .into_iter()
                    .map(Golden::from),
            )),
        );
    }
    report.finish();
    Ok(())
}

#[test]
fn brightsky() -> Result<(), Error> {
    replay(
        "weather/brightsky/update_data",
        weatherbrightsky::PROVIDER_ID,
    )
}
#[test]
fn openmeteo() -> Result<(), Error> {
    replay(
        "weather/openmeteo/update_data",
        weatheropenmeteo::PROVIDER_ID,
    )
}
#[test]
fn clearoutside() -> Result<(), Error> {
    replay(
        "weather/clearoutside/update_data",
        weatherclearoutside::PROVIDER_ID,
    )
}
