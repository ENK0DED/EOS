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
| Compiler | GCC 14.2.1 (Red Hat, manylinux_2_28) | the C and C++ compiler `cc` finds (GCC 15.2.0 when this was written) |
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
environment can undo the crate's. Before it compiles, `build.rs` checks each language three
ways and fails with a list of the problems and the variables they come from:

1. The command line `cc` will run (`cc::Build::try_get_compiler`, which holds every flag
   of every variable above in cc's order): no fast-math flag or part of it, no `-Ofast`,
   `-frounding-math`, x87 or soft-float flag, no flag that reads more flags from a file;
   the last flag that sets the contraction must set `off`; `-mfpmath` only `sse`.
2. The macros the compiler defines with that command line (`-dM -E`): no `__FAST_MATH__`
   and its parts, `__FLT_EVAL_METHOD__` 0, `__GCC_IEC_559` 2, `__SSE2_MATH__`.
3. A probe program, compiled, linked and run with that command line (`FLOAT_PROBE` in
   `build.rs`): products and sums that differ when fused or computed with x87 precision,
   in a loop the compiler may vectorise, a sum that reassociation changes, an overflow, a
   subnormal and a NaN. This covers flags that no variable shows, such as a compiler
   wrapper that appends `-march=native -ffp-contract=fast`: only the probe finds that one
   for C++.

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
