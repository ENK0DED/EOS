//! The call of HiGHS: what `scipy/optimize/_highspy/_highs_wrapper.py:_highs_wrapper`
//! returns for a linear program without integer variables.
//!
//! The work is done by the C++ shim `shim/eos_highs.cpp`, which makes the calls of the
//! wrapper on the HiGHS compiled by `build.rs`. This module is the only place of the crate
//! with `unsafe`: the declarations of the C functions of the shim and their calls.
//!
//! What the shim guarantees (`shim/eos_highs.h`): no C++ exception leaves one of its
//! functions. Each is `noexcept` and catches every exception. The solve and the exception
//! probe of the tests record it with handlers that do not allocate and cannot throw: they
//! hand `what()` to [`receive_text`], a Rust function that copies it whole and cannot
//! unwind. The copy allocates: should the allocator fail there, Rust aborts the process,
//! where Python would raise `MemoryError`. The functions for the effective options and the
//! version return -1 for an exception and record neither class nor text: [`version`] then
//! gives an empty string and [`effective_options`] None. An exception that escaped anyway
//! would end the process in `std::terminate` (an abort), never unwind into Rust. The
//! functions are therefore declared `extern "C"` here, not `extern "C-unwind"`.
#![allow(unsafe_code)]

use std::ffi::{CStr, c_char, c_void};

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

/// `EOS_HIGHS_TEXT_MESSAGE` of `shim/eos_highs.h`.
const TEXT_MESSAGE: i32 = 0;
/// `EOS_HIGHS_TEXT_ERROR`.
const TEXT_ERROR: i32 = 1;

/// `EosHighsTextSink` of `shim/eos_highs.h`.
type TextSink = unsafe extern "C" fn(*mut c_void, i32, *const c_char, usize);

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
    sink: TextSink,
    sink_context: *mut c_void,
}

/// The texts the shim hands to [`receive_text`] during a call.
#[derive(Default)]
struct Texts {
    /// The message of the result.
    message: Option<String>,
    /// `what()` of a C++ exception.
    error: Option<String>,
}

/// `EosHighsTextSink`: copies a text of the shim into the [`Texts`] at `context`.
///
/// The shim calls it from its exception handlers too, so it must not unwind: a panic here
/// aborts the process, as every panic in an `extern "C"` function does. The copy
/// allocates; a failed allocation aborts the process too (Rust's allocation error handler),
/// it does not unwind. Bytes that are not UTF-8 become U+FFFD.
///
/// # Safety
///
/// `context` points to the `Texts` of the running call, which nothing else touches during
/// it, and `text` to `length` readable bytes (or is anything if `length` is 0).
unsafe extern "C" fn receive_text(
    context: *mut c_void,
    which: i32,
    text: *const c_char,
    length: usize,
) {
    let bytes = if length == 0 {
        &[][..]
    } else {
        // SAFETY: the shim passes `length` readable bytes at `text`, alive during the call.
        unsafe { std::slice::from_raw_parts(text.cast::<u8>(), length) }
    };
    let copied = String::from_utf8_lossy(bytes).into_owned();
    // SAFETY: `context` is the `&mut Texts` the caller put into the result, exclusive to
    // this call of the shim, which runs on this thread.
    let texts = unsafe { &mut *context.cast::<Texts>() };
    if which == TEXT_ERROR {
        texts.error = Some(copied);
    } else if which == TEXT_MESSAGE {
        texts.message = Some(copied);
    }
}

impl RawResult {
    /// A result with no output arrays whose texts go to `texts`.
    fn empty(texts: &mut Texts) -> Self {
        Self {
            stage: STAGE_EXCEPTION,
            model_status: 0,
            rejected_options: 0,
            error_kind: 0,
            simplex_nit: 0,
            ipm_nit: 0,
            crossover_nit: 0,
            objective_function_value: 0.0,
            col_value: std::ptr::null_mut(),
            col_dual: std::ptr::null_mut(),
            col_status: std::ptr::null_mut(),
            row_value: std::ptr::null_mut(),
            row_dual: std::ptr::null_mut(),
            sink: receive_text,
            sink_context: std::ptr::from_mut(texts).cast::<c_void>(),
        }
    }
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
    fn eos_highs_float_environment() -> u32;
    #[cfg(all(test, target_arch = "x86_64"))]
    fn eos_highs_test_set_float_mode(mode: u32) -> u32;
    #[cfg(all(test, target_arch = "x86_64"))]
    fn eos_highs_test_restore_float_mode(saved: u32);
    #[cfg(test)]
    fn eos_highs_record_test_exception(
        exception: i32,
        text: *const c_char,
        result: *mut RawResult,
    ) -> i32;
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

    /// The class of an `EOS_HIGHS_ERROR_*` code of the shim.
    fn of_code(code: i32) -> Self {
        match code {
            2 => Self::Memory,
            3 => Self::Value,
            4 => Self::Index,
            5 => Self::Overflow,
            _ => Self::Runtime,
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

/// How the floating point environment of the solver thread differs from IEEE 754
/// defaults, the environment in which the reference returns its bits. `Display` says what
/// differs and the usual cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FloatEnvironment {
    /// Subnormal results are flushed to zero.
    pub flushes_subnormal_results: bool,
    /// Subnormal operands are read as zero.
    pub zeroes_subnormal_operands: bool,
    /// Results are not rounded to nearest.
    pub not_rounding_to_nearest: bool,
}

/// `EOS_HIGHS_FLOAT_*` of `shim/eos_highs.h`.
const FLOAT_FLUSHES_SUBNORMAL_RESULTS: u32 = 1;
const FLOAT_ZEROES_SUBNORMAL_OPERANDS: u32 = 2;
const FLOAT_NOT_ROUNDING_TO_NEAREST: u32 = 4;

impl FloatEnvironment {
    /// The environment of the bits `EOS_HIGHS_FLOAT_*`; None if nothing differs.
    fn of_bits(bits: u32) -> Option<Self> {
        (bits != 0).then_some(Self {
            flushes_subnormal_results: bits & FLOAT_FLUSHES_SUBNORMAL_RESULTS != 0,
            zeroes_subnormal_operands: bits & FLOAT_ZEROES_SUBNORMAL_OPERANDS != 0,
            not_rounding_to_nearest: bits & FLOAT_NOT_ROUNDING_TO_NEAREST != 0,
        })
    }
}

impl std::fmt::Display for FloatEnvironment {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let differences: Vec<&str> = [
            (
                self.flushes_subnormal_results,
                "subnormal results are flushed to zero",
            ),
            (
                self.zeroes_subnormal_operands,
                "subnormal operands are read as zero",
            ),
            (
                self.not_rounding_to_nearest,
                "results are not rounded to nearest",
            ),
        ]
        .into_iter()
        .filter_map(|(differs, text)| differs.then_some(text))
        .collect();
        write!(
            formatter,
            "the floating point environment of the solver thread is not the one of the \
             reference ({}); HiGHS would return other bits. A binary linked with -ffast-math \
             or -Ofast flushes subnormals in every thread (see vendor/README.md of eos-linprog)",
            differences.join(", ")
        )
    }
}

impl std::error::Error for FloatEnvironment {}

/// Why the wrapper returned no dict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum SolveError {
    /// A C++ exception, with the Python exception class it has in the reference and its
    /// whole text.
    Exception(ExceptionKind, String),
    /// Not an error of the reference: the floating point environment of the solver thread
    /// differs from the one of the reference, checked before the solve.
    FloatEnvironment(FloatEnvironment),
}

/// Checks the floating point environment of the calling thread with the shim, which is
/// compiled with the flags of HiGHS.
fn float_environment() -> Result<(), FloatEnvironment> {
    // SAFETY: the function takes no argument, computes with its own volatile doubles and is
    // `noexcept`.
    let bits = unsafe { eos_highs_float_environment() };
    FloatEnvironment::of_bits(bits).map_or(Ok(()), Err)
}

fn raw_options(time_limit: Option<f64>) -> RawOptions {
    RawOptions {
        has_time_limit: i32::from(time_limit.is_some()),
        time_limit: time_limit.unwrap_or(0.0),
    }
}

/// The output arrays of a solve, which the shim fills for an optimal result.
struct Outputs {
    col_value: Vec<f64>,
    col_dual: Vec<f64>,
    col_status: Vec<u8>,
    row_value: Vec<f64>,
    row_dual: Vec<f64>,
}

/// Solves the program with HiGHS as `_highs_wrapper` does.
///
/// Must run on the solver thread (`worker.rs`): HiGHS is neither safe to call from two
/// threads at once nor from a thread that ends.
///
/// # Errors
///
/// A C++ exception of HiGHS with the Python exception class it has in the reference;
/// [`SolveError::FloatEnvironment`] if the floating point environment of the thread is not
/// the one of the reference (checked before every solve, see [`float_environment`]).
pub(crate) fn solve(model: &Model, time_limit: Option<f64>) -> Result<WrapperResult, SolveError> {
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
    // The thread may have another environment than when it last solved: a job may change
    // it, and the first solve of the thread has no earlier check. Five operations.
    float_environment().map_err(SolveError::FloatEnvironment)?;
    let mut outputs = Outputs {
        col_value: vec![0.0_f64; num_col],
        col_dual: vec![0.0_f64; num_col],
        col_status: vec![0_u8; num_col],
        row_value: vec![0.0_f64; num_row],
        row_dual: vec![0.0_f64; num_row],
    };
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
    let mut texts = Texts::default();
    let mut raw = RawResult {
        col_value: outputs.col_value.as_mut_ptr(),
        col_dual: outputs.col_dual.as_mut_ptr(),
        col_status: outputs.col_status.as_mut_ptr(),
        row_value: outputs.row_value.as_mut_ptr(),
        row_dual: outputs.row_dual.as_mut_ptr(),
        ..RawResult::empty(&mut texts)
    };
    // SAFETY: every pointer of `lp` points to an array that lives until the call returns
    // and has the length the shim reads (checked above: `num_col` or `num_row` values, the
    // matrix arrays as `a_start` says). The output pointers of `raw` point to arrays of
    // `num_col` and `num_row` elements, which is what the shim writes; the sink context is
    // `texts`, which lives until the call returns and is not touched by this function
    // during the call. The function is `noexcept` and catches every C++ exception, so
    // nothing unwinds into Rust (an escaped exception would abort in `std::terminate`). The
    // only Rust code it calls is `receive_text`, which cannot unwind (a panic there aborts).
    // The caller runs on the one solver thread.
    unsafe { eos_highs_solve(&raw const lp, &raw const options, &raw mut raw) };
    wrapper_result(&raw, texts, outputs)
}

/// Reads the result of the shim as `_highs_wrapper` builds its dict.
fn wrapper_result(
    raw: &RawResult,
    texts: Texts,
    outputs: Outputs,
) -> Result<WrapperResult, SolveError> {
    if raw.stage == STAGE_EXCEPTION {
        let kind = ExceptionKind::of_code(raw.error_kind);
        return Err(SolveError::Exception(kind, texts.error.unwrap_or_default()));
    }
    let message = texts.message.unwrap_or_default();
    let solution = (raw.stage == STAGE_OPTIMAL).then(|| {
        let num_col = outputs.col_value.len();
        // Lagrangians for bounds based on column statuses
        let mut marg_lower = vec![0.0_f64; num_col];
        let mut marg_upper = vec![0.0_f64; num_col];
        for column in 0..num_col {
            if outputs.col_status[column] == BASIS_STATUS_LOWER {
                marg_lower[column] = outputs.col_dual[column];
            } else if outputs.col_status[column] == BASIS_STATUS_UPPER {
                marg_upper[column] = outputs.col_dual[column];
            }
        }
        Solution {
            x: outputs.col_value,
            row_value: outputs.row_value,
            row_dual: outputs.row_dual,
            marg_lower,
            marg_upper,
            fun: raw.objective_function_value,
        }
    });
    Ok(WrapperResult {
        model_status: raw.model_status,
        message,
        iterations: (raw.stage >= STAGE_NOT_OPTIMAL).then_some([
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
    if length < 0 {
        return None;
    }
    let bytes: Vec<u8> = buffer.iter().map(|&byte| byte as u8).collect();
    CStr::from_bytes_until_nul(&bytes)
        .ok()
        .map(|text| text.to_string_lossy().into_owned())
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
        // writable bytes and the shim writes at most that many (it returns -1 instead). The
        // function is `noexcept` and catches every C++ exception; it calls no Rust code.
        unsafe { eos_highs_effective_options(&raw const options, buffer, capacity) }
    })
}

/// Returns `major.minor.patch githash` of the compiled HiGHS.
pub(crate) fn version() -> String {
    shim_text(|buffer, capacity| {
        // SAFETY: `buffer` points to `capacity` writable bytes and the shim writes at most
        // that many (it returns -1 instead). The function reads constants only, is
        // `noexcept` and catches every C++ exception.
        unsafe { eos_highs_version(buffer, capacity) }
    })
    .unwrap_or_default()
}

/// Sets the float mode of the calling thread for a test (see
/// `eos_highs_test_set_float_mode`) and returns the mode to restore. x86-64 only, as the
/// tests that use it.
#[cfg(all(test, target_arch = "x86_64"))]
pub(crate) fn set_test_float_mode(mode: u32) -> u32 {
    // SAFETY: the function changes only the MXCSR of the calling thread; it is `noexcept`.
    unsafe { eos_highs_test_set_float_mode(mode) }
}

/// Restores the float mode [`set_test_float_mode`] returned.
#[cfg(all(test, target_arch = "x86_64"))]
pub(crate) fn restore_test_float_mode(saved: u32) {
    // SAFETY: as in `set_test_float_mode`.
    unsafe { eos_highs_test_restore_float_mode(saved) }
}

/// Throws a C++ exception of class `exception` (see `eos_highs_record_test_exception`) in
/// the shim and returns what [`solve`] returns for it.
#[cfg(test)]
pub(crate) fn record_test_exception(
    exception: i32,
    text: &str,
) -> Result<WrapperResult, SolveError> {
    let text = std::ffi::CString::new(text).expect("a text without 0");
    let mut texts = Texts::default();
    let mut raw = RawResult::empty(&mut texts);
    // SAFETY: `text` is a closed C string that lives until the call returns, the sink
    // context of `raw` is `texts`, untouched during the call. The function is `noexcept`
    // and catches the exception it throws; it writes no output array and calls only
    // `receive_text`, which cannot unwind.
    unsafe { eos_highs_record_test_exception(exception, text.as_ptr(), &raw mut raw) };
    wrapper_result(
        &raw,
        texts,
        Outputs {
            col_value: Vec::new(),
            col_dual: Vec::new(),
            col_status: Vec::new(),
            row_value: Vec::new(),
            row_dual: Vec::new(),
        },
    )
}

#[cfg(test)]
mod tests {
    use super::{ExceptionKind, SolveError, record_test_exception};

    #[test]
    fn each_exception_class_has_the_python_class_of_pybind11() {
        let classes = [
            (0, ExceptionKind::Memory, "std::bad_alloc"),
            (1, ExceptionKind::Value, "domain"),
            (2, ExceptionKind::Value, "invalid argument"),
            (3, ExceptionKind::Value, "length"),
            (4, ExceptionKind::Index, "out of range"),
            (5, ExceptionKind::Value, "range"),
            (6, ExceptionKind::Overflow, "overflow"),
            (7, ExceptionKind::Runtime, "runtime"),
            (8, ExceptionKind::Runtime, "logic"),
            (9, ExceptionKind::Runtime, "Caught an unknown exception!"),
        ];
        for (exception, kind, text) in classes {
            assert_eq!(
                record_test_exception(exception, text),
                Err(SolveError::Exception(kind, text.to_owned())),
                "exception class {exception}"
            );
        }
    }

    #[test]
    fn a_long_text_arrives_whole() {
        // Python shows `what()` whole; the shim hands it over without a buffer of its own.
        for length in [255, 256, 1023, 1024, 1025, 100_000] {
            let long: String = "0123456789".chars().cycle().take(length).collect();
            assert_eq!(
                record_test_exception(2, &long),
                Err(SolveError::Exception(ExceptionKind::Value, long.clone())),
                "a text of {length} bytes"
            );
        }
        let unicode = "Grenzwert überschritten: ∞ ".repeat(100);
        assert_eq!(
            record_test_exception(7, &unicode),
            Err(SolveError::Exception(
                ExceptionKind::Runtime,
                unicode.clone()
            ))
        );
    }
}
