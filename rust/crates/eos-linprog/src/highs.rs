//! The call of HiGHS: what `scipy/optimize/_highspy/_highs_wrapper.py:_highs_wrapper`
//! returns for a linear program without integer variables.
//!
//! The work is done by the C++ shim `shim/eos_highs.cpp`, which makes the calls of the
//! wrapper on the HiGHS compiled by `build.rs`. This module is the only place of the crate
//! with `unsafe`: the declaration of the three C functions of the shim and their calls.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char};

use crate::sparse::CscMatrix;

/// `HighsModelStatus::kOptimal` (`highs/lp_data/HConst.h`).
pub(crate) const MODEL_STATUS_OPTIMAL: i32 = 7;
/// `HighsBasisStatus::kLower`.
const BASIS_STATUS_LOWER: u8 = 0;
/// `HighsBasisStatus::kUpper`.
const BASIS_STATUS_UPPER: u8 = 2;

const STAGE_EXCEPTION: i32 = -1;
const STAGE_NOT_OPTIMAL: i32 = 3;
const STAGE_OPTIMAL: i32 = 4;
const REJECTED_TIME_LIMIT: i32 = 1;

/// `EosHighsLp` of `shim/eos_highs.h`.
#[repr(C)]
struct RawLp {
    num_col: i32,
    num_row: i32,
    col_cost: *const f64,
    col_lower: *const f64,
    col_upper: *const f64,
    row_lower: *const f64,
    row_upper: *const f64,
    a_start: *const i32,
    a_index: *const i32,
    a_value: *const f64,
}

/// `EosHighsOptions` of `shim/eos_highs.h`.
#[repr(C)]
struct RawOptions {
    has_time_limit: i32,
    time_limit: f64,
}

/// `EosHighsResult` of `shim/eos_highs.h`.
#[repr(C)]
struct RawResult {
    stage: i32,
    model_status: i32,
    rejected_options: i32,
    error_kind: i32,
    simplex_nit: i64,
    ipm_nit: i64,
    crossover_nit: i64,
    objective_function_value: f64,
    col_value: *mut f64,
    col_dual: *mut f64,
    col_status: *mut u8,
    row_value: *mut f64,
    row_dual: *mut f64,
    message: [c_char; 256],
    error: [c_char; 512],
}

unsafe extern "C" {
    fn eos_highs_solve(lp: *const RawLp, options: *const RawOptions, result: *mut RawResult)
    -> i32;
    fn eos_highs_effective_options(
        options: *const RawOptions,
        buffer: *mut c_char,
        capacity: usize,
    ) -> i64;
    fn eos_highs_version(buffer: *mut c_char, capacity: usize) -> i64;
}

/// The program as `_linprog_highs` hands it to the wrapper.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Model {
    /// Objective coefficients.
    pub(crate) cost: Vec<f64>,
    /// Lower bounds of the variables.
    pub(crate) col_lower: Vec<f64>,
    /// Upper bounds of the variables.
    pub(crate) col_upper: Vec<f64>,
    /// Lower sides of the rows.
    pub(crate) row_lower: Vec<f64>,
    /// Upper sides of the rows.
    pub(crate) row_upper: Vec<f64>,
    /// The constraint matrix, column-wise.
    pub(crate) matrix: CscMatrix,
}

/// The exception class of a C++ exception, as pybind11 translates it to Python.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExceptionKind {
    /// `RuntimeError`: `std::exception` and everything pybind11 does not know.
    Runtime,
    /// `MemoryError`: `std::bad_alloc`.
    Memory,
    /// `ValueError`: `std::domain_error`, `invalid_argument`, `length_error`, `range_error`.
    Value,
    /// `IndexError`: `std::out_of_range`.
    Index,
    /// `OverflowError`: `std::overflow_error`.
    Overflow,
}

impl ExceptionKind {
    /// The name of the Python exception class.
    #[must_use]
    pub fn python_type(self) -> &'static str {
        match self {
            Self::Runtime => "RuntimeError",
            Self::Memory => "MemoryError",
            Self::Value => "ValueError",
            Self::Index => "IndexError",
            Self::Overflow => "OverflowError",
        }
    }
}

/// The solution the wrapper reads when the model status is optimal.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Solution {
    /// `x`: the values of the variables.
    pub(crate) x: Vec<f64>,
    /// `rhs - row_value` is computed by the caller from this.
    pub(crate) row_value: Vec<f64>,
    /// `lambda`: the duals of the rows.
    pub(crate) row_dual: Vec<f64>,
    /// `marg_bnds[0]`: the duals of the variables at their lower bound, else 0.
    pub(crate) marg_lower: Vec<f64>,
    /// `marg_bnds[1]`: the duals of the variables at their upper bound, else 0.
    pub(crate) marg_upper: Vec<f64>,
    /// `fun`: the objective value.
    pub(crate) fun: f64,
}

/// The dict `_highs_wrapper` returns.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WrapperResult {
    /// `status`: the model status of HiGHS as a number.
    pub(crate) model_status: i32,
    /// `message`.
    pub(crate) message: String,
    /// `simplex_nit`, `ipm_nit` and `crossover_nit`; missing if HiGHS reported an error.
    pub(crate) iterations: Option<[i64; 3]>,
    /// The solution; missing unless the model status is optimal.
    pub(crate) solution: Option<Solution>,
    /// Whether scipy warned about the time limit and did not set it.
    pub(crate) time_limit_rejected: bool,
}

/// Returns the text of a buffer the shim filled, up to its closing 0.
fn text(buffer: &[c_char]) -> String {
    let bytes: Vec<u8> = buffer.iter().map(|&byte| byte as u8).collect();
    CStr::from_bytes_until_nul(&bytes)
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn raw_options(time_limit: Option<f64>) -> RawOptions {
    RawOptions {
        has_time_limit: i32::from(time_limit.is_some()),
        time_limit: time_limit.unwrap_or(0.0),
    }
}

/// Solves the program with HiGHS as `_highs_wrapper` does.
///
/// Must run on the solver thread (`worker.rs`): HiGHS is neither safe to call from two
/// threads at once nor from a thread that ends.
///
/// # Errors
///
/// A C++ exception of HiGHS with the Python exception class it has in the reference.
pub(crate) fn solve(
    model: &Model,
    time_limit: Option<f64>,
) -> Result<WrapperResult, (ExceptionKind, String)> {
    let num_col = model.cost.len();
    let num_row = model.row_lower.len();
    assert!(
        model.col_lower.len() == num_col
            && model.col_upper.len() == num_col
            && model.row_upper.len() == num_row
            && model.matrix.columns == num_col
            && model.matrix.rows == num_row
            && model.matrix.indptr.len() == num_col + 1
            && model.matrix.indptr.first() == Some(&0)
            && model.matrix.indptr.last().copied() == i32::try_from(model.matrix.data.len()).ok()
            && model.matrix.indices.len() == model.matrix.data.len(),
        "the arrays of the model do not have the sizes of the model"
    );
    let mut col_value = vec![0.0_f64; num_col];
    let mut col_dual = vec![0.0_f64; num_col];
    let mut col_status = vec![0_u8; num_col];
    let mut row_value = vec![0.0_f64; num_row];
    let mut row_dual = vec![0.0_f64; num_row];
    let lp = RawLp {
        num_col: i32::try_from(num_col).expect("checked with the matrix"),
        num_row: i32::try_from(num_row).expect("checked with the matrix"),
        col_cost: model.cost.as_ptr(),
        col_lower: model.col_lower.as_ptr(),
        col_upper: model.col_upper.as_ptr(),
        row_lower: model.row_lower.as_ptr(),
        row_upper: model.row_upper.as_ptr(),
        a_start: model.matrix.indptr.as_ptr(),
        a_index: model.matrix.indices.as_ptr(),
        a_value: model.matrix.data.as_ptr(),
    };
    let options = raw_options(time_limit);
    let mut raw = RawResult {
        stage: STAGE_EXCEPTION,
        model_status: 0,
        rejected_options: 0,
        error_kind: 0,
        simplex_nit: 0,
        ipm_nit: 0,
        crossover_nit: 0,
        objective_function_value: 0.0,
        col_value: col_value.as_mut_ptr(),
        col_dual: col_dual.as_mut_ptr(),
        col_status: col_status.as_mut_ptr(),
        row_value: row_value.as_mut_ptr(),
        row_dual: row_dual.as_mut_ptr(),
        message: [0; 256],
        error: [0; 512],
    };
    // SAFETY: every pointer of `lp` points to an array that lives until the call returns
    // and has the length the shim reads (checked above: `num_col` or `num_row` values, the
    // matrix arrays as `a_start` says). The output pointers of `raw` point to arrays of
    // `num_col` and `num_row` elements, which is what the shim writes. The shim catches
    // every C++ exception. The caller runs on the one solver thread.
    let stage = unsafe { eos_highs_solve(&raw const lp, &raw const options, &raw mut raw) };
    if stage == STAGE_EXCEPTION {
        let kind = match raw.error_kind {
            2 => ExceptionKind::Memory,
            3 => ExceptionKind::Value,
            4 => ExceptionKind::Index,
            5 => ExceptionKind::Overflow,
            _ => ExceptionKind::Runtime,
        };
        return Err((kind, text(&raw.error)));
    }
    let solution = (stage == STAGE_OPTIMAL).then(|| {
        // Lagrangians for bounds based on column statuses
        let mut marg_lower = vec![0.0_f64; num_col];
        let mut marg_upper = vec![0.0_f64; num_col];
        for column in 0..num_col {
            if col_status[column] == BASIS_STATUS_LOWER {
                marg_lower[column] = col_dual[column];
            } else if col_status[column] == BASIS_STATUS_UPPER {
                marg_upper[column] = col_dual[column];
            }
        }
        Solution {
            x: col_value,
            row_value,
            row_dual,
            marg_lower,
            marg_upper,
            fun: raw.objective_function_value,
        }
    });
    Ok(WrapperResult {
        model_status: raw.model_status,
        message: text(&raw.message),
        iterations: (stage >= STAGE_NOT_OPTIMAL).then_some([
            raw.simplex_nit,
            raw.ipm_nit,
            raw.crossover_nit,
        ]),
        solution,
        time_limit_rejected: raw.rejected_options & REJECTED_TIME_LIMIT != 0,
    })
}

/// Calls a function of the shim that writes text into a buffer.
fn shim_text(write: impl Fn(*mut c_char, usize) -> i64) -> Option<String> {
    let mut buffer: Vec<c_char> = vec![0; 1 << 16];
    let length = write(buffer.as_mut_ptr(), buffer.len());
    (length >= 0).then(|| text(&buffer))
}

/// Returns the value of every option of HiGHS after the options of a solve were passed, one
/// `name=value` per line: bools as `true` and `false`, floats as the 16 hex digits of their
/// bits. None if HiGHS rejects the options.
///
/// Must run on the solver thread like [`solve`].
pub(crate) fn effective_options(time_limit: Option<f64>) -> Option<String> {
    let options = raw_options(time_limit);
    shim_text(|buffer, capacity| {
        // SAFETY: `options` lives until the call returns, `buffer` points to `capacity`
        // writable bytes and the shim writes at most that many. It catches every exception.
        unsafe { eos_highs_effective_options(&raw const options, buffer, capacity) }
    })
}

/// Returns `major.minor.patch githash` of the compiled HiGHS.
pub(crate) fn version() -> String {
    shim_text(|buffer, capacity| {
        // SAFETY: `buffer` points to `capacity` writable bytes and the shim writes at most
        // that many. The function reads constants only.
        unsafe { eos_highs_version(buffer, capacity) }
    })
    .unwrap_or_default()
}
