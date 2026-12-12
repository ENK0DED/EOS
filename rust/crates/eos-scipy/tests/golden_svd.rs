//! Replays the golden cases of `scipy.linalg.svd` (`parity/targets/scipypieces.py`), bit
//! for bit.

mod common;

use common::{arrays, list_of};
use eos_numeric::NdArray;
use eos_parity::{Case, Error, Report, Value};
use eos_scipy::linalg::{Svd, svd};

/// Returns the three results as scipy returns them.
fn value(result: &Svd) -> Value {
    let s = NdArray::from_vec(&[result.s.len()], result.s.clone()).expect("one dimension");
    Value::map([
        ("u", Value::from(&result.u)),
        ("s", Value::from(&s)),
        ("vh", Value::from(&result.vh)),
    ])
}

fn replay_each(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let (mut u, mut s, mut vh) = (Vec::new(), Vec::new(), Vec::new());
        for matrix in &arrays(call, "a")?[..call.sweep_count()?] {
            let result = svd(matrix).expect("a finite matrix");
            s.push(NdArray::from_vec(&[result.s.len()], result.s).expect("one dimension"));
            u.push(result.u);
            vh.push(result.vh);
        }
        report.add(call.compare_result(Value::map([
            ("u", list_of(&u)),
            ("s", list_of(&s)),
            ("vh", list_of(&vh)),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn svd_of_random_matrices_of_every_shape() -> Result<(), Error> {
    replay_each("scipy/linalg/svd_each_random")
}

#[test]
fn svd_through_the_branches_of_the_qr_iteration() -> Result<(), Error> {
    replay_each("scipy/linalg/svd_each_special")
}

#[test]
fn svd_of_the_matrices_of_a_trust_region_step() -> Result<(), Error> {
    replay_each("scipy/linalg/svd_each_trust_region")
}

#[test]
fn svd_raises_like_scipy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/linalg/svd_errors")?.calls {
        let matrix = call.arg("a")?.to_ndarray_f64()?;
        report.add(call.compare_outcome(svd(&matrix).map(|result| value(&result))));
    }
    report.finish();
    Ok(())
}
