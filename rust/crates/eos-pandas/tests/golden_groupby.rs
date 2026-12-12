//! Replays the golden cases of `Series.groupby` and `Series.rolling`
//! (`parity/targets/pandasgroupby.py`), bit for bit, with dtype, labels and names.

mod common;

use common::{is_series, of_series, replay, series};
use eos_pandas::groupby::{Aggregation, aggregate, transform_mean};
use eos_pandas::{Column, Scalar, rolling};
use eos_parity::{DType, Error, Value};

/// Returns the keys of a groupby: a Series (its values and name) or an array.
fn keys(value: &Value) -> Result<(Column, Scalar), Error> {
    if is_series(value) {
        let keys = series(value)?;
        return Ok((keys.values, keys.name));
    }
    let array = value.as_array()?;
    let column = match array.dtype() {
        DType::I64 => Column::Int64(array.to_i64()?),
        DType::F64 => Column::Float64(array.to_f64()?),
        DType::Bool => Column::Bool(array.to_bool()?),
        other => return Err(Error::Value(format!("keys of {other:?}"))),
    };
    Ok((column, Scalar::None))
}

#[test]
fn groupby_aggregate() -> Result<(), Error> {
    replay("pandas/groupby/groupby_aggregate", |call| {
        let values = series(call.arg("series")?)?;
        let (keys, name) = keys(call.arg("keys")?)?;
        let how = match call.arg("how")?.as_str()? {
            "sum" => Aggregation::Sum,
            "mean" => Aggregation::Mean,
            "count" => Aggregation::Count,
            "size" => Aggregation::Size,
            other => return Err(Error::Value(format!("how {other}"))),
        };
        Ok(of_series(aggregate(&values, &keys, name, how)))
    })
}

#[test]
fn groupby_transform() -> Result<(), Error> {
    replay("pandas/groupby/groupby_transform", |call| {
        let values = series(call.arg("series")?)?;
        let (keys, _) = keys(call.arg("keys")?)?;
        Ok(of_series(transform_mean(&values, &keys)))
    })
}

#[test]
fn rolling_quantile() -> Result<(), Error> {
    replay("pandas/groupby/rolling_quantile", |call| {
        let values = series(call.arg("series")?)?;
        let window = call.arg("window")?.as_usize()?;
        let min_periods = match call.arg("min_periods")? {
            Value::Null => None,
            other => Some(other.as_usize()?),
        };
        let q = call.arg("q")?.as_f64()?;
        Ok(of_series(rolling::quantile(
            &values,
            window,
            min_periods,
            q,
        )))
    })
}
