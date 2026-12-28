//! `elecpricefixed.py:ElecPriceFixed._update_data` and the input conversions for
//! `elecfeefixed.py` and `feedintarifffixed.py`.

use crate::{Prediction, Update};
use eos_config::{base::attr, config::ConfigEos};
use eos_data::{
    DataError, Result,
    series::{Column, Series},
    timestamp::instant_us,
};
use eos_pricefeed::{elecpriceabc::KEYS, priceabc::store_gross_series};
use eos_pydantic::value::Value;
use eos_tarifffeed::{
    common::{Horizon, datetime_at, duration_seconds},
    elecfee::{ElecFeeFixedInputs, add_hours, update_elecfeefixed},
    feedintariff::{FeedInTariffFixedInputs, ProviderState, update_feedintarifffixed},
    timewindow_error,
};
use eos_timewindow::configabc::ValueTimeWindowSequence;
use eos_timewindow_model::configabc::SequenceFields;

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
    fixed_schedule(u.inputs.config, section, key, u.window.hours)
}

/// The configured time windows of a fixed schedule (`config.<section>.<section>fixed.<key>`),
/// checked for the work of `hours` in quarter hours.
///
/// # Errors
/// Missing or invalid windows and a schedule with too many comparisons.
pub fn fixed_schedule(
    config: &ConfigEos,
    section: &str,
    key: &str,
    hours: Option<i64>,
) -> Result<ValueTimeWindowSequence> {
    let fixed = format!("{section}fixed");
    let field = |value| attr(value, &fixed).and_then(|v| attr(v, key));
    let schedule = config
        .section(section)
        .and_then(field)
        .ok_or_else(|| DataError::value(format!("Missing schedule for {key}")))?;
    check_work(schedule, hours)?;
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
        ..ProviderState::default()
    };
    let fees = u.others.selected_sequence(u.inputs.config, "elecfee");
    let result = update_feedintarifffixed(&mut u.base.sequence, &inputs, &mut state, fees);
    *u.highest_orig_datetime = state.highest_orig_datetime;
    result
}

/// The slots of a price of 0 that no window contains in the configured time zone.
fn uncovered_slots(
    windows: &ValueTimeWindowSequence,
    index: &[i64],
    values: &[f64],
    zone: Option<&str>,
) -> Result<Vec<i64>> {
    let mut uncovered = Vec::new();
    if windows.windows.is_empty() {
        return Ok(uncovered);
    }
    for (&slot, _) in index.iter().zip(values).filter(|(_, v)| **v == 0.0) {
        let local = datetime_at(slot, zone)?;
        let mut contained = false;
        for window in &windows.windows {
            contained |= window
                .contains(&local, None)
                .map_err(|e| timewindow_error(&e))?;
        }
        if !contained {
            uncovered.push(slot);
        }
    }
    Ok(uncovered)
}

fn price(u: &mut Update<'_, '_>) -> Result<()> {
    let windows = windows(u, "elecprice", "elecprice_marketprice_amt_kwh")?;
    let start = u.inputs.start.ok_or_else(|| {
        DataError::new("AttributeError", "'NoneType' object has no attribute 'add'")
    })?;
    // Fixed schedules use elapsed hours, unlike the DST-corrected prediction end.
    let end = add_hours(start, u.window.hours)?;
    if windows.windows.is_empty() {
        eos_log::warning!(
            "prediction.elecpricefixed",
            "No time windows configured for `{}`, defaulting to 0.",
            KEYS.raw
        );
    }
    let interval = duration_seconds(900)?;
    let (dates, mut values) = windows
        .to_series(start, &end, &interval, false, "context", true)
        .map_err(|e| timewindow_error(&e))?;
    let (Some(first), Some(last)) = (dates.first(), dates.last()) else {
        return Err(DataError::type_error(
            "'float' object cannot be interpreted as an integer",
        ));
    };
    let index = dates.iter().map(instant_us).collect::<Result<Vec<_>>>()?;
    let zone = u.base.sequence.settings.timezone.as_deref();
    let uncovered = uncovered_slots(&windows, &index, &values, zone)?;
    if let Some(&first) = uncovered.first() {
        eos_log::warning!(
            "prediction.elecpricefixed",
            "ElecPriceFixed: no time window for {} slots from {} on, their price is 0. \
             Windows defined by `duration` leave a gap on the day the clocks go back, \
             use `end_time` instead.",
            uncovered.len(),
            datetime_at(first, start.timezone_name().as_deref())?.str()?
        );
    }
    for value in &mut values {
        *value /= 1000.0;
    }
    let seq = &mut u.base.sequence;
    seq.key_from_series(KEYS.raw, &Series::new(None, index, Column::Float(values)))?;
    *u.highest_orig_datetime = Some(last.clone());
    let fees = u.others.selected_sequence(u.inputs.config, "elecfee");
    store_gross_series(
        seq,
        &KEYS,
        fees,
        Some(first),
        Some(&last.plus_duration(&duration_seconds(1)?)?),
    )
}
