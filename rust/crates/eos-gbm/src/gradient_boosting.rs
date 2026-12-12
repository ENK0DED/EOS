//! The regressor: fit of the boosted trees and prediction.
//!
//! Port of `sklearn/ensemble/_hist_gradient_boosting/gradient_boosting.py`
//! (`BaseHistGradientBoosting.fit`, `_raw_predict`, `HistGradientBoostingRegressor.predict`)
//! for the configurations of
//! `akkudoktoreos/prediction/elecpriceresidualloadcore.py` (`GBM_PARAMS` in `_gbm`,
//! `CURVE_PARAMS` with `monotonic_cst` in `PriceCurve.curve`): squared error, no sample
//! weights, no early stopping, continuous features, 255 bins, no depth limit.

use eos_numeric::NdArray;

use crate::binning::{BinMapper, MISSING_VALUES_BIN};
use crate::grower::{GrowerParams, TreeGrower};
use crate::loss;
use crate::predictor::TreePredictor;
use crate::random::random_seed;
use crate::splitting::MonotonicConstraint;
use crate::{FitError, InvalidParameterError, ValueError};

/// The estimator name in the messages of `check_array`.
const ESTIMATOR: Option<&str> = Some("HistGradientBoostingRegressor");

/// The parameters of `HistGradientBoostingRegressor` that the reference sets. All others
/// have the defaults of scikit-learn 1.9.1, and `early_stopping` is `False`.
#[derive(Debug, Clone, PartialEq)]
pub struct Params {
    /// Number of trees (`max_iter`).
    pub max_iter: usize,
    /// The factor of the leaf values (`learning_rate`).
    pub learning_rate: f64,
    /// The largest number of leaves of a tree (`max_leaf_nodes`).
    pub max_leaf_nodes: usize,
    /// The smallest number of samples of a leaf (`min_samples_leaf`).
    pub min_samples_leaf: u32,
    /// The L2 regularization of the leaf values (`l2_regularization`).
    pub l2_regularization: f64,
    /// One constraint per feature, `None` for no constraints (`monotonic_cst`).
    pub monotonic_cst: Option<Vec<MonotonicConstraint>>,
    /// The seed (`random_state`). Every fit draws two seeds from it; the first one selects
    /// the rows the bin thresholds are computed from, which changes the result only when
    /// there are more than 200 000 rows.
    pub random_state: u32,
}

impl Params {
    /// Checks the parameters like `BaseEstimator._validate_params`, which `fit` calls
    /// before it looks at the data (`sklearn/base.py:_fit_context`).
    ///
    /// Port of `sklearn/utils/_param_validation.py:validate_parameter_constraints` with the
    /// `_parameter_constraints` of `BaseHistGradientBoosting`: the parameters are checked
    /// in the alphabetical order of their Python names (`get_params` sorts them) and the
    /// first one outside its range is reported. A float `Interval` rejects NaN and, with
    /// the open upper end `inf`, also infinity. `monotonic_cst` and `random_state` cannot
    /// be invalid here, and the parameters the reference does not set keep their valid
    /// defaults.
    ///
    /// # Errors
    ///
    /// The [`InvalidParameterError`] of the first parameter outside its range.
    pub fn validate(&self) -> Result<(), InvalidParameterError> {
        // `Interval(Real, 0, None, closed="left")`
        let l2_regularization = self.l2_regularization;
        if l2_regularization.is_nan()
            || l2_regularization < 0.0
            || l2_regularization >= f64::INFINITY
        {
            return Err(InvalidParameterError::L2Regularization(l2_regularization));
        }
        // `Interval(Real, 0, None, closed="neither")`
        let learning_rate = self.learning_rate;
        if learning_rate.is_nan() || learning_rate <= 0.0 || learning_rate >= f64::INFINITY {
            return Err(InvalidParameterError::LearningRate(learning_rate));
        }
        // `Interval(Integral, 1, None, closed="left")`
        if self.max_iter < 1 {
            return Err(InvalidParameterError::MaxIter(self.max_iter));
        }
        // `Interval(Integral, 2, None, closed="left")` or `None`
        if self.max_leaf_nodes < 2 {
            return Err(InvalidParameterError::MaxLeafNodes(self.max_leaf_nodes));
        }
        // `Interval(Integral, 1, None, closed="left")`
        if self.min_samples_leaf < 1 {
            return Err(InvalidParameterError::MinSamplesLeaf(self.min_samples_leaf));
        }
        Ok(())
    }
}

/// A fitted `HistGradientBoostingRegressor`.
#[derive(Debug, Clone, PartialEq)]
pub struct HistGradientBoostingRegressor {
    /// The prediction without trees: the mean of the targets (`_baseline_prediction`).
    pub baseline_prediction: f64,
    /// The bin thresholds of the features (`_bin_mapper`).
    pub bin_mapper: BinMapper,
    /// The trees in the order they were fitted (`_predictors`).
    pub predictors: Vec<TreePredictor>,
}

/// Returns the shape of a feature matrix as samples and features.
fn samples_and_features(x: &NdArray<f64>) -> (usize, usize) {
    match *x.shape() {
        [samples, features] => (samples, features),
        ref shape => panic!("expected two dimensions, found shape {shape:?}"),
    }
}

/// Checks a feature matrix like `validation.py:check_array` with the defaults for a
/// two-dimensional array: at least one row and one column. NaN and infinity are allowed.
fn check_x(x: &NdArray<f64>) -> Result<(usize, usize), ValueError> {
    let (samples, features) = samples_and_features(x);
    if samples == 0 {
        return Err(ValueError::NoSamples {
            features,
            estimator: ESTIMATOR,
        });
    }
    if features == 0 {
        return Err(ValueError::NoFeatures {
            samples,
            estimator: ESTIMATOR,
        });
    }
    Ok((samples, features))
}

impl HistGradientBoostingRegressor {
    /// Fits the model: `HistGradientBoostingRegressor(**params, early_stopping=False)
    /// .fit(x, y)`.
    ///
    /// Port of `BaseHistGradientBoosting.fit`. `x` holds one row per sample; NaN is a
    /// missing value. The model keeps no column names: build the columns of `x` in the
    /// same order for `fit` and [`predict`](Self::predict).
    ///
    /// # Errors
    ///
    /// The exceptions of the reference: [`FitError::InvalidParameter`] for the first
    /// parameter outside its range ([`Params::validate`]), before any check of the data;
    /// then [`FitError::Value`] for an empty matrix, a target that is not finite, another
    /// number of targets than rows, constraints that do not fit the features and a feature
    /// without any value.
    ///
    /// # Panics
    ///
    /// If `x` does not have two dimensions.
    pub fn fit(x: &NdArray<f64>, y: &[f64], params: &Params) -> Result<Self, FitError> {
        // `_fit_context`: `self._validate_params()`
        params.validate()?;
        let (n_samples, n_features) = check_x(x)?;
        // `_check_y`
        if y.iter().any(|target| target.is_nan()) {
            return Err(ValueError::TargetNan.into());
        }
        if y.iter().any(|target| target.is_infinite()) {
            return Err(ValueError::TargetInfinite.into());
        }
        if y.len() != n_samples {
            return Err(ValueError::InconsistentSamples {
                features: n_samples,
                targets: y.len(),
            }
            .into());
        }
        // `_check_monotonic_cst`
        let monotonic_cst = match &params.monotonic_cst {
            None => vec![MonotonicConstraint::NoCst; n_features],
            Some(constraints) if constraints.len() == n_features => constraints.clone(),
            Some(constraints) => {
                return Err(ValueError::MonotonicShape {
                    constraints: constraints.len(),
                    features: n_features,
                }
                .into());
            }
        };

        // Bin the data
        let bin_mapper = BinMapper::fit(x, random_seed(params.random_state))?;
        let x_binned = bin_mapper.transform(x)?;
        // Uses binned data to check for missing values
        let has_missing_values: Vec<bool> = x_binned
            .iter()
            .map(|binned_feature| binned_feature.contains(&MISSING_VALUES_BIN))
            .collect();

        let baseline_prediction = loss::fit_intercept_only(y);
        // `np.zeros(...)` and `raw_predictions += self._baseline_prediction`
        let mut raw_predictions = vec![0.0 + baseline_prediction; n_samples];
        let mut gradient = vec![0.0_f32; n_samples];
        let grower_params = GrowerParams {
            n_bins_non_missing: &bin_mapper.n_bins_non_missing,
            has_missing_values: &has_missing_values,
            monotonic_cst: &monotonic_cst,
            max_leaf_nodes: params.max_leaf_nodes,
            min_samples_leaf: params.min_samples_leaf,
            l2_regularization: params.l2_regularization,
            shrinkage: params.learning_rate,
        };

        let mut predictors = Vec::with_capacity(params.max_iter);
        for _ in 0..params.max_iter {
            // Update gradients, inplace; the hessians are constant.
            loss::gradient(y, &raw_predictions, &mut gradient);
            let mut grower = TreeGrower::new(&x_binned, &gradient, grower_params);
            grower.grow();
            predictors.push(grower.make_predictor(&bin_mapper.bin_thresholds));
            // Update raw_predictions with the predictions of the newly created tree.
            grower.update_raw_predictions(&mut raw_predictions);
        }
        Ok(Self {
            baseline_prediction,
            bin_mapper,
            predictors,
        })
    }

    /// Returns the prediction for each row of `x`: `model.predict(x)`.
    ///
    /// Port of `HistGradientBoostingRegressor.predict`, `_raw_predict` and
    /// `_predict_iterations`: the baseline plus the leaf value of each tree, added in the
    /// order of the trees. The link of the loss is the identity.
    ///
    /// The model keeps no column names. The reference fits on a data frame, and
    /// scikit-learn rejects a frame to predict whose column names differ from the fitted
    /// ones or come in another order; here only the number of columns is checked, so the
    /// caller must build the columns of `x` in the same order as for
    /// [`fit`](Self::fit).
    ///
    /// # Errors
    ///
    /// The `ValueError`s of the reference: an empty matrix and another number of features
    /// than the model was fitted with.
    ///
    /// # Panics
    ///
    /// If `x` does not have two dimensions.
    pub fn predict(&self, x: &NdArray<f64>) -> Result<Vec<f64>, ValueError> {
        let (_, n_features) = check_x(x)?;
        let expected = self.bin_mapper.bin_thresholds.len();
        if n_features != expected {
            return Err(ValueError::FeatureCount {
                found: n_features,
                expected,
            });
        }
        Ok(x.as_slice()
            .chunks_exact(n_features)
            .map(|sample| {
                let mut raw_prediction = 0.0 + self.baseline_prediction;
                for predictor in &self.predictors {
                    raw_prediction += predictor.predict_one(sample);
                }
                raw_prediction
            })
            .collect())
    }
}
