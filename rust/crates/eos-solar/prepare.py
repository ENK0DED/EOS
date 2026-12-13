"""Prepare the solar data directory offline using the locked pvlib wheel.

Run at packaging time only. Rust reads the original SAM CSV files and one
zlib-compressed tile per location. Each tile contains 13 row-major uint8
layers, altitude followed by January through December Linke turbidity.
"""

import argparse
import hashlib
import shutil
import zlib
from importlib.metadata import distribution
from pathlib import Path

import h5py  # type: ignore[import-untyped]
import numpy as np

EOS = Path(__file__).resolve().parents[3] / "src/akkudoktoreos/data"
GRIDS = {
    "Altitude.h5": "d3cad4677889aca72b92cbc4882e3f95024bf288888ec549362bd44563d0defd",
    "LinkeTurbidities.h5": "34c7e4c0bf865416ecbbfc32b0c3e9b56039a6aadff6997cc3c9ccae8c63e931",
}


def prepare(output: Path) -> None:
    """Copy the six source tables, pvlib license and full 5 arc minute grids."""
    wheel = distribution("pvlib")
    if wheel.version != "0.16.1":
        raise ValueError(f"Expected pvlib 0.16.1, found {wheel.version}")
    data = Path(str(wheel.locate_file("pvlib/data")))
    for name, digest in GRIDS.items():
        with (data / name).open("rb") as source:
            if hashlib.file_digest(source, "sha256").hexdigest() != digest:
                raise ValueError(f"Unexpected pvlib grid {name}")
    output.mkdir(parents=True, exist_ok=True)
    license_text = wheel.read_text("licenses/LICENSE")
    if not license_text:
        raise ValueError("Missing pvlib license")
    (output / "LICENSE-pvlib").write_text(license_text, encoding="utf-8")
    for kind in ("modules", "inverters"):
        for prefix in ("cec", "emhass"):
            shutil.copyfile(EOS / f"{prefix}_{kind}.csv", output / f"{prefix}_{kind}.csv")
        shutil.copyfile(
            data / f"sam-library-cec-{kind}-2019-03-05.csv", output / f"pvlib_{kind}.csv"
        )

    # Match the spatial chunks of LinkeTurbidities.h5. A lookup expands
    # 473850 bytes irrespective of latitude or the installation's history.
    with (
        h5py.File(data / "Altitude.h5") as altitude,
        h5py.File(data / "LinkeTurbidities.h5") as linke,
    ):
        for row in range(16):
            for col in range(16):
                area = np.s_[row * 135 : (row + 1) * 135, col * 270 : (col + 1) * 270]
                layers = altitude["Altitude"][area].tobytes()
                layers += linke["LinkeTurbidity"][area].transpose(2, 0, 1).tobytes()
                (output / f"sky-{row}-{col}.z").write_bytes(zlib.compress(layers))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path)
    prepare(parser.parse_args().output)
