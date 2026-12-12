//! Growth of one tree on the gradients of the training samples.
//!
//! Port of `sklearn/ensemble/_hist_gradient_boosting/grower.py` (`TreeNode`, `TreeGrower`,
//! `_fill_predictor_arrays`) and of `_gradient_boosting.pyx:_update_raw_predictions`,
//! without a depth limit (`max_depth=None`), categorical features and interaction
//! constraints. The nodes wait for their split in a heap that follows Python's `heapq`,
//! so that nodes of equal gain are split in the order of the reference.

use crate::histogram::{HistogramBuilder, Histograms, compute_histograms_subtraction};
use crate::predictor::{Node, TreePredictor};
use crate::splitting::{
    MIN_HESSIAN_TO_SPLIT, MonotonicConstraint, NodeStatistics, SplitInfo, Splitter,
};

/// The settings of a tree that do not change between the trees of a model.
#[derive(Debug, Clone, Copy)]
pub struct GrowerParams<'a> {
    /// For each feature the number of bins of values that are not missing.
    pub n_bins_non_missing: &'a [u32],
    /// For each feature whether the training data has missing values.
    pub has_missing_values: &'a [bool],
    /// The constraint of each feature.
    pub monotonic_cst: &'a [MonotonicConstraint],
    /// The largest number of leaves.
    pub max_leaf_nodes: usize,
    /// The smallest number of samples of a leaf.
    pub min_samples_leaf: u32,
    /// The L2 regularization of the leaf values.
    pub l2_regularization: f64,
    /// The factor of the leaf values (the learning rate).
    pub shrinkage: f64,
}

/// A node of a tree in growth (`grower.py:TreeNode`).
#[derive(Debug)]
struct TreeNode {
    /// Distance from the root.
    depth: u32,
    /// Start of the samples of the node in the partition of the splitter.
    partition_start: usize,
    /// End of the samples of the node in the partition of the splitter.
    partition_stop: usize,
    /// Sum of the gradients of the samples.
    sum_gradients: f64,
    /// Sum of the hessians of the samples.
    sum_hessians: f64,
    /// The value of the node; of a leaf with shrinkage once the tree is grown.
    value: f64,
    /// Whether the node is a leaf of the grown tree.
    is_leaf: bool,
    /// Lower bound of the values of the children.
    children_lower_bound: f64,
    /// Upper bound of the values of the children.
    children_upper_bound: f64,
    /// The best split of the node, if it was searched.
    split_info: Option<SplitInfo>,
    /// The children, once the node is split.
    children: Option<(usize, usize)>,
    /// The histograms of the node while it waits for its split.
    histograms: Option<Histograms>,
}

impl TreeNode {
    /// Returns a node without split and bounds.
    const fn new(
        depth: u32,
        partition_start: usize,
        partition_stop: usize,
        sum_gradients: f64,
        sum_hessians: f64,
        value: f64,
    ) -> Self {
        Self {
            depth,
            partition_start,
            partition_stop,
            sum_gradients,
            sum_hessians,
            value,
            is_leaf: false,
            children_lower_bound: f64::NEG_INFINITY,
            children_upper_bound: f64::INFINITY,
            split_info: None,
            children: None,
            histograms: None,
        }
    }

    /// Number of samples of the node.
    const fn n_samples(&self) -> usize {
        self.partition_stop - self.partition_start
    }

    /// The gain of the best split; only for nodes whose split was searched.
    fn gain(&self) -> f64 {
        self.split_info.expect("the split was searched").gain
    }
}

/// Grows one tree (`grower.py:TreeGrower`).
#[derive(Debug)]
pub struct TreeGrower<'a> {
    /// The settings of the tree.
    params: GrowerParams<'a>,
    /// Builds the histograms of the nodes.
    histogram_builder: HistogramBuilder<'a>,
    /// Finds the splits and keeps the samples of each node.
    splitter: Splitter<'a>,
    /// Whether a feature has a monotonic constraint.
    with_monotonic_cst: bool,
    /// All nodes; the root is the first one.
    nodes: Vec<TreeNode>,
    /// The nodes that wait for their split, as a heap by gain.
    splittable_nodes: Vec<usize>,
    /// The leaves of the tree, in the order they became leaves.
    finalized_leaves: Vec<usize>,
}

impl<'a> TreeGrower<'a> {
    /// Returns a grower with the root node and its best split.
    ///
    /// Port of `TreeGrower.__init__` and `_initialize_root`.
    ///
    /// # Panics
    ///
    /// If the number of samples does not fit 32 bits.
    #[must_use]
    pub fn new(x_binned: &'a [Vec<u8>], gradients: &'a [f32], params: GrowerParams<'a>) -> Self {
        let mut grower = Self {
            params,
            histogram_builder: HistogramBuilder::new(x_binned, gradients),
            splitter: Splitter::new(
                x_binned,
                params.n_bins_non_missing,
                params.has_missing_values,
                params.monotonic_cst,
                params.l2_regularization,
                params.min_samples_leaf,
            ),
            with_monotonic_cst: params
                .monotonic_cst
                .iter()
                .any(|&constraint| constraint != MonotonicConstraint::NoCst),
            nodes: Vec::new(),
            splittable_nodes: Vec::new(),
            finalized_leaves: Vec::new(),
        };
        grower.initialize_root();
        grower
    }

    /// Creates the root node and searches its split. Port of `_initialize_root`.
    fn initialize_root(&mut self) {
        let histograms = self
            .histogram_builder
            .compute_histograms_brute(&self.splitter.partition);
        let n_samples = self.splitter.partition.len();
        // The sum of all gradients is taken from the histogram of the first feature:
        // `histogram_array["sum_gradients"].sum()`, numpy's pairwise sum over all bins.
        let bin_sums: Vec<f64> = histograms
            .iter()
            .take(crate::histogram::N_BINS)
            .map(|bin| bin.sum_gradients)
            .collect();
        let sum_gradients = eos_numeric::np::sum(&bin_sums);
        // Constant hessians: `hessians[0] * n_samples` with a hessian of 1.
        #[allow(clippy::cast_precision_loss)]
        let sum_hessians = 1.0 * n_samples as f64;
        self.nodes.push(TreeNode::new(
            0,
            0,
            n_samples,
            sum_gradients,
            sum_hessians,
            0.0,
        ));
        if n_samples < 2 * self.params.min_samples_leaf as usize {
            // Do not even bother computing any splitting statistics.
            self.finalize_leaf(0);
            return;
        }
        if sum_hessians < MIN_HESSIAN_TO_SPLIT {
            self.finalize_leaf(0);
            return;
        }
        self.nodes[0].histograms = Some(histograms);
        self.compute_best_split_and_push(0);
    }

    /// Searches the best split of a node and lets it wait for the split, or makes it a
    /// leaf if no split has a gain. Port of `_compute_best_split_and_push`.
    fn compute_best_split_and_push(&mut self, node_id: usize) {
        let node = &self.nodes[node_id];
        let statistics = NodeStatistics {
            n_samples: u32::try_from(node.n_samples()).expect("at most 2^32 samples"),
            sum_gradients: node.sum_gradients,
            sum_hessians: node.sum_hessians,
            value: node.value,
            lower_bound: node.children_lower_bound,
            upper_bound: node.children_upper_bound,
        };
        let histograms = node.histograms.as_ref().expect("histograms of the node");
        let split_info = self.splitter.find_node_split(&statistics, histograms);
        self.nodes[node_id].split_info = Some(split_info);
        if split_info.gain <= 0.0 {
            // no valid split
            self.finalize_leaf(node_id);
        } else {
            self.heappush(node_id);
        }
    }

    /// Returns whether a node comes before another one in the heap: `TreeNode.__lt__`,
    /// the node of the higher gain first.
    fn lt(&self, node_id: usize, other_id: usize) -> bool {
        self.nodes[node_id].gain() > self.nodes[other_id].gain()
    }

    /// `heapq.heappush(self.splittable_nodes, node)`.
    fn heappush(&mut self, node_id: usize) {
        self.splittable_nodes.push(node_id);
        self.siftdown(0, self.splittable_nodes.len() - 1);
    }

    /// `heapq.heappop(self.splittable_nodes)`.
    fn heappop(&mut self) -> usize {
        let last = self
            .splittable_nodes
            .pop()
            .expect("a node waits for its split");
        if self.splittable_nodes.is_empty() {
            return last;
        }
        let first = std::mem::replace(&mut self.splittable_nodes[0], last);
        self.siftup(0);
        first
    }

    /// `heapq._siftdown`: moves the item at `position` towards the root of the heap while
    /// it comes before its parent.
    fn siftdown(&mut self, start: usize, mut position: usize) {
        let new_item = self.splittable_nodes[position];
        while position > start {
            let parent_position = (position - 1) >> 1;
            let parent = self.splittable_nodes[parent_position];
            if self.lt(new_item, parent) {
                self.splittable_nodes[position] = parent;
                position = parent_position;
                continue;
            }
            break;
        }
        self.splittable_nodes[position] = new_item;
    }

    /// `heapq._siftup`: moves the smaller child up until a leaf of the heap, then the item
    /// that was at `position` down from there.
    fn siftup(&mut self, mut position: usize) {
        let end = self.splittable_nodes.len();
        let start = position;
        let new_item = self.splittable_nodes[position];
        let mut child_position = 2 * position + 1;
        while child_position < end {
            let right_position = child_position + 1;
            if right_position < end
                && !self.lt(
                    self.splittable_nodes[child_position],
                    self.splittable_nodes[right_position],
                )
            {
                child_position = right_position;
            }
            self.splittable_nodes[position] = self.splittable_nodes[child_position];
            position = child_position;
            child_position = 2 * position + 1;
        }
        self.splittable_nodes[position] = new_item;
        self.siftdown(start, position);
    }

    /// Grows the tree from the root to its leaves and applies the shrinkage.
    ///
    /// Port of `TreeGrower.grow` and `_apply_shrinkage`.
    pub fn grow(&mut self) {
        while !self.splittable_nodes.is_empty() {
            self.split_next();
        }
        for &leaf in &self.finalized_leaves {
            self.nodes[leaf].value *= self.params.shrinkage;
        }
    }

    /// Makes a node a leaf of the tree. Port of `_finalize_leaf`.
    fn finalize_leaf(&mut self, node_id: usize) {
        self.nodes[node_id].is_leaf = true;
        self.nodes[node_id].histograms = None;
        self.finalized_leaves.push(node_id);
    }

    /// Splits the node of the highest gain. Port of `TreeGrower.split_next`.
    fn split_next(&mut self) {
        // Consider the node with the highest loss reduction (a.k.a. gain)
        let node_id = self.heappop();
        let (split_info, start, stop, depth, lower_bound, upper_bound) = {
            let node = &self.nodes[node_id];
            (
                node.split_info.expect("the split was searched"),
                node.partition_start,
                node.partition_stop,
                node.depth + 1,
                node.children_lower_bound,
                node.children_upper_bound,
            )
        };
        let right_child_position = self.splitter.split_indices(&split_info, start, stop);

        let mut n_leaf_nodes = self.finalized_leaves.len() + self.splittable_nodes.len();
        n_leaf_nodes += 2;

        let left_id = self.nodes.len();
        let right_id = left_id + 1;
        self.nodes.push(TreeNode::new(
            depth,
            start,
            start + right_child_position,
            split_info.sum_gradient_left,
            split_info.sum_hessian_left,
            split_info.value_left,
        ));
        self.nodes.push(TreeNode::new(
            depth,
            start + right_child_position,
            stop,
            split_info.sum_gradient_right,
            split_info.sum_hessian_right,
            split_info.value_right,
        ));
        self.nodes[node_id].children = Some((left_id, right_id));
        let (n_samples_left, n_samples_right) = (
            self.nodes[left_id].n_samples(),
            self.nodes[right_id].n_samples(),
        );

        if !self.params.has_missing_values[split_info.feature_idx] {
            // If no missing values are encountered at fit time, then samples with missing
            // values during predict() will go to whichever child has the most samples.
            let split = self.nodes[node_id].split_info.as_mut().expect("the split");
            split.missing_go_to_left = n_samples_left > n_samples_right;
        }

        if n_leaf_nodes == self.params.max_leaf_nodes {
            self.finalize_leaf(left_id);
            self.finalize_leaf(right_id);
            // `_finalize_splittable_nodes`
            while let Some(waiting) = self.splittable_nodes.pop() {
                self.finalize_leaf(waiting);
            }
            self.nodes[node_id].histograms = None;
            return;
        }

        let min_samples_split = self.params.min_samples_leaf as usize * 2;
        if n_samples_left < min_samples_split {
            self.finalize_leaf(left_id);
        }
        if n_samples_right < min_samples_split {
            self.finalize_leaf(right_id);
        }

        if self.with_monotonic_cst {
            // Set value bounds for respecting monotonic constraints
            let (lower_left, upper_left, lower_right, upper_right) = match self.params.monotonic_cst
                [split_info.feature_idx]
            {
                MonotonicConstraint::NoCst => (lower_bound, upper_bound, lower_bound, upper_bound),
                constraint => {
                    let mid = (self.nodes[left_id].value + self.nodes[right_id].value) / 2.0;
                    if constraint == MonotonicConstraint::Pos {
                        (lower_bound, mid, mid, upper_bound)
                    } else {
                        (mid, upper_bound, lower_bound, mid)
                    }
                }
            };
            self.nodes[left_id].children_lower_bound = lower_left;
            self.nodes[left_id].children_upper_bound = upper_left;
            self.nodes[right_id].children_lower_bound = lower_right;
            self.nodes[right_id].children_upper_bound = upper_right;
        }

        // Compute histograms of children, and compute their best possible split (if needed)
        let should_split_left = !self.nodes[left_id].is_leaf;
        let should_split_right = !self.nodes[right_id].is_leaf;
        let parent_histograms = self.nodes[node_id].histograms.take();
        if should_split_left || should_split_right {
            // The brute method on the child with the fewest samples, the subtraction on
            // the other one, also if one of them is a leaf.
            let (smallest_child, largest_child) = if n_samples_left < n_samples_right {
                (left_id, right_id)
            } else {
                (right_id, left_id)
            };
            let smallest = &self.nodes[smallest_child];
            let smallest_histograms = self.histogram_builder.compute_histograms_brute(
                &self.splitter.partition[smallest.partition_start..smallest.partition_stop],
            );
            let largest_histograms = compute_histograms_subtraction(
                parent_histograms.expect("histograms of the split node"),
                &smallest_histograms,
            );
            self.nodes[smallest_child].histograms = Some(smallest_histograms);
            self.nodes[largest_child].histograms = Some(largest_histograms);

            if should_split_left {
                self.compute_best_split_and_push(left_id);
            }
            if should_split_right {
                self.compute_best_split_and_push(right_id);
            }
            // Leaves do not need their histograms any more.
            for child in [left_id, right_id] {
                if self.nodes[child].is_leaf {
                    self.nodes[child].histograms = None;
                }
            }
        }
    }

    /// Returns the grown tree in the form that predicts.
    ///
    /// Port of `TreeGrower.make_predictor` and `_fill_predictor_arrays`.
    #[must_use]
    pub fn make_predictor(&self, binning_thresholds: &[Vec<f64>]) -> TreePredictor {
        let mut predictor_nodes = Vec::with_capacity(self.nodes.len());
        self.fill_predictor_arrays(&mut predictor_nodes, 0, binning_thresholds);
        TreePredictor {
            nodes: predictor_nodes,
        }
    }

    /// Appends a node and its subtrees, the left one first. Port of
    /// `_fill_predictor_arrays`.
    fn fill_predictor_arrays(
        &self,
        predictor_nodes: &mut Vec<Node>,
        grower_node_id: usize,
        binning_thresholds: &[Vec<f64>],
    ) {
        let grower_node = &self.nodes[grower_node_id];
        let position = predictor_nodes.len();
        predictor_nodes.push(Node {
            value: grower_node.value,
            count: u32::try_from(grower_node.n_samples()).expect("at most 2^32 samples"),
            feature_idx: 0,
            num_threshold: 0.0,
            missing_go_to_left: false,
            left: 0,
            right: 0,
            gain: grower_node
                .split_info
                .map_or(-1.0, |split_info| split_info.gain),
            depth: grower_node.depth,
            is_leaf: grower_node.is_leaf,
            bin_threshold: 0,
        });
        if grower_node.is_leaf {
            return;
        }
        let split_info = grower_node.split_info.expect("a split node has a split");
        let (left_child, right_child) = grower_node.children.expect("a split node has children");
        let feature_idx = split_info.feature_idx;
        let num_threshold = if split_info.bin_idx == self.params.n_bins_non_missing[feature_idx] - 1
        {
            // Split is on the last non-missing bin: it's a "split on nans". All nans go to
            // the right, the rest go to the left.
            f64::INFINITY
        } else {
            binning_thresholds[feature_idx][split_info.bin_idx as usize]
        };
        let left = u32::try_from(predictor_nodes.len()).expect("fewer than 2^32 nodes");
        self.fill_predictor_arrays(predictor_nodes, left_child, binning_thresholds);
        let right = u32::try_from(predictor_nodes.len()).expect("fewer than 2^32 nodes");
        self.fill_predictor_arrays(predictor_nodes, right_child, binning_thresholds);
        let node = &mut predictor_nodes[position];
        node.feature_idx = feature_idx;
        node.bin_threshold = u8::try_from(split_info.bin_idx).expect("a bin of at most 254");
        node.missing_go_to_left = split_info.missing_go_to_left;
        node.num_threshold = num_threshold;
        node.left = left;
        node.right = right;
    }

    /// Adds the value of the leaf of each training sample to its raw prediction.
    ///
    /// Port of `_gradient_boosting.pyx:_update_raw_predictions`. Each sample is in one
    /// leaf, so that the order of the leaves does not matter.
    pub fn update_raw_predictions(&self, raw_predictions: &mut [f64]) {
        for &leaf in &self.finalized_leaves {
            let node = &self.nodes[leaf];
            for &sample in &self.splitter.partition[node.partition_start..node.partition_stop] {
                raw_predictions[sample as usize] += node.value;
            }
        }
    }
}
