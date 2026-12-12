//! Compiles the vendored HiGHS and the shim into the static library `eos_highs`.
//!
//! The build repeats how the scipy 1.17.1 wheel builds its HiGHS (see `vendor/README.md`):
//! the sources of `vendor/sources.txt` (the lists of HiGHS's `highs/meson.build`), the
//! configuration of `HConfig.h` below, C++17 and C17, `-O3 -DNDEBUG`, the baseline x86-64
//! instruction set. The optimisation level is fixed here and does not follow the cargo
//! profile, so that a debug build and a release build of the workspace run the same solver.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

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

/// Compiler flags that let the compiler change float results. With one of them in the
/// environment the build fails instead of producing a solver with other bits.
const UNSAFE_MATH_FLAGS: [&str; 8] = [
    "-ffast-math",
    "-Ofast",
    "-funsafe-math-optimizations",
    "-fassociative-math",
    "-freciprocal-math",
    "-ffinite-math-only",
    "-fno-signed-zeros",
    "-ffp-contract=fast",
];

/// Fails the build if the compiler flags of the environment allow other float results.
fn reject_unsafe_math_flags() {
    for (name, value) in env::vars() {
        let is_flags = ["CFLAGS", "CXXFLAGS"]
            .iter()
            .any(|kind| name == *kind || name.starts_with(&format!("{kind}_")))
            || name.ends_with("_CFLAGS")
            || name.ends_with("_CXXFLAGS");
        if !is_flags {
            continue;
        }
        println!("cargo::rerun-if-env-changed={name}");
        for flag in value.split_whitespace() {
            if UNSAFE_MATH_FLAGS.contains(&flag) {
                panic!(
                    "eos-linprog: {name} contains {flag}. HiGHS must be compiled with IEEE 754 \
                     arithmetic to return the bits of the reference; remove the flag."
                );
            }
        }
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
        .flag("-ffp-contract=off")
        .includes(include);
    build
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-changed=shim");
    println!("cargo::rerun-if-changed=vendor");
    reject_unsafe_math_flags();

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
    let c_objects = c_code.compile_intermediates();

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
    cpp_code.objects(c_objects);
    cpp_code.compile("eos_highs");
}
