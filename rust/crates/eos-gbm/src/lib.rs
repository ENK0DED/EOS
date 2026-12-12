//! Histogram gradient boosting of the residual-load electricity price forecast.
//!
//! The Python reference forecasts load, wind and solar generation and the price curve with
//! `sklearn.ensemble.HistGradientBoostingRegressor` of scikit-learn 1.9.1
//! (`akkudoktoreos/prediction/elecpriceresidualloadcore.py`: `_gbm` with `GBM_PARAMS` in
//! `StageA.train_month`, and `CURVE_PARAMS` with `monotonic_cst=[1, 0, 0]` in
//! `PriceCurve.curve`). No Rust library fits the same model, so this crate is a port of
//! scikit-learn's `sklearn/ensemble/_hist_gradient_boosting/` by hand, one module per
//! module of scikit-learn, for exactly the configurations the reference uses:
//!
//! - [`binning`]: thresholds of the at most 255 bins of each feature and the bins of the
//!   samples (`binning.py`, `_binning.pyx`)
//! - [`histogram`]: gradient sums per bin (`histogram.pyx`)
//! - [`splitting`]: the best split of a node (`splitting.pyx`)
//! - [`grower`]: one tree, best split first (`grower.py`, `_gradient_boosting.pyx`)
//! - [`predictor`]: a fitted tree and its prediction (`predictor.py`, `_predictor.pyx`)
//! - [`loss`]: the half squared error (`sklearn/_loss`)
//! - [`gradient_boosting`]: fit and predict of the regressor (`gradient_boosting.py`)
//! - [`random`]: numpy's legacy `RandomState`, which selects the rows for the thresholds
//!   of a matrix of more than 200 000 rows
//!
//! Not ported, because the reference does not use them: sample weights (non-constant
//! hessians), early stopping with its validation split and scorer, other losses,
//! categorical features, interaction constraints, feature subsampling, `max_depth`, warm
//! starts and the persistence with joblib.
//!
//! The golden cases in `parity/golden/gbm` are replayed bit for bit in `tests/`.

pub mod binning;
mod error;
pub mod gradient_boosting;
pub mod grower;
pub mod histogram;
pub mod loss;
pub mod predictor;
pub mod random;
pub mod splitting;

pub use error::ValueError;
pub use gradient_boosting::{HistGradientBoostingRegressor, Params};
pub use splitting::MonotonicConstraint;
