//! Replays the golden cases of the solver layer (`parity/targets/linprog.py`): the sparse
//! matrices, the options and the input of HiGHS, and the results of `linprog`, bit for bit.

use eos_linprog::{
    CsrMatrix, Entry, LinprogError, OptimizeResult, Options, Problem, Sensitivity, SparseError,
    check_result, effective_options, highs_input, highs_version, linprog, status_message,
};
use eos_parity::{Alias, Call, Case, Error, Report, Value};

/// A program as the wrappers of the target take it: both matrices in coordinate form.
#[derive(Debug, Clone)]
struct Program {
    c: Vec<f64>,
    ub_value: Vec<f64>,
    ub_row: Vec<i64>,
    ub_column: Vec<i64>,
    ub_shape: [usize; 2],
    b_ub: Vec<f64>,
    eq_value: Vec<f64>,
    eq_row: Vec<i64>,
    eq_column: Vec<i64>,
    eq_shape: [usize; 2],
    b_eq: Vec<f64>,
    /// Lower and upper bounds, row by row.
    bounds: Vec<f64>,
}

fn shape(value: &Value) -> Result<[usize; 2], Error> {
    let items = value.as_list()?;
    assert_eq!(items.len(), 2, "a shape has two numbers");
    Ok([items[0].as_usize()?, items[1].as_usize()?])
}

impl Program {
    fn of(call: &Call) -> Result<Self, Error> {
        Ok(Self {
            c: call.arg("c")?.to_f64s()?,
            ub_value: call.arg("ub_value")?.to_f64s()?,
            ub_row: call.arg("ub_row")?.to_i64s()?,
            ub_column: call.arg("ub_column")?.to_i64s()?,
            ub_shape: shape(call.arg("ub_shape")?)?,
            b_ub: call.arg("b_ub")?.to_f64s()?,
            eq_value: call.arg("eq_value")?.to_f64s()?,
            eq_row: call.arg("eq_row")?.to_i64s()?,
            eq_column: call.arg("eq_column")?.to_i64s()?,
            eq_shape: shape(call.arg("eq_shape")?)?,
            b_eq: call.arg("b_eq")?.to_f64s()?,
            bounds: call.arg("bounds")?.to_f64s()?,
        })
    }

    /// Builds both matrices as `heatplan._Rows.matrix` does.
    fn matrices(&self) -> Result<(CsrMatrix, CsrMatrix), SparseError> {
        Ok((
            matrix(&self.ub_value, &self.ub_row, &self.ub_column, self.ub_shape)?,
            matrix(&self.eq_value, &self.eq_row, &self.eq_column, self.eq_shape)?,
        ))
    }

    fn bound_pairs(&self) -> Vec<[f64; 2]> {
        self.bounds.as_chunks::<2>().0.to_vec()
    }

    /// Calls `run` with the program as the arguments of `linprog`.
    fn with_problem<T>(&self, run: impl FnOnce(&Problem<'_>) -> T) -> T {
        let (a_ub, a_eq) = self
            .matrices()
            .expect("the recorded matrices are valid for scipy");
        let bounds = self.bound_pairs();
        run(&Problem {
            c: &self.c,
            a_ub: &a_ub,
            b_ub: &self.b_ub,
            a_eq: &a_eq,
            b_eq: &self.b_eq,
            bounds: &bounds,
        })
    }
}

fn matrix(
    value: &[f64],
    row: &[i64],
    column: &[i64],
    shape: [usize; 2],
) -> Result<CsrMatrix, SparseError> {
    let entries: Vec<Entry> = value
        .iter()
        .zip(row)
        .zip(column)
        .map(|((&value, &row), &column)| Entry { row, column, value })
        .collect();
    CsrMatrix::from_entries(&entries, shape[0], shape[1])
}

fn integers(values: impl IntoIterator<Item = usize>) -> Value {
    Value::from(
        values
            .into_iter()
            .map(|value| i64::try_from(value).expect("an index fits 64 bits"))
            .collect::<Vec<i64>>(),
    )
}

fn optional_floats(values: Option<&Vec<f64>>) -> Value {
    values.map_or(Value::Null, |values| Value::from(values.clone()))
}

fn sensitivity(part: &Sensitivity) -> Value {
    Value::map([
        ("residual", optional_floats(part.residual.as_ref())),
        ("marginals", optional_floats(part.marginals.as_ref())),
    ])
}

fn warnings(messages: &[String]) -> Value {
    Value::list(
        messages
            .iter()
            .map(|message| Value::from(format!("OptimizeWarning: {message}").as_str())),
    )
}

/// The result as the wrapper `solve` of the target returns it.
fn result_value(result: &OptimizeResult) -> Value {
    Value::map([
        ("x", optional_floats(result.x.as_ref())),
        ("fun", result.fun.map_or(Value::Null, Value::from)),
        ("slack", optional_floats(result.slack.as_ref())),
        ("con", optional_floats(result.con.as_ref())),
        ("status", Value::from(result.status)),
        ("success", Value::from(result.success)),
        ("message", Value::from(result.message.as_str())),
        ("nit", Value::from(result.nit)),
        (
            "crossover_nit",
            result.crossover_nit.map_or(Value::Null, Value::from),
        ),
        ("ineqlin", sensitivity(&result.ineqlin)),
        ("eqlin", sensitivity(&result.eqlin)),
        ("lower", sensitivity(&result.lower)),
        ("upper", sensitivity(&result.upper)),
        ("warnings", warnings(&result.warnings)),
    ])
}

/// Checks the alias groups of a recorded result of `solve`. scipy's `OptimizeResult` holds
/// `slack` as `ineqlin.residual` and `con` as `eqlin.residual`, one array each
/// (`_linprog_highs`); the port returns two equal vectors for each pair, which no caller
/// tells apart: `plan_heat` reads `status`, `message` and `x` only, and writes nothing.
fn check_aliases_of_solve(call: &Call, outcome: &Result<OptimizeResult, LinprogError>) {
    let aliases = call.aliases();
    assert!(
        aliases.before.is_empty(),
        "{}: arguments are copies",
        call.place()
    );
    let recorded: Vec<Vec<String>> = aliases
        .after
        .iter()
        .map(|alias| match alias {
            Alias::Same { paths } => paths.iter().map(ToString::to_string).collect(),
            Alias::Overlap { .. } => panic!("{}: a result shares no memory", call.place()),
        })
        .collect();
    let mut expected = Vec::new();
    if let Ok(result) = outcome {
        for (name, values, residual) in [
            ("slack", &result.slack, &result.ineqlin.residual),
            ("con", &result.con, &result.eqlin.residual),
        ] {
            let bits = |values: &Option<Vec<f64>>| {
                values.as_ref().map(|values| {
                    values
                        .iter()
                        .map(|value| value.to_bits())
                        .collect::<Vec<_>>()
                })
            };
            assert_eq!(bits(values), bits(residual), "{}: {name}", call.place());
            if values.is_some() {
                expected.push(vec![
                    format!("result.{name}"),
                    format!(
                        "result.{}lin.residual",
                        if name == "slack" { "ineq" } else { "eq" }
                    ),
                ]);
            }
        }
    }
    assert_eq!(recorded, expected, "{}", call.place());
}

fn replay_solve(case: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(case)?.calls {
        let program = Program::of(call)?;
        let options = Options {
            time_limit: call.arg("time_limit")?.as_optional_f64()?,
        };
        let outcome = program.with_problem(|problem| linprog(problem, &options));
        check_aliases_of_solve(call, &outcome);
        report.add(call.compare_outcome(outcome.map(|result| result_value(&result))));
    }
    assert!(report.compared() > 0);
    report.finish();
    Ok(())
}

#[test]
fn solve_heatplan() -> Result<(), Error> {
    replay_solve("linprog/solve_heatplan")
}

#[test]
fn solve_other() -> Result<(), Error> {
    replay_solve("linprog/solve_other")
}

#[test]
fn highs_input_of_scipy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("linprog/highs_input")?.calls {
        let outcome = Program::of(call)?.with_problem(highs_input);
        let wide = |values: &[i32]| {
            Value::from(
                values
                    .iter()
                    .map(|&value| i64::from(value))
                    .collect::<Vec<i64>>(),
            )
        };
        report.add(call.compare_outcome(outcome.map(|input| {
            Value::map([
                ("c", Value::from(input.c)),
                ("indptr", wide(&input.indptr)),
                ("indices", wide(&input.indices)),
                ("index_type", Value::from("int32")),
                ("data", Value::from(input.data)),
                ("lhs", Value::from(input.lhs)),
                ("rhs", Value::from(input.rhs)),
                ("lb", Value::from(input.lb)),
                ("ub", Value::from(input.ub)),
                ("integrality", Value::from(0_i64)),
            ])
        })));
    }
    report.finish();
    Ok(())
}

#[test]
fn csr_from_entries() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("linprog/csr_from_entries")?.calls {
        let built = matrix(
            &call.arg("value")?.to_f64s()?,
            &call.arg("row")?.to_i64s()?,
            &call.arg("column")?.to_i64s()?,
            [
                call.arg("rows")?.as_usize()?,
                call.arg("columns")?.as_usize()?,
            ],
        );
        report.add(call.compare_outcome(built.map(|matrix| {
            Value::map([
                ("indptr", integers(matrix.indptr().iter().copied())),
                ("indices", integers(matrix.indices().iter().copied())),
                ("data", Value::from(matrix.data())),
            ])
        })));
    }
    report.finish();
    Ok(())
}

#[test]
fn highs_options() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("linprog/highs_options")?.calls {
        let options = Options {
            time_limit: call.arg("time_limit")?.as_optional_f64()?,
        };
        let text = effective_options(&options).expect("HiGHS accepts the options of scipy");
        // The warning of scipy is the one `linprog` reports for the same options.
        let c = [1.0];
        let a_ub = matrix(&[-1.0], &[0], &[0], [1, 1]).expect("a valid matrix");
        let a_eq = matrix(&[], &[], &[], [0, 1]).expect("a valid matrix");
        let solved = linprog(
            &Problem {
                c: &c,
                a_ub: &a_ub,
                b_ub: &[-1.0],
                a_eq: &a_eq,
                b_eq: &[],
                bounds: &[[0.0, f64::INFINITY]],
            },
            &options,
        )
        .expect("the program is valid");
        report.add(call.compare_result(Value::map([
            ("options", Value::from(text.as_str())),
            ("warnings", warnings(&solved.warnings)),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn status_messages() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("linprog/status_message")?.calls {
        let code = i32::try_from(call.arg("code")?.as_i64()?).expect("a small number");
        let (status, text) = status_message(code, call.arg("message")?.as_str()?);
        report.add(call.compare_result(Value::list([
            Value::from(status),
            Value::from(text.as_str()),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn check_results() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("linprog/check_result")?.calls {
        let x = call.arg("x")?;
        let x = if x.is_null() {
            None
        } else {
            Some(x.to_f64s()?)
        };
        let bounds: Vec<[f64; 2]> = call.arg("bounds")?.to_f64s()?.as_chunks::<2>().0.to_vec();
        let checked = check_result(
            x.as_deref(),
            call.arg("fun")?.as_f64()?,
            call.arg("status")?.as_i64()?,
            &call.arg("slack")?.to_f64s()?,
            &call.arg("con")?.to_f64s()?,
            &bounds,
            call.arg("message")?.as_str()?,
        );
        report.add(call.compare_outcome(
            checked.map(|(status, text)| {
                Value::list([Value::from(status), Value::from(text.as_str())])
            }),
        ));
    }
    report.finish();
    Ok(())
}

#[test]
fn highs_is_the_one_of_scipy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("linprog/highs_version")?.calls {
        report.add(call.compare_result(Value::from(highs_version().as_str())));
    }
    report.finish();
    Ok(())
}

#[test]
fn a_long_row_with_a_repeated_entry_is_rejected() {
    // 17 entries in one row, column 3 twice: scipy adds them in the order of `std::sort`.
    let mut columns: Vec<i64> = (0..16).collect();
    columns.push(3);
    let values = vec![0.1; 17];
    let rows = vec![0; 17];
    assert_eq!(
        matrix(&values, &rows, &columns, [1, 16]),
        Err(SparseError::UnsupportedDuplicates { row: 0 })
    );
    // Without the repeated entry the order is unique.
    assert!(matrix(&values[..16], &rows[..16], &columns[..16], [1, 16]).is_ok());
}

// --------------------------------------------------------------------------- sweeps

/// Parts of a program a sweep changes (bits of `parts`), as in the target.
const COST: i64 = 1;
const MATRIX: i64 = 2;
const SIDES: i64 = 4;
const BOUNDS: i64 = 8;

/// `uniform` of the target: `count` numbers in [0, 1) from splitmix64.
fn uniform(seed: u64, count: usize) -> Vec<f64> {
    (1..=count as u64)
        .map(|index| {
            let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15_u64.wrapping_mul(index));
            z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            z ^= z >> 31;
            (z >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
        })
        .collect()
}

/// `digest` of the target: FNV-1a over the bit patterns, as a signed number.
fn digest(arrays: &[&[f64]]) -> i64 {
    let mut value = 0xCBF2_9CE4_8422_2325_u64;
    for array in arrays {
        for word in *array {
            value = (value ^ word.to_bits()).wrapping_mul(0x0100_0000_01B3);
        }
    }
    value.cast_signed()
}

/// `variant` of the target.
fn variant(program: &Program, seed: u64, amplitude: f64, parts: i64, levels: i64) -> Program {
    let mut changed = program.clone();
    let arrays: [(&mut Vec<f64>, i64); 6] = [
        (&mut changed.c, COST),
        (&mut changed.ub_value, MATRIX),
        (&mut changed.b_ub, SIDES),
        (&mut changed.eq_value, MATRIX),
        (&mut changed.b_eq, SIDES),
        (&mut changed.bounds, BOUNDS),
    ];
    let total = arrays.iter().map(|(array, _)| array.len()).sum();
    let mut stream = uniform(seed, total).into_iter();
    for (array, part) in arrays {
        for value in array.iter_mut() {
            let mut u = stream.next().expect("one number per value");
            if levels > 0 {
                u = (u * levels as f64).floor() / levels as f64;
            }
            let factor = 1.0 + amplitude * (2.0 * u - 1.0);
            if parts & part != 0 {
                *value *= factor;
            }
        }
    }
    changed
}

#[test]
fn solve_variants() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("linprog/solve_variants")?.calls {
        let program = Program::of(call)?;
        let seed = u64::try_from(call.arg("seed")?.as_i64()?).expect("a positive seed");
        let amplitude = call.arg("amplitude")?.as_f64()?;
        let parts = call.arg("parts")?.as_i64()?;
        let levels = call.arg("levels")?.as_i64()?;
        let mut found: [Vec<i64>; 6] = Default::default();
        let mut fun = Vec::new();
        let mut success = Vec::new();
        let mut message = Vec::new();
        let mut crossover_nit = Vec::new();
        for index in 0..call.arg("count")?.as_usize()? {
            let changed = variant(&program, seed + index as u64, amplitude, parts, levels);
            let input = digest(&[
                &changed.c,
                &changed.ub_value,
                &changed.b_ub,
                &changed.eq_value,
                &changed.b_eq,
                &changed.bounds,
            ]);
            let result = changed
                .with_problem(|problem| linprog(problem, &Options::default()))
                .expect("a variant of a valid program is valid");
            success.push(Value::from(result.success));
            message.push(Value::from(result.message.as_str()));
            crossover_nit.push(result.crossover_nit.map_or(Value::Null, Value::from));
            let residuals = match (
                &result.ineqlin.residual,
                &result.eqlin.residual,
                &result.lower.residual,
                &result.upper.residual,
            ) {
                (Some(ineq), Some(eq), Some(lower), Some(upper)) => {
                    digest(&[ineq, eq, lower, upper])
                }
                _ => 0,
            };
            let digests = match (
                &result.x,
                &result.slack,
                &result.con,
                &result.ineqlin.marginals,
                &result.eqlin.marginals,
                &result.lower.marginals,
                &result.upper.marginals,
            ) {
                (
                    Some(x),
                    Some(slack),
                    Some(con),
                    Some(ineq),
                    Some(eq),
                    Some(lower),
                    Some(upper),
                ) => {
                    fun.push(result.fun.expect("a solution has an objective value"));
                    [
                        digest(&[x]),
                        digest(&[x, slack, con, ineq, eq, lower, upper]),
                    ]
                }
                _ => {
                    fun.push(f64::NAN);
                    [0, 0]
                }
            };
            for (list, value) in found.iter_mut().zip([
                input,
                result.status,
                result.nit,
                digests[0],
                digests[1],
                residuals,
            ]) {
                list.push(value);
            }
        }
        let [input, status, nit, x, all, residuals] = found;
        report.add(call.compare_result(Value::map([
            ("input", Value::from(input)),
            ("status", Value::from(status)),
            ("nit", Value::from(nit)),
            ("x", Value::from(x)),
            ("all", Value::from(all)),
            ("residuals", Value::from(residuals)),
            ("fun", Value::from(fun)),
            ("success", Value::list(success)),
            ("message", Value::list(message)),
            ("crossover_nit", Value::list(crossover_nit)),
        ])));
    }
    report.finish();
    Ok(())
}
