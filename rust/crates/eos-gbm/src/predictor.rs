//! A fitted tree and its prediction.
//!
//! Port of `sklearn/ensemble/_hist_gradient_boosting/predictor.py:TreePredictor` and
//! `_predictor.pyx:_predict_one_from_raw_data` for continuous features.

/// One node of a fitted tree (`common.pyx:PREDICTOR_RECORD_DTYPE` without the fields of
/// categorical splits).
///
/// A leaf holds 0 in the fields of the split, like the reference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Node {
    /// The value of the node: of a leaf with shrinkage (what it predicts), of another node
    /// without.
    pub value: f64,
    /// Number of training samples of the node.
    pub count: u32,
    /// The feature the node splits on.
    pub feature_idx: usize,
    /// Samples with a feature value up to this threshold go left; infinite for a split of
    /// missing values against all others.
    pub num_threshold: f64,
    /// Whether samples without a value for the feature go left.
    pub missing_go_to_left: bool,
    /// Position of the left child among the nodes.
    pub left: u32,
    /// Position of the right child among the nodes.
    pub right: u32,
    /// The gain of the best split of the node; -1 if none was searched or found.
    pub gain: f64,
    /// Distance from the root.
    pub depth: u32,
    /// Whether the node is a leaf.
    pub is_leaf: bool,
    /// The last bin of the left child.
    pub bin_threshold: u8,
}

/// A fitted tree: its nodes with the root first and each left subtree before the right one.
#[derive(Debug, Clone, PartialEq)]
pub struct TreePredictor {
    /// The nodes of the tree.
    pub nodes: Vec<Node>,
}

impl TreePredictor {
    /// Returns the value of the leaf that a sample of raw (not binned) feature values
    /// reaches.
    ///
    /// Port of `_predictor.pyx:_predict_one_from_raw_data`: a NaN follows
    /// `missing_go_to_left`, any other value goes left if it is at most the threshold.
    ///
    /// # Panics
    ///
    /// If the sample has fewer features than the tree uses.
    #[must_use]
    pub fn predict_one(&self, sample: &[f64]) -> f64 {
        let mut node = &self.nodes[0];
        loop {
            if node.is_leaf {
                return node.value;
            }
            let data_val = sample[node.feature_idx];
            let node_idx = if data_val.is_nan() {
                if node.missing_go_to_left {
                    node.left
                } else {
                    node.right
                }
            } else if data_val <= node.num_threshold {
                node.left
            } else {
                node.right
            };
            node = &self.nodes[node_idx as usize];
        }
    }
}
