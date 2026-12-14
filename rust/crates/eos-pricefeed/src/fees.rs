//! Fee interpolation on a regular price grid without materializing the gaps
//! between the requested range and neighbouring fee records.

use crate::{
    Result,
    priceabc::{PriceKeys, US_PER_SECOND, duration_of_seconds},
};
use eos_data::{
    resample,
    sequence::{DataSequence, SeriesQuery},
    series::Column,
    timestamp::{DbTimestamp, datetime_utc, floor_div},
};
use eos_numeric::pyfmt;
use std::collections::VecDeque;

pub(crate) const BATCH: i64 = 2048;

struct FeeColumn {
    key: &'static str,
    previous: Option<(i64, f64)>,
    pending: VecDeque<(i64, f64)>,
    cursor: i64,
    end: i64,
    step: i64,
}

fn point(fees: &mut DataSequence, key: &str, stamp: DbTimestamp) -> Result<f64> {
    let v = fees.key_to_value(key, &stamp.to_datetime()?, None)?;
    Ok(Column::infer(vec![v]).as_floats()[0])
}

impl FeeColumn {
    fn new(
        fees: &mut DataSequence,
        key: &'static str,
        first: i64,
        end: i64,
        step: i64,
    ) -> Result<Self> {
        let start = DbTimestamp(floor_div(first, US_PER_SECOND));
        // With no earlier record, DataSequence prepends the first observation
        // one interval before the query, even if it is after the price window.
        let previous = if let Some(t) = fees.db_previous_timestamp(start)? {
            Some((floor_div(t.instant(), step) * step, point(fees, key, t)?))
        } else if let Some(t) = fees.db_next_timestamp(DbTimestamp(start.0 - 1))? {
            Some((first - step, point(fees, key, t)?))
        } else {
            None
        };
        Ok(Self {
            key,
            previous: previous.filter(|(_, v)| !v.is_nan()),
            pending: VecDeque::new(),
            cursor: first,
            end,
            step,
        })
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

    // Include the endpoint and the first strictly later observation, as in
    // boundary="context". Only their bin labels matter for interpolation.
    fn right_context(&mut self, fees: &mut DataSequence) -> Result<()> {
        let end = DbTimestamp(floor_div(self.end, US_PER_SECOND));
        let next = fees.db_next_timestamp(end)?;
        let mut label = self.end;
        let mut value = point(fees, self.key, end)?;
        if let Some(t) = next {
            let bin = floor_div(t.instant(), self.step) * self.step;
            if bin == label {
                // Both observations and the repeated boundary value can
                // fall in the same bin. Use the data layer's exact mean.
                let query = self.query(self.end, t.after().instant())?;
                value = fees
                    .key_to_series(self.key, &query)?
                    .values
                    .as_floats()
                    .first()
                    .copied()
                    .unwrap_or(f64::NAN);
            } else if value.is_nan() {
                value = point(fees, self.key, t)?;
                label = bin;
            }
        }
        if !value.is_nan() {
            self.pending.push_back((label, value));
        }
        Ok(())
    }

    // Read ahead to one real anchor beyond the requested batch, even when
    // an entire page consists of nulls. Retain at most one extra page.
    fn values(&mut self, fees: &mut DataSequence, index: &[i64]) -> Result<Vec<f64>> {
        let last = index[index.len() - 1];
        while self.cursor < self.end && self.pending.back().is_none_or(|(t, _)| *t < last) {
            let end = self
                .cursor
                .saturating_add(self.step.saturating_mul(BATCH))
                .min(self.end);
            let page = fees.key_to_series(self.key, &self.query(self.cursor, end)?)?;
            self.pending.extend(
                page.index
                    .into_iter()
                    .zip(page.values.as_floats())
                    .filter(|(_, v)| !v.is_nan()),
            );
            self.cursor = end;
            if end == self.end {
                self.right_context(fees)?;
            }
        }
        let mut labels = Vec::with_capacity(index.len() + 2);
        let mut values = Vec::with_capacity(index.len() + 2);
        if let Some((t, v)) = self.previous {
            labels.push(t);
            values.push(v);
        }
        let offset = labels.len();
        for &t in index {
            labels.push(t);
            if self.pending.front().is_some_and(|(stamp, _)| *stamp == t) {
                self.previous = self.pending.pop_front();
                values.push(self.previous.map_or(f64::NAN, |(_, v)| v));
            } else {
                values.push(f64::NAN);
            }
        }
        if let Some(&(t, v)) = self.pending.front() {
            labels.push(t);
            values.push(v);
        }
        let filled = resample::interpolate_time(&labels, &Column::Float(values)).as_floats();
        Ok(filled[offset..offset + index.len()]
            .iter()
            .map(|&v| if v.is_nan() { 0.0 } else { v })
            .collect())
    }
}

/// Keep each fee's interpolation anchors across gross-price batches.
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
        end: i64,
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
                this.columns
                    .push(FeeColumn::new(fees, key, first, end, step)?);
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
