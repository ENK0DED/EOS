//! The plain forms of `parity/pandascodec.py`: golden values to `eos_pandas` types and
//! back.

#![allow(dead_code)]

use eos_pandas::frame::Block;
use eos_pandas::index::Labels;
use eos_pandas::{Column, DataFrame, Dtype, Error as PandasError, Index, Scalar, Series};
use eos_parity::{Array, Call, Case, DType, Error, Map, Report, Value};

/// Returns the entry `key` of a plain form.
pub fn entry<'a>(map: &'a Map, key: &str) -> Result<&'a Value, Error> {
    map.get(key)
        .ok_or_else(|| Error::Value(format!("missing entry {key}")))
}

/// Returns a Python or numpy scalar of a case.
pub fn scalar(value: &Value) -> Result<Scalar, Error> {
    Ok(match value {
        Value::Null => Scalar::None,
        Value::Bool(b) => Scalar::Bool(*b),
        Value::Int(i) => Scalar::Int(*i),
        Value::Float(x) => Scalar::Float(*x),
        Value::Str(s) => Scalar::Str(s.clone()),
        Value::NumpyScalar(a) => match a.dtype() {
            DType::F64 => Scalar::NpFloat64(value.as_np_f64()?),
            DType::I64 => Scalar::NpInt64(value.as_np_i64()?),
            DType::Bool => Scalar::NpBool(value.as_np_bool()?),
            other => return Err(Error::Value(format!("numpy scalar of {other:?}"))),
        },
        other => return Err(Error::Value(format!("no scalar: {}", other.describe()))),
    })
}

/// Returns the value of a scalar as a case holds it.
pub fn scalar_value(s: &Scalar) -> Value {
    match s {
        Scalar::None => Value::Null,
        Scalar::Bool(b) => Value::Bool(*b),
        Scalar::Int(i) => Value::Int(*i),
        Scalar::Float(x) => Value::Float(*x),
        Scalar::Str(t) => Value::Str(t.clone()),
        Scalar::NpBool(b) => Value::np_bool(*b),
        Scalar::NpInt64(i) => Value::np_i64(*i),
        Scalar::NpFloat64(x) => Value::np_f64(*x),
    }
}

/// Returns the column of a plain form (`dtype` and `values`).
pub fn column(map: &Map) -> Result<Column, Error> {
    let name = entry(map, "dtype")?.as_str()?;
    let dtype = Dtype::from_name(name).ok_or_else(|| Error::Value(format!("dtype {name}")))?;
    let values = entry(map, "values")?;
    Ok(match dtype {
        Dtype::Float64 => Column::Float64(values.as_array()?.to_f64()?),
        Dtype::Int64 => Column::Int64(values.as_array()?.to_i64()?),
        Dtype::Bool => Column::Bool(values.as_array()?.to_bool()?),
        Dtype::Datetime64(unit) => Column::Datetime64(unit, values.as_array()?.to_i64()?),
        Dtype::Timedelta64(unit) => Column::Timedelta64(unit, values.as_array()?.to_i64()?),
        Dtype::Object => Column::Object(
            values
                .as_list()?
                .iter()
                .map(scalar)
                .collect::<Result<_, _>>()?,
        ),
        Dtype::Str => Column::Str(
            values
                .as_list()?
                .iter()
                .map(|v| match v {
                    Value::Null => Ok(None),
                    other => other.as_str().map(|s| Some(s.to_owned())),
                })
                .collect::<Result<_, _>>()?,
        ),
    })
}

/// Returns the entries `dtype` and `values` of a column.
pub fn column_entries(column: &Column) -> Vec<(&'static str, Value)> {
    let values = match column {
        Column::Float64(v) => Value::from(v.as_slice()),
        Column::Int64(v) | Column::Datetime64(_, v) | Column::Timedelta64(_, v) => {
            Value::from(v.as_slice())
        }
        Column::Bool(v) => Value::Array(Array::from_bool(&[v.len()], v)),
        Column::Object(v) => Value::List(v.iter().map(scalar_value).collect()),
        Column::Str(v) => Value::List(
            v.iter()
                .map(|s| s.as_ref().map_or(Value::Null, |s| Value::Str(s.clone())))
                .collect(),
        ),
    };
    vec![
        ("dtype", Value::Str(column.dtype().name())),
        ("values", values),
    ]
}

/// Returns the Index of a plain form.
pub fn index(value: &Value) -> Result<Index, Error> {
    let map = value.as_map()?;
    let name = scalar(entry(map, "name")?)?;
    match entry(map, "class")?.as_str()? {
        "RangeIndex" => Index::range(
            entry(map, "start")?.as_i64()?,
            entry(map, "stop")?.as_i64()?,
            entry(map, "step")?.as_i64()?,
            name,
        )
        .map_err(|e| Error::Value(e.to_string())),
        "Index" => Ok(Index::new(column(map)?, name)),
        "DatetimeIndex" => {
            let mut index = Index::new(column(map)?, name);
            index.freq = match entry(map, "freq")? {
                Value::Null => None,
                other => Some(other.as_str()?.to_owned()),
            };
            Ok(index)
        }
        other => Err(Error::Value(format!("index class {other}"))),
    }
}

/// Returns the plain form of an Index.
pub fn index_value(index: &Index) -> Value {
    let mut entries: Vec<(&str, Value)> = vec![
        ("class", Value::Str(index.class_name().to_owned())),
        ("name", scalar_value(&index.name)),
    ];
    match &index.labels {
        Labels::Range { start, stop, step } => {
            entries.push(("start", Value::Int(*start)));
            entries.push(("stop", Value::Int(*stop)));
            entries.push(("step", Value::Int(*step)));
        }
        Labels::Values(column) => {
            if matches!(column, Column::Datetime64(..)) {
                entries.push((
                    "freq",
                    index
                        .freq
                        .as_ref()
                        .map_or(Value::Null, |f| Value::Str(f.clone())),
                ));
            }
            entries.extend(column_entries(column));
        }
    }
    Value::map(entries)
}

/// Returns the Series of a plain form.
pub fn series(value: &Value) -> Result<Series, Error> {
    let map = value.as_map()?;
    if entry(map, "class")?.as_str()? != "Series" {
        return Err(Error::Value("not a Series".to_owned()));
    }
    Ok(Series {
        values: column(map)?,
        index: index(entry(map, "index")?)?,
        name: scalar(entry(map, "name")?)?,
        stride: match map.get("stride") {
            None => 1,
            Some(step) => isize::try_from(step.as_i64()?)
                .map_err(|_| Error::Value("a stride past isize".to_owned()))?,
        },
    })
}

/// Returns the plain form of a Series.
pub fn series_value(s: &Series) -> Value {
    let mut entries: Vec<(&str, Value)> = vec![
        ("class", Value::Str("Series".to_owned())),
        ("name", scalar_value(&s.name)),
        ("index", index_value(&s.index)),
    ];
    entries.extend(column_entries(&s.values));
    // The codec writes the step of a view of numpy values of two or more.
    let numpy = matches!(
        s.values.dtype(),
        Dtype::Float64 | Dtype::Int64 | Dtype::Bool
    );
    if numpy && s.len() > 1 && s.stride != 1 {
        entries.push((
            "stride",
            Value::Int(i64::try_from(s.stride).unwrap_or(i64::MAX)),
        ));
    }
    Value::map(entries)
}

/// Returns the DataFrame of a plain form, with its blocks.
pub fn frame(value: &Value) -> Result<DataFrame, Error> {
    let map = value.as_map()?;
    let data = entry(map, "data")?
        .as_list()?
        .iter()
        .map(|c| column(c.as_map()?))
        .collect::<Result<Vec<_>, _>>()?;
    let mut blocks = Vec::new();
    for block in entry(map, "blocks")?.as_list()? {
        let block = block.as_map()?;
        let columns = entry(block, "columns")?
            .as_list()?
            .iter()
            .map(Value::as_usize)
            .collect::<Result<Vec<_>, _>>()?;
        let strides = match entry(block, "strides")? {
            Value::Null => [0, 0],
            strides => match strides.as_list()? {
                [a, b] => [a.as_i64()?, b.as_i64()?].map(|s| isize::try_from(s).unwrap_or(0)),
                _ => return Err(Error::Value("two strides".to_owned())),
            },
        };
        blocks.push(Block { columns, strides });
    }
    DataFrame::from_blocks(
        index(entry(map, "index")?)?,
        index(entry(map, "columns")?)?,
        data,
        blocks,
    )
    .map_err(|e| Error::Value(e.to_string()))
}

/// Returns the strides of a block as `parity/pandascodec.py` writes them: 0 for an axis
/// of one element, all 0 for an empty block, `None` for a column of `str`.
fn block_strides(frame: &DataFrame, block: &Block) -> Value {
    let first = block.columns.first().and_then(|&c| frame.data().get(c));
    if first.is_some_and(|c| c.dtype() == Dtype::Str) {
        return Value::Null;
    }
    let shape = [block.columns.len(), frame.index().len()];
    let strides = if shape.contains(&0) {
        [0, 0]
    } else {
        [0, 1].map(|axis| {
            if shape[axis] == 1 {
                0
            } else {
                block.strides[axis]
            }
        })
    };
    Value::List(strides.iter().map(|&s| Value::Int(s as i64)).collect())
}

/// Returns the plain form of a DataFrame.
pub fn frame_value(frame: &DataFrame) -> Value {
    let blocks = frame
        .blocks()
        .iter()
        .map(|block| {
            Value::map([
                (
                    "columns",
                    Value::List(
                        block
                            .columns
                            .iter()
                            .map(|&c| Value::Int(c as i64))
                            .collect(),
                    ),
                ),
                ("strides", block_strides(frame, block)),
            ])
        })
        .collect();
    Value::map([
        ("class", Value::Str("DataFrame".to_owned())),
        ("index", index_value(frame.index())),
        ("columns", index_value(frame.columns())),
        (
            "data",
            Value::List(
                frame
                    .data()
                    .iter()
                    .map(|c| Value::map(column_entries(c)))
                    .collect(),
            ),
        ),
        ("blocks", Value::List(blocks)),
    ])
}

/// Returns whether a value is the plain form of a Series.
pub fn is_series(value: &Value) -> bool {
    matches!(value, Value::Map(m) if m.get("class").is_some_and(|c| matches!(c, Value::Str(s) if s == "Series")))
}

/// Returns whether a value is the plain form of an Index.
pub fn is_index(value: &Value) -> bool {
    matches!(value, Value::Map(m) if m.get("class").is_some_and(|c| matches!(c, Value::Str(s) if s.ends_with("Index"))))
}

/// Returns an Index of labels of a list as pandas infers it (`ensure_index(list)`).
pub fn index_of_list(value: &Value) -> Result<Index, Error> {
    let labels = value
        .as_list()?
        .iter()
        .map(scalar)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Index::new(
        eos_pandas::series::infer_column(labels),
        Scalar::None,
    ))
}

/// The outcome of one replayed call.
pub type Outcome = Result<Value, PandasError>;

/// Replays every call of a case with `run` and compares the outcome.
pub fn replay(name: &str, run: impl Fn(&Call) -> Result<Outcome, Error>) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let outcome = run(call)?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

/// Returns a bool argument.
pub fn flag(call: &Call, name: &str) -> Result<bool, Error> {
    call.arg(name)?.as_bool()
}

/// Returns an optional scalar argument (`None` for Python `None`).
pub fn optional(call: &Call, name: &str) -> Result<Option<Scalar>, Error> {
    Ok(match scalar(call.arg(name)?)? {
        Scalar::None => None,
        other => Some(other),
    })
}

/// Returns a scalar result as a case value.
pub fn of_scalar(result: Result<Scalar, PandasError>) -> Outcome {
    result.map(|s| scalar_value(&s))
}

/// Returns a Series result as a case value.
pub fn of_series(result: Result<Series, PandasError>) -> Outcome {
    result.map(|s| series_value(&s))
}
