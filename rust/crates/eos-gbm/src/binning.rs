//! Mapping of real-valued features into at most 255 integer bins.
//!
//! Port of `sklearn/ensemble/_hist_gradient_boosting/binning.py` (`_find_binning_thresholds`,
//! `_BinMapper`) and `_binning.pyx` (`_map_to_bins`) for continuous features without sample
//! weights, with `np.percentile(..., method="averaged_inverted_cdf")` and `np.unique` of
//! numpy 2.4.6 (`numpy/lib/_function_base_impl.py:_quantile`, `_lerp`).

use eos_numeric::{NdArray, np};

use crate::ValueError;
use crate::random::RandomState;

/// The largest threshold (`common.pyx:ALMOST_INF`): an infinite one would be taken for a
/// split on missing values.
pub const ALMOST_INF: f64 = 1e300;

/// Number of bins for values that are not missing (`max_bins` of the regressor, its
/// default).
pub const MAX_BINS: usize = 255;

/// The bin of missing values, the last of `MAX_BINS + 1` bins
/// (`_BinMapper.missing_values_bin_idx_`).
pub const MISSING_VALUES_BIN: u8 = 255;

/// Number of rows above which the thresholds come from a random sample of this many rows
/// (`_BinMapper.subsample`).
pub const SUBSAMPLE: usize = 200_000;

/// Returns `np.unique(values)`: the sorted values without repetitions, one NaN at the end
/// if there is any.
fn unique(values: &[f64]) -> Vec<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_by(|left, right| {
        left.partial_cmp(right)
            .unwrap_or_else(|| left.is_nan().cmp(&right.is_nan()))
    });
    let mut kept: Vec<f64> = Vec::with_capacity(sorted.len());
    for value in sorted {
        match kept.last() {
            Some(&last) if last == value || (last.is_nan() && value.is_nan()) => {}
            _ => kept.push(value),
        }
    }
    kept
}

/// Returns `np.percentile(sorted, percentiles, method="averaged_inverted_cdf")` of values
/// that are sorted already.
///
/// Port of `_function_base_impl.py:_quantile`: the position of a percentile is
/// `n * q - 1`. Both cases are numpy's `_lerp` of that value `a` and the next one `b`: a
/// whole position takes the weight 0.5, `b - (b - a) * 0.5` and not `(a + b) / 2`, any
/// other position the weight 1, `b - (b - a) * 0`. That is `b`, unless `b - a` overflows
/// to infinity: then it is NaN.
fn percentile_averaged_inverted_cdf(sorted: &[f64], percentiles: &[f64]) -> Vec<f64> {
    let count = sorted.len();
    #[allow(clippy::cast_precision_loss)]
    let values_count = count as f64;
    percentiles
        .iter()
        .map(|&percentile| {
            let quantile = percentile / 100.0;
            let virtual_index = values_count * quantile - 1.0;
            // `_get_indexes`: the neighbours, at the ends the first or the last value. The
            // thresholds never reach the ends: they are the percentiles `100 * i / max_bins`
            // for `0 < i < max_bins` of more than `max_bins` values, whose positions lie
            // between 0 and `count - 1`. No golden case runs the first two branches.
            let (previous, next, previous_index) = if virtual_index >= values_count - 1.0 {
                (count - 1, count - 1, -1.0)
            } else if virtual_index < 0.0 {
                (0, 0, 0.0)
            } else {
                let floor = virtual_index.floor();
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                let index = floor as usize;
                (index, index + 1, floor)
            };
            // `_get_gamma` with the `fix_gamma` of the method.
            let gamma = if virtual_index - previous_index == 0.0 {
                0.5
            } else {
                1.0
            };
            // `_lerp`: both weights are at least 0.5, which selects the second formula.
            let (a, b) = (sorted[previous], sorted[next]);
            let diff_b_a = b - a;
            b - diff_b_a * (1.0 - gamma)
        })
        .collect()
}

/// Returns the thresholds that separate the bins of one feature.
///
/// Port of `binning.py:_find_binning_thresholds` without sample weights. Missing values
/// (NaN) are ignored. A feature with at most `max_bins` distinct values gets the midpoints
/// between them, another one the percentiles of its values. A value `x` belongs to bin `i`
/// if `thresholds[i - 1] < x <= thresholds[i]`.
///
/// If the column holds zeros of both signs, the sign of a threshold that is zero belongs
/// to numpy's unstable sort and is not reproduced here; such a threshold compares the same
/// with either sign.
///
/// # Errors
///
/// [`ValueError::EmptyFeature`] if every value is missing: numpy's `sliding_window_view`
/// raises for the empty array of distinct values.
///
/// # Panics
///
/// For `max_bins` of 0 and a feature with two or more distinct values, where the reference
/// fails an `assert` of its own (`AssertionError` without a message). The regressor passes
/// 255.
pub fn find_binning_thresholds(col_data: &[f64], max_bins: usize) -> Result<Vec<f64>, ValueError> {
    let mut sorted: Vec<f64> = col_data
        .iter()
        .copied()
        .filter(|value| !value.is_nan())
        .collect();
    sorted.sort_by(|left, right| left.partial_cmp(right).expect("no NaN is left"));

    let mut distinct_values = sorted.clone();
    distinct_values.dedup_by(|value, kept| value == kept);

    if distinct_values.len() == 1 {
        return Ok(Vec::new());
    }
    let mut bin_thresholds: Vec<f64> = if distinct_values.len() <= max_bins {
        if distinct_values.is_empty() {
            return Err(ValueError::EmptyFeature);
        }
        // `sliding_window_view(distinct_values, 2).mean(axis=1)`
        distinct_values
            .windows(2)
            .map(|pair| (pair[0] + pair[1]) / 2.0)
            .collect()
    } else {
        // `assert bin_thresholds.shape[0] == max_bins - 1` of the reference fails for 0.
        assert!(max_bins > 0, "no bins for a feature with distinct values");
        let percentiles = np::linspace(0.0, 100.0, max_bins + 1);
        percentile_averaged_inverted_cdf(&sorted, &percentiles[1..max_bins])
    };

    // Remove duplicated thresholds if they exist.
    let unique_bin_values = unique(&bin_thresholds);
    if unique_bin_values.len() != bin_thresholds.len() {
        bin_thresholds = unique_bin_values;
    }

    // `np.clip(bin_thresholds, a_min=None, a_max=ALMOST_INF)`; a NaN stays.
    for threshold in &mut bin_thresholds {
        if *threshold > ALMOST_INF {
            *threshold = ALMOST_INF;
        }
    }
    Ok(bin_thresholds)
}

/// Returns the bin of each value of one feature.
///
/// Port of `_binning.pyx:_map_col_to_bins`: a missing value goes to the last bin, any
/// other value to the bin its binary search between the thresholds ends in.
#[must_use]
pub fn map_col_to_bins(data: &[f64], binning_thresholds: &[f64]) -> Vec<u8> {
    data.iter()
        .map(|&value| {
            if value.is_nan() {
                return MISSING_VALUES_BIN;
            }
            let (mut left, mut right) = (0, binning_thresholds.len());
            while left < right {
                let middle = left + (right - left - 1) / 2;
                if value <= binning_thresholds[middle] {
                    right = middle;
                } else {
                    left = middle + 1;
                }
            }
            u8::try_from(left).expect("at most 254 thresholds")
        })
        .collect()
}

/// Returns the values of one column of a matrix.
fn column(x: &NdArray<f64>, feature: usize) -> Vec<f64> {
    let n_features = x.shape()[1];
    x.as_slice()
        .iter()
        .skip(feature)
        .step_by(n_features)
        .copied()
        .collect()
}

/// The thresholds of every feature, fitted on training data
/// (`binning.py:_BinMapper` with `n_bins=256`).
#[derive(Debug, Clone, PartialEq)]
pub struct BinMapper {
    /// For each feature the upper bounds of its bins, increasing
    /// (`_BinMapper.bin_thresholds_`).
    pub bin_thresholds: Vec<Vec<f64>>,
    /// For each feature the number of bins that values which are not missing use
    /// (`_BinMapper.n_bins_non_missing_`).
    pub n_bins_non_missing: Vec<u32>,
}

/// Checks a matrix to bin like `validation.py:check_array`, which the bin mapper calls
/// without an estimator: at least one row and one column. NaN and infinity are allowed.
///
/// # Panics
///
/// If `x` does not have two dimensions.
fn check_array(x: &NdArray<f64>) -> Result<(usize, usize), ValueError> {
    let &[n_samples, n_features] = x.shape() else {
        panic!("expected two dimensions, found shape {:?}", x.shape());
    };
    if n_samples == 0 {
        return Err(ValueError::NoSamples {
            features: n_features,
            estimator: None,
        });
    }
    if n_features == 0 {
        return Err(ValueError::NoFeatures {
            samples: n_samples,
            estimator: None,
        });
    }
    Ok((n_samples, n_features))
}

impl BinMapper {
    /// Returns the bin mapper fitted on a matrix of samples by features.
    ///
    /// Port of `binning.py:_BinMapper.fit`. With more than [`SUBSAMPLE`] rows the
    /// thresholds come from that many rows drawn with replacement by
    /// `RandomState(random_seed).choice`.
    ///
    /// # Errors
    ///
    /// [`ValueError::NoSamples`] and [`ValueError::NoFeatures`] for a matrix without rows
    /// or columns (`check_array`, without an estimator name), [`ValueError::EmptyFeature`]
    /// if a feature holds only missing values.
    ///
    /// # Panics
    ///
    /// If `x` does not have two dimensions.
    pub fn fit(x: &NdArray<f64>, random_seed: u32) -> Result<Self, ValueError> {
        let (n_samples, n_features) = check_array(x)?;
        let subset = if n_samples > SUBSAMPLE {
            Some(RandomState::new(random_seed).choice(n_samples, SUBSAMPLE)?)
        } else {
            None
        };
        let mut bin_thresholds = Vec::with_capacity(n_features);
        let mut n_bins_non_missing = Vec::with_capacity(n_features);
        for feature in 0..n_features {
            let mut col_data = column(x, feature);
            if let Some(subset) = &subset {
                col_data = subset.iter().map(|&row| col_data[row]).collect();
            }
            let thresholds = find_binning_thresholds(&col_data, MAX_BINS)?;
            n_bins_non_missing.push(u32::try_from(thresholds.len() + 1).expect("at most 255"));
            bin_thresholds.push(thresholds);
        }
        Ok(Self {
            bin_thresholds,
            n_bins_non_missing,
        })
    }

    /// Returns the bins of a matrix of samples by features, one vector per feature
    /// (column-major, like the Fortran-ordered array of the reference).
    ///
    /// Port of `binning.py:_BinMapper.transform` and `_binning.pyx:_map_to_bins`.
    ///
    /// # Errors
    ///
    /// [`ValueError::NoSamples`] and [`ValueError::NoFeatures`] for a matrix without rows
    /// or columns, then [`ValueError::TransformFeatureCount`] for another number of
    /// features than the fitted matrix.
    ///
    /// # Panics
    ///
    /// If `x` does not have two dimensions.
    pub fn transform(&self, x: &NdArray<f64>) -> Result<Vec<Vec<u8>>, ValueError> {
        let (_, n_features) = check_array(x)?;
        if n_features != self.n_bins_non_missing.len() {
            return Err(ValueError::TransformFeatureCount {
                fitted: self.n_bins_non_missing.len(),
                found: n_features,
            });
        }
        Ok(self
            .bin_thresholds
            .iter()
            .enumerate()
            .map(|(feature, thresholds)| map_col_to_bins(&column(x, feature), thresholds))
            .collect())
    }
}
