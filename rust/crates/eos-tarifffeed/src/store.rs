//! Writing a series of a provider into its records.

use eos_data::sequence::DataSequence;
use eos_data::series::{Column, Series};
use eos_data::timestamp::floor_div;

use crate::common::{PriceSeries, Result, US_PER_SECOND};

/// `await self.key_from_series(key, series)` of a [`PriceSeries`].
///
/// The entries are written in the order of the whole seconds of their instants, those of
/// one second in their order in the series: the records are one per second, so this is
/// the result of the reference's order, while `DataSequence` inserts each new record into
/// a sorted list and the reference's order (descending time stamps of an answer) would cost
/// time by the square of the entries.
///
/// # Errors
///
/// The errors of `key_from_series`.
// WAITING (eos-data): a `key_from_series` whose cost does not grow with the square of the
// records of an unsorted series.
pub fn key_from_price_series(
    sequence: &mut DataSequence,
    key: &str,
    series: &PriceSeries,
) -> Result<()> {
    let mut order: Vec<usize> = (0..series.len()).collect();
    order.sort_by_key(|&i| {
        series
            .index
            .get(i)
            .map_or(i64::MAX, |us| floor_div(*us, US_PER_SECOND))
    });
    let index = order
        .iter()
        .filter_map(|&i| series.index.get(i).copied())
        .collect();
    let values = order
        .iter()
        .filter_map(|&i| series.values.get(i).copied())
        .collect();
    eos_pricefeed::priceabc::write_series(
        sequence,
        key,
        &Series::new(Some(key.to_owned()), index, Column::Float(values)),
    )
}
