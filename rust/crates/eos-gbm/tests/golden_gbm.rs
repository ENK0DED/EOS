//! Replays the golden cases of scikit-learn's `HistGradientBoostingRegressor` as the
//! residual-load price forecast uses it (`parity/targets/gbm.py`).
//!
//! Every comparison is bit for bit: thresholds, every node of every tree and the
//! predictions. A NaN is compared as NaN without its sign and payload, by the rule of
//! `parity/README.md`; two recorded NaN thresholds (fits with infinite feature values) have
//! another sign bit in the port. The tolerance of 1e-9 that the plan allows for the
//! gradient boosting is not used. Exceptions are compared by class name and message.

use eos_gbm::binning::{self, BinMapper};
use eos_gbm::random::{self, RandomState};
use eos_gbm::{FitError, HistGradientBoostingRegressor, MonotonicConstraint, Params};
use eos_numeric::NdArray;
use eos_parity::{Array, Call, Case, Error, Exception, Report, Value};

/// Returns a one-dimensional float array as a recorded value.
fn floats(values: &[f64]) -> Value {
    Value::Array(Array::from_f64(&[values.len()], values))
}

/// Returns a one-dimensional int32 array of counts or positions as a recorded value.
fn ints<T: Copy + TryInto<i32>>(values: impl IntoIterator<Item = T>) -> Value {
    let values: Vec<i32> = values
        .into_iter()
        .map(|value| value.try_into().ok().expect("the value fits int32"))
        .collect();
    Value::Array(Array::from_i32(&[values.len()], &values))
}

/// Returns a one-dimensional bool array as a recorded value.
fn bools(values: impl IntoIterator<Item = bool>) -> Value {
    let values: Vec<bool> = values.into_iter().collect();
    Value::Array(Array::from_bool(&[values.len()], &values))
}

/// Returns the thresholds of each feature as a recorded list of arrays.
fn thresholds(bin_thresholds: &[Vec<f64>]) -> Value {
    Value::list(bin_thresholds.iter().map(|feature| floats(feature)))
}

/// Returns a feature matrix of a call.
///
/// The targets pass some matrices as views of a larger one (a selection of rows or
/// columns), which the case records as a strided layout. scikit-learn reads a feature
/// matrix element by element (sorting a column for the thresholds, binning, walking a
/// tree) and never reduces it, so the layout of the caller's array does not reach a
/// result: only the elements are taken here.
fn matrix(call: &Call, name: &str) -> Result<NdArray<f64>, Error> {
    call.arg(name)?.as_array()?.in_c_order().to_ndarray_f64()
}

/// Returns a failure of the port as the Python exception it stands for: the name of the
/// class and the message, which the comparison of the outcome checks against the case.
fn raised(name: &'static str, message: &impl std::fmt::Display) -> Exception {
    Exception::new(name, message.to_string())
}

/// Returns the bins of the reference, samples by features, from the columns of the port.
fn binned(samples: usize, columns: &[Vec<u8>]) -> Value {
    let features = columns.len();
    let mut binned = vec![0_u8; samples * features];
    for (feature, column) in columns.iter().enumerate() {
        for (sample, &bin) in column.iter().enumerate() {
            binned[sample * features + feature] = bin;
        }
    }
    Value::Array(Array::from_u8(&[samples, features], &binned))
}

#[test]
fn find_binning_thresholds() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("gbm/binning/find_binning_thresholds")?.calls {
        assert!(call.arg("sample_weight")?.is_null(), "{}", call.place());
        let actual = binning::find_binning_thresholds(
            &call.arg("col_data")?.to_f64s()?,
            call.arg("max_bins")?.as_usize()?,
        );
        report.add(call.compare_outcome(match &actual {
            Ok(found) => Ok(floats(found)),
            Err(error) => Err(raised(error.name(), error)),
        }));
    }
    report.finish();
    Ok(())
}

#[test]
fn find_binning_thresholds_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("gbm/binning/find_binning_thresholds_each")?.calls {
        let max_bins = call.arg("max_bins")?.as_usize()?;
        let mut actual = Vec::new();
        for column in call.arg("columns")?.as_list()? {
            let found = binning::find_binning_thresholds(&column.to_f64s()?, max_bins)
                .expect("no column of the sweep is empty");
            actual.push(floats(&found));
        }
        report.add(call.compare_result(Value::list(actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn bin_mapper() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("gbm/binning/bin_mapper_fit_transform")?.calls {
        let x = matrix(call, "X")?;
        let seed = u32::try_from(call.arg("random_seed")?.as_i64()?).expect("a seed of 32 bits");
        // `fit_transform`: the fit raises for an empty matrix.
        let mapper = match BinMapper::fit(&x, seed) {
            Ok(mapper) => mapper,
            Err(error) => {
                report.add(
                    call.compare_outcome::<Value, Exception>(Err(raised(error.name(), &error))),
                );
                continue;
            }
        };
        let columns = mapper.transform(&x).expect("the fitted matrix");
        let n_bins: Vec<i64> = mapper
            .n_bins_non_missing
            .iter()
            .map(|&n| i64::from(n))
            .collect();
        report.add(call.compare_result(Value::map([
            ("bin_thresholds", thresholds(&mapper.bin_thresholds)),
            ("n_bins_non_missing", Value::from(n_bins)),
            ("binned", binned(x.shape()[0], &columns)),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn bin_mapper_transform() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("gbm/binning/bin_mapper_transform")?.calls {
        let seed = u32::try_from(call.arg("random_seed")?.as_i64()?).expect("a seed of 32 bits");
        let mapper = BinMapper::fit(&matrix(call, "X")?, seed).expect("a matrix to fit");
        let x_transform = matrix(call, "X_transform")?;
        report.add(call.compare_outcome(match mapper.transform(&x_transform) {
            Ok(columns) => Ok(binned(x_transform.shape()[0], &columns)),
            Err(error) => Err(raised(error.name(), &error)),
        }));
    }
    report.finish();
    Ok(())
}

#[test]
fn random_seed() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("gbm/random/random_seed")?.calls {
        let random_state =
            u32::try_from(call.arg("random_state")?.as_i64()?).expect("a seed of 32 bits");
        report.add(call.compare_result(i64::from(random::random_seed(random_state))));
    }
    report.finish();
    Ok(())
}

/// Returns what the target's `choice` returns: the drawn rows and the next 32 random bits.
fn choice_outcome(seed: u32, population: usize, size: usize) -> Result<Value, Exception> {
    let mut random_state = RandomState::new(seed);
    match random_state.choice(population, size) {
        Ok(drawn) => {
            let drawn: Vec<i64> = drawn
                .into_iter()
                .map(|row| i64::try_from(row).expect("a row index"))
                .collect();
            Ok(Value::map([
                ("drawn", Value::from(drawn)),
                ("next_draw", Value::from(i64::from(random_state.next_u32()))),
            ]))
        }
        Err(error) => Err(raised(error.name(), &error)),
    }
}

#[test]
fn choice() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("gbm/random/choice")?.calls {
        let seed = u32::try_from(call.arg("seed")?.as_i64()?).expect("a seed of 32 bits");
        report.add(call.compare_outcome(choice_outcome(
            seed,
            call.arg("population")?.as_usize()?,
            call.arg("size")?.as_usize()?,
        )));
    }
    report.finish();
    Ok(())
}

#[test]
fn choice_above_2_63() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("gbm/random/choice_above_2_63")?.calls {
        let seed = u32::try_from(call.arg("seed")?.as_i64()?).expect("a seed of 32 bits");
        let population = (1_usize << 63) + call.arg("excess")?.as_usize()?;
        report.add(call.compare_outcome(choice_outcome(
            seed,
            population,
            call.arg("size")?.as_usize()?,
        )));
    }
    report.finish();
    Ok(())
}

/// Returns the recorded parameters of a fit.
fn params(call: &Call) -> Result<Params, Error> {
    let constraints = call.arg("monotonic_cst");
    let monotonic_cst = match constraints {
        // `fit_predict_with_level` has no constraints.
        Err(_) => None,
        Ok(value) if value.is_null() => None,
        Ok(value) => Some(
            value
                .as_list()?
                .iter()
                .map(|constraint| {
                    Ok(match constraint.as_i64()? {
                        0 => MonotonicConstraint::NoCst,
                        1 => MonotonicConstraint::Pos,
                        -1 => MonotonicConstraint::Neg,
                        other => panic!("{other} is not a monotonic constraint"),
                    })
                })
                .collect::<Result<Vec<_>, Error>>()?,
        ),
    };
    Ok(Params {
        max_iter: call.arg("max_iter")?.as_usize()?,
        learning_rate: call.arg("learning_rate")?.as_f64()?,
        max_leaf_nodes: call.arg("max_leaf_nodes")?.as_usize()?,
        min_samples_leaf: u32::try_from(call.arg("min_samples_leaf")?.as_usize()?)
            .expect("a count of 32 bits"),
        l2_regularization: call.arg("l2_regularization")?.as_f64()?,
        monotonic_cst,
        // The reference always passes `random_state=0`, `fit_predict_seeded` another one.
        random_state: match call.arg("random_state") {
            Err(_) => 0,
            Ok(value) => u32::try_from(value.as_i64()?).expect("a seed of 32 bits"),
        },
    })
}

/// Fits and predicts like `fit_predict` of the target and returns its result: the model
/// with all nodes, the predictions for the training rows and for the rows to predict.
fn fit_predict(
    x: &NdArray<f64>,
    y: &[f64],
    x_predict: &NdArray<f64>,
    params: &Params,
) -> Result<Value, FitError> {
    let model = HistGradientBoostingRegressor::fit(x, y, params)?;
    let nodes = || model.predictors.iter().flat_map(|tree| tree.nodes.iter());
    let train_prediction = model.predict(x)?;
    let prediction = model.predict(x_predict)?;
    Ok(Value::map([
        (
            "baseline_prediction",
            Value::from(model.baseline_prediction),
        ),
        (
            "bin_thresholds",
            thresholds(&model.bin_mapper.bin_thresholds),
        ),
        (
            "tree_sizes",
            ints(model.predictors.iter().map(|tree| tree.nodes.len())),
        ),
        (
            "value",
            floats(&nodes().map(|node| node.value).collect::<Vec<_>>()),
        ),
        ("count", ints(nodes().map(|node| node.count))),
        ("feature_idx", ints(nodes().map(|node| node.feature_idx))),
        (
            "num_threshold",
            floats(&nodes().map(|node| node.num_threshold).collect::<Vec<_>>()),
        ),
        (
            "missing_go_to_left",
            bools(nodes().map(|node| node.missing_go_to_left)),
        ),
        ("left", ints(nodes().map(|node| node.left))),
        ("right", ints(nodes().map(|node| node.right))),
        (
            "gain",
            floats(&nodes().map(|node| node.gain).collect::<Vec<_>>()),
        ),
        ("depth", ints(nodes().map(|node| node.depth))),
        ("is_leaf", bools(nodes().map(|node| node.is_leaf))),
        (
            "bin_threshold",
            Value::Array({
                let bins: Vec<u8> = nodes().map(|node| node.bin_threshold).collect();
                Array::from_u8(&[bins.len()], &bins)
            }),
        ),
        ("train_prediction", floats(&train_prediction)),
        ("prediction", floats(&prediction)),
    ]))
}

/// Replays a case of `fit_predict`.
fn replay_fit_predict(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        // Some calls predict on rows of the matrix they were fitted on. Fit and predict
        // only read their matrices, so sharing memory changes nothing as long as the
        // result is not part of it.
        for alias in call.aliases() {
            assert!(
                alias.paths.iter().all(|path| path.starts_with("args.X")),
                "{}: an alias beyond the feature matrices: {alias:?}",
                call.place()
            );
        }
        let actual = fit_predict(
            &matrix(call, "X")?,
            &call.arg("y")?.to_f64s()?,
            &matrix(call, "X_predict")?,
            &params(call)?,
        );
        report.add(call.compare_outcome(match &actual {
            Ok(result) => Ok(result.clone()),
            Err(error) => Err(raised(error.name(), error)),
        }));
    }
    report.finish();
    Ok(())
}

#[test]
fn regressor_branches() -> Result<(), Error> {
    replay_fit_predict("gbm/regressor/fit_predict/branches")
}

#[test]
fn regressor_sweep() -> Result<(), Error> {
    replay_fit_predict("gbm/regressor/fit_predict/sweep")
}

#[test]
fn regressor_subsample() -> Result<(), Error> {
    replay_fit_predict("gbm/regressor/fit_predict/subsample")
}

#[test]
fn regressor_random_state() -> Result<(), Error> {
    replay_fit_predict("gbm/regressor/fit_predict_seeded/random_state")
}

#[test]
fn regressor_curve() -> Result<(), Error> {
    replay_fit_predict("gbm/regressor/fit_predict/curve")
}

/// Returns `np.column_stack([features, level])`.
fn with_level(features: &NdArray<f64>, level: &[f64]) -> NdArray<f64> {
    let (samples, columns) = (features.shape()[0], features.shape()[1]);
    assert_eq!(samples, level.len(), "one level per row");
    let mut data = Vec::with_capacity(samples * (columns + 1));
    for (row, &level) in features.as_slice().chunks_exact(columns).zip(level) {
        data.extend_from_slice(row);
        data.push(level);
    }
    NdArray::from_vec(&[samples, columns + 1], data).expect("the data fits the shape")
}

#[test]
fn regressor_stage_a() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("gbm/regressor/fit_predict_with_level/stage_a")?.calls {
        let x = with_level(&matrix(call, "features")?, &call.arg("level")?.to_f64s()?);
        let x_predict = with_level(
            &matrix(call, "predict_features")?,
            &call.arg("predict_level")?.to_f64s()?,
        );
        let actual = fit_predict(&x, &call.arg("y")?.to_f64s()?, &x_predict, &params(call)?)
            .expect("the reference fitted the model");
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}
