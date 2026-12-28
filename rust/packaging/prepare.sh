#!/usr/bin/env bash
# Assemble a fresh Docker and Supervisor build context from local, locked inputs.
set -euo pipefail

if [[ $# != 1 ]]; then
    echo "Usage: $0 NEW_CONTEXT_DIRECTORY" >&2
    exit 2
fi
mkdir -- "$1"
out=$(realpath -- "$1")
cd "$(dirname "$0")/../.."
export UV_PROJECT_ENVIRONMENT="${UV_PROJECT_ENVIRONMENT:-$HOME/.cache/eos-venv-d7ec2cbe}"
export UV_OFFLINE=1 DO_NOT_TRACK=1

# Supervisor only sends the app folder. Exclude other apps, secrets, build trees
# and untracked files. Preserve the paths used by include_bytes! in eos-loadfeed.
git ls-files -z -- rust/Cargo.toml rust/Cargo.lock rust/crates \
    src/akkudoktoreos/data ':(glob)src/akkudoktoreos/heatpump*presets.json' | tar --null -T - -cf - | tar -xf - -C "$out"
cat rust/packaging/Dockerfile.{source,runtime} > "$out/Dockerfile"
cp rust/packaging/{run.sh,DOCS.md} "$out/"
cp rust/packaging/config.yaml.in "$out/config.yaml"
(
    cd "$out/rust"
    cargo vendor --locked --offline --versioned-dirs vendor > sources.toml
    mkdir -p .cargo
    mv sources.toml .cargo/config.toml
)

uv run --frozen --no-sync python rust/crates/eos-solar/prepare.py "$out/solar"
(
    work=$(mktemp -d /var/tmp/wattwerk-web.XXXXXXXX)
    trap 'rm -rf -- "$work"' EXIT
    git ls-files -z -- web | tar --null -T - -cf - | tar -xf - -C "$work"
    cd "$work/web"
    bun install --offline --frozen-lockfile --ignore-scripts
    bun --no-install --bun ./node_modules/vite/bin/vite.js build --emptyOutDir --outDir "$out/web"
    mkdir -p "$out/licenses"
    cd "$work"
    find web/node_modules -maxdepth 3 -type f \
        \( -iname 'licen*' -o -iname 'notice*' -o -iname 'copying*' \) \
        -exec cp --parents -t "$out/licenses/" {} +
)

cp --parents LICENSE NOTICE rust/crates/*/NOTICE \
    rust/crates/eos-linprog/vendor/highs/{LICENSE.txt,extern/LICENCE_1_0.txt,extern/*/[Ll][Ii][Cc]*} \
    "$out/licenses/"
# Include dependency notices without shipping the build tools or package sources.
(
    cd "$out"
    find rust/vendor -mindepth 2 -maxdepth 2 -type f \
        \( -iname 'licen*' -o -iname 'notice*' -o -iname 'copying*' \) \
        -exec cp --parents -t licenses/ {} +
)
