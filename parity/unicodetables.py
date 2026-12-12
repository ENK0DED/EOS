"""Generate the Unicode tables of Python's ``str`` that the Rust port needs.

``float(str)`` turns Unicode decimal digits into ASCII digits and Unicode white space
into spaces before it parses a number, ``repr(str)`` escapes every character that
``str.isprintable()`` refuses, and ``str.lower()`` maps characters to lower case, a
capital sigma by the characters around it. The answers belong to the Unicode database
of the Python version of the reference, not to the one of a Rust crate. This script asks the reference
interpreter itself and writes the answers as a Rust file:

    uv run --frozen --no-sync python -m parity.unicodetables          # write the file
    uv run --frozen --no-sync python -m parity.unicodetables --check  # compare, write nothing

``--check`` exits with 1 if the file is not the one the interpreter gives.
"""

import argparse
import sys
import unicodedata
from pathlib import Path

from parity import reference

# The checkout and the generated file in it.
ROOT = Path(__file__).resolve().parent.parent
TABLES = ROOT / "rust/crates/eos-pvlib/src/pystr/tables.rs"

# The code points of Unicode.
_CODE_POINTS = range(0x110000)


def _is_surrogate(code: int) -> bool:
    """Return whether a code point is a surrogate, which a Rust string cannot hold."""
    return 0xD800 <= code <= 0xDFFF


def decimal_runs() -> list[tuple[int, int, int]]:
    """Return the runs of characters from U+0080 that ``float()`` reads as digits.

    A run is ``(first, last, value of first)`` of consecutive code points whose values
    rise by one. The oracle is ``float()`` itself: a character alone is a number exactly
    when it is a decimal digit.
    """
    runs: list[tuple[int, int, int]] = []
    for code in _CODE_POINTS:
        if code < 0x80 or _is_surrogate(code):
            continue
        try:
            value = float(chr(code))
        except ValueError:
            continue
        digit = int(value)
        if runs and runs[-1][1] == code - 1 and runs[-1][2] + (code - runs[-1][0]) == digit:
            runs[-1] = (runs[-1][0], code, runs[-1][2])
        else:
            runs.append((code, code, digit))
    return runs


def spaces() -> list[int]:
    """Return the characters from U+0080 that ``float()`` reads as a space.

    ``str.isspace()`` is ``Py_UNICODE_ISSPACE``, which ``float()`` asks; the oracle
    checks that ``float()`` strips the character.
    """
    found = []
    for code in _CODE_POINTS:
        if code < 0x80 or _is_surrogate(code):
            continue
        if chr(code).isspace():
            if float(chr(code) + "1" + chr(code)) != 1.0:
                raise RuntimeError(f"float() does not strip U+{code:04X}")
            found.append(code)
    return found


def not_printable_runs() -> list[tuple[int, int]]:
    """Return the runs ``(first, last)`` of code points from U+007F that ``repr`` escapes.

    Surrogates are left out: a Rust string cannot hold them.
    """
    runs: list[tuple[int, int]] = []
    for code in _CODE_POINTS:
        if code < 0x7F or _is_surrogate(code):
            continue
        if not chr(code).isprintable():
            if runs and runs[-1][1] == code - 1:
                runs[-1] = (runs[-1][0], code)
            else:
                runs.append((code, code))
    return runs


_CAPITAL_SIGMA = "\u03a3"


def lower_runs() -> list[tuple[int, int, int, int]]:
    """Return the runs of characters that ``str.lower()`` maps to one other character.

    A run is ``(first, last, step, delta)``: the code points ``first``, ``first + step``,
    ... up to ``last`` map to themselves plus ``delta``; the code points between them do not
    belong to the run. The capital sigma is mapped alone, as ``chr(0x3a3).lower()`` maps it.
    Runs do not overlap.
    """
    runs: list[tuple[int, int, int, int]] = []
    for code in _CODE_POINTS:
        if _is_surrogate(code):
            continue
        lowered = chr(code).lower()
        if len(lowered) != 1 or lowered == chr(code):
            continue
        delta = ord(lowered) - code
        if runs:
            first, last, step, last_delta = runs[-1]
            if delta == last_delta and first != last and code == last + step:
                runs[-1] = (first, code, step, delta)
                continue
            if delta == last_delta and first == last and code - last in (1, 2):
                runs[-1] = (first, code, code - last, delta)
                continue
        runs.append((code, code, 1, delta))
    return runs


def lower_specials() -> list[tuple[int, str]]:
    """Return the characters that ``str.lower()`` maps to more than one character."""
    return [
        (code, chr(code).lower())
        for code in _CODE_POINTS
        if not _is_surrogate(code) and len(chr(code).lower()) > 1
    ]


def _sigma_context(code: int) -> tuple[bool, bool]:
    """Return what ``str.lower()`` makes of a capital sigma next to a character.

    The rule of the final sigma: a capital sigma after a cased character, past any
    case-ignorable ones, and not before a cased one, past any case-ignorable ones, becomes
    the final sigma. So the sigma of ``"A" + c + "Σ"`` is final if ``c`` is case-ignorable
    or cased, the sigma of ``"AΣ" + c`` if ``c`` is case-ignorable or not cased.

    Returns:
        Whether the character is case-ignorable, and whether it is cased; the second
        only for characters that are not case-ignorable (False for the others), as the
        rule never asks.
    """
    character = chr(code)
    before = ("A" + character + _CAPITAL_SIGMA).lower()[-1] == "\u03c2"
    after = ("A" + _CAPITAL_SIGMA + character).lower()[1] == "\u03c2"
    if not before and not after:
        raise RuntimeError(f"no final sigma around U+{code:04X}")
    ignorable = before and after
    return ignorable, before and not ignorable


def _runs(codes: list[int]) -> list[tuple[int, int]]:
    """Return the runs ``(first, last)`` of consecutive code points of a sorted list."""
    runs: list[tuple[int, int]] = []
    for code in codes:
        if runs and runs[-1][1] == code - 1:
            runs[-1] = (runs[-1][0], code)
        else:
            runs.append((code, code))
    return runs


def sigma_runs() -> tuple[list[tuple[int, int]], list[tuple[int, int]]]:
    """Return the runs of case-ignorable characters and of cased ones that are not.

    Found with ``str.lower()`` itself, see ``_sigma_context``.
    """
    ignorable = []
    cased = []
    for code in _CODE_POINTS:
        if _is_surrogate(code):
            continue
        is_ignorable, is_cased = _sigma_context(code)
        if is_ignorable:
            ignorable.append(code)
        if is_cased:
            cased.append(code)
    return _runs(ignorable), _runs(cased)


def _lines(items: list[str], per_line: int) -> str:
    """Return items of an array literal, ``per_line`` to a line."""
    rows = [
        "    " + " ".join(item + "," for item in items[start : start + per_line])
        for start in range(0, len(items), per_line)
    ]
    return "\n".join(rows)


def render() -> str:
    """Return the text of the generated file."""
    version = ".".join(str(part) for part in sys.version_info[:3])
    decimals = [f"(0x{first:x}, 0x{last:x}, {value})" for first, last, value in decimal_runs()]
    blanks = [f"0x{code:x}" for code in spaces()]
    escaped = [f"(0x{first:x}, 0x{last:x})" for first, last in not_printable_runs()]
    lowers = [
        f"(0x{first:x}, 0x{last:x}, {step}, {delta})" for first, last, step, delta in lower_runs()
    ]
    specials = [
        "(0x{:x}, &[{}])".format(code, ", ".join(f"0x{ord(c):x}" for c in text))
        for code, text in lower_specials()
    ]
    ignorable_runs, cased_runs = sigma_runs()
    ignorable = [f"(0x{first:x}, 0x{last:x})" for first, last in ignorable_runs]
    cased = [f"(0x{first:x}, 0x{last:x})" for first, last in cased_runs]
    return f"""\
//! Unicode tables of Python's `str`, generated by `parity/unicodetables.py` from Python
//! {version} (Unicode {unicodedata.unidata_version}). Do not edit: run
//! `python -m parity.unicodetables` instead.

/// Runs of the characters from U+0080 that `float()` reads as decimal digits: first code
/// point, last code point, value of the first one; the values rise by one in a run.
#[rustfmt::skip]
pub const DECIMALS: &[(u32, u32, u8)] = &[
{_lines(decimals, 3)}
];

/// The characters from U+0080 that `float()` reads as a space (`str.isspace()`).
#[rustfmt::skip]
pub const SPACES: &[u32] = &[
{_lines(blanks, 8)}
];

/// Runs of the code points from U+007F that `str.isprintable()` refuses and `repr`
/// escapes, surrogates left out: first and last code point.
#[rustfmt::skip]
pub const NOT_PRINTABLE: &[(u32, u32)] = &[
{_lines(escaped, 4)}
];

/// Runs of the characters that `str.lower()` maps to one other character: first and last
/// code point, step, and the difference of the lower case to the character. The code
/// points `first`, `first + step`, ... up to `last` belong to the run. The capital sigma is
/// mapped as it is alone; runs do not overlap.
#[rustfmt::skip]
pub const LOWER: &[(u32, u32, u32, i32)] = &[
{_lines(lowers, 3)}
];

/// The characters that `str.lower()` maps to more than one character, and that mapping.
#[rustfmt::skip]
pub const LOWER_SPECIAL: &[(u32, &[u32])] = &[
{_lines(specials, 2)}
];

/// Runs of the case-ignorable characters of the rule of the final sigma: first and last
/// code point.
#[rustfmt::skip]
pub const CASE_IGNORABLE: &[(u32, u32)] = &[
{_lines(ignorable, 4)}
];

/// Runs of the cased characters of the rule of the final sigma that are not
/// case-ignorable, which the rule never asks whether they are cased: first and last code
/// point.
#[rustfmt::skip]
pub const CASED: &[(u32, u32)] = &[
{_lines(cased, 4)}
];
"""


def main(arguments: list[str] | None = None) -> int:
    """Write or check the generated file.

    Returns:
        The exit code: 0 on success, 1 if ``--check`` found a difference.
    """
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument(
        "--check", action="store_true", help="compare with the file instead of writing"
    )
    options = parser.parse_args(arguments)
    found = ".".join(str(part) for part in sys.version_info[:2])
    if found != reference.PYTHON:
        print(f"Python is {found}, the reference is {reference.PYTHON}", file=sys.stderr)
        return 1
    text = render()
    if options.check:
        if not TABLES.exists() or TABLES.read_text(encoding="ascii") != text:
            print(f"{TABLES} is not the one Python {found} gives", file=sys.stderr)
            return 1
        print(f"{TABLES.relative_to(ROOT)} matches Python {found}")
        return 0
    Path(TABLES).parent.mkdir(parents=True, exist_ok=True)
    TABLES.write_text(text, encoding="ascii")
    print(f"wrote {TABLES.relative_to(ROOT)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
