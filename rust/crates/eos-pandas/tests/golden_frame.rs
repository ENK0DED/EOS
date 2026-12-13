//! Replays the golden cases of `pandas.DataFrame` (`parity/targets/pandasframe.py`), bit
//! for bit, with dtype, labels and names.

mod common;

use common::{flag, frame, frame_value, of_series, replay, scalar, series};
use eos_pandas::frame::{RowReduction, concat_axis1};
use eos_pandas::{Dtype, Error as PandasError, Scalar, Series};
use eos_parity::{Case, Error, Report};

#[test]
fn frame_reduce() -> Result<(), Error> {
    replay("pandas/frame/frame_reduce", |call| {
        let target = frame(call.arg("frame")?)?;
        let how = match call.arg("how")?.as_str()? {
            "sum" => RowReduction::Sum,
            "mean" => RowReduction::Mean,
            "max" => RowReduction::Max,
            "min" => RowReduction::Min,
            other => return Err(Error::Value(format!("how {other}"))),
        };
        let min_count = call.arg("min_count")?.as_usize()?;
        Ok(of_series(target.reduce_rows(
            how,
            flag(call, "skipna")?,
            min_count,
        )))
    })
}

#[test]
fn frame_all() -> Result<(), Error> {
    replay("pandas/frame/frame_all", |call| {
        Ok(of_series(frame(call.arg("frame")?)?.all_any_rows(true)))
    })
}

#[test]
fn frame_any() -> Result<(), Error> {
    replay("pandas/frame/frame_any", |call| {
        Ok(of_series(frame(call.arg("frame")?)?.all_any_rows(false)))
    })
}

#[test]
fn frame_isna() -> Result<(), Error> {
    replay("pandas/frame/frame_isna", |call| {
        Ok(Ok(frame_value(&frame(call.arg("frame")?)?.isna())))
    })
}

#[test]
fn frame_notna() -> Result<(), Error> {
    replay("pandas/frame/frame_notna", |call| {
        Ok(Ok(frame_value(&frame(call.arg("frame")?)?.notna())))
    })
}

#[test]
fn frame_column() -> Result<(), Error> {
    replay("pandas/frame/frame_column", |call| {
        let target = frame(call.arg("frame")?)?;
        Ok(of_series(target.column(&scalar(call.arg("label")?)?)))
    })
}

#[test]
fn frame_sort_values() -> Result<(), Error> {
    replay("pandas/frame/frame_sort_values", |call| {
        let target = frame(call.arg("frame")?)?;
        let by = scalar(call.arg("by")?)?;
        Ok(target
            .sort_values(&by, flag(call, "ascending")?)
            .map(|sorted| frame_value(&sorted)))
    })
}

#[test]
fn concat() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pandas/frame/concat")?.calls {
        let objs = call
            .arg("objs")?
            .as_list()?
            .iter()
            .map(series)
            .collect::<Result<Vec<_>, _>>()?;
        let inner = call.arg("join")?.as_str()? == "inner";
        // `objs * repeat`: the same Series again, so the same index objects.
        let repeat = call.arg("repeat")?.as_usize()?;
        let mut refs: Vec<&Series> = (0..repeat).flat_map(|_| objs.iter()).collect();
        // `copies`: a `copy()` of each Series follows, its index a view of one `_id`.
        let copies: Vec<Series> = if call.arg("copies")?.as_bool()? {
            refs.iter().map(|&s| s.clone()).collect()
        } else {
            Vec::new()
        };
        refs.extend(copies.iter());
        let outcome = concat_axis1(&refs, inner);
        let datetimes = objs
            .iter()
            .all(|s| matches!(s.index.dtype(), Dtype::Datetime64(_)));
        if datetimes
            && objs.iter().any(|s| {
                !matches!(
                    s.index.equals(&objs[0].index),
                    Scalar::Bool(true) | Scalar::NpBool(true)
                )
            })
        {
            assert!(
                matches!(outcome, Err(PandasError::NotPorted(_))),
                "{}: the port refuses DatetimeIndex that differ",
                call.label
            );
            call.skip("the union of DatetimeIndex keeps or infers the freq (offsets, part 2)");
            continue;
        }
        report.add(call.compare_outcome(outcome.map(|f| frame_value(&f))));
    }
    report.finish();
    Ok(())
}
