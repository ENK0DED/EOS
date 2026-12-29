//! `prediction/elecpriceabc.py`: price records, fees, and the common update tail.
use crate::{
    DataError, Result,
    priceabc::{self, PriceKeys, SourceState, US_PER_SECOND},
    training::Extrapolation,
};
use eos_data::record::RecordClass;
use eos_data::sequence::DataSequence;
use eos_data::series::{Column, Series};
use eos_data::timestamp::{datetime_utc, floor_div, instant_us, to_local};
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::{Dict, ModelInstance, Value};
use eos_time::datetime::{DateTime, Units};
use eos_time::timedelta::Num;
use std::collections::BTreeMap;

/// The consumption-fee keys and the add-then-tax formula.
pub const KEYS: PriceKeys = PriceKeys {
    fills_gaps: true,
    raw: "elecprice_marketprice_raw_wh",
    gross: "elecprice_marketprice_wh",
    fees: &[
        "elecfee_consumption_amt_wh",
        "elecfee_consumption_percent_amt",
    ],
    compute_gross: |price, fees| match fees {
        [amount, percent] => (price + amount) * (100.0 + percent) / 100.0,
        _ => price,
    },
};
/// Computed field in amount per kWh.
pub const KWH: &str = "elecprice_marketprice_kwh";

/// `ElecPriceDataRecord`, including the optional computed price.
pub fn record_class() -> RecordClass {
    let price = |description: &str| {
        Field::default(Value::None).json_schema_extra(Value::Dict(Dict::from_str_pairs(vec![(
            "description".into(),
            Value::from(description),
        )])))
    };
    RecordClass::new("ElecPriceDataRecord", None, &[], |b| {
        b.module("akkudoktoreos.prediction.elecpriceabc").field(
            KEYS.raw,
            Type::optional(Type::Float),
            price("Raw electricity market price per Wh, always excluding fees [amount/Wh]"),
        )
        .field(
            KEYS.gross,
            Type::optional(Type::Float),
            price("Electricity market price per Wh, including fees if configured [amount/Wh]"),
        )
        .computed_field(
            KWH,
            Type::optional(Type::Float),
            Some("Electricity market price per kWh [amount/kWh].\n\nConvenience attribute calculated from `elecprice_marketprice_wh`."),
            |m| match m.get(KEYS.gross) {
                Some(Value::Float(v)) => Value::Float(v * 1000.0),
                _ => Value::None,
            },
        )
    })
}

/// `ElecPriceProvider.enabled` on the selected provider setting.
pub fn enabled(id: &str, selected: Option<&str>) -> bool {
    selected == Some(id)
}

/// State retained on the provider, also on partial update failures.
#[derive(Default)]
pub struct State {
    /// Last original price, excluding the forecast tail.
    pub highest_orig_datetime: Option<DateTime>,
    /// Last successful fetch (SMARD uses the creation time).
    pub update_datetime: Option<DateTime>,
    /// Market of the stored prices and the pause after a source outage.
    pub source: SourceState,
}

/// Inputs of all four provider updates. The current clock comes from eos-time.
pub struct PriceInputs<'a> {
    /// Registry providing the file store and cache folder. None bypasses caching.
    pub cache: Option<&'a eos_cache::coreabc::Registry>,
    /// Nested provider model of ElecPriceCommonSettings.
    pub settings: &'a ModelInstance,
    /// Configured time zone.
    pub timezone: &'a str,
    /// EMS start.
    pub start: Option<&'a DateTime>,
    /// Forecast hours.
    pub hours: Option<i64>,
    /// Force a full update.
    pub force_update: bool,
    /// Enabled fee provider if any.
    pub fees: Option<&'a mut DataSequence>,
    /// Provider metadata.
    pub state: &'a mut State,
    /// Backoff in seconds, injected so replay never waits.
    pub wait: &'a dyn Fn(u64),
}

impl PriceInputs<'_> {
    pub(crate) fn start_time(&self) -> Result<&DateTime> {
        self.start
            .ok_or_else(|| DataError::value("Start DateTime not set: None"))
    }
    pub(crate) fn end(&self) -> Result<DateTime> {
        let start = self.start_time()?;
        let hours = self.hours.unwrap_or(0);
        if hours == 0 {
            return datetime_utc(eos_time::context::now_us());
        }
        if !(0..=32768).contains(&hours) {
            return Err(DataError::not_supported("forecast horizon"));
        }
        let end = start.add(&Units {
            hours: Num::Int(hours),
            ..Units::default()
        })?;
        let shift = (start.offset()?.unwrap_or(0) - end.offset()?.unwrap_or(0)) / 3600;
        Ok(end.add(&Units {
            hours: Num::Int(shift),
            ..Units::default()
        })?)
    }
    pub(crate) fn end_date(&self) -> Result<String> {
        Ok(to_local(&self.end()?)?.to_date_string()?)
    }
    pub(crate) fn fetched(&mut self) -> Result<()> {
        self.state.update_datetime = Some(eos_data::timestamp::datetime_in(
            eos_time::context::now_us(),
            self.timezone,
        )?);
        Ok(())
    }
}

/// A sorted price series, the last insertion at an instant winning.
pub fn series(points: BTreeMap<i64, f64>) -> Series {
    let (index, values) = points.into_iter().unzip();
    Series::new(None, index, Column::Float(values))
}

/// `start - to_duration("35 days")`: elapsed days, so across a change of the clocks the
/// time of day differs.
pub(crate) fn past(start: &DateTime) -> Result<DateTime> {
    Ok(start.minus_duration(&priceabc::duration_of_seconds("3024000")?)?)
}

pub(crate) fn store(sequence: &mut DataSequence, prices: &Series, _: i64) -> Result<()> {
    priceabc::write_series(sequence, KEYS.raw, prices)
}

/// How a provider writes its raw prices, given the slot size in seconds.
pub(crate) type Store = fn(&mut DataSequence, &Series, i64) -> Result<()>;

/// The published prices of an update: the first instant to reprice, the last published
/// slot, the slot size in seconds, and how the forecast is trained and stored.
pub(crate) struct Published {
    pub gross_start: i64,
    pub highest: i64,
    pub resolution: i64,
    pub market: crate::training::Market,
    pub store: Store,
    /// Logs that the published prices reach to the end of the forecast.
    pub covered: fn(&Covered),
}

/// An update that needs no forecast, with the date-times as texts.
pub(crate) struct Covered {
    pub needed: i64,
    pub hours: i64,
    pub resolution: i64,
    pub highest: String,
    pub start: String,
}

pub(crate) fn finish(
    sequence: &mut DataSequence,
    inputs: &mut PriceInputs<'_>,
    published: &Published,
    training: &mut Extrapolation,
) -> Result<()> {
    let Published {
        gross_start,
        highest,
        resolution,
        market,
        store,
        covered: log_covered,
    } = *published;
    let start = instant_us(inputs.start_time()?)?;
    let rate = 3600 / resolution;
    let interval = resolution * US_PER_SECOND;
    let hours = inputs.hours.ok_or_else(|| {
        DataError::type_error(
            if resolution == 3600
                && !matches!(market, crate::training::Market::Tibber(_))
                && inputs.settings.class.name == "ElecPriceAkkudoktorCommonSettings"
            {
                "unsupported operand type(s) for -: 'NoneType' and 'float'"
            } else {
                "unsupported operand type(s) for *: 'NoneType' and 'int'"
            },
        )
    })?;
    let covered = floor_div(highest - start, interval);
    let needed = hours.saturating_mul(rate).saturating_sub(covered);
    let mut last = highest;
    if needed > 0 {
        let prediction =
            training.forecast(sequence, KEYS.raw, highest, resolution, needed, market)?;
        let index = prediction
            .iter()
            .map(|_| {
                last += interval;
                last
            })
            .collect();
        store(
            sequence,
            &Series::new(None, index, Column::Float(prediction)),
            resolution,
        )?;
    } else {
        log_covered(&Covered {
            needed,
            hours,
            resolution,
            highest: match &inputs.state.highest_orig_datetime {
                Some(last) => last.str()?,
                None => to_local(&datetime_utc(highest)?)?.str()?,
            },
            start: inputs.start_time()?.str()?,
        });
    }
    priceabc::store_gross_series(
        sequence,
        &KEYS,
        inputs.fees.as_deref_mut(),
        Some(&datetime_utc(gross_start)?),
        Some(&datetime_utc(last + US_PER_SECOND)?),
    )
}
