/* C interface of the shim between the Rust crate eos-linprog and HiGHS.
 *
 * The shim does what scipy's `_highs_wrapper` does (scipy 1.17.1,
 * scipy/optimize/_highspy/_highs_wrapper.py) with the same calls of the C++ interface of
 * HiGHS that scipy's Python binding makes. `src/highs.rs` declares the same types in Rust:
 * change both together.
 *
 * Exceptions: no C++ exception leaves a function of this header. Each function is declared
 * `noexcept` in C++ and catches every exception. `eos_highs_solve` and
 * `eos_highs_record_test_exception` record the class and the text of the exception: their
 * handlers cannot throw, they hand `what()`, a `const char*`, to the text sink of the caller
 * without allocating, and the sink does not unwind. `eos_highs_effective_options` and
 * `eos_highs_version` return -1 for an exception and record neither class nor text. An
 * exception that still escaped would end the process in `std::terminate`, never unwind
 * into Rust.
 */
#ifndef EOS_HIGHS_H_
#define EOS_HIGHS_H_

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
#define EOS_HIGHS_NOEXCEPT noexcept
extern "C" {
#else
#define EOS_HIGHS_NOEXCEPT
#endif

/* Which `return` of `_highs_wrapper` was taken. */
enum {
  /* A C++ exception left HiGHS; `error_kind` and the text the sink receives as
   * EOS_HIGHS_TEXT_ERROR describe it. */
  EOS_HIGHS_EXCEPTION = -1,
  /* `passOptions` returned an error. */
  EOS_HIGHS_OPTIONS_ERROR = 0,
  /* `passModel` returned an error. */
  EOS_HIGHS_MODEL_ERROR = 1,
  /* `run` returned an error. */
  EOS_HIGHS_RUN_ERROR = 2,
  /* The model status is not optimal: no solution is read. */
  EOS_HIGHS_NOT_OPTIMAL = 3,
  /* Optimal: the solution arrays are filled. */
  EOS_HIGHS_OPTIMAL = 4
};

/* The exception classes pybind11 translates to different Python exceptions. */
enum {
  EOS_HIGHS_ERROR_NONE = 0,
  EOS_HIGHS_ERROR_RUNTIME = 1,   /* std::exception and unknown: RuntimeError */
  EOS_HIGHS_ERROR_MEMORY = 2,    /* std::bad_alloc: MemoryError */
  EOS_HIGHS_ERROR_VALUE = 3,     /* domain_error, invalid_argument, length_error,
                                    range_error: ValueError */
  EOS_HIGHS_ERROR_INDEX = 4,     /* std::out_of_range: IndexError */
  EOS_HIGHS_ERROR_OVERFLOW = 5   /* std::overflow_error: OverflowError */
};

/* Bits of `rejected_options`: options scipy warns about and does not set. */
enum { EOS_HIGHS_REJECTED_TIME_LIMIT = 1 };

/* Which text a call of the text sink carries. */
enum { EOS_HIGHS_TEXT_MESSAGE = 0, EOS_HIGHS_TEXT_ERROR = 1 };

/* Receives a text of the shim, `length` bytes at `text` (no closing 0 is needed), and
 * copies it: the text lives only during the call. `which` is EOS_HIGHS_TEXT_*. The caller
 * of `eos_highs_solve` provides it; it must not unwind (a Rust `extern "C"` function, which
 * aborts on a panic). The shim hands texts over whole, so none is cut, and its exception
 * handlers do not allocate for them. */
typedef void (*EosHighsTextSink)(void* context, int32_t which, const char* text,
                                 size_t length);

/* The linear program `lhs <= A x <= rhs`, `lb <= x <= ub`, minimise `c x`; A column-wise. */
typedef struct {
  int32_t num_col;
  int32_t num_row;
  const double* col_cost;  /* num_col */
  const double* col_lower; /* num_col */
  const double* col_upper; /* num_col */
  const double* row_lower; /* num_row */
  const double* row_upper; /* num_row */
  const int32_t* a_start;  /* num_col + 1 */
  const int32_t* a_index;  /* a_start[num_col] */
  const double* a_value;   /* a_start[num_col] */
} EosHighsLp;

/* The options scipy's `linprog(method="highs")` sets, and the one of the caller. */
typedef struct {
  int32_t has_time_limit;
  double time_limit;
} EosHighsOptions;

typedef struct {
  int32_t stage;         /* EOS_HIGHS_* */
  int32_t model_status;  /* HighsModelStatus as int */
  int32_t rejected_options;
  int32_t error_kind;    /* EOS_HIGHS_ERROR_* */
  int64_t simplex_nit;
  int64_t ipm_nit;
  int64_t crossover_nit;
  double objective_function_value;
  /* The solution, written only for EOS_HIGHS_OPTIMAL. The caller allocates. */
  double* col_value;   /* num_col */
  double* col_dual;    /* num_col */
  uint8_t* col_status; /* num_col, HighsBasisStatus */
  double* row_value;   /* num_row */
  double* row_dual;    /* num_row */
  /* Receives the texts: the message as `_highs_wrapper` builds it (EOS_HIGHS_TEXT_MESSAGE)
   * unless an exception was caught, else `what()` of the exception (EOS_HIGHS_TEXT_ERROR).
   * Set by the caller; the shim calls it at most once per text and passes `sink_context`. */
  EosHighsTextSink sink;
  void* sink_context;
} EosHighsResult;

/* Solves the program. Returns `result->stage`. Not safe to call from several threads at
 * once, and the calling thread must not end (see worker.rs). The caller checks the float
 * environment of the thread first (`eos_highs_float_environment`). */
int32_t eos_highs_solve(const EosHighsLp* lp, const EosHighsOptions* options,
                        EosHighsResult* result) EOS_HIGHS_NOEXCEPT;

/* Writes the value of every HiGHS option after the options of `eos_highs_solve` were
 * passed, one `name=value` per line (bool as true/false, double as the 16 hex digits of its
 * bits) with a closing 0. Returns the length without the 0, or -1 if `capacity` is too
 * small or an exception was caught. */
int64_t eos_highs_effective_options(const EosHighsOptions* options, char* buffer,
                                    size_t capacity) EOS_HIGHS_NOEXCEPT;

/* Writes `major.minor.patch githash` of the compiled HiGHS with a closing 0. Returns the
 * length without the 0, or -1 if `capacity` is too small or an exception was caught. */
int64_t eos_highs_version(char* buffer, size_t capacity) EOS_HIGHS_NOEXCEPT;

/* Bits of `eos_highs_float_environment`: how the floating point environment of the calling
 * thread differs from IEEE 754 defaults, under which the reference was measured. */
enum {
  /* A subnormal result is flushed to zero (flush-to-zero, set by `-ffast-math` at link). */
  EOS_HIGHS_FLOAT_FLUSHES_SUBNORMAL_RESULTS = 1,
  /* A subnormal operand is read as zero (denormals-are-zero, the same). */
  EOS_HIGHS_FLOAT_ZEROES_SUBNORMAL_OPERANDS = 2,
  /* Results are not rounded to nearest. */
  EOS_HIGHS_FLOAT_NOT_ROUNDING_TO_NEAREST = 4
};

/* Computes, on the calling thread, a quotient with a subnormal result, a sum with a
 * subnormal operand and three sums whose rounding tells the rounding mode, from volatile
 * values no compiler can fold, and returns the EOS_HIGHS_FLOAT_* bits of what differs (0
 * for the environment of the reference). Cheap: five operations. */
uint32_t eos_highs_float_environment(void) EOS_HIGHS_NOEXCEPT;

/* For the tests of the crate, on x86-64: sets flush-to-zero (`mode` bit 0),
 * denormals-are-zero (bit 1) and the rounding (bits 2 and 3: 0 to nearest, 1 down, 2 up,
 * 3 toward zero) in the MXCSR of the calling thread and returns the MXCSR before.
 * `eos_highs_test_restore_float_mode` sets that value again. On other machines both do
 * nothing and the first returns 0. */
uint32_t eos_highs_test_set_float_mode(uint32_t mode) EOS_HIGHS_NOEXCEPT;
void eos_highs_test_restore_float_mode(uint32_t saved) EOS_HIGHS_NOEXCEPT;

/* For the tests of the crate: throws an exception of class `exception` with the text
 * `text` (closed by a 0) and records it as `eos_highs_solve` records an exception of HiGHS, with the same
 * handlers. Classes: 0 std::bad_alloc (its own text), 1 std::domain_error,
 * 2 std::invalid_argument, 3 std::length_error, 4 std::out_of_range, 5 std::range_error,
 * 6 std::overflow_error, 7 std::runtime_error, 8 std::logic_error, 9 an int (not a
 * std::exception). Returns `result->stage`, which is EOS_HIGHS_EXCEPTION. */
int32_t eos_highs_record_test_exception(int32_t exception, const char* text,
                                        EosHighsResult* result) EOS_HIGHS_NOEXCEPT;

#ifdef __cplusplus
}
#endif

#endif /* EOS_HIGHS_H_ */
