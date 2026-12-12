// The shim between the Rust crate eos-linprog and HiGHS.
//
// It repeats, call by call, what scipy 1.17.1 does between `_linprog_highs` and HiGHS:
//
// - scipy/optimize/_highspy/_highs_wrapper.py:_highs_wrapper (fill a HighsLp, check and set
//   the options, passOptions, passModel, run, read status, info, solution and basis),
// - scipy/optimize/_highspy/highs_options.cpp:HighsOptionsManager (the option check),
// - the pybind11 binding of HiGHS (highs/highs_bindings.cpp), which maps each Python call
//   to the member function of `Highs` used here.
//
// The options are the ones `_linprog_highs` passes for `linprog(method="highs")` without
// user options: `presolve=True`, `highs_debug_level`, `log_to_console=False`,
// `output_flag=False`, `simplex_strategy` (dual) and, if given, `time_limit`. Options that
// `_linprog_highs` passes as None are skipped by the wrapper and keep the default of HiGHS.
//
// No exception leaves a function of this file that Rust calls: each is `noexcept`, catches
// everything and records it with `record_exception`, whose handlers do not allocate: they
// hand `what()` to the text sink of the caller, which copies it.

#include "eos_highs.h"

#include <cstdio>
#include <cstring>
#include <new>
#include <stdexcept>
#include <string>
#include <vector>

#include "Highs.h"
#include "lp_data/HighsOptions.h"

namespace {

// Hands the message to the sink of the caller, whole.
void set_message(EosHighsResult& out, const std::string& text) noexcept {
  out.sink(out.sink_context, EOS_HIGHS_TEXT_MESSAGE, text.data(), text.size());
}

// Hands `what()` of an exception to the sink of the caller, whole. Does not allocate and
// cannot throw: the sink copies the text and does not unwind.
void set_error(EosHighsResult& out, int32_t kind, const char* text) noexcept {
  out.error_kind = kind;
  out.sink(out.sink_context, EOS_HIGHS_TEXT_ERROR, text, std::strlen(text));
}

// Records the exception that is being handled, trying the classes in the order in which
// pybind11 tries them. Called only from inside a handler. No handler can throw: `what()` of
// a standard exception is noexcept, `set_error` does not allocate and the sink does not
// unwind.
void record_exception(EosHighsResult& out) noexcept {
  try {
    throw;
  } catch (const std::bad_alloc& e) {
    set_error(out, EOS_HIGHS_ERROR_MEMORY, e.what());
  } catch (const std::domain_error& e) {
    set_error(out, EOS_HIGHS_ERROR_VALUE, e.what());
  } catch (const std::invalid_argument& e) {
    set_error(out, EOS_HIGHS_ERROR_VALUE, e.what());
  } catch (const std::length_error& e) {
    set_error(out, EOS_HIGHS_ERROR_VALUE, e.what());
  } catch (const std::out_of_range& e) {
    set_error(out, EOS_HIGHS_ERROR_INDEX, e.what());
  } catch (const std::range_error& e) {
    set_error(out, EOS_HIGHS_ERROR_VALUE, e.what());
  } catch (const std::overflow_error& e) {
    set_error(out, EOS_HIGHS_ERROR_OVERFLOW, e.what());
  } catch (const std::exception& e) {
    set_error(out, EOS_HIGHS_ERROR_RUNTIME, e.what());
  } catch (...) {
    set_error(out, EOS_HIGHS_ERROR_RUNTIME, "Caught an unknown exception!");
  }
  out.stage = EOS_HIGHS_EXCEPTION;
}

// Sets every output field to its value before a solve; the sink stays as the caller set it.
void clear_result(EosHighsResult& out) noexcept {
  out.stage = EOS_HIGHS_EXCEPTION;
  out.model_status = 0;
  out.rejected_options = 0;
  out.error_kind = EOS_HIGHS_ERROR_NONE;
  out.simplex_nit = 0;
  out.ipm_nit = 0;
  out.crossover_nit = 0;
  out.objective_function_value = 0.0;
}

// HighsOptionsManager::check_option of scipy for a double option: a manager with default
// options and its own log options checks the value.
bool check_double_option(const std::string& name, const double value) {
  static const bool log_to_console = false;
  static const bool output_flag = true;
  HighsOptions manager_options;
  HighsLogOptions log_options;
  log_options.log_stream = nullptr;
  log_options.output_flag = const_cast<bool*>(&output_flag);
  log_options.log_to_console = const_cast<bool*>(&log_to_console);
  log_options.log_dev_level = nullptr;
  log_options.user_log_callback = nullptr;
  log_options.user_log_callback_data = nullptr;
  log_options.user_callback_data = nullptr;
  log_options.user_callback_active = false;
  HighsInt index = 0;
  if (getOptionIndex(log_options, name.c_str(), manager_options.records, index) !=
      OptionStatus::kOk)
    return false;
  OptionRecordDouble& record =
      static_cast<OptionRecordDouble&>(*manager_options.records.at(index));
  return checkOptionValue(log_options, record, value) != OptionStatus::kIllegalValue;
}

// The option loop of `_highs_wrapper` for the options of `_linprog_highs`, in the order of
// its dict. Returns the options scipy would warn about (EOS_HIGHS_REJECTED_*).
int32_t fill_options(Highs& highs, const EosHighsOptions& options,
                     HighsOptions& highs_options) {
  int32_t rejected = 0;
  // 'presolve': True becomes "on"
  highs_options.presolve = "on";
  // 'time_limit'
  if (options.has_time_limit) {
    // check_option: the option exists, the manager accepts the value, the value is readable
    HighsOptionType option_type;
    double current = 0.0;
    if (highs.getOptionType("time_limit", option_type) == HighsStatus::kOk &&
        check_double_option("time_limit", options.time_limit) &&
        highs.getOptionValue("time_limit", current) == HighsStatus::kOk) {
      highs_options.time_limit = options.time_limit;
    } else {
      rejected |= EOS_HIGHS_REJECTED_TIME_LIMIT;
    }
  }
  // 'highs_debug_level': HighsDebugLevel.kHighsDebugLevelNone
  highs_options.highs_debug_level = kHighsDebugLevelNone;
  // 'log_to_console': disp, 'output_flag': disp
  highs_options.log_to_console = false;
  highs_options.output_flag = false;
  // 'simplex_strategy': SimplexStrategy.kSimplexStrategyDual
  highs_options.simplex_strategy = kSimplexStrategyDual;
  return rejected;
}

int32_t solve(const EosHighsLp& in, const EosHighsOptions& options, EosHighsResult& out) {
  const HighsInt numcol = in.num_col;
  const HighsInt numrow = in.num_row;
  const HighsInt numnz = in.a_start[numcol];

  // Fill up a HighsLp object
  HighsLp lp;
  lp.num_col_ = numcol;
  lp.num_row_ = numrow;
  lp.a_matrix_.num_col_ = numcol;
  lp.a_matrix_.num_row_ = numrow;
  lp.a_matrix_.format_ = MatrixFormat::kColwise;
  lp.col_cost_.assign(in.col_cost, in.col_cost + numcol);
  lp.col_lower_.assign(in.col_lower, in.col_lower + numcol);
  lp.col_upper_.assign(in.col_upper, in.col_upper + numcol);
  lp.row_lower_.assign(in.row_lower, in.row_lower + numrow);
  lp.row_upper_.assign(in.row_upper, in.row_upper + numrow);
  lp.a_matrix_.start_.assign(in.a_start, in.a_start + numcol + 1);
  lp.a_matrix_.index_.assign(in.a_index, in.a_index + numnz);
  lp.a_matrix_.value_.assign(in.a_value, in.a_value + numnz);

  // Make a Highs object and pass it everything
  Highs highs;
  HighsOptions highs_options;
  out.rejected_options = fill_options(highs, options, highs_options);

  const HighsStatus opt_status = highs.passOptions(highs_options);
  if (opt_status == HighsStatus::kError) {
    out.model_status = static_cast<int32_t>(highs.getModelStatus());
    set_message(out, highs.modelStatusToString(highs.getModelStatus()));
    return EOS_HIGHS_OPTIONS_ERROR;
  }

  const HighsStatus init_status = highs.passModel(lp);
  if (init_status == HighsStatus::kError) {
    // if model fails to load, highs.getModelStatus() will be NOT_SET
    const HighsModelStatus err_model_status = HighsModelStatus::kModelError;
    out.model_status = static_cast<int32_t>(err_model_status);
    set_message(out, highs.modelStatusToString(err_model_status));
    return EOS_HIGHS_MODEL_ERROR;
  }

  // Solve the LP
  const HighsStatus run_status = highs.run();
  if (run_status == HighsStatus::kError) {
    out.model_status = static_cast<int32_t>(highs.getModelStatus());
    set_message(out, highs.modelStatusToString(highs.getModelStatus()));
    return EOS_HIGHS_RUN_ERROR;
  }

  // Extract what we need from the solution
  const HighsModelStatus model_status = highs.getModelStatus();
  const HighsInfo& info = highs.getInfo();
  out.model_status = static_cast<int32_t>(model_status);
  out.simplex_nit = info.simplex_iteration_count;
  out.ipm_nit = info.ipm_iteration_count;
  out.crossover_nit = info.crossover_iteration_count;

  // The program has no integer variables: lpFailCondition
  if (model_status != HighsModelStatus::kOptimal) {
    set_message(out, "model_status is " + highs.modelStatusToString(model_status) +
                         "; primal_status is " +
                         highs.solutionStatusToString(info.primal_solution_status));
    return EOS_HIGHS_NOT_OPTIMAL;
  }

  // Should be safe to read the solution:
  const HighsSolution& solution = highs.getSolution();
  const HighsBasis& basis = highs.getBasis();
  if (solution.col_value.size() != static_cast<size_t>(numcol) ||
      solution.col_dual.size() != static_cast<size_t>(numcol) ||
      basis.col_status.size() != static_cast<size_t>(numcol) ||
      solution.row_value.size() != static_cast<size_t>(numrow) ||
      solution.row_dual.size() != static_cast<size_t>(numrow))
    throw std::out_of_range("the solution of HiGHS has not the size of the model");
  for (HighsInt i = 0; i < numcol; i++) {
    out.col_value[i] = solution.col_value[i];
    out.col_dual[i] = solution.col_dual[i];
    out.col_status[i] = static_cast<uint8_t>(basis.col_status[i]);
  }
  for (HighsInt i = 0; i < numrow; i++) {
    out.row_value[i] = solution.row_value[i];
    out.row_dual[i] = solution.row_dual[i];
  }
  set_message(out, highs.modelStatusToString(model_status));
  out.objective_function_value = info.objective_function_value;
  return EOS_HIGHS_OPTIMAL;
}

std::string option_line(const OptionRecord* record) {
  char text[64];
  std::string line = record->name + "=";
  switch (record->type) {
    case HighsOptionType::kBool:
      line += *static_cast<const OptionRecordBool*>(record)->value ? "true" : "false";
      break;
    case HighsOptionType::kInt:
      std::snprintf(text, sizeof(text), "%lld",
                    static_cast<long long>(
                        *static_cast<const OptionRecordInt*>(record)->value));
      line += text;
      break;
    case HighsOptionType::kDouble: {
      const double value = *static_cast<const OptionRecordDouble*>(record)->value;
      uint64_t bits = 0;
      std::memcpy(&bits, &value, sizeof(bits));
      std::snprintf(text, sizeof(text), "%016llx", static_cast<unsigned long long>(bits));
      line += text;
      break;
    }
    case HighsOptionType::kString:
      line += *static_cast<const OptionRecordString*>(record)->value;
      break;
  }
  return line + "\n";
}

}  // namespace

extern "C" int32_t eos_highs_solve(const EosHighsLp* lp, const EosHighsOptions* options,
                                   EosHighsResult* result) noexcept {
  clear_result(*result);
  try {
    result->stage = solve(*lp, *options, *result);
  } catch (...) {
    record_exception(*result);
  }
  return result->stage;
}

extern "C" int64_t eos_highs_effective_options(const EosHighsOptions* options, char* buffer,
                                               size_t capacity) noexcept {
  try {
    Highs highs;
    HighsOptions highs_options;
    fill_options(highs, *options, highs_options);
    if (highs.passOptions(highs_options) == HighsStatus::kError) return -1;
    std::string text;
    for (const OptionRecord* record : highs.getOptions().records)
      text += option_line(record);
    if (text.size() + 1 > capacity) return -1;
    std::memcpy(buffer, text.c_str(), text.size() + 1);
    return static_cast<int64_t>(text.size());
  } catch (...) {
    return -1;
  }
}

extern "C" int64_t eos_highs_version(char* buffer, size_t capacity) noexcept {
  try {
    const std::string text = std::string(highsVersion()) + " " + highsGithash();
    if (text.size() + 1 > capacity) return -1;
    std::memcpy(buffer, text.c_str(), text.size() + 1);
    return static_cast<int64_t>(text.size());
  } catch (...) {
    return -1;
  }
}

extern "C" int32_t eos_highs_record_test_exception(int32_t exception, const char* text,
                                                   EosHighsResult* result) noexcept {
  clear_result(*result);
  try {
    switch (exception) {
      case 0:
        throw std::bad_alloc();
      case 1:
        throw std::domain_error(text);
      case 2:
        throw std::invalid_argument(text);
      case 3:
        throw std::length_error(text);
      case 4:
        throw std::out_of_range(text);
      case 5:
        throw std::range_error(text);
      case 6:
        throw std::overflow_error(text);
      case 7:
        throw std::runtime_error(text);
      case 8:
        throw std::logic_error(text);
      default:
        throw exception;
    }
  } catch (...) {
    record_exception(*result);
  }
  return result->stage;
}
