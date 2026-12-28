//! Replay provider updates with the same clock, schedules and HTTP fixtures as Python.

use std::cell::RefCell;

use eos_data::record::RecordClass;
use eos_data::sequence::{DataSequence, SeriesQuery};
use eos_data::timestamp::instant_us;
use eos_parity::{Call, Case, Error, Report, Value as G};
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::Value;
use eos_requests::Fixtures;
use eos_tarifffeed::common::{Horizon, datetime_of, duration_seconds};
use eos_tarifffeed::feedintariff::{GROSS_KEY, ProviderState, RAW_KEY};
use eos_tarifffeed::{
    akkudoktor, dvhubonline, elecfee, energycharts, feedintariff, records, tibber,
};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Input, time_validate};
use eos_time::tzdb::TzSource;
use eos_timewindow::configabc::{
    C_DAY_NAMES, TimeWindowInit, ValueTimeWindow, ValueTimeWindowSequence,
};

const ZONE: &str = "Europe/Berlin";
const PURCHASE: &str = "elecprice_marketprice_raw_wh";

fn invalid(e: impl std::fmt::Debug) -> Error {
    Error::Value(format!("{e:?}"))
}

fn optional(v: &G) -> Result<Option<String>, Error> {
    match v {
        G::Null => Ok(None),
        value => Ok(Some(value.as_str()?.to_owned())),
    }
}

fn date(value: &G) -> Result<Option<DateTime>, Error> {
    if *value == G::Null {
        return Ok(None);
    }
    datetime_of(&Input::Int(value.as_i64()?), &Input::Str(ZONE.into()))
        .map(Some)
        .map_err(invalid)
}

fn stamp(date: Option<&DateTime>) -> Result<G, Error> {
    date.map(instant_us)
        .transpose()
        .map(|t| t.map_or(G::Null, G::Int))
        .map_err(invalid)
}

fn windows(rows: &G) -> Result<ValueTimeWindowSequence, Error> {
    let mut windows = vec![];
    for row in rows.as_list()? {
        let [time, duration, amount] = row.as_list()? else {
            return Err(invalid(row));
        };
        let mut init = TimeWindowInit::new(
            time_validate(&Input::Str(time.as_str()?.into())).map_err(invalid)?,
        );
        init.duration = Some(Input::Str(duration.as_str()?.into()));
        windows.push(
            ValueTimeWindow::new(init, amount.as_optional_f64()?, &C_DAY_NAMES).map_err(invalid)?,
        );
    }
    Ok(ValueTimeWindowSequence::new(windows))
}

fn sequence(class: RecordClass) -> DataSequence {
    let mut sequence = DataSequence::new(class, "tariff");
    sequence.settings.timezone = Some(ZONE.into());
    sequence
}

fn seed(sequence: &mut DataSequence, key: &str, rows: &G) -> Result<(), Error> {
    for row in rows.as_list()? {
        let [t, price] = row.as_list()? else {
            return Err(invalid(row));
        };
        let dt = date(t)?.ok_or_else(|| invalid(t))?;
        sequence
            .update_value(&dt, vec![(key.into(), Value::Float(price.as_f64()?))])
            .map_err(invalid)?;
    }
    Ok(())
}

fn number(value: Value) -> Result<G, Error> {
    match value {
        Value::Float(f) => Ok(G::Float(f)),
        Value::None => Ok(G::Null),
        _ => Err(invalid(value)),
    }
}

/// Messages as the recorder keeps them: level, module and text.
fn messages(entries: Vec<eos_log::Entry>) -> G {
    G::list(entries.into_iter().map(|e| {
        G::list([
            G::from(e.level.name()),
            G::from(e.module),
            G::Str(e.message),
        ])
    }))
}

fn replay(call: &Call, config: &G) -> Result<G, Error> {
    let name = call.arg("name")?.as_str()?;
    let transport = Fixtures::from_json(call.arg("fixtures")?.as_str()?).map_err(invalid)?;
    let waits = RefCell::new(Vec::new());
    let sleep = |seconds| waits.borrow_mut().push(seconds);
    let hours = match config.get("hours")? {
        G::Null => None,
        hours => Some(hours.as_i64()?),
    };
    let horizon = Horizon {
        ems_start: date(config.get("start")?)?,
        timezone: Some(ZONE.into()),
        hours,
    };
    let mut state = ProviderState {
        highest_orig_datetime: date(config.get("highest")?)?,
        ..ProviderState::default()
    };
    let mut fees = sequence(records::elec_fee_record());
    let fee_settings = config.get("fees")?;
    let enabled_fees = *fee_settings != G::Null;
    let schedules = if enabled_fees {
        fee_settings
            .as_list()?
            .iter()
            .map(windows)
            .collect::<Result<Vec<_>, _>>()?
            .try_into()
            .map_err(invalid)?
    } else {
        std::array::from_fn(|_| ValueTimeWindowSequence::new(vec![]))
    };
    let fee_inputs = elecfee::ElecFeeFixedInputs {
        horizon: horizon.clone(),
        windows: schedules,
    };
    if enabled_fees && name != "fee" {
        elecfee::update_elecfeefixed(&mut fees, &fee_inputs).map_err(invalid)?;
    }
    let mut seq = if name == "fee" {
        sequence(records::elec_fee_record())
    } else {
        sequence(records::feed_in_tariff_record())
    };
    seed(&mut seq, RAW_KEY, config.get("prior")?)?;
    let zone = config.get("zone")?.as_str()?.to_owned();
    let mut last = None;
    for _ in 0..config.get("updates")?.as_i64()? {
        let fees = enabled_fees.then_some(&mut fees);
        let zone = zone.clone();
        last = Some(match name {
            "fee" => (
                elecfee::ELEC_FEE_FIXED,
                elecfee::HISTORIC_HOURS_MIN,
                elecfee::update_elecfeefixed(&mut seq, &fee_inputs),
            ),
            "fixed" => {
                let inputs = feedintariff::FeedInTariffFixedInputs {
                    horizon: horizon.clone(),
                    windows: windows(config.get("windows")?)?,
                };
                (
                    feedintariff::FEED_IN_TARIFF_FIXED,
                    feedintariff::HISTORIC_HOURS_MIN,
                    feedintariff::update_feedintarifffixed(&mut seq, &inputs, &mut state, fees),
                )
            }
            "dvhubonline" => {
                let inputs = dvhubonline::DvhubOnlineInputs {
                    base_url: "https://dvhub.online".into(),
                    zone,
                    horizon: horizon.clone(),
                };
                (
                    dvhubonline::PROVIDER_ID,
                    dvhubonline::HISTORIC_HOURS_MIN,
                    dvhubonline::update_dvhubonline(
                        &mut seq, &inputs, &mut state, &transport, &sleep, fees,
                    ),
                )
            }
            "akkudoktor" => (
                akkudoktor::PROVIDER_ID,
                akkudoktor::HISTORIC_HOURS_MIN,
                akkudoktor::update_akkudoktor(
                    &mut seq, &horizon, &mut state, &transport, &sleep, fees,
                ),
            ),
            "tibber" => {
                let inputs = tibber::TibberInputs {
                    access_token: optional(config.get("token")?)?,
                    home_id: optional(config.get("home")?)?,
                    horizon: horizon.clone(),
                };
                (
                    tibber::PROVIDER_ID,
                    tibber::HISTORIC_HOURS_MIN,
                    tibber::update_tibber(&mut seq, &inputs, &mut state, &transport, fees),
                )
            }
            "energycharts" => {
                let inputs = energycharts::EnergyChartsInputs {
                    horizon: horizon.clone(),
                    bidding_zone: Some(zone),
                    direct_marketing_enabled: config.get("direct")?.as_bool()?,
                    elecprice_provider: optional(config.get("purchase")?)?,
                    elecprice_zone: config.get("purchase_zone")?.as_str()?.into(),
                    smard_region: config.get("region")?.as_str()?.into(),
                    smard_filter_id: config.get("filter_id")?.as_i64()?,
                    smard: false,
                    purchase_holds_other_market: false,
                    force_update: config.get("force")?.as_bool()?,
                };
                let mut purchase = sequence(RecordClass::new("Purchase", None, &[], |b| {
                    b.field(
                        PURCHASE,
                        Type::Optional(Box::new(Type::Float)),
                        Field::default(Value::None),
                    )
                }));
                seed(&mut purchase, PURCHASE, config.get("mirror")?)?;
                let active = (!purchase.is_empty()).then_some(&mut purchase);
                (
                    energycharts::PROVIDER_ID,
                    energycharts::HISTORIC_HOURS_MIN,
                    energycharts::update_energycharts(
                        &mut seq, &inputs, &mut state, &transport, &sleep, fees, active,
                    ),
                )
            }
            _ => return Err(invalid(name)),
        });
    }
    let (id, history, result) = last.ok_or_else(|| invalid("no update"))?;
    let keys: Vec<_> = seq
        .record_keys()
        .into_iter()
        .filter(|k| k != "date_time")
        .collect();
    let class = seq.record_class().clone();
    let mut rows = vec![];
    for record in seq.records().map_err(invalid)? {
        let mut row = vec![stamp(record.date_time())?];
        for key in &keys {
            row.push(number(class.get(record, key).map_err(invalid)?)?);
        }
        rows.push(G::list(row));
    }
    let mut arrays = vec![];
    if let Some(start) = horizon.ems_start
        && result.is_ok()
        && let Some(hours) = hours
        && hours != 0
    {
        let end = start
            .plus_duration(&duration_seconds(hours * 3600).map_err(invalid)?)
            .map_err(invalid)?;
        let read: &[&str] = if name == "fee" {
            &elecfee::ELEC_FEE_KEYS
        } else {
            &[GROSS_KEY]
        };
        for key in read {
            for seconds in [900, 3600] {
                let query = SeriesQuery {
                    start: Some(start.clone()),
                    end: Some(end.clone()),
                    interval: Some(duration_seconds(seconds).map_err(invalid)?),
                    fill_method: Some("ffill".into()),
                    ..SeriesQuery::default()
                };
                let values = seq.key_to_array(key, &query).map_err(invalid)?;
                arrays.push(G::list(
                    values
                        .to_values()
                        .into_iter()
                        .map(number)
                        .collect::<Result<Vec<_>, _>>()?,
                ));
            }
        }
    }
    let enabled = if name == "fee" {
        elecfee::enabled(id, enabled_fees.then_some(id))
    } else {
        feedintariff::enabled(id, config.get("enabled")?.as_bool()?.then_some(id))
    };
    let error = result
        .err()
        .map_or(G::Null, |e| G::list([e.class.clone(), e.py_str()]));
    assert!(transport.unanswered().is_empty());
    Ok(G::map([
        ("provider", G::from(id)),
        ("enabled", G::Bool(enabled)),
        ("history", G::Int(history)),
        ("error", error),
        ("keys", G::list(keys)),
        ("rows", G::list(rows)),
        ("arrays", G::list(arrays)),
        ("highest", stamp(state.highest_orig_datetime.as_ref())?),
        ("updated", stamp(state.update_datetime.as_ref())?),
        ("outgoing", G::list(transport.outgoing())),
        ("waits", G::list(waits.into_inner())),
    ]))
}

/// The reference quotes the damaged entries, this port names position and kind.
const DVHUBONLINE: [(&str, Option<&str>); 6] = [
    (
        "Skipping malformed dvhub.online price entry None: 'NoneType' object is not subscriptable",
        Some(
            "Skipping malformed dvhub.online price entry at index 0 (NoneType): TypeError: 'NoneType' object is not subscriptable",
        ),
    ),
    (
        "Skipping malformed dvhub.online price entry []: list indices must be integers or slices, not str",
        Some(
            "Skipping malformed dvhub.online price entry at index 1 (list of size 0): TypeError: list indices must be integers or slices, not str",
        ),
    ),
    (
        "Skipping malformed dvhub.online price entry {}: 'ts'",
        Some(
            "Skipping malformed dvhub.online price entry at index 2 (dict of size 0): KeyError: 'ts'",
        ),
    ),
    (
        "Skipping malformed dvhub.online price entry {'ts': 'bad', 'price': 2}: Date string bad does not match any known formats.",
        Some("Skipping malformed dvhub.online price entry at index 3 (dict of size 2): ValueError"),
    ),
    (
        "Skipping malformed dvhub.online price entry {'ts': 1733785200, 'price': 'bad'}: could not convert string to float: 'bad'",
        Some("Skipping malformed dvhub.online price entry at index 4 (dict of size 2): ValueError"),
    ),
    (
        "Skipping malformed dvhub.online price entry {'ts': 1733787000, 'price': None}: float() argument must be a string or a real number, not 'NoneType'",
        Some(
            "Skipping malformed dvhub.online price entry: 6 in this answer, the first 5 are named above.",
        ),
    ),
];

fn check(path: &str, own: &[(&str, Option<&str>)]) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(path)?.own_messages(own)?.calls {
        let setup = call.arg("setup")?;
        let clock = Clock::Frozen(setup.get("now")?.as_i64()? * 1_000_000);
        let ctx = Context::new(TzSource::Bundled, Environ::tz("UTC"), clock);
        let (actual, logged) = eos_log::capture(eos_log::Level::Info, || {
            with_context(ctx, || replay(call, setup))
        });
        let G::Map(mut actual) = actual? else {
            return Err(invalid("result"));
        };
        actual.insert("messages", messages(logged));
        report.add(call.compare_result(G::Map(actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn fees() -> Result<(), Error> {
    check("tarifffeed/fee/update_data", &[])
}
#[test]
fn fixed() -> Result<(), Error> {
    check("tarifffeed/fixed/update_data", &[])
}
#[test]
fn dvhubonline() -> Result<(), Error> {
    check("tarifffeed/dvhubonline/update_data", &DVHUBONLINE)
}
#[test]
fn akkudoktor() -> Result<(), Error> {
    let own = [(
        "Date string bad does not match any known formats.",
        Some("`start` cannot be read (str of size 3)"),
    )];
    check("tarifffeed/akkudoktor/update_data", &own)
}
#[test]
fn tibber() -> Result<(), Error> {
    check("tarifffeed/tibber/update_data", &[])
}
#[test]
fn energycharts() -> Result<(), Error> {
    check("tarifffeed/energycharts/update_data", &[])
}
