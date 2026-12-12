r"""Serve the Python reference server on a port with the pins of the REST cases.

Usage, from the repository root with the environment outside the workspace and the
variables of the set-up contract (``parity/README.md``, "REST cases")::

    EOS_DIR=<root> EOS_CONFIG_DIR=<root> EOS_PARITY_NOW=<instant> \
        uv run --frozen --no-sync python -m parity.rest.serve --port 8503

The process starts itself again with the pinned environment of ``parity.record`` plus
every ``EOS_*`` variable of its caller (the set-up of the case), checks that the pinned
settings are in effect, applies the pins of ``parity.rest.harness`` for a server on a port
and runs the app with uvicorn as ``akkudoktoreos.server.eos.run_eos`` does (proxy
headers, no reload). The replay client starts one such process per case
(``python -m parity.rest.replay --launch``).
"""

from __future__ import annotations

import argparse
import os
import sys
from typing import Optional

from parity import record as golden_record
from parity.rest import format as fmt
from parity.rest import harness

_MODULE = "parity.rest.serve"


def _environment(caller: dict[str, str]) -> dict[str, str]:
    """The pinned environment plus the set-up variables (``EOS_*``) of the caller."""
    environment = golden_record.pinned_environment(caller)
    environment.update({name: value for name, value in caller.items() if name.startswith("EOS_")})
    return environment


def _check_pinned() -> None:
    """Check the pinned settings; the set-up variables are not part of them."""
    setup = {
        name: os.environ.pop(name)
        for name in list(os.environ)
        if name.startswith("EOS_") and name != golden_record._PINNED_MARK
    }
    try:
        golden_record.check_pinned()
    finally:
        os.environ.update(setup)


def main(arguments: Optional[list[str]] = None) -> int:
    """Serve until the server ends (shutdown, restart or a signal)."""
    arguments = sys.argv[1:] if arguments is None else arguments
    if os.environ.get(golden_record._PINNED_MARK) != "1":
        os.chdir(fmt.GOLDEN.parents[2])  # the repository root
        os.execve(  # noqa: S606 - starts this module again with the pinned settings
            sys.executable,
            [sys.executable, "-m", _MODULE, *arguments],
            _environment(dict(os.environ)),
        )
    parser = argparse.ArgumentParser(prog=f"python -m {_MODULE}", description=__doc__)
    parser.add_argument("--host", default="127.0.0.1", help="address to listen on")
    parser.add_argument("--port", type=int, required=True, help="port to listen on")
    options = parser.parse_args(arguments)
    # The reference reads its command line into the configuration (``--port`` becomes
    # ``server.port``): the server must see none, as in the recorder.
    sys.argv = sys.argv[:1]
    _check_pinned()
    now = os.environ.get(harness.ENV_NOW)
    if not now or not os.environ.get("EOS_DIR") or not os.environ.get("EOS_CONFIG_DIR"):
        parser.error(f"EOS_DIR, EOS_CONFIG_DIR and {harness.ENV_NOW} must be set")
    fixtures = harness.read_fixtures(os.environ.get(harness.ENV_FIXTURES))
    eos = harness.install(now, fixtures, in_process=False)

    import uvicorn

    uvicorn.run(
        eos.app,
        host=options.host,
        port=options.port,
        log_level="warning",
        access_log=False,
        proxy_headers=True,
        forwarded_allow_ips="*",
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
