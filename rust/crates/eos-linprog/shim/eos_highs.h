/* C interface of the shim between the Rust crate eos-linprog and HiGHS.
 *
 * The shim does what scipy's `_highs_wrapper` does (scipy 1.17.1,
 * scipy/optimize/_highspy/_highs_wrapper.py) with the same calls of the C++ interface of
 * HiGHS that scipy's Python binding makes. `src/highs.rs` declares the same types in Rust:
 * change both together.
 */
#ifndef EOS_HIGHS_H_
#define EOS_HIGHS_H_

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* Which `return` of `_highs_wrapper` was taken. */
enum {
  /* A C++ exception left HiGHS; `error_kind` and `error` describe it. */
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
  /* The message as `_highs_wrapper` builds it, UTF-8 with a closing 0. */
  char message[256];
  /* `what()` of the exception for EOS_HIGHS_EXCEPTION. */
  char error[512];
} EosHighsResult;

/* Solves the program. Returns `result->stage`. Never lets a C++ exception out. Not safe to
 * call from several threads at once, and the calling thread must not end (see worker.rs). */
int32_t eos_highs_solve(const EosHighsLp* lp, const EosHighsOptions* options,
                        EosHighsResult* result);

/* Writes the value of every HiGHS option after the options of `eos_highs_solve` were
 * passed, one `name=value` per line (bool as true/false, double as the 16 hex digits of its
 * bits) with a closing 0. Returns the length without the 0, or -1 if `capacity` is too
 * small or an exception was caught. */
int64_t eos_highs_effective_options(const EosHighsOptions* options, char* buffer,
                                    size_t capacity);

/* Writes `major.minor.patch githash` of the compiled HiGHS with a closing 0. Returns the
 * length without the 0, or -1 if `capacity` is too small. */
int64_t eos_highs_version(char* buffer, size_t capacity);

#ifdef __cplusplus
}
#endif

#endif /* EOS_HIGHS_H_ */
