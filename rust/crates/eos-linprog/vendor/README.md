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
| Fused multiply-add | none in the binary | `-ffp-contract=off`, so that a target with FMA cannot fuse |
| Fast math | off | off; the build fails if `CFLAGS` or `CXXFLAGS` turn it on |
| `HConfig.h` | `CUPDLP_CPU`, `HIGHS_HAVE_MM_PAUSE`, `HIGHS_HAVE_BUILTIN_CLZ`, no `HIGHSINT64`, no `ZLIB_FOUND` | the same, written by `build.rs` |
| Sources | lists of `highs/meson.build` | `sources.txt` |
| Symbols | `gnu_symbol_visibility: inlineshidden`, position independent | `-fvisibility-inlines-hidden`, position independent |
| C library | `exp`, `exp2`, `fmax`, `frexp`, `ldexp`, `log`, `log10`, `log2`, `pow`, `sqrt` of the glibc at run time, bound to the versions `GLIBC_2.2.5` | the same functions, bound to the current versions of the glibc |

HiGHS's own `-mpopcnt` and `-Wno-…` arguments are not in the wheel: scipy compiles the
library inside its own meson project (`scipy/optimize/_highspy/meson.build`), where the
project arguments of the HiGHS subproject do not apply.

Measured on the 24 recorded heat plan programs, the hand-made ones and 576 sweep
variants (`parity/golden/linprog`):

| Build | Result |
|---|---|
| as above | every value equal to scipy's, bit for bit |
| `-O2`, `-O0` | equal |
| `-march=native` with `-ffp-contract=off` (AVX2, no FMA) | equal |
| `-march=native -ffp-contract=fast` (FMA) | all 24 heat plans and all sweep calls differ, by 1 to 10 units in the last place |
| `-ffast-math` | heat plans, hand-made programs and sweeps differ |

So the float contraction is the one flag that decides the bits here; the others are
matched because nothing proves they never will.

Compiling takes about one minute on 22 cores (3 minutes of processor time), once per
cargo profile.
