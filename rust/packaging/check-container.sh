#!/usr/bin/env bash
# Exercise Supervisor startup with a private root-owned mount and no network.
set -euo pipefail

if [[ $# != 1 ]]; then
    echo "Usage: $0 LOCAL_SUPERVISOR_IMAGE" >&2
    exit 2
fi
image=$1
volume=$(docker volume create)
container=
cleanup() {
    if [[ -n $container ]]; then docker rm -f "$container" >/dev/null; fi
    docker volume rm "$volume" >/dev/null
}
trap cleanup EXIT

start() {
    container=$(docker run --pull=never --detach --network none \
        --mount "type=volume,source=$volume,target=/data,volume-nocopy" \
        --env TZ=Europe/Berlin --env SUPERVISOR_TOKEN=local-test --env EOS_EMS__MODE=DISABLED \
        "$image")
    docker exec "$container" sh -ec 'test "$(id -u)" = 0 && test -r /usr/share/zoneinfo/Europe/Berlin'
    # Each invocation launches a separate probe. Bound the total startup time.
    local limit=$((SECONDS+30))
    until docker exec "$container" wattwerk-run --healthcheck >/dev/null 2>&1; do
        if (( SECONDS >= limit )) || [[ $(docker inspect -f '{{.State.Running}}' "$container") != true ]]; then
            docker logs "$container" >&2
            exit 1
        fi
    done
    docker exec "$container" sh -ec '
        grep -Eq "^Uid:[[:space:]]+10001[[:space:]]" /proc/1/status
        test "$(stat -c %u /data)" = 10001
        test "$(stat -c %u /data/config)" = 10001
    '
}

request() {
    docker exec "$container" bash -ec '
        exec 3<>/dev/tcp/127.0.0.1/8503
        printf "%s %s HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: %s\r\n\r\n%s" "$1" "$2" "${#3}" "$3" >&3
        IFS= read -rt 10 status <&3
        [[ $status == "HTTP/1.1 200 "* ]] || { echo "$status" >&2; exit 1; }
        while IFS= read -rt 10 line <&3; do [[ $line == $'\''\r'\'' ]] && break; done
        cat <&3
    ' bash "$1" "$2" "${3:-}"
}

stop() {
    docker stop --time 30 "$container" >/dev/null
    [[ $(docker inspect -f '{{.State.ExitCode}}' "$container") == 0 ]]
    docker rm "$container" >/dev/null
    container=
}

start
[[ $(request GET /) == *'./assets/'* ]]
# The planning reads all three heat pump catalogs from the package folder.
docker exec "$container" sh -c '[ "$(ls "$WATTWERK_PACKAGE_ROOT"/heatpump*presets.json | wc -l)" = 3 ]'
path=/v1/config/optimization/interval_sec
value=900
if [[ $(request GET "$path") == 900 ]]; then value=3600; fi
request PUT "$path" "$value" >/dev/null
request PUT /v1/config/file >/dev/null
stop
start
[[ $(request GET "$path") == "$value" ]]
stop
echo "Container identity, health, dashboard, persistence and graceful shutdown passed."
