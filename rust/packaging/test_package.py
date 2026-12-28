"""Offline checks for a context produced by prepare.sh and passed by check.sh."""

import json
import os
import re
import zlib
from pathlib import Path
from unittest import TestCase, skipUnless

import yaml


@skipUnless("WATTWERK_CONTEXT" in os.environ, "Run rust/packaging/check.sh on a prepared context")
class TestWattwerkPackage(TestCase):
    """Check packaging against the Supervisor, server and dashboard contracts."""

    def setUp(self) -> None:
        """Read the generated context, including the files sent to Supervisor."""
        self.root = Path(os.environ["WATTWERK_CONTEXT"])
        self.dockerfile = (self.root / "Dockerfile").read_text()
        self.app = yaml.safe_load((self.root / "config.yaml").read_text())

    def test_ingress(self) -> None:
        """Keep the upstream app installed and expose only a single internal port."""
        self.assertEqual(self.app["slug"], "wattwerk")
        manifest = Path(__file__).resolve().parents[2] / "custom_components/wattwerk/manifest.json"
        self.assertEqual(self.app["version"], json.loads(manifest.read_text())["version"])
        self.assertIs(self.app["ingress"], True)
        self.assertEqual(self.app["ingress_port"], 8503)
        self.assertEqual(self.app["ports"], {"8503/tcp": None})
        self.assertIs(self.app["homeassistant_api"], True)
        self.assertFalse(self.app.get("host_network"))
        # Without it the Supervisor sends each request body whole, with its length.
        self.assertFalse(self.app.get("ingress_stream"))
        self.assertEqual(self.app["services"], ["mqtt:want"])
        self.assertEqual(self.app["backup_exclude"], ["cache"])
        self.assertEqual(self.app["timeout"], 60)
        self.assertIn('CMD ["--host", "0.0.0.0", "--port", "8503"]', self.dockerfile)
        self.assertEqual(re.findall(r"^EXPOSE (.*)$", self.dockerfile, re.M), ["8503"])

    def test_runtime(self) -> None:
        """Check the persistent volume, unprivileged services and shared native probe."""
        self.assertEqual(set(self.app["arch"]), {"amd64", "aarch64"})
        self.assertNotIn("BUILD_FROM", self.dockerfile)
        packaging = Path(__file__).parent
        runtime = (packaging / "Dockerfile.runtime").read_text()
        source = (packaging / "Dockerfile.source").read_text()
        prebuilt = (packaging / "Dockerfile.prebuilt").read_text()
        self.assertEqual(self.dockerfile, source + runtime)
        self.assertIn("AS builder", source)
        self.assertIn("cp target/release/wattwerk /wattwerk", source)
        self.assertEqual(
            prebuilt.splitlines(), ["FROM scratch AS builder", "COPY wattwerk /wattwerk"]
        )
        self.assertRegex(runtime, r"(?m)^FROM debian:")
        self.assertEqual(len(re.findall(r"^FROM ", runtime, re.M)), 1)
        for line in (
            "ARG START_USER=0:0",
            "USER ${START_USER}",
            'VOLUME ["/data"]',
            "EOS_DIR=/data",
            "EOS_CONFIG_DIR=/data/config",
            "EOS_HEALTHCHECK_PORT_FILE=/data/health-port",
            'ENTRYPOINT ["/usr/local/bin/wattwerk-run"]',
            'CMD ["/usr/local/bin/wattwerk-run", "--healthcheck"]',
            "COPY --from=builder /wattwerk /usr/local/bin/wattwerk",
        ):
            self.assertIn(line, runtime)
        self.assertNotRegex(runtime.lower(), r"python|eosdash|node_modules")
        script = (self.root / "run.sh").read_text()
        self.assertIn("exec setpriv --reuid=10001 --regid=10001 --clear-groups", script)
        self.assertIn('exec wattwerk "$@"', script)

    def test_dashboard(self) -> None:
        """Verify ingress-relative URLs and the formats accepted by eos-http."""
        self.assertIn("WATTWERK_WEB_ROOT=/opt/wattwerk/web", self.dockerfile)
        self.assertIn("COPY web/ web/", self.dockerfile)
        web = self.root / "web"
        links = re.findall(r'(?:src|href)="([^"]+)"', (web / "index.html").read_text())
        self.assertTrue(any(link.endswith(".js") for link in links))
        for link in links:
            self.assertTrue(link.startswith("./assets/"), link)
            self.assertTrue((web / link).is_file(), link)
        for asset in [web / "index.html", *(web / "assets").iterdir()]:
            self.assertRegex(
                asset.name, r"^[A-Za-z0-9_-][A-Za-z0-9_.-]*\.(woff2|(js|css|html|svg)(\.br|\.gz)?)$"
            )
            self.assertGreater(asset.stat().st_size, 0)
            if asset.suffix in {".br", ".gz"}:
                self.assertTrue(asset.with_suffix("").is_file(), asset)
            elif asset.suffix != ".woff2":
                self.assertGreater(asset.with_name(asset.name + ".br").stat().st_size, 0)
                compressed = asset.with_name(asset.name + ".gz").read_bytes()
                self.assertEqual(zlib.decompress(compressed, wbits=31), asset.read_bytes())

    def test_data(self) -> None:
        """Check every packed sky tile, database, profile kind and primary attribution."""
        self.assertIn("EOS_SOLAR_DATA=/opt/wattwerk/solar", self.dockerfile)
        self.assertIn("COPY solar/ solar/", self.dockerfile)
        self.assertIn("WATTWERK_PACKAGE_ROOT=/opt/wattwerk/package", self.dockerfile)
        self.assertIn("COPY src/akkudoktoreos/data/profile/ package/data/profile/", self.dockerfile)
        self.assertIn("COPY src/akkudoktoreos/heatpump*presets.json package/", self.dockerfile)
        package = Path(__file__).resolve().parents[2] / "src/akkudoktoreos"
        presets = sorted(path.name for path in package.glob("heatpump*presets.json"))
        self.assertEqual(
            sorted(path.name for path in (self.root / "src/akkudoktoreos").glob("*.json")), presets
        )
        self.assertEqual(len(presets), 3)
        data = self.root / "src/akkudoktoreos/data"
        for kind in ("battery", "inverter"):
            self.assertTrue(list((data / "profile" / kind).glob("*.json")))
        for path in ("load_profiles.npz", "regular_grid_interpolator.pkl"):
            self.assertGreater((data / path).stat().st_size, 0)
        solar = self.root / "solar"
        for row in range(16):
            for col in range(16):
                tile = (solar / f"sky-{row}-{col}.z").read_bytes()
                self.assertEqual(len(zlib.decompress(tile)), 13 * 135 * 270)
        for prefix in ("cec", "emhass", "pvlib"):
            for kind in ("modules", "inverters"):
                self.assertGreater((solar / f"{prefix}_{kind}.csv").stat().st_size, 0)
        for name in ("licenses/LICENSE", "licenses/NOTICE", "solar/LICENSE-pvlib"):
            self.assertTrue((self.root / name).is_file())

    def test_native_target(self) -> None:
        """Require the assembled server binary in the offline Cargo metadata."""
        metadata = json.loads(Path(os.environ["WATTWERK_METADATA"]).read_text())
        server = next(p for p in metadata["packages"] if p["name"] == "eos-server")
        self.assertIn("wattwerk", [t["name"] for t in server["targets"] if "bin" in t["kind"]])
