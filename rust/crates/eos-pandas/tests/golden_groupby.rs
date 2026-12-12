//! Replays the golden cases of `Series.groupby` and `Series.rolling`
//! (`parity/targets/pandasgroupby.py`), bit for bit, with dtype, labels and names.

mod common;

use common::{frame, frame_value, is_series, of_series, replay, scalar, series};
use eos_pandas::groupby::{
    Aggregation, Grouper, aggregate, aggregate_frame, cumcount, named_aggregate, size_frame,
    transform_mean,
};
use eos_pandas::{Column, Scalar, rolling};
use eos_parity::{DType, Error, Value};

/// Returns the keys of a groupby: a Series (aligned on labels), an array, or `None` for
/// `level=0`.
fn keys(value: &Value) -> Result<Grouper, Error> {
    if is_series(value) {
        return Ok(Grouper::Series(series(value)?));
    }
    if matches!(value, Value::Null) {
        return Ok(Grouper::Level);
    }
    let array = value.as_array()?;
    let column = match array.dtype() {
        DType::I64 => Column::Int64(array.to_i64()?),
        DType::F64 => Column::Float64(array.to_f64()?),
        DType::Bool => Column::Bool(array.to_bool()?),
        other => return Err(Error::Value(format!("keys of {other:?}"))),
    };
    Ok(Grouper::Array(column, Scalar::None))
}

/// Returns the aggregation of its name.
fn how(name: &str) -> Result<Aggregation, Error> {
    Ok(match name {
        "sum" => Aggregation::Sum,
        "mean" => Aggregation::Mean,
        "count" => Aggregation::Count,
        "size" => Aggregation::Size,
        "max" => Aggregation::Max,
        "min" => Aggregation::Min,
        other => return Err(Error::Value(format!("how {other}"))),
    })
}

#[test]
fn groupby_aggregate() -> Result<(), Error> {
    replay("pandas/groupby/groupby_aggregate", |call| {
        let values = series(call.arg("series")?)?;
        let grouper = keys(call.arg("keys")?)?;
        Ok(of_series(aggregate(
            &values,
            &grouper,
            how(call.arg("how")?.as_str()?)?,
        )))
    })
}

#[test]
fn groupby_frame() -> Result<(), Error> {
    replay("pandas/groupby/groupby_frame", |call| {
        let target = frame(call.arg("frame")?)?;
        let keys_value = call.arg("keys")?;
        let grouper = match keys_value {
            // A column label: pandas groups by that column.
            Value::Str(_) => Grouper::Series(
                target
                    .column(&scalar(keys_value)?)
                    .map_err(|e| Error::Value(e.to_string()))?,
            ),
            other => keys(other)?,
        };
        let how = how(call.arg("how")?.as_str()?)?;
        if how == Aggregation::Size {
            return Ok(of_series(size_frame(&target, &grouper)));
        }
        Ok(aggregate_frame(&target, &grouper, how).map(|f| frame_value(&f)))
    })
}

#[test]
fn groupby_named() -> Result<(), Error> {
    replay("pandas/groupby/groupby_named", |call| {
        let target = frame(call.arg("frame")?)?;
        let key = scalar(call.arg("key")?)?;
        let grouper = Grouper::Series(
            target
                .column(&key)
                .map_err(|e| Error::Value(e.to_string()))?,
        );
        let mut named = Vec::new();
        for (name, spec) in call.arg("aggregations")?.as_map()?.iter() {
            let [column, function] = spec.as_list()? else {
                return Err(Error::Value("an aggregation of two".to_owned()));
            };
            named.push((
                Scalar::Str(name.clone()),
                scalar(column)?,
                how(function.as_str()?)?,
            ));
        }
        Ok(named_aggregate(&target, &grouper, &named).map(|f| frame_value(&f)))
    })
}

#[test]
fn groupby_cumcount() -> Result<(), Error> {
    replay("pandas/groupby/groupby_cumcount", |call| {
        let target = frame(call.arg("frame")?)?;
        let mut columns = Vec::new();
        for key in call.arg("keys")?.as_list()? {
            match target.column(&scalar(key)?) {
                Ok(column) => columns.push(column.values),
                Err(error) => return Ok(Err(error)),
            }
        }
        Ok(of_series(cumcount(target.index(), &columns)))
    })
}

#[test]
fn groupby_transform() -> Result<(), Error> {
    replay("pandas/groupby/groupby_transform", |call| {
        let values = series(call.arg("series")?)?;
        let grouper = keys(call.arg("keys")?)?;
        Ok(of_series(transform_mean(&values, &grouper)))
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
