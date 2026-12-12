//! Replays the golden cases of `pandas.Series` (`parity/targets/pandasseries.py`), bit
//! for bit, with dtype, labels and names.

mod common;

use common::{
    index, index_of_list, is_index, is_series, scalar, scalar_value, series, series_value,
};
use eos_pandas::missing::InterpolateMethod;
use eos_pandas::series::{BinaryOp, FillMethod, Keep, Located, Operand, WhereOther, infer_column};
use eos_pandas::{Column, Dtype, Error as PandasError, Scalar, Series, nanops};
use eos_parity::{Array, Call, Case, Error, Report, Value};

/// The outcome of one replayed call.
type Outcome = Result<Value, PandasError>;

/// Replays every call of a case with `run` and compares the outcome.
fn replay(name: &str, run: impl Fn(&Call) -> Result<Outcome, Error>) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let outcome = run(call)?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// Returns a bool argument.
fn flag(call: &Call, name: &str) -> Result<bool, Error> {
    call.arg(name)?.as_bool()
}

/// Returns an optional scalar argument (`None` for Python `None`).
fn optional(call: &Call, name: &str) -> Result<Option<Scalar>, Error> {
    Ok(match scalar(call.arg(name)?)? {
        Scalar::None => None,
        other => Some(other),
    })
}

/// Returns a scalar result as a case value.
fn of_scalar(result: Result<Scalar, PandasError>) -> Outcome {
    result.map(|s| scalar_value(&s))
}

/// Returns a Series result as a case value.
fn of_series(result: Result<Series, PandasError>) -> Outcome {
    result.map(|s| series_value(&s))
}

/// The keep argument of `duplicated`.
fn keep(call: &Call) -> Result<Keep, Error> {
    Ok(match call.arg("keep")? {
        Value::Bool(false) => Keep::None,
        Value::Str(s) if s == "first" => Keep::First,
        Value::Str(s) if s == "last" => Keep::Last,
        other => return Err(Error::Value(format!("keep {}", other.describe()))),
    })
}

#[test]
fn series_sum() -> Result<(), Error> {
    replay("pandas/series/series_sum", |call| {
        let s = series(call.arg("series")?)?;
        let min_count = call.arg("min_count")?.as_usize()?;
        Ok(of_scalar(s.sum(flag(call, "skipna")?, min_count)))
    })
}

#[test]
fn series_mean() -> Result<(), Error> {
    replay("pandas/series/series_mean", |call| {
        Ok(of_scalar(
            series(call.arg("series")?)?.mean(flag(call, "skipna")?),
        ))
    })
}

#[test]
fn series_median() -> Result<(), Error> {
    replay("pandas/series/series_median", |call| {
        let s = series(call.arg("series")?)?;
        Ok(of_scalar(nanops::median(&s.values, flag(call, "skipna")?)))
    })
}

#[test]
fn series_quantile() -> Result<(), Error> {
    replay("pandas/series/series_quantile", |call| {
        let s = series(call.arg("series")?)?;
        Ok(of_scalar(nanops::quantile(
            &s.values,
            call.arg("q")?.as_f64()?,
        )))
    })
}

#[test]
fn series_var() -> Result<(), Error> {
    replay("pandas/series/series_var", |call| {
        let s = series(call.arg("series")?)?;
        let ddof = call.arg("ddof")?.as_usize()?;
        Ok(of_scalar(nanops::var(
            &s.values,
            ddof,
            flag(call, "skipna")?,
        )))
    })
}

#[test]
fn series_std() -> Result<(), Error> {
    replay("pandas/series/series_std", |call| {
        let s = series(call.arg("series")?)?;
        let ddof = call.arg("ddof")?.as_usize()?;
        Ok(of_scalar(nanops::std(
            &s.values,
            ddof,
            flag(call, "skipna")?,
        )))
    })
}

#[test]
fn series_max() -> Result<(), Error> {
    replay("pandas/series/series_max", |call| {
        Ok(of_scalar(
            series(call.arg("series")?)?.max(flag(call, "skipna")?),
        ))
    })
}

#[test]
fn series_min() -> Result<(), Error> {
    replay("pandas/series/series_min", |call| {
        Ok(of_scalar(
            series(call.arg("series")?)?.min(flag(call, "skipna")?),
        ))
    })
}

#[test]
fn series_count() -> Result<(), Error> {
    replay("pandas/series/series_count", |call| {
        Ok(Ok(scalar_value(&nanops::count(
            &series(call.arg("series")?)?.values,
        ))))
    })
}

#[test]
fn series_nunique() -> Result<(), Error> {
    replay("pandas/series/series_nunique", |call| {
        Ok(Ok(scalar_value(
            &series(call.arg("series")?)?.nunique(flag(call, "dropna")?),
        )))
    })
}

#[test]
fn series_all() -> Result<(), Error> {
    replay("pandas/series/series_all", |call| {
        let s = series(call.arg("series")?)?;
        Ok(of_scalar(nanops::all_any(
            &s.values,
            true,
            flag(call, "skipna")?,
        )))
    })
}

#[test]
fn series_any() -> Result<(), Error> {
    replay("pandas/series/series_any", |call| {
        let s = series(call.arg("series")?)?;
        Ok(of_scalar(nanops::all_any(
            &s.values,
            false,
            flag(call, "skipna")?,
        )))
    })
}

#[test]
fn series_new() -> Result<(), Error> {
    replay("pandas/series/series_new", |call| {
        let data: Vec<Scalar> = call
            .arg("data")?
            .as_list()?
            .iter()
            .map(scalar)
            .collect::<Result<_, _>>()?;
        let mut values = infer_column(data);
        if let Value::Str(dtype) = call.arg("dtype")? {
            let target = Dtype::from_name(dtype).ok_or_else(|| Error::Value(dtype.clone()))?;
            values = Series::new(values, None, Scalar::None)
                .and_then(|s| s.astype(target))
                .map(|s| s.values)
                .map_err(|e| Error::Value(e.to_string()))?;
        }
        let index = match call.arg("index")? {
            Value::Null => None,
            Value::Array(a) => Some(eos_pandas::Index::new(
                Column::Int64(a.to_i64()?),
                Scalar::None,
            )),
            other => return Err(Error::Value(format!("index {}", other.describe()))),
        };
        let name = scalar(call.arg("name")?)?;
        Ok(of_series(Series::new(values, index, name)))
    })
}

#[test]
fn series_loc() -> Result<(), Error> {
    replay("pandas/series/series_loc", |call| {
        let s = series(call.arg("series")?)?;
        let key = call.arg("key")?;
        Ok(match key {
            Value::List(_) => {
                let labels = index_of_list(key)?;
                let list: Vec<Scalar> = key
                    .as_list()?
                    .iter()
                    .map(scalar)
                    .collect::<Result<_, _>>()?;
                of_series(s.loc_list(&list, labels.dtype()))
            }
            _ => s.loc(&scalar(key)?).map(|located| match located {
                Located::Value(v) => scalar_value(&v),
                Located::Series(s) => series_value(&s),
            }),
        })
    })
}

#[test]
fn series_iloc() -> Result<(), Error> {
    replay("pandas/series/series_iloc", |call| {
        let s = series(call.arg("series")?)?;
        let key = call.arg("key")?;
        Ok(match key {
            Value::Int(i) => of_scalar(s.iloc(*i)),
            Value::List(items) => {
                let positions: Vec<i64> =
                    items.iter().map(Value::as_i64).collect::<Result<_, _>>()?;
                of_series(s.iloc_take(&positions))
            }
            Value::Map(m) => {
                let bounds = common::entry(m, "slice")?.as_list()?;
                let bound = |v: &Value| -> Result<Option<i64>, Error> {
                    if v.is_null() {
                        Ok(None)
                    } else {
                        v.as_i64().map(Some)
                    }
                };
                of_series(s.iloc_slice(bound(&bounds[0])?, bound(&bounds[1])?, bound(&bounds[2])?))
            }
            other => return Err(Error::Value(format!("key {}", other.describe()))),
        })
    })
}

#[test]
fn series_filter() -> Result<(), Error> {
    replay("pandas/series/series_filter", |call| {
        let s = series(call.arg("series")?)?;
        let mask = call.arg("mask")?;
        Ok(if is_series(mask) {
            of_series(s.filter_series(&series(mask)?))
        } else {
            of_series(s.filter(&mask.as_array()?.to_bool()?))
        })
    })
}

#[test]
fn series_reindex() -> Result<(), Error> {
    replay("pandas/series/series_reindex", |call| {
        let s = series(call.arg("series")?)?;
        let labels = call.arg("labels")?;
        let (target, is_list) = if is_index(labels) {
            (index(labels)?, false)
        } else {
            (index_of_list(labels)?, true)
        };
        let fill = optional(call, "fill_value")?;
        let method = match call.arg("method")? {
            Value::Null => None,
            Value::Str(m) if m == "bfill" => Some(FillMethod::Backward),
            Value::Str(m) if m == "ffill" => Some(FillMethod::Forward),
            other => return Err(Error::Value(format!("method {}", other.describe()))),
        };
        Ok(of_series(s.reindex(
            &target,
            is_list,
            fill.as_ref(),
            method,
        )))
    })
}

#[test]
fn series_binary() -> Result<(), Error> {
    replay("pandas/series/series_binary", |call| {
        let left = series(call.arg("left")?)?;
        let op = call.arg("op")?.as_str()?;
        let op = BinaryOp::from_symbol(op).ok_or_else(|| Error::Value(op.to_owned()))?;
        let right = call.arg("right")?;
        // `s + s`: both operands are one object; the port reads both and changes neither.
        let one_object = call
            .aliases()
            .before
            .iter()
            .any(|alias| alias.paths().len() > 1);
        let right = if one_object {
            Operand::Series(left.clone())
        } else if is_series(right) {
            Operand::Series(series(right)?)
        } else {
            Operand::Scalar(scalar(right)?)
        };
        Ok(of_series(left.binary(op, &right)))
    })
}

#[test]
fn series_where() -> Result<(), Error> {
    replay("pandas/series/series_where", |call| {
        let s = series(call.arg("series")?)?;
        let cond = call.arg("cond")?;
        let cond = if is_series(cond) {
            match series(cond)?.values {
                Column::Bool(v) => v,
                _ => return Err(Error::Value("condition".to_owned())),
            }
        } else {
            cond.as_array()?.to_bool()?
        };
        let other = call.arg("other")?;
        let other = if other.is_null() {
            WhereOther::Scalar(Scalar::Float(f64::NAN))
        } else if is_series(other) {
            WhereOther::Values(series(other)?.values)
        } else {
            WhereOther::Scalar(scalar(other)?)
        };
        Ok(of_series(s.where_(&cond, &other)))
    })
}

#[test]
fn series_clip() -> Result<(), Error> {
    replay("pandas/series/series_clip", |call| {
        let s = series(call.arg("series")?)?;
        let lower = optional(call, "lower")?;
        let upper = optional(call, "upper")?;
        Ok(of_series(s.clip(lower.as_ref(), upper.as_ref())))
    })
}

#[test]
fn series_abs() -> Result<(), Error> {
    replay("pandas/series/series_abs", |call| {
        Ok(of_series(series(call.arg("series")?)?.abs()))
    })
}

#[test]
fn series_isna() -> Result<(), Error> {
    replay("pandas/series/series_isna", |call| {
        Ok(Ok(series_value(&series(call.arg("series")?)?.isna())))
    })
}

#[test]
fn series_notna() -> Result<(), Error> {
    replay("pandas/series/series_notna", |call| {
        Ok(Ok(series_value(&series(call.arg("series")?)?.notna())))
    })
}

#[test]
fn series_ffill() -> Result<(), Error> {
    replay("pandas/series/series_ffill", |call| {
        Ok(Ok(series_value(&series(call.arg("series")?)?.ffill())))
    })
}

#[test]
fn series_bfill() -> Result<(), Error> {
    replay("pandas/series/series_bfill", |call| {
        Ok(Ok(series_value(&series(call.arg("series")?)?.bfill())))
    })
}

#[test]
fn series_dropna() -> Result<(), Error> {
    replay("pandas/series/series_dropna", |call| {
        Ok(Ok(series_value(&series(call.arg("series")?)?.dropna())))
    })
}

#[test]
fn series_fillna() -> Result<(), Error> {
    replay("pandas/series/series_fillna", |call| {
        let s = series(call.arg("series")?)?;
        Ok(of_series(s.fillna(&scalar(call.arg("value")?)?)))
    })
}

#[test]
fn series_interpolate() -> Result<(), Error> {
    replay("pandas/series/series_interpolate", |call| {
        let s = series(call.arg("series")?)?;
        let method = match call.arg("method")?.as_str()? {
            "time" => InterpolateMethod::Time,
            "linear" => InterpolateMethod::Linear,
            other => return Err(Error::Value(other.to_owned())),
        };
        Ok(of_series(s.interpolate(method)))
    })
}

#[test]
fn series_diff() -> Result<(), Error> {
    replay("pandas/series/series_diff", |call| {
        let s = series(call.arg("series")?)?;
        Ok(of_series(s.diff(call.arg("periods")?.as_i64()?)))
    })
}

#[test]
fn series_shift() -> Result<(), Error> {
    replay("pandas/series/series_shift", |call| {
        let s = series(call.arg("series")?)?;
        Ok(Ok(series_value(&s.shift(call.arg("periods")?.as_i64()?))))
    })
}

#[test]
fn series_astype() -> Result<(), Error> {
    replay("pandas/series/series_astype", |call| {
        let s = series(call.arg("series")?)?;
        let dtype = match call.arg("dtype")?.as_str()? {
            "float" => Dtype::Float64,
            "int" => Dtype::Int64,
            "bool" => Dtype::Bool,
            "object" => Dtype::Object,
            other => return Err(Error::Value(other.to_owned())),
        };
        Ok(of_series(s.astype(dtype)))
    })
}

#[test]
fn series_sort_index() -> Result<(), Error> {
    replay("pandas/series/series_sort_index", |call| {
        let s = series(call.arg("series")?)?;
        Ok(of_series(s.sort_index(flag(call, "ascending")?)))
    })
}

#[test]
fn series_sort_values() -> Result<(), Error> {
    replay("pandas/series/series_sort_values", |call| {
        let s = series(call.arg("series")?)?;
        Ok(of_series(s.sort_values(flag(call, "ascending")?)))
    })
}

#[test]
fn series_duplicated() -> Result<(), Error> {
    replay("pandas/series/series_duplicated", |call| {
        Ok(Ok(series_value(
            &series(call.arg("series")?)?.duplicated(keep(call)?),
        )))
    })
}

#[test]
fn series_drop_duplicates() -> Result<(), Error> {
    replay("pandas/series/series_drop_duplicates", |call| {
        Ok(Ok(series_value(
            &series(call.arg("series")?)?.drop_duplicates(keep(call)?),
        )))
    })
}

#[test]
fn index_duplicated() -> Result<(), Error> {
    replay("pandas/series/index_duplicated", |call| {
        let labels = index(call.arg("index")?)?.column();
        let marks = eos_pandas::series::duplicated(&labels, keep(call)?);
        Ok(Ok(Value::Array(Array::from_bool(&[marks.len()], &marks))))
    })
}

#[test]
fn series_isin() -> Result<(), Error> {
    replay("pandas/series/series_isin", |call| {
        let s = series(call.arg("series")?)?;
        let values: Vec<Scalar> = call
            .arg("values")?
            .as_list()?
            .iter()
            .map(scalar)
            .collect::<Result<_, _>>()?;
        Ok(Ok(series_value(&s.isin(&values))))
    })
}

#[test]
fn series_to_numpy() -> Result<(), Error> {
    replay("pandas/series/series_to_numpy", |call| {
        let s = series(call.arg("series")?)?;
        let as_float = !call.arg("dtype")?.is_null();
        // Without a dtype pandas 3 returns a read-only view of the values (copy-on-write).
        let view = |value: Value| match value {
            Value::Array(array) => Value::Array(array.read_only()),
            other => other,
        };
        Ok(Ok(match (&s.values, as_float) {
            (_, true) => Value::from(s.to_f64().map_err(|e| Error::Value(e.to_string()))?),
            (Column::Float64(v), false) => view(Value::from(v.as_slice())),
            (Column::Int64(v), false) => view(Value::from(v.as_slice())),
            (Column::Bool(v), false) => view(Value::Array(Array::from_bool(&[v.len()], v))),
            _ => return Err(Error::Value("to_numpy of other dtypes".to_owned())),
        }))
    })
}

#[test]
fn series_to_dict() -> Result<(), Error> {
    replay("pandas/series/series_to_dict", |call| {
        let s = series(call.arg("series")?)?;
        Ok(s.to_dict().map(|pairs| {
            Value::List(
                pairs
                    .iter()
                    .map(|(k, v)| Value::List(vec![scalar_value(k), scalar_value(v)]))
                    .collect(),
            )
        }))
    })
}
