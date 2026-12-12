# Vendored HiGHS

`highs/` is the source of the HiGHS that scipy 1.17.1 ships, the solver of the Python
reference. Do not edit a file in it: a changed line can change a pivot and with it the
bits of every heat plan.

## Origin

| | |
|---|---|
| Repository | `https://github.com/scipy/highs` (scipy's fork of `ERGO-Code/HiGHS`) |
| Commit | `4f96ee8f40b2d3a46e00d6137d5eb31044680776`, "Merge pull request #73 from rgommers/update-to-v1.12.0" |
| Version | 1.12.0 (`Version.txt`), `Highs::githash()` is `4f96ee8` |
| Same as | `subprojects/highs` of the scipy 1.17.1 source archive: no file of that directory differs from the commit |
| Licence | MIT (`highs/LICENSE.txt`); `extern/pdqsort` zlib (`extern/pdqsort/license.txt`); `extern/filereaderlp` MIT (`extern/filereaderlp/LICENSE`); the Boost licence text `extern/LICENCE_1_0.txt` is kept as upstream ships it |

The 496 files are byte for byte those of the commit. `scipy.optimize._highspy._core`
reports the version and the hash at run time; the golden case `linprog/highs_version`
holds both and `highs_is_the_one_of_scipy` compares them with this build.

## What was left out

Only what a build of the library does not read: `app/`, `check/`, `cmake/`, `docs/`,
`examples/`, `nuget/`, `scripts/`, `subprojects/`, `tests/`, the build files of other
build systems, `highs/highspy/`, `highs/highs_bindings.cpp` (the Python binding),
`highs/CMakeLists.txt`, `highs/HConfig.h.in`, `highs/HConfig.h.bazel.in`,
`extern/catch.hpp`, `extern/zstr/` (zlib is off) and the C# and Fortran interfaces.
`meson.build`, `meson_options.txt` and `highs/meson.build` are kept as the record of how
the library is built.

## `sources.txt`

The 176 translation units, relative to `highs/`: the four lists `_cupdlp_srcs`,
`_basiclu_srcs`, `_ipx_srcs` and `_srcs` of `highs/meson.build`, in that order. To
update, take the lists of the new `highs/meson.build`.

## How the build follows the wheel

The wheel `scipy-1.17.1-cp313-cp313-manylinux_2_27_x86_64.manylinux_2_28_x86_64` was
read for this: the meson files of the source archive and the disassembly of
`scipy/optimize/_highspy/_core.cpython-313-x86_64-linux-gnu.so`.

| | scipy wheel | `build.rs` |
|---|---|---|
| Compiler | GCC 14.2.1 (Red Hat, manylinux_2_28) | the C and C++ compiler `cc` finds: GCC or clang (GCC 15.2.0 when this was written; clang 21.1.8 of Ubuntu also passes every golden case) |
| Language | `c_std=c17`, `cpp_std=c++17` | `-std=c17`, `-std=c++17` |
| Optimisation | meson-python release: `-O3 -DNDEBUG` | `-O3 -DNDEBUG`, for every cargo profile |
| Instruction set | x86-64 baseline: SSE2, no AVX, no FMA, no `popcnt` instruction in the binary | the default of the target, no `-march` |
| Fused multiply-add | none in the binary | `-ffp-contract=off`, so that a target with FMA cannot fuse; the build fails if a later flag sets another contraction |
| Fast math, x87 | off, SSE2 | off, SSE2; the build fails if a flag turns them on (see below) |
| `HConfig.h` | `CUPDLP_CPU`, `HIGHS_HAVE_MM_PAUSE`, `HIGHS_HAVE_BUILTIN_CLZ`, no `HIGHSINT64`, no `ZLIB_FOUND` | the same, written by `build.rs` |
| Sources | lists of `highs/meson.build` | `sources.txt` |
| Symbols | `gnu_symbol_visibility: inlineshidden`, position independent | `-fvisibility-inlines-hidden`, position independent |
| C library | `exp`, `exp2`, `fmax`, `frexp`, `ldexp`, `log`, `log10`, `log2`, `pow`, `sqrt` of the glibc at run time, bound to the versions `GLIBC_2.2.5` | the same functions, bound to the current versions of the glibc |

scipy compiles the library inside its own meson project
(`scipy/optimize/_highspy/meson.build`) and passes it the lists of the HiGHS subproject:
the warning suppressions `_highs_cpp_suppressions` and `_highs_c_suppressions` and the
extra arguments `_args` (empty on Linux). HiGHS's `-mpopcnt` is a project argument of the
subproject (`add_project_arguments`), which does not apply to scipy's target, so it is not
in the wheel. `build.rs` turns warnings off instead of listing the suppressions; warning
flags change no code.

## Flags the build refuses

`cc` puts the flags of the environment after the crate's own: the arguments of `CC` and
`CXX` first, then cc's defaults, the crate's flags (`-ffp-contract=off`), then `CPPFLAGS`
and `CFLAGS` or `CXXFLAGS`, each also in the forms `<var>_<target>`, `<var>_<target with
underscores>` and `HOST_<var>` (`TARGET_<var>` when cross compiling). So a flag of the
environment can undo the crate's. Before it compiles, `build.rs` checks each language two
ways and fails with a list of the problems and the variables they come from:

1. The command line `cc` will run (`cc::Build::try_get_compiler`, which holds every flag
   of every variable above in cc's order): no fast-math flag or part of it, no `-Ofast`,
   `-frounding-math`, x87 or soft-float flag, no flag that reads more flags from a file
   (`@file`, `-include`, `-imacros`, also with the file joined to the flag); the last flag
   that sets the contraction must set `off`; `-mfpmath` only `sse`. A `-D` or `-U` of a
   macro of `HConfig.h` or of `NDEBUG` (other than the build's own `-DNDEBUG`) is refused
   in four forms, written here for `-D` and the same for `-U`: `-DNAME`, `-D NAME` (two
   arguments), `-Xpreprocessor -DNAME`, and `-DNAME` as one part of `-Wp,`
   (`-Wp,-DNAME,...`). The parser takes each argument with
   at most the next one and does not pair split forms: `-Wp,-D,NAME` and
   `-Xpreprocessor -D -Xpreprocessor NAME` pass it. For those the compiled checks of
   step 2 decide, which see the macros as the compiler defines them: in the third review
   `-Wp,-D,HIGHSINT64` and `-Xpreprocessor -D -Xpreprocessor HIGHSINT64` stopped the
   build there alone (the `#error` for `HIGHSINT64` and the assertion on
   `sizeof(HighsInt)`), and `-Wp,-U,FAST_BUILD -Xpreprocessor -U -Xpreprocessor
   ZLIB_FOUND` passed both steps and every golden case: both macros are undefined in
   `HConfig.h` anyway.
2. A probe program (`FLOAT_PROBE` in `build.rs`), compiled to an object by `cc` with the
   setup of the HiGHS sources of the language, so with the very command `cc` runs for each
   of them (compiler, wrapper, flags, `-c`), then linked and run. Compiling it checks, with
   `#error` and static assertions after `#include "HConfig.h"`: every macro of `HConfig.h`
   defined or undefined as in the reference, `NDEBUG` defined, `sizeof(HighsInt) == 4`, no
   `__FAST_MATH__` or its parts, `__FINITE_MATH_ONLY__` 0, `__GCC_IEC_559` 2 (GCC),
   `__SSE2_MATH__` on x86-64 and `FLT_EVAL_METHOD == 0`. Running it computes products
   and sums that differ when fused or computed with x87 precision, in a loop the compiler
   may vectorise, a sum that reassociation changes, an overflow, a subnormal and a NaN.
   This covers flags that no variable shows, such as a compiler wrapper that appends
   `-march=native -ffp-contract=fast` only when it compiles (`-c`): only the probe finds
   that one, and only because it is compiled like a source of HiGHS.

Outside the check: a wrapper that changes the flags by the name or content of the file
it compiles gives the probe another command than the sources of HiGHS. Clang 21 shows no
`__FLT_EVAL_METHOD__` in `-dM -E` but expands it to 0 in code, so the build tests it in
compiled code only.

`-march=native` and other instruction sets are accepted: with the contraction off they
gave the same bits.

Measured on the 24 recorded heat plan programs, the hand-made ones and 576 sweep
variants (`parity/golden/linprog`):

| Build | Result |
|---|---|
| as above | every value equal to scipy's, bit for bit |
| `-O2`, `-O0` | equal |
| `-march=native` with `-ffp-contract=off` (AVX2, no FMA) | equal |
| `-march=native -ffp-contract=fast` (FMA) | all 24 heat plans and all sweep calls differ, from 1 unit in the last place to more than 1,000 (`x[15]` of the heat plan "slots of 30 min, shortened first slot": `0x406e2f893712ff71` instead of `0x406e2f893712fb57`) |
| `-mfpmath=387` (x87) | heat plans, hand-made programs and sweeps differ |
| `-ffast-math` | heat plans, hand-made programs and sweeps differ |

So the contraction and the x87 unit decide the bits here; the other refused flags are
refused because nothing proves they never will.

Compiling takes about one minute on 22 cores (3 minutes of processor time), once per
cargo profile.

## The floating point environment of the binary

The build checks how HiGHS is compiled, not the process it runs in. A binary that links
this crate with `-ffast-math` or `-Ofast` (for example `RUSTFLAGS="-C
link-arg=-ffast-math"`) gets GCC's `crtfastmath.o`, which sets flush-to-zero and
denormals-are-zero in the MXCSR at the start of the process; every thread inherits them.
HiGHS then computes other bits from subnormal numbers: with `c = [1]`, no rows and bounds
`[1e-310, 1]` scipy gives `fun = 1e-310`, such a binary `fun = 0`; with `c = [1e-310]` and
`x` fixed at 1 also the lower marginal becomes 0 (golden cases `solve_other` "subnormal
…", measured with `RUSTFLAGS="-C target-feature=+avx2,+fma -C link-arg=-ffast-math"`).
Code that sets flush-to-zero or denormals-are-zero on the solver thread does the same.

Another rounding mode (`fesetround`, or the rounding bits of the MXCSR) is a different
risk: it keeps subnormal results (both cases above kept `1e-310` in scipy under all three
directed modes, measured in the third review) but rounds every inexact result
differently, such as `1 - 0.1` in `upper.residual` of `c = [1]` with bounds `[0.1, 1]`:
`0x3feccccccccccccd` to nearest, `...ccc` rounded down or toward zero.

A binary that links the crate must therefore keep the IEEE 754 defaults: subnormal results
not flushed, subnormal operands not read as zero, rounding to nearest. Before every solve
the solver thread checks this with a computation in the shim (`eos_highs_float_environment`:
five operations on volatile values, compiled with the flags of HiGHS); if one differs,
`linprog` returns `LinprogError::FloatEnvironment` (`RuntimeError`, not an exception of
scipy) that names what differs, instead of a solution with other bits. The check tells
the three apart: flushed results, operands read as zero, and rounding other than to
nearest each have their own flag in the error. With the link flag above every solve is
refused; without the check the two golden cases fail.

Only the environment of the solver thread counts. `linprog` also builds its result there
(the residuals are differences), as the reference computes the whole call in its
one-worker executor, so a calling thread with another rounding mode or with flush-to-zero
gets the same bits (test `the_float_mode_of_the_caller_does_not_change_the_result`).

