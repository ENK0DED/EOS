# Package Wattwerk

One Linux container serves the Wattwerk dashboard and the EOS API. The root
Dockerfile and app manifest still build the upstream Python app. Wattwerk has
its own build context, app slug and volume.

## Prepare and check locally

Use a Linux checkout with Git, Bash, GNU coreutils and tar. Start with the
workspace Rust toolchain (1.99.1) and a populated Cargo cache for the entire
lockfile, including other targets. The external Python 3.13 environment must
already contain the locked project and dev dependencies, including pvlib
0.16.1, h5py, PyYAML and pytest. Use Bun 1.4.5 with dependencies installed in
`web/` from `bun.lock` using `bun install --frozen-lockfile`. No dependency
installation takes place during preparation. Run from the repository root
as an ordinary user.

```fish
set -gx UV_PROJECT_ENVIRONMENT "$HOME/.cache/eos-venv"
set context (mktemp -d /var/tmp/wattwerk.XXXXXXXX)/wattwerk
rust/packaging/prepare.sh "$context"
rust/packaging/check.sh "$context"
```

Preparation requires a **new directory**. It copies working-tree contents of
Git-tracked Rust and data files, vendors locked crates offline, builds Vite
with automatic installation disabled and runs the solar converter. Add new
Rust files to Git and refresh the lock before staging. Keep the generated
directory outside Git. Repeat preparation into a fresh directory after changes.

The checks resolve Cargo metadata with an empty registry, verify the binary
target, inspect the app and Docker settings, unpack all sky tiles and check the
dashboard links, profiles and notices. They also run the non-root entrypoint
against an argument recorder, including its probe and failure paths. They do
not build an image, run a native server or contact Home Assistant.

## Exercise the native server locally

Run these commands as an ordinary user after preparation. They use the staged
sources and a temporary data directory. They leave the build outside the
context so Docker does not copy native build artifacts.

```fish
set build (mktemp -d /var/tmp/wattwerk-build.XXXXXXXX)
pushd "$context/rust"
env CARGO_HOME="$build/cargo" CARGO_TARGET_DIR="$build/target" cargo build --offline --locked --release -p eos-server --bin wattwerk
popd
uv run --frozen --no-sync python rust/packaging/smoke.py "$context" "$build/target/release/wattwerk"
```

The check starts the packaged entrypoint on loopback with scheduling disabled.
It exercises the health probe, dashboard, provider list, configuration save,
restart and shutdown. It needs no Docker daemon or Home Assistant instance.

## Standalone Docker

The build needs locally available `rust:1.99.1-trixie` and `debian:trixie-slim`
images for the target architecture. A missing image can prompt Docker or
Supervisor to contact a registry. The Dockerfile builds the server from the
vendored sources with two Cargo jobs. Allow time and disk space for the C++
solver and release build. Python, Bun and the compiler stay outside the runtime.

```fish
docker build --network=none --pull=false -t wattwerk:local "$context"
docker run -d --name wattwerk --restart unless-stopped \
    -p 127.0.0.1:8513:8503 -v wattwerk-data:/data wattwerk:local
docker inspect --format '{{.State.Health.Status}}' wattwerk
```

Open `http://127.0.0.1:8513/`. The server and health probe use UID and GID
10001. A bind mount must be writable by that identity. Back up the entire
volume while stopped, including `/data/config/EOS.config.json`, user profiles
and databases. Keep the data path under `/data` when importing settings.
The probe runs `wattwerk --healthcheck` using the port the server writes to
`/data/health-port`. The app uses one listener on container port 8503.

## Home Assistant local app

Copy the **contents** of the prepared context, including hidden files such
as `rust/.cargo/config.toml`, to `/addons/wattwerk/` on the target. Reload
the app store, select **Wattwerk** under local apps, install and start it.
Supervisor builds locally on amd64 or aarch64 and supplies its own private
`/data` mount. Its build argument starts the wrapper as root to set ownership
of that mount point. The wrapper drops groups and switches to 10001 before
executing either the server or probe. The app requests Home Assistant Core
API access for the native adapter. See [DOCS.md](DOCS.md) for ingress,
the optional custom integration and coexistence with EOS.

After installation, verify **Web UI** opens under the ingress prefix, including
a reload on a hash route. Save a setting, restart the app and verify it persists.
Confirm the upstream app still answers separately. The app publishes no host
port by default. Direct access bypasses ingress authentication.
