#!/bin/sh
# Started as root (no --user), rex-addons makes /data its own and drops to uid 1000: a bind of
# a directory Docker just created is root-owned (Unraid's appdata, a plain compose bind), and
# as uid 1000 it could not write there. Files an earlier start wrote as root are taken over
# too. Started as another user (--user 568:568, TrueNAS) it runs as that user unchanged.
set -e
if [ "$(id -u)" = 0 ]; then
    if [ -n "$(find /data \( -not -user 1000 -o -not -group 1000 \) -print -quit)" ]; then
        chown -R 1000:1000 /data
    fi
    exec setpriv --reuid=1000 --regid=1000 --init-groups "$@"
fi
exec "$@"
