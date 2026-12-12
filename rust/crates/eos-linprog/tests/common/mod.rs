//! The reference program of the thread tests: the heat plan of the house of
//! `scripts/heatplan_stress.py` (48 slots), read from the golden cases.

use eos_linprog::{CsrMatrix, Entry, OptimizeResult, Options, Problem, linprog};
use eos_parity::{Call, Case, Error, Value};

/// A program that owns its arrays, so that threads can share it.
pub struct OwnedProgram {
    c: Vec<f64>,
    a_ub: CsrMatrix,
    b_ub: Vec<f64>,
    a_eq: CsrMatrix,
    b_eq: Vec<f64>,
    bounds: Vec<[f64; 2]>,
}

fn matrix(call: &Call, name: &str) -> Result<CsrMatrix, Error> {
    let values = call.arg(&format!("{name}_value"))?.to_f64s()?;
    let rows = call.arg(&format!("{name}_row"))?.to_i64s()?;
    let columns = call.arg(&format!("{name}_column"))?.to_i64s()?;
    let entries: Vec<Entry> = values
        .iter()
        .zip(&rows)
        .zip(&columns)
        .map(|((&value, &row), &column)| Entry { row, column, value })
        .collect();
    let shape: Vec<usize> = call
        .arg(&format!("{name}_shape"))?
        .as_list()?
        .iter()
        .map(Value::as_usize)
        .collect::<Result<_, _>>()?;
    Ok(CsrMatrix::from_entries(&entries, shape[0], shape[1]).expect("a recorded matrix is valid"))
}

impl OwnedProgram {
    /// Loads the stress house and the `x` the reference found for it.
    pub fn stress_house() -> Result<(Self, Vec<f64>), Error> {
        let case = Case::load("linprog/solve_heatplan")?;
        let call = case
            .calls
            .iter()
            .find(|call| call.label == "stress house, 48 slots")
            .expect("the case holds the stress house");
        let program = Self {
            c: call.arg("c")?.to_f64s()?,
            a_ub: matrix(call, "ub")?,
            b_ub: call.arg("b_ub")?.to_f64s()?,
            a_eq: matrix(call, "eq")?,
            b_eq: call.arg("b_eq")?.to_f64s()?,
            bounds: call.arg("bounds")?.to_f64s()?.as_chunks::<2>().0.to_vec(),
        };
        let expected = call
            .result()
            .expect("the reference solved the stress house")
            .get("x")?
            .to_f64s()?;
        Ok((program, expected))
    }

    /// Solves the program without time limit.
    pub fn solve(&self) -> OptimizeResult {
        linprog(
            &Problem {
                c: &self.c,
                a_ub: &self.a_ub,
                b_ub: &self.b_ub,
                a_eq: &self.a_eq,
                b_eq: &self.b_eq,
                bounds: &self.bounds,
            },
            &Options::default(),
        )
        .expect("the stress house is a valid program")
    }
}

/// Returns whether a result holds exactly the solution of the reference.
pub fn is_expected(result: &OptimizeResult, expected: &[f64]) -> bool {
    result.x.as_ref().is_some_and(|x| {
        x.len() == expected.len()
            && x.iter()
                .zip(expected)
                .all(|(found, wanted)| found.to_bits() == wanted.to_bits())
    })
}
