//! Histograms of gradients per feature bin.
//!
//! Port of `sklearn/ensemble/_hist_gradient_boosting/histogram.pyx` for constant hessians
//! (the squared error without sample weights): the hessian sums of the reference stay 0
//! and are left out, the splitter uses the counts instead.
//!
//! The sums are float64 sums of the float32 gradients in the order of the samples of the
//! node. The reference unrolls its loops by four, which does not change that order, and
//! runs the features in parallel, each on its own histogram: the sums do not depend on
//! the number of threads.

/// Number of bins of a histogram, the bin of missing values included (`n_bins`).
pub const N_BINS: usize = 256;

/// One bin of a histogram (`common.pyx:HISTOGRAM_DTYPE` without `sum_hessians`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Bin {
    /// Sum of the gradients of the samples in the bin.
    pub sum_gradients: f64,
    /// Number of samples in the bin.
    pub count: u32,
}

/// The histograms of a node: [`N_BINS`] bins for each feature, feature after feature.
pub type Histograms = Vec<Bin>;

/// Builds the histograms of the nodes of one tree (`histogram.pyx:HistogramBuilder`).
#[derive(Debug)]
pub struct HistogramBuilder<'a> {
    /// The bins of the training samples, one vector per feature.
    x_binned: &'a [Vec<u8>],
    /// The gradient of each training sample.
    gradients: &'a [f32],
    /// The gradients of the samples of the node in work, in the order of its samples.
    ordered_gradients: Vec<f32>,
}

impl<'a> HistogramBuilder<'a> {
    /// Returns a builder over binned samples and their gradients.
    #[must_use]
    pub fn new(x_binned: &'a [Vec<u8>], gradients: &'a [f32]) -> Self {
        Self {
            x_binned,
            gradients,
            // For the root node the gradients are ordered already.
            ordered_gradients: gradients.to_vec(),
        }
    }

    /// Returns the histograms of a node from all of its samples.
    ///
    /// Port of `HistogramBuilder.compute_histograms_brute` with
    /// `_build_histogram_root_no_hessian` and `_build_histogram_no_hessian`.
    pub fn compute_histograms_brute(&mut self, sample_indices: &[u32]) -> Histograms {
        let n_samples = sample_indices.len();
        if n_samples != self.gradients.len() {
            for (ordered, &sample) in self.ordered_gradients.iter_mut().zip(sample_indices) {
                *ordered = self.gradients[sample as usize];
            }
        }
        let ordered_gradients = &self.ordered_gradients[..n_samples];
        let mut histograms = vec![Bin::default(); self.x_binned.len() * N_BINS];
        for (binned_feature, histogram) in self.x_binned.iter().zip(histograms.chunks_mut(N_BINS)) {
            for (&sample, &gradient) in sample_indices.iter().zip(ordered_gradients) {
                let bin = &mut histogram[usize::from(binned_feature[sample as usize])];
                bin.sum_gradients += f64::from(gradient);
                bin.count += 1;
            }
        }
        histograms
    }
}

/// Returns the histograms of a node as those of its parent minus those of its sibling.
///
/// Port of `HistogramBuilder.compute_histograms_subtraction` and `_subtract_histograms`:
/// the memory of the parent is reused.
///
/// # Panics
///
/// If the histograms differ in length.
#[must_use]
pub fn compute_histograms_subtraction(
    mut parent_histograms: Histograms,
    sibling_histograms: &[Bin],
) -> Histograms {
    assert!(
        parent_histograms.len() == sibling_histograms.len(),
        "histograms of the same features"
    );
    for (parent, sibling) in parent_histograms.iter_mut().zip(sibling_histograms) {
        parent.sum_gradients -= sibling.sum_gradients;
        parent.count -= sibling.count;
    }
    parent_histograms
}
