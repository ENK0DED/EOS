"""Write the load table of the reference as the file the Rust kernel compiles in.

    uv run --frozen --no-sync python -m parity.loadtable            write the file
    uv run --frozen --no-sync python -m parity.loadtable --check    compare with the file

The table is data of the reference (``data/regular_grid_interpolator.pkl``, a pickle of a
scipy object that Rust cannot read). ``optimization.kernel.selfconsumption.load_table``
returns its three arrays; the file holds them as plain numbers:

    8 bytes   ``EOSLOADT``
    8 bytes   number of mean loads (64 bit little endian int)
    8 bytes   number of load levels
    doubles   the mean load axis, the load levels, the probabilities row by row
              (64 bit little endian)

The golden case ``kernel/selfconsumption/load_table`` proves that the Rust kernel reads the
same bits from it.
"""

import argparse
import struct
import sys
from pathlib import Path
from typing import Optional

import numpy as np

from parity import reference

MAGIC = b"EOSLOADT"

ROOT = Path(__file__).resolve().parent.parent

PATH = ROOT / "rust" / "crates" / "eos-kernel" / "data" / "load_table.bin"


def content() -> bytes:
    """Return the content of the file from the load table of the reference.

    Raises:
        ValueError: If the table does not have the shape of its axes.
    """
    from akkudoktoreos.optimization.kernel.selfconsumption import load_table

    axis, levels, values = load_table()
    if axis.ndim != 1 or levels.ndim != 1 or values.shape != (len(axis), len(levels)):
        raise ValueError(
            f"the load table has shapes {axis.shape}, {levels.shape} and {values.shape}"
        )
    return b"".join(
        (
            MAGIC,
            struct.pack("<QQ", len(axis), len(levels)),
            np.ascontiguousarray(axis, dtype="<f8").tobytes(),
            np.ascontiguousarray(levels, dtype="<f8").tobytes(),
            np.ascontiguousarray(values, dtype="<f8").tobytes(order="C"),
        )
    )


def main(arguments: Optional[list[str]] = None, path: Path = PATH) -> int:
    """Write the file, or compare with it.

    Args:
        arguments: Command line arguments, default ``sys.argv[1:]``.
        path: The file.

    Returns:
        The exit code: 0 on success, 1 if ``--check`` found a difference.
    """
    parser = argparse.ArgumentParser(
        prog="python -m parity.loadtable",
        description="Write the load table of the reference for the Rust kernel.",
    )
    parser.add_argument(
        "--check", action="store_true", help="compare with the file instead of writing"
    )
    options = parser.parse_args(sys.argv[1:] if arguments is None else arguments)
    reference.check()
    data = content()
    if options.check:
        same = path.is_file() and path.read_bytes() == data
        print(f"{path.name}: {len(data)} bytes, {'matches' if same else 'differs from'} the file")
        return 0 if same else 1
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    print(f"{path.name}: wrote {len(data)} bytes")
    return 0


if __name__ == "__main__":
    sys.exit(main())
