//! Fees on a regular price grid, each valid until the next one, without materializing
//! the gap between the requested range and the fee record before it.

use crate::{
    Result,
    priceabc::{PriceKeys, US_PER_SECOND, duration_of_seconds},
};
use eos_data::{
    sequence::{DataSequence, SeriesQuery},
    series::Column,
    timestamp::{DbTimestamp, datetime_utc, floor_div},
};
use eos_numeric::pyfmt;

pub(crate) const BATCH: i64 = 2048;

struct FeeColumn {
    key: &'static str,
    valid: Option<f64>,
    step: i64,
}

fn point(fees: &mut DataSequence, key: &str, stamp: DbTimestamp) -> Result<f64> {
    let v = fees.key_to_value(key, &stamp.to_datetime()?, None)?;
    Ok(Column::infer(vec![v]).as_floats()[0])
}

impl FeeColumn {
    fn new(fees: &mut DataSequence, key: &'static str, first: i64, step: i64) -> Result<Self> {
        let start = DbTimestamp(floor_div(first, US_PER_SECOND));
        // With no earlier record, DataSequence prepends the first observation
        // one interval before the query, even if it is after the price window.
        let stamp = match fees.db_previous_timestamp(start)? {
            Some(t) => Some(t),
            None => fees.db_next_timestamp(DbTimestamp(start.0 - 1))?,
        };
        let valid = match stamp {
            Some(t) => Some(point(fees, key, t)?).filter(|v| !v.is_nan()),
            None => None,
        };
        Ok(Self { key, valid, step })
    }

    fn query(&self, start: i64, end: i64) -> Result<SeriesQuery> {
        let seconds = pyfmt::float_repr(self.step as f64 / 1e6);
        Ok(SeriesQuery {
            start: Some(datetime_utc(start)?),
            end: Some(datetime_utc(end)?),
            interval: Some(duration_of_seconds(&seconds)?),
            fill_method: Some("none".into()),
            dropna: false,
            boundary: "strict".into(),
            ..SeriesQuery::default()
        })
    }

    // A fee is valid until the next one, it does not change gradually. The grid of
    // the prices is contiguous, so a batch reads exactly its own slots.
    fn values(&mut self, fees: &mut DataSequence, index: &[i64]) -> Result<Vec<f64>> {
        let (Some(&first), Some(&last)) = (index.first(), index.last()) else {
            return Ok(Vec::new());
        };
        let end = last.saturating_add(self.step);
        let page = fees.key_to_series(self.key, &self.query(first, end)?)?;
        let mut set = page
            .index
            .into_iter()
            .zip(page.values.as_floats())
            .filter(|(_, v)| !v.is_nan())
            .peekable();
        let mut values = Vec::with_capacity(index.len());
        for &t in index {
            while let Some((_, v)) = set.next_if(|(stamp, _)| *stamp <= t) {
                self.valid = Some(v);
            }
            values.push(self.valid.unwrap_or(0.0));
        }
        Ok(values)
    }
}

/// Keep the valid value of each fee across gross-price batches.
pub(crate) struct Fees<'a> {
    provider: Option<&'a mut DataSequence>,
    columns: Vec<FeeColumn>,
    keys: &'a PriceKeys,
}

impl<'a> Fees<'a> {
    pub(crate) fn new(
        provider: Option<&'a mut DataSequence>,
        keys: &'a PriceKeys,
        first: i64,
        step: i64,
    ) -> Result<Self> {
        let mut this = Self {
            provider,
            columns: Vec::new(),
            keys,
        };
        // align_to_interval=True then reindex: off-grid prices have no matches.
        if let Some(fees) = this.provider.as_deref_mut()
            && first % step == 0
            && keys.fees.iter().all(|key| fees.validate_key(key).is_ok())
        {
            for key in keys.fees {
                this.columns.push(FeeColumn::new(fees, key, first, step)?);
            }
        }
        Ok(this)
    }

    pub(crate) fn apply(&mut self, index: &[i64], raw: &mut [f64]) -> Result<()> {
        let mut columns = Vec::new();
        if let Some(fees) = self.provider.as_deref_mut() {
            for column in &mut self.columns {
                columns.push(column.values(fees, index)?);
            }
        }
        let mut slot = vec![0.0; self.keys.fees.len()];
        for (i, price) in raw.iter_mut().enumerate() {
            for (value, column) in slot.iter_mut().zip(&columns) {
                *value = column[i];
            }
            *price = (self.keys.compute_gross)(*price, &slot);
        }
        Ok(())
    }
}
