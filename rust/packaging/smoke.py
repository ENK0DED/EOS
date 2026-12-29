"""Check the staged Wattwerk app on loopback with isolated writable directories."""

import argparse
import json
import os
import signal
import socket
import subprocess
import tempfile
import time
from http.client import HTTPConnection
from pathlib import Path


def free_port() -> int:
    """Reserve a candidate inside the configured server port range."""
    with socket.socket() as listener:
        for port in range(20000 + os.getpid() % 20000, 49000):
            try:
                listener.bind(("127.0.0.1", port))
            except OSError:
                continue
            return port
    raise RuntimeError("No loopback port available")


def request(port: int, method: str, path: str, body: bytes = b"") -> bytes:
    """Return one successful HTTP response body, bypassing system proxies."""
    client = HTTPConnection("127.0.0.1", port, timeout=5)
    try:
        client.request(method, path, body, {"Content-Type": "application/json"})
        response = client.getresponse()
        data = response.read()
        if response.status != 200:
            raise RuntimeError(f"{path} returned {response.status} {data[:200]!r}")
        return data
    finally:
        client.close()


def ready(server: subprocess.Popen[bytes], marker: Path, port: int) -> None:
    """Wait for this child to publish its bound port and confirm process identity."""
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if marker.is_file() and marker.read_text().strip() == str(port):
            health = json.loads(request(port, "GET", "/v1/health"))
            if health["pid"] != server.pid or health["status"] != "alive":
                raise RuntimeError("Unexpected server identity or status")
            return
        try:
            server.wait(timeout=0.05)
        except subprocess.TimeoutExpired:
            continue
        raise RuntimeError(f"Server exited during startup with {server.returncode}")
    raise TimeoutError("Server did not publish its health port")


def smoke(context: Path, binary: Path, data: Path) -> None:
    """Run the non-root entrypoint, save a setting, restart and shut down."""
    if os.geteuid() == 0 or binary.name != "wattwerk" or not binary.is_file():
        raise ValueError("Run as an ordinary user with the path to the wattwerk binary")
    port = free_port()
    marker = data / "health-port"
    env = {
        "PATH": f"{binary.parent}:/usr/bin:/bin",
        "HOME": str(data),
        "EOS_DIR": str(data),
        "EOS_DATA_DIR": str(data),
        "EOS_CONFIG_DIR": str(data / "config"),
        "EOS_HEALTHCHECK_PORT_FILE": str(marker),
        "EOS_EMS__MODE": "DISABLED",
        "WATTWERK_WEB_ROOT": str(context / "web"),
        "WATTWERK_PACKAGE_ROOT": str(context / "src/akkudoktoreos"),
        "EOS_SOLAR_DATA": str(context / "solar"),
    }
    wrapper = context / "run.sh"
    with subprocess.Popen(  # noqa: S603 - local packaged entrypoint, no shell
        [wrapper, "--host", "127.0.0.1", "--port", str(port)], cwd=data, env=env
    ) as server:
        try:
            ready(server, marker, port)
            subprocess.run(  # noqa: S603 - same entrypoint with fixed arguments
                [wrapper, "--healthcheck"], cwd=data, env=env, check=True, timeout=8
            )
            if request(port, "GET", "/") != (context / "web/index.html").read_bytes():
                raise RuntimeError("Dashboard differs from the staged page")
            providers = json.loads(request(port, "GET", "/v1/prediction/providers"))
            if len(set(providers)) != 34:
                raise RuntimeError("Incomplete prediction registry")
            path = "/v1/config/optimization/interval_sec"
            initial = json.loads(request(port, "GET", path))
            changed = 900 if initial == 3600 else 3600
            request(port, "PUT", path, str(changed).encode())
            request(port, "PUT", "/v1/config/file")
            marker.unlink()
            request(port, "POST", "/v1/admin/server/restart")
            ready(server, marker, port)
            if json.loads(request(port, "GET", path)) != changed:
                raise RuntimeError("Saved interval lost during restart")
            request(port, "POST", "/v1/admin/server/shutdown")
            # Started directly, it ends by the signal, as the parent of the process sees it.
            if server.wait(timeout=15) != -signal.SIGTERM:
                raise RuntimeError(f"Shutdown failed with {server.returncode}")
        finally:
            if server.poll() is None:
                server.kill()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("context", type=Path)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="wattwerk-smoke-") as folder:
        smoke(args.context.resolve(), args.binary.resolve(), Path(folder))
    print("Dashboard, health, providers, save, restart and shutdown passed.")
