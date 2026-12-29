# Package Wattwerk

One Linux container serves the Wattwerk dashboard and the EOS API. The root
Dockerfile and app manifest still build the upstream Python app. Wattwerk has
its own build context, app slug and volume.

## Prepare and check locally

Use a Linux checkout with Git, Bash, GNU coreutils and tar. Start with the
workspace Rust toolchain (1.99.1) and a populated Cargo cache for the entire
lockfile, including other targets. The external Python 3.13 environment must
already contain the locked project and dev dependencies, including pvlib
0.16.2, h5py, PyYAML and pytest. Use Bun 1.5.0 with dependencies installed in
`web/` from `bun.lock` using `bun install --frozen-lockfile`. The build uses a temporary copy of tracked web files and resolves
the frozen lockfile from the local Bun cache. Run from the repository root
as an ordinary user.

```fish
set -gx UV_PROJECT_ENVIRONMENT "$HOME/.cache/eos-venv-d7ec2cbe"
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

## Shared container runtime

Both build contexts append `Dockerfile.runtime` unchanged. The source stage
compiles the server and places it at `/wattwerk`. The prebuilt stage supplies
the tested binary at the same path. The release script runs the isolated
container checks on both images before writing the archives.

## Standalone Docker

The build needs locally available `rust:1.99.1-trixie` and `debian:trixie-slim`
images for the target architecture. A missing image can prompt Docker or
Supervisor to contact a registry. The Dockerfile builds the server from the
vendored sources with two Cargo jobs. Allow time and disk space for the C++
solver and release build. Python, Bun and the compiler stay outside the runtime.

```fish
docker build --network=none --pull=false --build-arg START_USER=10001:10001 -t wattwerk:local "$context"
docker run -d --name wattwerk --restart unless-stopped --stop-timeout 60 \
    -p 127.0.0.1:8513:8503 -v wattwerk-data:/data wattwerk:local
docker inspect --format '{{.State.Health.Status}}' wattwerk
```

Open `http://127.0.0.1:8513/`. The server and health probe use UID and GID
10001. A bind mount must be writable by that identity. Back up the entire
volume while stopped, including `/data/config/EOS.config.json`, user profiles
and databases. Keep the data path under `/data` when importing settings.
The probe runs `wattwerk --healthcheck` using the port the server writes to
`/data/health-port`. It asks 127.0.0.1 and, if nothing listens there, `::1`: with the host `::`
the server accepts IPv6 connections only. The app uses one listener on container port 8503.

### Announce the server on the local network

The server announces itself via mDNS as `_akkudoktor-eos._tcp` (`server.mdns_enabled`, on by
default). A Docker bridge does not forward multicast, so with the command above clients on the
local network do not find it. On Linux, run the container in the network of the host instead:

```fish
docker run -d --name wattwerk --restart unless-stopped --stop-timeout 60 \
    --network host -v wattwerk-data:/data wattwerk:local --host 0.0.0.0 --port 8513
```

The server then listens on port 8513 of **all** addresses of the host, without a login. Use this
only in a network you trust. There is no port mapping, and the port must be free. Anyone in
the network can see the version and the port. Set `EOS_SERVER__MDNS_ENABLED=false` to turn the
announcement off. It works the same on both networks otherwise, see
[Network Discovery](../../docs/akkudoktoreos/integration.md).

## Storage and EOS import

SQLite is the only persistent database. Use a local volume for the database
and its write-ahead log. A null provider or NoDB keeps the database off.
Saving a new database selection or folder takes effect on restart. The
forecast cache can follow its configured path immediately.

Wattwerk is in pre-production. Use the server, dashboard and integration
from the same build. Restarts keep compatible data. There is no migration
between Wattwerk versions. If an adaptive PV archive is incompatible,
Wattwerk refuses to open it. Stop the app and move that archive aside to
start a new one.

For a one-time import from EOS, use a copy of the saved settings or backup.
Wattwerk reads an LMDB selection as SQLite. Change any environment override
to SQLite too. Keep EOS data separate. Databases, learning history and
forecast caches are not imported.

## Home Assistant local app

For a source installation, copy the **contents** of the prepared context, including hidden files such
as `rust/.cargo/config.toml`, to `/addons/wattwerk/` on the target. Reload
the app store, select **Wattwerk** under local apps, install and start it.
Supervisor builds locally on amd64 or aarch64 and supplies its own private
`/data` mount. The Dockerfile pins Debian because the native executable needs
glibc and Supervisor can supply an Alpine base. The wrapper starts as root
by default to set ownership of the mount point. It drops groups and switches to 10001 before
executing either the server or probe. The app requests Home Assistant Core
API access for the native adapter. See [DOCS.md](DOCS.md) for ingress,
the optional custom integration and coexistence with EOS.

After installation, verify **Web UI** opens under the ingress prefix, including
a reload on a hash route. Save a setting, restart the app and verify it persists.
Confirm the upstream app still answers separately. The app publishes no host
port by default. Direct access bypasses ingress authentication.

## Build installable archives

With the prerequisites above and a local Docker builder, run this from a clean
checkout. Use an empty destination on a disk with room for the compiler layers.
Docker may download its base images. All compiler steps run without networking.

```fish
rust/packaging/release.sh /var/tmp/wattwerk-release
cd /var/tmp/wattwerk-release
sha256sum -c SHA256SUMS
```

The script verifies the context, compiles the native executable and packages
a smaller app for the builder's CPU. It runs that app twice on an isolated
Docker network with the same fresh volume and verifies ownership, health,
dashboard delivery, settings persistence and clean shutdown. Checksum the
three archives before copying. The CPU-specific and source app archives
are alternatives. Install only one. Use the Samba shares for `addons` and
`config` or the Terminal & SSH app to transfer and extract the archives.
Check that the extracted files sit directly inside the folders listed below.

1. Choose `wattwerk-app-<version>-amd64.tar.gz` for x86-64 or the matching
   `aarch64` build for ARM64. Extract into `/addons` so the result includes
   `/addons/wattwerk/config.yaml`. The source archive can build on either
   platform, with the extra cost of compiling the solver and Rust on the host.
   Allow Supervisor registry access for the base and builder images even when
   the source dependencies are vendored.
2. Reload the local app store. Install Wattwerk, start it and open **Web UI**.
   Start with no device mappings. Verify settings and the plan before enabling
   control. The original EOS app has its own files and storage.
3. For entities and actions, extract `wattwerk-integration-<version>.tar.gz`
   into the Home Assistant configuration folder. Follow the
   [integration setup instructions](../../custom_components/wattwerk/README.md).
4. For an update, back up Wattwerk and stop the app. Move the old build folder
   outside `/addons` before extracting the new one. Reload the store and use
   **Update** for a newer version or **Rebuild** for the same version. Replace
   the integration folder separately and restart Core. A new build may
   require fresh app storage. Keep backups paired with the original build.
