//! Search of the best split of a node, and the split of its samples.
//!
//! Port of `sklearn/ensemble/_hist_gradient_boosting/splitting.pyx` for continuous
//! features, constant hessians and all features at every split
//! (`feature_fraction_per_split=1`): no categorical splits, no feature subsampling and no
//! interaction constraints.

use crate::histogram::{Bin, N_BINS};

/// Smallest sum of hessians of a child (`min_hessian_to_split` of the grower, its default).
pub const MIN_HESSIAN_TO_SPLIT: f64 = 1e-3;

/// Smallest gain of a split (`min_gain_to_split` of the grower, its default).
pub const MIN_GAIN_TO_SPLIT: f64 = 0.0;

/// The constraint of one feature on the predictions (`common.pxd:MonotonicConstraint`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MonotonicConstraint {
    /// No constraint (`0`).
    #[default]
    NoCst,
    /// The prediction does not decrease with the feature (`1`).
    Pos,
    /// The prediction does not increase with the feature (`-1`).
    Neg,
}

/// A possible split of a node (`splitting.pyx:SplitInfo`).
///
/// With a `gain` of -1 no split was found and the other fields mean nothing (the
/// reference leaves them uninitialized).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SplitInfo {
    /// The reduction of the loss by the split.
    pub gain: f64,
    /// The feature that is split.
    pub feature_idx: usize,
    /// The last bin of the left child.
    pub bin_idx: u32,
    /// Whether missing values go to the left child.
    pub missing_go_to_left: bool,
    /// Sum of the gradients of the left child.
    pub sum_gradient_left: f64,
    /// Sum of the gradients of the right child.
    pub sum_gradient_right: f64,
    /// Sum of the hessians of the left child.
    pub sum_hessian_left: f64,
    /// Sum of the hessians of the right child.
    pub sum_hessian_right: f64,
    /// Number of samples of the left child.
    pub n_samples_left: u32,
    /// Number of samples of the right child.
    pub n_samples_right: u32,
    /// Value of the left child within the bounds of the node.
    pub value_left: f64,
    /// Value of the right child within the bounds of the node.
    pub value_right: f64,
}

impl SplitInfo {
    /// Returns the result of a search that has not found a split yet.
    const fn none(feature_idx: usize) -> Self {
        Self {
            gain: -1.0,
            feature_idx,
            bin_idx: 0,
            missing_go_to_left: false,
            sum_gradient_left: 0.0,
            sum_gradient_right: 0.0,
            sum_hessian_left: 0.0,
            sum_hessian_right: 0.0,
            n_samples_left: 0,
            n_samples_right: 0,
            value_left: 0.0,
            value_right: 0.0,
        }
    }
}

/// What a node knows when its best split is searched.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeStatistics {
    /// Number of samples of the node.
    pub n_samples: u32,
    /// Sum of the gradients of the samples.
    pub sum_gradients: f64,
    /// Sum of the hessians of the samples.
    pub sum_hessians: f64,
    /// The value of the node within the bounds of its parent.
    pub value: f64,
    /// Lower bound of the values of the children, from the monotonic constraints.
    pub lower_bound: f64,
    /// Upper bound of the values of the children.
    pub upper_bound: f64,
}

/// Returns the value of a node within its bounds, without shrinkage.
///
/// Port of `splitting.pyx:compute_node_value`.
#[must_use]
pub fn compute_node_value(
    sum_gradient: f64,
    sum_hessian: f64,
    lower_bound: f64,
    upper_bound: f64,
    l2_regularization: f64,
) -> f64 {
    let mut value = -sum_gradient / (sum_hessian + l2_regularization + 1e-15);
    if value < lower_bound {
        value = lower_bound;
    } else if value > upper_bound {
        value = upper_bound;
    }
    value
}

/// Returns the loss of a node from its value. Port of `splitting.pyx:_loss_from_value`.
fn loss_from_value(value: f64, sum_gradient: f64) -> f64 {
    sum_gradient * value
}

/// Finds the splits of the nodes of one tree and keeps the samples of each node
/// (`splitting.pyx:Splitter`).
#[derive(Debug)]
pub struct Splitter<'a> {
    /// The bins of the training samples, one vector per feature.
    x_binned: &'a [Vec<u8>],
    /// For each feature the number of bins of values that are not missing.
    n_bins_non_missing: &'a [u32],
    /// For each feature whether the training data has missing values.
    has_missing_values: &'a [bool],
    /// The constraint of each feature.
    monotonic_cst: &'a [MonotonicConstraint],
    /// The L2 regularization of the leaf values.
    l2_regularization: f64,
    /// Smallest number of samples of a child.
    min_samples_leaf: u32,
    /// The samples of all nodes: each node owns a range of it.
    pub partition: Vec<u32>,
}

impl<'a> Splitter<'a> {
    /// Returns a splitter whose root node holds all samples in their order.
    ///
    /// # Panics
    ///
    /// If the number of samples does not fit 32 bits.
    #[must_use]
    pub fn new(
        x_binned: &'a [Vec<u8>],
        n_bins_non_missing: &'a [u32],
        has_missing_values: &'a [bool],
        monotonic_cst: &'a [MonotonicConstraint],
        l2_regularization: f64,
        min_samples_leaf: u32,
    ) -> Self {
        let n_samples = x_binned.first().map_or(0, Vec::len);
        let n_samples = u32::try_from(n_samples).expect("at most 2^32 samples");
        Self {
            x_binned,
            n_bins_non_missing,
            has_missing_values,
            monotonic_cst,
            l2_regularization,
            min_samples_leaf,
            partition: (0..n_samples).collect(),
        }
    }

    /// Moves the samples of the left child to the front of the range of a node and returns
    /// the position of the right child in the range.
    ///
    /// Port of `Splitter.split_indices`. The samples of each child keep their order: the
    /// reference splits the range in chunks, one per thread, and joins the parts of the
    /// chunks in order, so that its result does not depend on the number of threads.
    pub fn split_indices(&mut self, split_info: &SplitInfo, start: usize, stop: usize) -> usize {
        let binned_feature = &self.x_binned[split_info.feature_idx];
        let sample_indices = &mut self.partition[start..stop];
        let mut right_indices = Vec::with_capacity(sample_indices.len());
        let mut right_child_position = 0;
        for position in 0..sample_indices.len() {
            let sample = sample_indices[position];
            // `sample_goes_left`
            let bin_value = binned_feature[sample as usize];
            let turn_left = (split_info.missing_go_to_left
                && bin_value == crate::binning::MISSING_VALUES_BIN)
                || u32::from(bin_value) <= split_info.bin_idx;
            if turn_left {
                sample_indices[right_child_position] = sample;
                right_child_position += 1;
            } else {
                right_indices.push(sample);
            }
        }
        sample_indices[right_child_position..].copy_from_slice(&right_indices);
        right_child_position
    }

    /// Returns the best split of a node among all features.
    ///
    /// Port of `Splitter.find_node_split` and `_find_best_feature_to_split_helper`: of
    /// features with the same gain the first one wins. A gain of -1 means that no split
    /// respects the constraints.
    ///
    /// # Panics
    ///
    /// If the histograms do not hold [`N_BINS`] bins for each feature.
    #[must_use]
    pub fn find_node_split(&self, node: &NodeStatistics, histograms: &[Bin]) -> SplitInfo {
        let n_features = self.x_binned.len();
        assert!(
            histograms.len() == n_features * N_BINS,
            "one histogram per feature"
        );
        let mut best_split_info = SplitInfo::none(0);
        for (feature_idx, histogram) in histograms.chunks(N_BINS).enumerate() {
            // Start with a gain of -1: if no better split is found, one of the constraints
            // is not respected and the grower turns the node into a leaf.
            let mut split_info = SplitInfo::none(feature_idx);
            // Bins are scanned from left to right in all cases, and with missing values
            // also from right to left: missing values go right in the first scan and left
            // in the second one.
            self.find_best_bin_to_split_left_to_right(
                feature_idx,
                histogram,
                node,
                &mut split_info,
            );
            if self.has_missing_values[feature_idx] {
                self.find_best_bin_to_split_right_to_left(
                    feature_idx,
                    histogram,
                    node,
                    &mut split_info,
                );
            }
            if feature_idx == 0 || split_info.gain > best_split_info.gain {
                best_split_info = split_info;
            }
        }
        best_split_info
    }

    /// Returns the reduction of the loss by a split, -1 if the split breaks the monotonic
    /// constraint of its feature. Port of `splitting.pyx:_split_gain`.
    fn split_gain(
        &self,
        sum_gradient_left: f64,
        sum_hessian_left: f64,
        sum_gradient_right: f64,
        sum_hessian_right: f64,
        monotonic_cst: MonotonicConstraint,
        node: &NodeStatistics,
    ) -> f64 {
        // Compute values of potential left and right children
        let value_left = compute_node_value(
            sum_gradient_left,
            sum_hessian_left,
            node.lower_bound,
            node.upper_bound,
            self.l2_regularization,
        );
        let value_right = compute_node_value(
            sum_gradient_right,
            sum_hessian_right,
            node.lower_bound,
            node.upper_bound,
            self.l2_regularization,
        );
        if (monotonic_cst == MonotonicConstraint::Pos && value_left > value_right)
            || (monotonic_cst == MonotonicConstraint::Neg && value_left < value_right)
        {
            // The split does not respect the monotonic constraints.
            return -1.0;
        }
        // `loss_current_node`, which the reference computes once per scan.
        let mut gain = loss_from_value(node.value, node.sum_gradients);
        gain -= loss_from_value(value_left, sum_gradient_left);
        gain -= loss_from_value(value_right, sum_gradient_right);
        gain
    }

    /// Writes a found split into `split_info`: the end of both scans of the reference.
    fn store_split(
        &self,
        split_info: &mut SplitInfo,
        best: &BestBin,
        missing_go_to_left: bool,
        node: &NodeStatistics,
    ) {
        split_info.gain = best.gain;
        split_info.bin_idx = best.bin_idx;
        split_info.missing_go_to_left = missing_go_to_left;
        split_info.sum_gradient_left = best.sum_gradient_left;
        split_info.sum_gradient_right = node.sum_gradients - best.sum_gradient_left;
        split_info.sum_hessian_left = best.sum_hessian_left;
        split_info.sum_hessian_right = node.sum_hessians - best.sum_hessian_left;
        split_info.n_samples_left = best.n_samples_left;
        split_info.n_samples_right = node.n_samples - best.n_samples_left;
        // The best values are computed again here.
        split_info.value_left = compute_node_value(
            split_info.sum_gradient_left,
            split_info.sum_hessian_left,
            node.lower_bound,
            node.upper_bound,
            self.l2_regularization,
        );
        split_info.value_right = compute_node_value(
            split_info.sum_gradient_right,
            split_info.sum_hessian_right,
            node.lower_bound,
            node.upper_bound,
            self.l2_regularization,
        );
    }

    /// Scans the bins of a feature from the left; missing values go to the right child.
    ///
    /// Port of `Splitter._find_best_bin_to_split_left_to_right`.
    fn find_best_bin_to_split_left_to_right(
        &self,
        feature_idx: usize,
        histogram: &[Bin],
        node: &NodeStatistics,
        split_info: &mut SplitInfo,
    ) {
        // The last bin of values that are not missing never goes to the left child (the
        // right child would be empty), unless there are missing values, which go right.
        let end = self.n_bins_non_missing[feature_idx] - 1
            + u32::from(self.has_missing_values[feature_idx]);
        let mut best: Option<BestBin> = None;
        let mut best_gain = -1.0;
        let (mut sum_gradient_left, mut sum_hessian_left) = (0.0, 0.0);
        let mut n_samples_left = 0_u32;

        for bin_idx in 0..end {
            let hist = histogram[bin_idx as usize];
            n_samples_left += hist.count;
            let n_samples_right = node.n_samples - n_samples_left;
            // Constant hessians: the sum is the number of samples.
            sum_hessian_left += f64::from(hist.count);
            let sum_hessian_right = node.sum_hessians - sum_hessian_left;
            sum_gradient_left += hist.sum_gradients;
            let sum_gradient_right = node.sum_gradients - sum_gradient_left;

            if n_samples_left < self.min_samples_leaf {
                continue;
            }
            if n_samples_right < self.min_samples_leaf {
                // won't get any better
                break;
            }
            if sum_hessian_left < MIN_HESSIAN_TO_SPLIT {
                continue;
            }
            if sum_hessian_right < MIN_HESSIAN_TO_SPLIT {
                // won't get any better (hessians are > 0 since loss is convex)
                break;
            }
            let gain = self.split_gain(
                sum_gradient_left,
                sum_hessian_left,
                sum_gradient_right,
                sum_hessian_right,
                self.monotonic_cst[feature_idx],
                node,
            );
            if gain > best_gain && gain > MIN_GAIN_TO_SPLIT {
                best_gain = gain;
                best = Some(BestBin {
                    gain,
                    bin_idx,
                    sum_gradient_left,
                    sum_hessian_left,
                    n_samples_left,
                });
            }
        }
        if let Some(best) = best {
            self.store_split(split_info, &best, false, node);
        }
    }

    /// Scans the bins of a feature from the right; missing values go to the left child.
    ///
    /// Port of `Splitter._find_best_bin_to_split_right_to_left`. It starts from the gain
    /// of the scan from the left and replaces that split only by a better one. A feature
    /// with one bin of values has nothing to scan.
    fn find_best_bin_to_split_right_to_left(
        &self,
        feature_idx: usize,
        histogram: &[Bin],
        node: &NodeStatistics,
        split_info: &mut SplitInfo,
    ) {
        let mut best: Option<BestBin> = None;
        let mut best_gain = split_info.gain;
        let (mut sum_gradient_right, mut sum_hessian_right) = (0.0, 0.0);
        let mut n_samples_right = 0_u32;

        // `range(n_bins_non_missing - 2, -1, -1)`
        for bin_idx in (0..self.n_bins_non_missing[feature_idx].saturating_sub(1)).rev() {
            let hist = histogram[bin_idx as usize + 1];
            n_samples_right += hist.count;
            let n_samples_left = node.n_samples - n_samples_right;
            sum_hessian_right += f64::from(hist.count);
            let sum_hessian_left = node.sum_hessians - sum_hessian_right;
            sum_gradient_right += hist.sum_gradients;
            let sum_gradient_left = node.sum_gradients - sum_gradient_right;

            if n_samples_right < self.min_samples_leaf {
                continue;
            }
            if n_samples_left < self.min_samples_leaf {
                // won't get any better
                break;
            }
            if sum_hessian_right < MIN_HESSIAN_TO_SPLIT {
                continue;
            }
            if sum_hessian_left < MIN_HESSIAN_TO_SPLIT {
                // won't get any better (hessians are > 0 since loss is convex)
                break;
            }
            let gain = self.split_gain(
                sum_gradient_left,
                sum_hessian_left,
                sum_gradient_right,
                sum_hessian_right,
                self.monotonic_cst[feature_idx],
                node,
            );
            if gain > best_gain && gain > MIN_GAIN_TO_SPLIT {
                best_gain = gain;
                best = Some(BestBin {
                    gain,
                    bin_idx,
                    sum_gradient_left,
                    sum_hessian_left,
                    n_samples_left,
                });
            }
        }
        if let Some(best) = best {
            self.store_split(split_info, &best, true, node);
        }
    }
}

/// The best bin of a scan so far.
#[derive(Debug, Clone, Copy)]
struct BestBin {
    /// The gain of the split behind the bin.
    gain: f64,
    /// The last bin of the left child.
    bin_idx: u32,
    /// Sum of the gradients of the left child.
    sum_gradient_left: f64,
    /// Sum of the hessians of the left child.
    sum_hessian_left: f64,
    /// Number of samples of the left child.
    n_samples_left: u32,
}
