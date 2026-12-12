//! Compiles the vendored HiGHS and the shim into the static library `eos_highs`.
//!
//! The build repeats how the scipy 1.17.1 wheel builds its HiGHS (see `vendor/README.md`):
//! the sources of `vendor/sources.txt` (the lists of HiGHS's `highs/meson.build`), the
//! configuration of `HConfig.h` below, C++17 and C17, `-O3 -DNDEBUG`, the baseline x86-64
//! instruction set. The optimisation level is fixed here and does not follow the cargo
//! profile, so that a debug build and a release build of the workspace run the same solver.
//!
//! Before it compiles, the build checks the command line `cc` will run for each language,
//! with every flag the environment adds (see [`check_compiler`]), and compiles a probe
//! program the way `cc` compiles every source of HiGHS, then links and runs it
//! ([`run_float_probe`]): the probe fails to compile if a macro of the compiler or of
//! `HConfig.h` is not the one of the reference, and reports every float result that is not.
//! The build fails if any check fails.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// `HConfig.h` as meson writes it from `highs/HConfig.h.meson.in` for the scipy wheel:
/// `highsint64=false`, `use_zlib=disabled`, `fast_build=false`.
const HCONFIG: &str = "\
#ifndef HCONFIG_H_
#define HCONFIG_H_

/* #undef FAST_BUILD */
/* #undef ZLIB_FOUND */
#define CUPDLP_CPU
/* #undef HIGHSINT64 */
#define HIGHS_HAVE_MM_PAUSE
#define HIGHS_HAVE_BUILTIN_CLZ
/* #undef HIGHS_HAVE_BITSCAN_REVERSE */
/* #undef HIGHS_NO_DEFAULT_THREADS */

#define HIGHS_GITHASH \"4f96ee8\"
#define HIGHS_VERSION_MAJOR 1
#define HIGHS_VERSION_MINOR 12
#define HIGHS_VERSION_PATCH 0

#endif /* HCONFIG_H_ */
";

/// The contraction the crate sets. The last `-ffp-contract` of the command line decides.
const CONTRACTION: &str = "-ffp-contract=off";

/// Flags that change float results, refused wherever they stand on the command line, with
/// the reason. Rows marked "(x87)" act on the x87 unit, which the SSE2 build does not use,
/// but turn it on or change it.
const REFUSED_FLAGS: &[(&str, &str)] = &[
    ("-ffast-math", "reorders and simplifies float expressions"),
    ("-Ofast", "turns on -ffast-math"),
    (
        "-funsafe-math-optimizations",
        "reorders and simplifies float expressions",
    ),
    ("-fassociative-math", "reorders sums and products"),
    (
        "-freciprocal-math",
        "replaces divisions by multiplications with the reciprocal",
    ),
    (
        "-ffinite-math-only",
        "assumes that no NaN and no infinity occurs",
    ),
    ("-fno-honor-infinities", "assumes that no infinity occurs"),
    ("-fno-honor-nans", "assumes that no NaN occurs"),
    ("-fno-signed-zeros", "treats -0.0 as 0.0"),
    (
        "-frounding-math",
        "evaluates constant expressions at run time",
    ),
    (
        "-fsingle-precision-constant",
        "rounds float constants to single precision",
    ),
    (
        "-fcx-limited-range",
        "computes complex products and quotients without range reduction",
    ),
    (
        "-fcx-fortran-rules",
        "computes complex quotients without range reduction",
    ),
    ("-fapprox-func", "replaces math functions by approximations"),
    (
        "-fno-builtin",
        "calls library math functions where the compiler folds or expands them",
    ),
    ("-ffreestanding", "turns off the built-in math functions"),
    (
        "-ffloat-store",
        "stores floats to memory between operations (x87)",
    ),
    ("-mno-sse", "computes floats on the x87 unit"),
    ("-mno-sse2", "computes doubles on the x87 unit"),
    ("-msoft-float", "computes floats in software"),
    ("-mno-80387", "takes the x87 unit away (x87)"),
    (
        "-mno-ieee-fp",
        "compares floats without IEEE 754 NaN rules (x87)",
    ),
    ("-mpc32", "lowers the precision of the x87 unit (x87)"),
    ("-mpc64", "lowers the precision of the x87 unit (x87)"),
    ("-mpc80", "sets the precision of the x87 unit (x87)"),
    (
        "-mrecip",
        "replaces divisions and square roots by estimates",
    ),
    ("-mdaz-ftz", "flushes subnormal numbers to zero"),
    ("-mlong-double-64", "changes the precision of long double"),
    ("-mlong-double-80", "changes the precision of long double"),
    ("-mlong-double-128", "changes the precision of long double"),
];

/// Prefixes of flags with a value that change float results, refused with every value.
const REFUSED_PREFIXES: &[(&str, &str)] = &[
    (
        "-fexcess-precision=",
        "changes the precision of intermediate results",
    ),
    (
        "-ffp-eval-method=",
        "changes the precision of intermediate results",
    ),
    ("-fdenormal-fp-math", "flushes subnormal numbers to zero"),
    (
        "-mrecip=",
        "replaces divisions and square roots by estimates",
    ),
    (
        "-fno-builtin-",
        "calls a library math function where the compiler folds or expands it",
    ),
    (
        "-mveclibabi=",
        "calls vector math libraries with other rounding",
    ),
    (
        "-fcomplex-arithmetic=",
        "changes how complex products and quotients are computed",
    ),
];

/// Flags whose effect the build cannot see: they read files or pass options on unchecked.
/// Refused alone, with `=` and with a value joined to them (`-includefile.h`).
const UNCHECKABLE_FLAGS: &[&str] = &[
    "-include", "-imacros", "-specs", "--specs", "--config", "-Xclang", "-mllvm",
];

/// Macros the C preprocessor defines when a flag changed float results (GCC and clang).
const REFUSED_MACROS: &[&str] = &[
    "__FAST_MATH__",
    "__ASSOCIATIVE_MATH__",
    "__RECIPROCAL_MATH__",
    "__NO_SIGNED_ZEROS__",
    "__ROUNDING_MATH__",
];

/// A macro of [`HCONFIG`].
enum ConfigMacro<'a> {
    /// `#define NAME` or `#define NAME value`.
    Defined(&'a str, Option<&'a str>),
    /// `/* #undef NAME */`.
    Undefined(&'a str),
}

/// The macros of [`HCONFIG`], defined and left undefined, in their order.
fn config_macros() -> Vec<ConfigMacro<'static>> {
    HCONFIG
        .lines()
        .filter_map(|line| {
            let words: Vec<&str> = line
                .split_ascii_whitespace()
                .filter(|word| *word != "/*" && *word != "*/")
                .collect();
            match words.as_slice() {
                ["#define", name, value @ ..] if !name.ends_with("_H_") => Some(
                    ConfigMacro::Defined(name, (!value.is_empty()).then(|| value[0])),
                ),
                ["#undef", name] => Some(ConfigMacro::Undefined(name)),
                _ => None,
            }
        })
        .collect()
}

/// The checks of the configuration in compiled code: after `HConfig.h`, every macro must be
/// as in the reference and `HighsInt` 32 bits, whatever a `-D`, `-U`, `-include` or wrapper
/// did. `#error` and static assertions stop the compilation with their text.
fn configuration_checks() -> String {
    let mut text = String::from(
        "#include \"HConfig.h\"\n#include \"util/HighsInt.h\"\n\
         #ifdef __cplusplus\n#define EOS_STATIC_ASSERT(condition, text) static_assert(condition, text)\n\
         #else\n#define EOS_STATIC_ASSERT(condition, text) _Static_assert(condition, text)\n#endif\n",
    );
    let mut text_macros = Vec::new();
    for config in config_macros() {
        match config {
            ConfigMacro::Undefined(name) => text.push_str(&format!(
                "#ifdef {name}\n#error \"{name} is defined; HConfig.h of the reference leaves it \
                 undefined\"\n#endif\n"
            )),
            ConfigMacro::Defined(name, None) => text.push_str(&format!(
                "#ifndef {name}\n#error \"{name} is undefined; HConfig.h of the reference defines \
                 it\"\n#endif\n"
            )),
            ConfigMacro::Defined(name, Some(value)) if value.starts_with('"') => {
                text.push_str(&format!(
                    "#ifndef {name}\n#error \"{name} is undefined; HConfig.h of the reference \
                     defines it\"\n#endif\n"
                ));
                text_macros.push((name, value));
            }
            ConfigMacro::Defined(name, Some(value)) => text.push_str(&format!(
                "#if !defined({name}) || {name} != {value}\n#error \"{name} is not {value} as in \
                 HConfig.h of the reference\"\n#endif\n"
            )),
        }
    }
    text.push_str(
        "#ifndef NDEBUG\n#error \"NDEBUG is undefined; HiGHS is compiled with it\"\n#endif\n\
         EOS_STATIC_ASSERT(sizeof(HighsInt) == 4, \"HighsInt is not 32 bits as in the \
         reference\");\n",
    );
    text.push_str("static int config_text_differs(void) {\n  int differs = 0;\n");
    for (name, value) in text_macros {
        text.push_str(&format!(
            "  if (strcmp({name}, {value}) != 0) {{\n    puts(\"{name} is not {} as in HConfig.h \
             of the reference\");\n    differs++;\n  }}\n",
            value.replace('"', "\\\"")
        ));
    }
    text.push_str("  return differs;\n}\n");
    text
}

/// The checks of the float model the compiler chose, in compiled code: the macros that a
/// flag changing float results defines or changes, wherever the flag came from.
fn float_model_checks() -> String {
    let mut text = String::new();
    for name in REFUSED_MACROS {
        text.push_str(&format!(
            "#ifdef {name}\n#error \"the compiler defines {name}: a flag changes float \
             results\"\n#endif\n"
        ));
    }
    text.push_str(
        "#if defined(__FINITE_MATH_ONLY__) && __FINITE_MATH_ONLY__ != 0\n\
         #error \"the compiler sets __FINITE_MATH_ONLY__: it assumes that no NaN and no \
         infinity occurs\"\n#endif\n\
         #if (defined(__GNUC__) && !defined(__clang__) && !defined(__GCC_IEC_559)) || \
         (defined(__GCC_IEC_559) && __GCC_IEC_559 != 2)\n\
         #error \"__GCC_IEC_559 is not 2: the arithmetic does not follow IEEE 754\"\n#endif\n\
         #if defined(__x86_64__) && !defined(__SSE2_MATH__)\n\
         #error \"__SSE2_MATH__ is undefined: doubles are not computed with SSE2\"\n#endif\n\
         EOS_STATIC_ASSERT(FLT_EVAL_METHOD == 0, \"FLT_EVAL_METHOD is not 0: intermediate \
         results have excess precision\");\n",
    );
    text
}

/// A program compiled and run with the command line of every HiGHS source of a language. It
/// computes what flags change: a product and a sum that differ when contracted to a fused
/// multiply-add or computed with x87 excess precision, the same in a loop the compiler may
/// vectorise, a sum that reassociation changes, an overflow that excess range hides, a
/// subnormal result that a flush to zero loses, and a NaN that finite math assumes away.
/// The inputs are volatile, so no result is known when the program is compiled. Valid C17
/// and C++17. Prints one line per wrong result and returns their number. Before `main` it
/// holds the compiled checks of the configuration and of the float model.
/// `@CHECKS@` stands for [`configuration_checks`] and [`float_model_checks`].
const FLOAT_PROBE: &str = r#"
#include <float.h>
#include <stdio.h>
#include <string.h>
@CHECKS@

static volatile double a_in = 1.0 + 0x1p-30;
static volatile double b_in = 1.0 - 0x1p-30;
static volatile double c_in = -1.0;
static volatile double big_in = 0x1p60;
static volatile double huge_in = DBL_MAX;
static volatile double tiny_in = DBL_MIN;
static volatile double zero_in = 0.0;

static double mul_add(double a, double b, double c) { return a * b + c; }

static double product_then_sum(double a, double b, double c) {
  double product = a * b;
  return product + c;
}

int main(void) {
  double a = a_in, b = b_in, c = c_in;
  int failures = config_text_differs();
  /* a * b is 1 - 2^-60, which rounds to 1: the sum is 0, fused or in x87 it is -2^-60. */
  if (mul_add(a, b, c) != 0.0) {
    puts("a * b + c is not 0: contraction to fused multiply-add or excess precision");
    failures++;
  }
  if (product_then_sum(a, b, c) != 0.0) {
    puts("(a * b) then + c is not 0: contraction across statements or excess precision");
    failures++;
  }
  double xs[64], ys[64], zs[64], sums[64];
  for (int i = 0; i < 64; i++) {
    xs[i] = a_in;
    ys[i] = b_in;
    zs[i] = c_in;
  }
  for (int i = 0; i < 64; i++) sums[i] = xs[i] * ys[i] + zs[i];
  for (int i = 0; i < 64; i++) {
    if (sums[i] != 0.0) {
      puts("a vectorised a * b + c is not 0: contraction to fused multiply-add");
      failures++;
      break;
    }
  }
  double one = -c, big = big_in;
  /* 1 + 2^60 rounds to 2^60. */
  if ((one + big) - big != 0.0) {
    puts("(1 + 2^60) - 2^60 is not 0: reassociation or excess precision");
    failures++;
  }
  double huge = huge_in, two = 2.0 * one;
  if (huge * two / two <= DBL_MAX) {
    puts("DBL_MAX * 2 / 2 is finite: excess range");
    failures++;
  }
  if (tiny_in / two == 0.0) {
    puts("DBL_MIN / 2 is 0: subnormal results are flushed to zero");
    failures++;
  }
  double nan = zero_in / zero_in;
  if (nan == nan) {
    puts("0 / 0 equals itself: NaN is assumed away");
    failures++;
  }
  return failures;
}
"#;

/// The language of a compiler command, for messages.
#[derive(Clone, Copy)]
enum Language {
    C,
    Cpp,
}

impl Language {
    fn name(self) -> &'static str {
        match self {
            Self::C => "C",
            Self::Cpp => "C++",
        }
    }

    fn compiler_variable(self) -> &'static str {
        match self {
            Self::C => "CC",
            Self::Cpp => "CXX",
        }
    }

    fn float_probe_file(self) -> &'static str {
        match self {
            Self::C => "float_probe.c",
            Self::Cpp => "float_probe.cpp",
        }
    }
}

/// Returns where a flag of the command line comes from: the environment variables whose
/// value holds it, else the part of the command line it stands in.
fn source_of(flag: &str, in_compiler_variable: bool, language: Language) -> String {
    let mut names: Vec<String> = env::vars_os()
        .filter_map(|(name, value)| {
            let value = value.to_string_lossy().into_owned();
            value
                .split_ascii_whitespace()
                .any(|part| part == flag)
                .then(|| name.to_string_lossy().into_owned())
        })
        .collect();
    names.sort();
    if !names.is_empty() {
        format!("in {}", names.join(", "))
    } else if in_compiler_variable {
        format!(
            "from the compiler command {} (or a form of it)",
            language.compiler_variable()
        )
    } else {
        "from cc's own flags or the flags it inherits from RUSTFLAGS".to_owned()
    }
}

/// The reason a flag is refused, if it is.
fn refusal(flag: &str) -> Option<String> {
    if let Some((_, why)) = REFUSED_FLAGS.iter().find(|(refused, _)| *refused == flag) {
        return Some((*why).to_owned());
    }
    if let Some((_, why)) = REFUSED_PREFIXES
        .iter()
        .find(|(prefix, _)| flag.starts_with(prefix))
    {
        return Some((*why).to_owned());
    }
    if let Some(value) = flag.strip_prefix("-ffp-model=")
        && value != "precise"
    {
        return Some(format!("selects the float model {value}"));
    }
    if let Some(value) = flag.strip_prefix("-fveclib=")
        && value != "none"
    {
        return Some("calls vector math libraries with other rounding".to_owned());
    }
    if flag.starts_with('@') {
        return Some("reads more flags from a file the build does not check".to_owned());
    }
    if UNCHECKABLE_FLAGS
        .iter()
        .any(|uncheckable| flag.starts_with(uncheckable))
    {
        return Some("passes options or files the build does not check".to_owned());
    }
    // The macros of HConfig.h and NDEBUG select the code that is compiled.
    for prefix in ["-D", "-U"] {
        if let Some(definition) = flag.strip_prefix(prefix) {
            let name = definition.split('=').next().unwrap_or_default();
            let configured = config_macros().iter().any(|config| match config {
                ConfigMacro::Defined(configured, _) | ConfigMacro::Undefined(configured) => {
                    *configured == name
                }
            });
            if configured || (name == "NDEBUG" && flag != "-DNDEBUG") {
                return Some("changes the configuration of HiGHS".to_owned());
            }
        }
    }
    None
}

/// The refusals of a command line: each flag alone, a `-D` or `-U` with its macro in the
/// next argument, the next argument of `-Xpreprocessor`, and each part of `-Wp,` alone.
/// Returns the position of the flag and the reason.
///
/// Split forms are not paired: `-Wp,-D,NAME` (the parts `-D` and `NAME`) and
/// `-Xpreprocessor -D -Xpreprocessor NAME` pass. The compiled checks of the probe
/// ([`configuration_checks`]) catch what such a form changes, as they see the macros the
/// compiler defines; the third review measured that for `HIGHSINT64` in both forms.
fn refusals(args: &[String], skip_first: bool) -> Vec<(usize, String, String)> {
    let mut found = Vec::new();
    for (position, flag) in args.iter().enumerate() {
        if skip_first && position == 0 {
            continue;
        }
        let next = args.get(position + 1);
        let mut forms = vec![flag.clone()];
        match (flag.as_str(), next) {
            ("-D" | "-U", Some(value)) => forms.push(format!("{flag}{value}")),
            ("-Xpreprocessor", Some(value)) => forms.push(value.clone()),
            _ => {}
        }
        if let Some(parts) = flag.strip_prefix("-Wp,") {
            forms.extend(parts.split(',').map(str::to_owned));
        }
        for form in forms {
            if let Some(why) = refusal(&form) {
                found.push((position, form, why));
            }
        }
    }
    found
}

/// The contraction a flag sets, if it sets one. Clang also sets it with its float models
/// and fast-math switches; GCC only with `-ffp-contract`.
fn contraction_of(flag: &str, clang: bool) -> Option<String> {
    if let Some(value) = flag.strip_prefix("-ffp-contract=") {
        return Some(value.to_owned());
    }
    if let Some(value) = flag.strip_prefix("-ffp-model=") {
        let mode = match value {
            "strict" => "off",
            "precise" => "on",
            _ => "fast",
        };
        return Some(mode.to_owned());
    }
    if clang {
        match flag {
            "-ffast-math" | "-Ofast" | "-funsafe-math-optimizations" => {
                return Some("fast".to_owned());
            }
            "-fno-fast-math" | "-fno-unsafe-math-optimizations" => return Some("on".to_owned()),
            _ => {}
        }
    }
    None
}

/// Checks the command line of a compiler and what the compiler makes of it. Returns the
/// problems, one sentence each.
///
/// The command is the one `cc` runs for every source of the language, without the
/// arguments of the file (`-c`, `-o`, the source): the program, the arguments of `CC` or
/// `CXX`, cc's own flags, the flags inherited from `RUSTFLAGS`, the flags of this build,
/// `CPPFLAGS`, `CFLAGS` or `CXXFLAGS` in all their forms, in the order cc passes them. The
/// probe of [`run_float_probe`] then checks what the compiler makes of it, which also covers
/// flags from places the command line does not show (configuration and specs files of the
/// compiler, compiler wrappers).
fn check_compiler(build: &cc::Build, language: Language, out: &Path) -> Vec<String> {
    let tool = build.try_get_compiler().unwrap_or_else(|error| {
        panic!(
            "eos-linprog: cc finds no {} compiler: {error}",
            language.name()
        )
    });
    let command = tool.to_command();
    let args: Vec<String> = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    // The arguments before cc's own ones come from CC or CXX; with a wrapper, the first of
    // them is the path of the compiler.
    let leading = args.len().saturating_sub(tool.args().len());
    let wrapped = command.get_program() != tool.path().as_os_str();
    let clang = tool.is_like_clang();
    let name = language.name();
    let mut problems = Vec::new();
    if !(tool.is_like_gnu() || clang) {
        problems.push(format!(
            "the {name} compiler {} is neither GCC nor clang; the build supports only those",
            tool.path().display()
        ));
        return problems;
    }

    let mut contraction: Option<(String, usize)> = None;
    let mut fpmath: Option<(String, usize)> = None;
    let mut word_size: Option<(String, usize)> = None;
    for (position, flag, why) in refusals(&args, wrapped) {
        problems.push(format!(
            "the {name} command line contains {flag} ({}): it {why}",
            source_of(&args[position], position < leading, language)
        ));
    }
    for (position, flag) in args.iter().enumerate() {
        if wrapped && position == 0 {
            continue;
        }
        if let Some(mode) = contraction_of(flag, clang) {
            contraction = Some((mode, position));
        }
        if let Some(value) = flag.strip_prefix("-mfpmath=") {
            fpmath = Some((value.to_owned(), position));
        }
        if matches!(flag.as_str(), "-m16" | "-m32" | "-m64" | "-mx32") {
            word_size = Some((flag.clone(), position));
        }
    }
    let source = |position: usize| source_of(&args[position], position < leading, language);
    match &contraction {
        Some((mode, _)) if mode == "off" => {}
        Some((mode, position)) => problems.push(format!(
            "the {name} command line contracts float expressions ({mode}): the last flag that \
             sets the contraction is {} ({}); HiGHS must be compiled with {CONTRACTION}",
            args[*position],
            source(*position)
        )),
        None => problems.push(format!(
            "the {name} command line does not hold {CONTRACTION}, which this build passes"
        )),
    }
    if let Some((value, position)) = &fpmath
        && value != "sse"
    {
        problems.push(format!(
            "the {name} command line computes floats with {} ({}): HiGHS must use SSE2",
            args[*position],
            source(*position)
        ));
    }
    if let Some((flag, position)) = &word_size
        && flag != "-m64"
    {
        problems.push(format!(
            "the {name} command line selects {flag} ({}): HiGHS must be compiled for \
                 x86-64",
            source(*position)
        ));
    }
    for (variable, value) in tool.get_envs().chain(
        env::var_os("CCC_OVERRIDE_OPTIONS")
            .as_deref()
            .map(|value| (std::ffi::OsStr::new("CCC_OVERRIDE_OPTIONS"), value))
            .into_iter()
            .collect::<Vec<_>>(),
    ) {
        if variable == "CCC_OVERRIDE_OPTIONS" {
            problems.push(format!(
                "the {name} compiler runs with CCC_OVERRIDE_OPTIONS={}, which changes its \
                 command line in a way the build does not check",
                value.to_string_lossy()
            ));
        }
    }
    problems.extend(run_float_probe(build, &tool, language, out));
    problems
}

/// Compiles [`FLOAT_PROBE`] to an object with `build`, the setup every HiGHS source of the
/// language is compiled with (`cc` runs the same command for it: compiler, wrapper, flags,
/// `-c`), links the object with the command of `tool` and runs the program. This proves the
/// configuration, the float macros and the float results of that command, whatever put a
/// flag on it or into the compiler (a variable, a wrapper that adds flags only when it
/// compiles, a configuration or specs file). It cannot prove the command of another file:
/// a wrapper that changes the flags by the name of the file is outside the check. When the
/// build compiles for another machine than the one it runs on, the probe is compiled and
/// linked but not run.
fn run_float_probe(
    build: &cc::Build,
    tool: &cc::Tool,
    language: Language,
    out: &Path,
) -> Vec<String> {
    let name = language.name();
    let probe_dir = out.join("float_probe");
    fs::create_dir_all(&probe_dir).expect("the output directory is writable");
    let source = probe_dir.join(language.float_probe_file());
    let program = probe_dir.join(format!("{}.bin", language.float_probe_file()));
    let text = FLOAT_PROBE.replace(
        "@CHECKS@",
        &format!("{}{}", configuration_checks(), float_model_checks()),
    );
    fs::write(&source, text).expect("the output directory is writable");
    let mut probe = build.clone();
    probe.file(&source);
    let objects = match probe.try_compile_intermediates() {
        Ok(objects) => objects,
        Err(_) => {
            // The same command once more, for the messages of the compiler (cc printed the
            // command and the whole output above).
            let output = tool
                .to_command()
                .arg("-o")
                .arg(probe_dir.join("messages.o"))
                .arg("-c")
                .arg(&source)
                .output();
            let messages = output.map_or_else(
                |error| error.to_string(),
                |output| {
                    String::from_utf8_lossy(&output.stderr)
                        .lines()
                        .filter_map(|line| line.split_once("error: ").map(|(_, text)| text))
                        .collect::<Vec<_>>()
                        .join("; ")
                },
            );
            return vec![format!(
                "the float probe does not compile with the command cc runs for every {name} \
                 source of HiGHS: {messages}"
            )];
        }
    };
    let output = tool
        .to_command()
        .args(&objects)
        .arg("-o")
        .arg(&program)
        .output()
        .unwrap_or_else(|error| panic!("eos-linprog: the {name} compiler does not run: {error}"));
    if !output.status.success() {
        return vec![format!(
            "the {name} compiler fails to link the float probe with the command line of cc: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )];
    }
    if env::var_os("HOST") != env::var_os("TARGET") {
        println!(
            "cargo::warning=eos-linprog: the float probe was compiled for another machine and \
             did not run; its compiled checks passed"
        );
        return Vec::new();
    }
    let run = Command::new(&program).output().unwrap_or_else(|error| {
        panic!("eos-linprog: the {name} float probe does not run: {error}")
    });
    if run.status.success() {
        return Vec::new();
    }
    let lines = String::from_utf8_lossy(&run.stdout).into_owned();
    let mut problems: Vec<String> = lines
        .lines()
        .map(|line| {
            format!("the float probe compiled with the {name} command line computes {line}")
        })
        .collect();
    if problems.is_empty() {
        problems.push(format!(
            "the float probe compiled with the {name} command line fails ({})",
            run.status
        ));
    }
    problems
}

/// Fails the build if a compiler command can give other float results than the reference.
fn refuse_unsafe_float_flags(builds: &[(&cc::Build, Language)], out: &Path) {
    println!("cargo::rerun-if-env-changed=CCC_OVERRIDE_OPTIONS");
    let problems: Vec<String> = builds
        .iter()
        .flat_map(|(build, language)| check_compiler(build, *language, out))
        .collect();
    if !problems.is_empty() {
        panic!(
            "eos-linprog: HiGHS must be compiled with IEEE 754 double arithmetic and without \
             contraction to return the bits of the reference (see vendor/README.md). Remove \
             the flags:\n- {}",
            problems.join("\n- ")
        );
    }
}

/// Returns a compiler setup with the flags both languages share.
fn compiler(include: &[PathBuf]) -> cc::Build {
    let mut build = cc::Build::new();
    build
        .opt_level(3)
        .define("NDEBUG", None)
        .pic(true)
        .warnings(false)
        .extra_warnings(false)
        .cargo_warnings(false)
        // No fused multiply-add, whatever instruction set the environment selects: the
        // wheel is compiled for baseline x86-64, which has none.
        .flag(CONTRACTION)
        .includes(include);
    build
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=shim");
    println!("cargo::rerun-if-changed=vendor");

    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let out = PathBuf::from(env::var("OUT_DIR").expect("set by cargo"));
    let highs = manifest.join("vendor/highs");
    let config = out.join("config");
    fs::create_dir_all(&config).expect("the output directory is writable");
    fs::write(config.join("HConfig.h"), HCONFIG).expect("the output directory is writable");

    let include = [
        config,
        highs.join("extern"),
        highs.join("extern/pdqsort"),
        highs.join("extern/filereaderlp"),
        highs.join("highs"),
    ];
    let listed = fs::read_to_string(manifest.join("vendor/sources.txt"))
        .expect("vendor/sources.txt lists the sources of HiGHS");
    let sources: Vec<&str> = listed
        .lines()
        .filter(|line| !line.trim().is_empty())
        .collect();
    let is_c = |source: &&&str| Path::new(source).extension().is_some_and(|ext| ext == "c");

    // The setup of each language without its files: the HiGHS sources and the float probe
    // are compiled with it, so the probe gets the command of every source.
    let mut c_setup = compiler(&include);
    c_setup.std("c17");
    let mut cpp_setup = compiler(&include);
    cpp_setup
        .cpp(true)
        .std("c++17")
        .flag("-fvisibility-inlines-hidden")
        .include(manifest.join("shim"));

    refuse_unsafe_float_flags(
        &[(&c_setup, Language::C), (&cpp_setup, Language::Cpp)],
        &out,
    );

    // One archive for both languages: the C objects go into the library of the C++ ones.
    let mut c_code = c_setup;
    c_code.files(sources.iter().filter(is_c).map(|source| highs.join(source)));
    let mut cpp_code = cpp_setup;
    cpp_code.files(
        sources
            .iter()
            .filter(|source| !is_c(source))
            .map(|source| highs.join(source)),
    );
    cpp_code.file(manifest.join("shim/eos_highs.cpp"));

    let c_objects = c_code.compile_intermediates();
    cpp_code.objects(c_objects);
    cpp_code.compile("eos_highs");
}
