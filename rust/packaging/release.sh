#!/usr/bin/env bash
# Build, test and archive a local app for this Docker host plus the HA integration.
set -euo pipefail

if [[ $# != 1 || $EUID == 0 ]]; then
    echo "Usage (as an ordinary user): $0 NEW_RELEASE_DIRECTORY" >&2
    exit 2
fi
mkdir -- "$1"
out=$(realpath -- "$1")
cd "$(dirname "$0")/../.."
export UV_PROJECT_ENVIRONMENT="${UV_PROJECT_ENVIRONMENT:-$HOME/.cache/eos-venv}"
revision=$(git rev-parse HEAD)
echo "Preparing Wattwerk revision $revision"
work=$(mktemp -d /var/tmp/wattwerk-release.XXXXXXXX)
container=
cleanup() {
    if [[ -n $container ]]; then docker rm -v "$container" >/dev/null; fi
    rm -rf -- "$work"
}
trap cleanup EXIT
version=$(sed -n 's/^version: "\(.*\)"$/\1/p' rust/packaging/config.yaml.in)
[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
context="$work/source/wattwerk"
mkdir "$work/source"
rust/packaging/prepare.sh "$context"
rust/packaging/check.sh "$context"

build() {
    local -a platform=()
    if [[ -n ${2:-} ]]; then platform=(--build-arg "BUILD_ARCH=$2"); fi
    docker build "${platform[@]}" --network=none --pull=false --build-arg START_USER=0:0 \
        --build-arg "BUILD_VERSION=$version" --iidfile "$work/image" "$1"
}
build "$context"
image=$(cat "$work/image")
arch=$(docker image inspect -f '{{.Architecture}}' "$image")
[[ $arch == amd64 || $arch == arm64 ]] || { echo "Unsupported CPU: $arch" >&2; exit 1; }
if [[ $arch == arm64 ]]; then arch=aarch64; fi
app="$work/wattwerk"
mkdir -p "$app/src/akkudoktoreos/data"
cp -a "$context"/{DOCS.md,run.sh,solar,licenses,web} "$app/"
cp -a "$context/src/akkudoktoreos/data/profile" "$app/src/akkudoktoreos/data/"
container=$(docker create "$image")
docker cp "$container:/usr/local/bin/wattwerk" "$app/wattwerk"
chmod 755 "$app/wattwerk"
docker rm -v "$container" >/dev/null
container=
# Reuse the same runtime stage, with the tested binary instead of the compiler.
sed -e '1,/^ARG BUILD_FROM=/b' -e '/^FROM rust:/,/^FROM ${BUILD_FROM}/{ /^FROM ${BUILD_FROM}/!d; }' \
    -e 's@^COPY --from=builder [^ ]* @COPY wattwerk @' "$context/Dockerfile" > "$app/Dockerfile"
sed -E "/^  - (amd64|aarch64)$/ { /$arch$/!d; }" "$context/config.yaml" > "$app/config.yaml"
sed -E "/^  (amd64|aarch64):/ { /$arch:/!d; }" "$context/build.yaml" > "$app/build.yaml"
build "$app" "$arch"
rust/packaging/check-container.sh "$(cat "$work/image")"

archive() {
    tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C "$1" -cf - "$2" |
        gzip -n > "$out/$3.tar.gz"
    tar -tzf "$out/$3.tar.gz" >/dev/null
}
archive "$work" wattwerk "wattwerk-app-$version-$arch"
archive "$work/source" wattwerk "wattwerk-app-$version-source"
git ls-files -z -- custom_components/wattwerk | tar --null -T - -cf - | tar -xf - -C "$work"
cp LICENSE NOTICE "$work/custom_components/wattwerk/"
archive "$work" custom_components "wattwerk-integration-$version"
printf '%s\n' "$revision" > "$out/REVISION"
(cd "$out" && sha256sum ./*.tar.gz > SHA256SUMS && sha256sum -c SHA256SUMS)
