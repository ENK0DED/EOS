#!/usr/bin/env bash
# Check the actual staged context and the non-root startup path without Docker.
set -euo pipefail

if [[ $# != 1 || $EUID == 0 ]]; then
    echo "Usage (as an ordinary user): $0 CONTEXT_DIRECTORY" >&2
    exit 2
fi
context=$(realpath -- "$1")
cd "$(dirname "$0")/../.."
export UV_PROJECT_ENVIRONMENT="${UV_PROJECT_ENVIRONMENT:-$HOME/.cache/eos-venv-d7ec2cbe}"
export UV_OFFLINE=1
bash -n rust/packaging/prepare.sh
sh -n "$context/run.sh"

work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
# An empty Cargo home proves the build context resolves without a host registry.
(
    cd "$context/rust"
    CARGO_HOME="$work/cargo" cargo metadata --format-version 1 --offline --locked
) > "$work/metadata.json"

# Capture the arguments the wrapper would pass to the native executable.
cat > "$work/wattwerk" <<'PROBE'
#!/bin/sh
printf '%s\n' "$@"
PROBE
chmod +x "$work/wattwerk"
(
    export PATH="$work:$PATH" EOS_DATA_DIR="$work" EOS_CONFIG_DIR="$work/config"
    [[ $("$context/run.sh" --healthcheck) == --healthcheck && ! -e $EOS_CONFIG_DIR ]]
    "$context/run.sh" --host 0.0.0.0 --port 8503 > "$work/actual"
    diff -u <(printf '%s\n' --host 0.0.0.0 --port 8503) "$work/actual"
    [[ -d $EOS_CONFIG_DIR ]]
    if EOS_CONFIG_DIR="$work/actual" "$context/run.sh" 2>/dev/null; then
        echo 'Startup accepted a file as the config directory' >&2
        exit 1
    fi
)
WATTWERK_CONTEXT="$context" WATTWERK_METADATA="$work/metadata.json" \
    uv run --frozen --no-sync pytest -q -p no:cacheprovider rust/packaging/test_package.py
