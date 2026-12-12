//! Compiles the vendored HiGHS and the shim into the static library `eos_highs`.
//!
//! The build repeats how the scipy 1.17.1 wheel builds its HiGHS (see `vendor/README.md`):
//! the sources of `vendor/sources.txt` (the lists of HiGHS's `highs/meson.build`), the
//! configuration of `HConfig.h` below, C++17 and C17, `-O3 -DNDEBUG`, the baseline x86-64
//! instruction set. The optimisation level is fixed here and does not follow the cargo
//! profile, so that a debug build and a release build of the workspace run the same solver.
//!
//! Before it compiles, the build checks the command line `cc` will run for each language,
//! with every flag the environment adds (see [`check_compiler`]), the float macros the
//! compiler defines with it, and the results of a probe program compiled and run with it
//! ([`run_float_probe`]); it fails if any of them can give other float results than the
//! reference. The probe also covers flags that no variable `cc` reads shows.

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

/// A program compiled and run with the command line of every HiGHS source of a language. It
/// computes what flags change: a product and a sum that differ when contracted to a fused
/// multiply-add or computed with x87 excess precision, the same in a loop the compiler may
/// vectorise, a sum that reassociation changes, an overflow that excess range hides, a
/// subnormal result that a flush to zero loses, and a NaN that finite math assumes away.
/// The inputs are volatile, so no result is known when the program is compiled. Valid C17
/// and C++17. Prints one line per wrong result and returns their number.
const FLOAT_PROBE: &str = r#"
#include <float.h>
#include <stdio.h>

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
  int failures = 0;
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

    fn probe_file(self) -> &'static str {
        match self {
            Self::C => "probe.c",
            Self::Cpp => "probe.cpp",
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
        .any(|uncheckable| flag == *uncheckable || flag.starts_with(&format!("{uncheckable}=")))
    {
        return Some("passes options or files the build does not check".to_owned());
    }
    // The macros of HConfig.h and NDEBUG select the code that is compiled.
    for prefix in ["-D", "-U"] {
        if let Some(definition) = flag.strip_prefix(prefix) {
            let name = definition.split('=').next().unwrap_or_default();
            let configured = HCONFIG.lines().any(|line| {
                line.split_ascii_whitespace()
                    .nth(1)
                    .is_some_and(|word| word == name)
            });
            if configured || (name == "NDEBUG" && flag != "-DNDEBUG") {
                return Some("changes the configuration of HiGHS".to_owned());
            }
        }
    }
    None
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
/// preprocessor then reports the float model the compiler chose, which also covers flags
/// from places the command line does not show (configuration and specs files of the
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
    for (position, flag) in args.iter().enumerate() {
        if wrapped && position == 0 {
            continue;
        }
        let in_compiler_variable = position < leading;
        if let Some(why) = refusal(flag) {
            problems.push(format!(
                "the {name} command line contains {flag} ({}): it {why}",
                source_of(flag, in_compiler_variable, language)
            ));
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
    problems.extend(check_macros(&tool, language, out));
    problems.extend(run_float_probe(&tool, language, out));
    problems
}

/// Compiles [`FLOAT_PROBE`] with the command of `tool`, as `cc` compiles every source of the
/// language, links it and runs it. This proves the float results of the command, whatever
/// put a flag on it or into the compiler (a variable, a wrapper, a configuration or specs
/// file). When the build compiles for another machine than the one it runs on, the probe
/// cannot run there and is only compiled; the checks of the command line remain.
fn run_float_probe(tool: &cc::Tool, language: Language, out: &Path) -> Vec<String> {
    let name = language.name();
    let source = out.join(language.float_probe_file());
    let program = out.join(format!("{}.bin", language.float_probe_file()));
    fs::write(&source, FLOAT_PROBE).expect("the output directory is writable");
    let output = tool
        .to_command()
        .arg(&source)
        .arg("-o")
        .arg(&program)
        .output()
        .unwrap_or_else(|error| panic!("eos-linprog: the {name} compiler does not run: {error}"));
    if !output.status.success() {
        return vec![format!(
            "the {name} compiler fails to compile and link the float probe with the command \
             line of cc: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )];
    }
    if env::var_os("HOST") != env::var_os("TARGET") {
        println!(
            "cargo::warning=eos-linprog: the float probe was compiled for another machine and \
             did not run; only the command line of the {name} compiler was checked"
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

/// Preprocesses an empty file with the command of `tool` and checks the macros that tell
/// the float model of the compiler.
fn check_macros(tool: &cc::Tool, language: Language, out: &Path) -> Vec<String> {
    let name = language.name();
    let probe = out.join(language.probe_file());
    fs::write(&probe, "").expect("the output directory is writable");
    let output = tool
        .to_command()
        .args(["-dM", "-E"])
        .arg(&probe)
        .output()
        .unwrap_or_else(|error| panic!("eos-linprog: the {name} compiler does not run: {error}"));
    if !output.status.success() {
        return vec![format!(
            "the {name} compiler fails to preprocess an empty file with the command line of \
             cc: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )];
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let value = |macro_name: &str| {
        text.lines().find_map(|line| {
            let mut words = line.split_ascii_whitespace();
            (words.next() == Some("#define") && words.next() == Some(macro_name))
                .then(|| words.collect::<Vec<_>>().join(" "))
        })
    };
    let mut problems = Vec::new();
    let mut expect = |macro_name: &str, wanted: Option<&str>| {
        let found = value(macro_name);
        if found.as_deref() != wanted {
            let found = found.map_or_else(|| "undefined".to_owned(), |found| format!("{found:?}"));
            let wanted =
                wanted.map_or_else(|| "undefined".to_owned(), |wanted| format!("{wanted:?}"));
            problems.push(format!(
                "the {name} compiler sets {macro_name} to {found}, not {wanted}: a flag changes \
                 float results, from a place the command line of cc does not show (a \
                 configuration or specs file of the compiler, a compiler wrapper) or from a \
                 -D of the command line"
            ));
        }
    };
    for macro_name in REFUSED_MACROS {
        expect(macro_name, None);
    }
    expect("__FLT_EVAL_METHOD__", Some("0"));
    if value("__FINITE_MATH_ONLY__").is_some() {
        expect("__FINITE_MATH_ONLY__", Some("0"));
    }
    // GCC: 2 means the arithmetic follows IEEE 754 (Annex F of C).
    for macro_name in ["__GCC_IEC_559", "__GCC_IEC_559_COMPLEX"] {
        if tool.is_like_gnu() || value(macro_name).is_some() {
            expect(macro_name, Some("2"));
        }
    }
    if env::var("CARGO_CFG_TARGET_ARCH").is_ok_and(|arch| arch == "x86_64") {
        expect("__SSE2_MATH__", Some("1"));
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

    // One archive for both languages: the C objects go into the library of the C++ ones.
    let mut c_code = compiler(&include);
    c_code.std("c17");
    c_code.files(sources.iter().filter(is_c).map(|source| highs.join(source)));

    let mut cpp_code = compiler(&include);
    cpp_code
        .cpp(true)
        .std("c++17")
        .flag("-fvisibility-inlines-hidden");
    cpp_code.files(
        sources
            .iter()
            .filter(|source| !is_c(source))
            .map(|source| highs.join(source)),
    );
    cpp_code.file(manifest.join("shim/eos_highs.cpp"));
    cpp_code.include(manifest.join("shim"));

    refuse_unsafe_float_flags(&[(&c_code, Language::C), (&cpp_code, Language::Cpp)], &out);

    let c_objects = c_code.compile_intermediates();
    cpp_code.objects(c_objects);
    cpp_code.compile("eos_highs");
}
