//! prediction/interpolator.py. The installed minute-load probability table.
use eos_data::{DataError, Result};
use eos_numeric::{NdArray, np, py};
use eos_scipy::gridinterpolator::{
    GridInterpolatorBackend as Backend, SwitchableGridInterpolator, load_grid_interpolator,
};
use std::collections::HashMap;

/// fixed_order_dot, including strict length checking.
pub fn fixed_order_dot(a: &[f64], b: &[f64]) -> Result<f64> {
    if a.len() != b.len() {
        return Err(DataError::value(if a.len() > b.len() {
            "zip() argument 2 is shorter than argument 1"
        } else {
            "zip() argument 2 is longer than argument 1"
        }));
    }
    Ok(a.iter().zip(b).fold(0., |s, (x, y)| s + x * y))
}
/// An EOSLoadInterpolator owned by the caller, with bounded distribution and per-run caches.
pub struct Interpolator {
    grid: SwitchableGridInterpolator,
    backend: Backend,
    distributions: HashMap<u64, Vec<f64>>,
    direct: HashMap<(u64, u64), f64>,
}
impl Interpolator {
    /// Read only the table shipped with EOS.
    pub fn new(backend: Backend) -> Result<Self> {
        let table = load_grid_interpolator(include_bytes!(
            "../../../../src/akkudoktoreos/data/regular_grid_interpolator.pkl"
        ))
        .map_err(|e| DataError::value(e.to_string()))?;
        Ok(Self {
            grid: SwitchableGridInterpolator::new(table),
            backend,
            distributions: HashMap::new(),
            direct: HashMap::new(),
        })
    }
    /// Clear the per-run cache on an energy management generation change.
    pub fn begin_run(&mut self) {
        self.direct.clear()
    }
    fn bounded(&self, load: f64) -> f64 {
        let axis = self.grid.grid()[0];
        py::min(py::max(load, axis[0]), axis[axis.len() - 1])
    }
    fn probabilities(&self, mean: f64, levels: &[f64]) -> Result<Vec<f64>> {
        let points = NdArray::from_vec(
            &[levels.len(), 2],
            levels.iter().flat_map(|&v| [mean, v]).collect(),
        )
        .map_err(|e| DataError::value(e.to_string()))?;
        let values = self
            .grid
            .call(self.backend, &points)
            .map_err(|e| DataError::value(e.to_string()))?;
        Ok(values.as_slice().to_vec())
    }
    /// Legacy cumulative probability, including the 1 W offset in arange's stop.
    pub fn calculate_self_consumption(&self, load: f64, pv: f64) -> Result<f64> {
        if pv.is_nan() {
            return Err(DataError::value("arange: cannot compute length"));
        }
        let axis = self.grid.grid()[1];
        let stop = np::clip(pv, 0., axis[axis.len() - 1]) + 1.;
        let levels: Vec<_> = (0..axis.len())
            .map(|i| i as f64 * 50.)
            .take_while(|&v| v < stop)
            .collect();
        Ok(np::clip(
            np::sum(&self.probabilities(self.bounded(load), &levels)?),
            0.,
            1.,
        ))
    }
    /// Expected direct power after rescaling the load bins to preserve the mean.
    pub fn calculate_expected_direct_consumption(&mut self, load: f64, pv: f64) -> Result<f64> {
        let key = (load.to_bits(), pv.to_bits());
        if let Some(&answer) = self.direct.get(&key) {
            return Ok(answer);
        }
        let load = py::max(load, 0.);
        let pv = py::max(pv, 0.);
        if load == 0. || pv == 0. {
            return Ok(0.);
        }
        let mean = self.bounded(load);
        let levels = self.grid.grid()[1];
        let index = mean.to_bits();
        if !self.distributions.contains_key(&index) {
            let mut probabilities = self.probabilities(mean, levels)?;
            for p in &mut probabilities {
                *p = np::maximum(*p, 0.)
            }
            let sum = np::sum(&probabilities);
            if sum > 0. || sum.is_nan() {
                for p in &mut probabilities {
                    *p /= sum
                }
            }
            if self.distributions.len() >= 4096 {
                self.distributions.clear()
            }
            self.distributions.insert(index, probabilities);
        }
        let probs = &self.distributions[&index];
        let modeled = fixed_order_dot(probs, levels)?;
        if modeled <= 0. {
            return Ok(0.);
        }
        let normalized: Vec<_> = levels
            .iter()
            .map(|x| np::minimum(x * (load / modeled), pv))
            .collect();
        let answer = py::min(
            py::max(fixed_order_dot(probs, &normalized)?, 0.),
            py::min(load, pv),
        );
        if self.direct.len() >= 8192 {
            self.direct.clear()
        }
        self.direct.insert(key, answer);
        Ok(answer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_run_reuses_the_distribution_only() {
        let mut table = Interpolator::new("numpy".parse().unwrap()).unwrap();
        let direct = table
            .calculate_expected_direct_consumption(450., 120.)
            .unwrap();
        assert!(direct > 0. && direct <= 120.);
        assert_eq!(table.direct.len(), 1);
        table.begin_run();
        assert!(table.direct.is_empty());
        assert_eq!(table.distributions.len(), 1);
        assert_eq!(
            table
                .calculate_expected_direct_consumption(450., 120.)
                .unwrap(),
            direct
        );
    }
}
