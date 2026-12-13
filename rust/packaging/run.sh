#!/bin/sh
set -eu
umask 077

# The Supervisor bind mount hides the ownership set in the image. Only
# change the mount point itself. Create all children as the service user.
if [ "$(id -u)" = 0 ]; then
    if [ "${1:-}" != --healthcheck ]; then
        chown -h 10001:10001 /data
    fi
    exec setpriv --reuid=10001 --regid=10001 --clear-groups --no-new-privs "$0" "$@"
fi

if [ "${1:-}" != --healthcheck ]; then
    mkdir -p "$EOS_CONFIG_DIR"
    if [ ! -w "$EOS_CONFIG_DIR" ] || [ ! -w "$EOS_DATA_DIR" ]; then
        echo 'Wattwerk needs writable config and data directories' >&2
        exit 1
    fi
fi
exec wattwerk "$@"
