//! `elecpricefixed.py:ElecPriceFixed._update_data` and the input conversions for
//! `elecfeefixed.py` and `feedintarifffixed.py`.

use crate::{Prediction, Update};
use eos_config::base::attr;
use eos_data::{
    DataError, Result,
    series::{Column, Series},
    timestamp::instant_us,
};
use eos_pricefeed::{elecpriceabc::KEYS, priceabc::store_gross_series};
use eos_pydantic::{model::model_validate, value::Value};
use eos_tarifffeed::{
    common::{Horizon, duration_seconds},
    elecfee::{ElecFeeFixedInputs, update_elecfeefixed},
    feedintariff::{FeedInTariffFixedInputs, ProviderState, update_feedintarifffixed},
    timewindow_error,
};
use eos_time::{datetime::Units, timedelta::Num};
use eos_timewindow::configabc::ValueTimeWindowSequence;
use eos_timewindow_model::{configabc::SequenceFields, models};

pub(crate) fn register(p: &mut Prediction) -> Result<()> {
    p.set_updater("ElecFeeFixed", fees)?;
    p.set_updater("ElecPriceFixed", price)?;
    p.set_updater("FeedInTariffFixed", tariff)
}

fn horizon(u: &Update<'_, '_>) -> Horizon {
    Horizon {
        ems_start: u.inputs.start.cloned(),
        hours: u.window.hours,
        timezone: u.base.sequence.settings.timezone.clone(),
    }
}

fn check_work(schedule: &Value, hours: Option<i64>) -> Result<()> {
    if let Some(Value::List(list)) = attr(schedule, "windows") {
        let steps = hours.unwrap_or(0).saturating_mul(4).saturating_add(2);
        if list.len() > 4096 || (list.len() as i64).saturating_mul(steps) > 4_000_000 {
            return Err(DataError::not_supported(
                "Too many fixed schedule window comparisons",
            ));
        }
    }
    Ok(())
}

fn windows(u: &Update<'_, '_>, section: &str, key: &str) -> Result<ValueTimeWindowSequence> {
    let config = u.inputs.config;
    let fixed = format!("{section}fixed");
    let field = |value| attr(value, &fixed).and_then(|v| attr(v, key));
    // Older provider models did not declare the schedule fields. Validate any
    // retained runtime input with the very same ValueTimeWindowSequence class.
    let validated;
    let schedule = if let Some(model) = config.section(section).and_then(field) {
        check_work(model, u.window.hours)?;
        model
    } else if let Some(raw) = attr(config.runtime_settings(), section).and_then(field) {
        check_work(raw, u.window.hours)?;
        validated = model_validate(&models().value_time_window_sequence, raw, None)
            .map_err(DataError::from_model)?;
        &validated
    } else {
        return Ok(ValueTimeWindowSequence::default());
    };
    let Value::Model(m) = schedule else {
        return Err(DataError::type_error(format!(
            "Expected a time window sequence for {key}"
        )));
    };
    SequenceFields::of(m)
        .map_err(|e| DataError::from_value_error(&e))?
        .to_plain_values()
        .ok_or_else(|| DataError::value(format!("Invalid value window in {key}")))
}

fn fees(u: &mut Update<'_, '_>) -> Result<()> {
    let inputs = ElecFeeFixedInputs {
        horizon: horizon(u),
        windows: [
            windows(u, "elecfee", "consumption_amt_kwh")?,
            windows(u, "elecfee", "consumption_percent_amt")?,
            windows(u, "elecfee", "feedin_amt_kwh")?,
            windows(u, "elecfee", "feedin_percent_amt")?,
        ],
    };
    update_elecfeefixed(&mut u.base.sequence, &inputs)
}

fn tariff(u: &mut Update<'_, '_>) -> Result<()> {
    let inputs = FeedInTariffFixedInputs {
        horizon: horizon(u),
        windows: windows(u, "feedintariff", "feed_in_tariff_amt_kwh")?,
    };
    let mut state = ProviderState {
        highest_orig_datetime: u.highest_orig_datetime.clone(),
        update_datetime: u.base.update_datetime.clone(),
    };
    let fees = u.others.selected_sequence(u.inputs.config, "elecfee");
    let result = update_feedintarifffixed(&mut u.base.sequence, &inputs, &mut state, fees);
    *u.highest_orig_datetime = state.highest_orig_datetime;
    result
}

fn price(u: &mut Update<'_, '_>) -> Result<()> {
    let windows = windows(u, "elecprice", "elecprice_marketprice_amt_kwh")?;
    let start = u.inputs.start.ok_or_else(|| {
        DataError::new("AttributeError", "'NoneType' object has no attribute 'add'")
    })?;
    let hours = u
        .window
        .hours
        .ok_or_else(|| DataError::type_error("bad operand type for abs(): 'NoneType'"))?;
    if !(0..=8192).contains(&hours) {
        return Err(DataError::not_supported(
            "fixed schedule beyond 32768 slots",
        ));
    }
    // Fixed schedules use elapsed hours, unlike the DST-corrected prediction end.
    let end = start.add(&Units {
        hours: Num::Int(hours),
        ..Default::default()
    })?;
    let interval = duration_seconds(900)?;
    let seq = &mut u.base.sequence;
    let (first, last) = if windows.windows.is_empty() {
        let last = start.plus_duration(&interval)?;
        for date in [start, &last] {
            seq.update_value(date, vec![(KEYS.raw.into(), Value::Float(0.0))])?;
        }
        (start.clone(), last)
    } else {
        let (dates, mut values) = windows
            .to_series(start, &end, &interval, false, "context", true)
            .map_err(|e| timewindow_error(&e))?;
        let (Some(first), Some(last)) = (dates.first(), dates.last()) else {
            return Err(DataError::type_error(
                "'float' object cannot be interpreted as an integer",
            ));
        };
        let index = dates.iter().map(instant_us).collect::<Result<Vec<_>>>()?;
        for value in &mut values {
            *value /= 1000.0;
        }
        seq.key_from_series(KEYS.raw, &Series::new(None, index, Column::Float(values)))?;
        (first.clone(), last.clone())
    };
    *u.highest_orig_datetime = Some(last.clone());
    let fees = u.others.selected_sequence(u.inputs.config, "elecfee");
    store_gross_series(
        seq,
        &KEYS,
        fees,
        Some(&first),
        Some(&last.plus_duration(&duration_seconds(1)?)?),
    )
}
