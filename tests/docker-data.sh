#!/bin/sh
# The image starts and writes /data however a package starts it (tests/docker-data.sh IMAGE):
#   1. a bind of a directory Docker just created, owned by root (Unraid's appdata, a plain
#      compose bind): 0.12.0 ran as uid 1000 and panicked "cannot create the data directory";
#   2. a named volume, which Docker fills from the image's /data (CasaOS, Cosmos);
#   3. --user 568:568 on a directory already owned by 568 (TrueNAS's permissions container);
#   4. a directory 0.12.0 already wrote as root under --user 0:0 (the first Unraid template),
#      which a root start must keep and make its own.
# Each case starts the image detached with no network, waits for "rex-addons <version> on" in
# its log and checks the container still runs and its files belong to the uid it runs as.
set -u
IMAGE=${1:?usage: tests/docker-data.sh IMAGE}
WORK=$(mktemp -d)
FAILED=0
NAME=rex-addons-data-test-$$

ready() { # container
    for _ in $(seq 1 30); do
        docker logs "$1" 2>&1 | grep -q 'rex-addons .* on ' && return 0
        [ "$(docker inspect -f '{{.State.Running}}' "$1" 2>/dev/null)" = true ] || return 1
        sleep 1
    done
    return 1
}

check() { # label, expected uid, docker run arguments...
    label=$1; uid=$2; shift 2
    docker rm -f "$NAME" >/dev/null 2>&1
    if docker run -d --name "$NAME" --network none "$@" "$IMAGE" >/dev/null && ready "$NAME"; then
        # PID 1 is rex-addons itself (exec'd); `docker exec` runs as the image's user, not its.
        running=$(docker exec -u 0 "$NAME" awk '/^Uid:/ {print $2}' /proc/1/status)
        owners=$(docker exec -u 0 "$NAME" find /data -not -user "$running" | head -3)
        if [ -z "$owners" ] && [ "$running" = "$uid" ]; then
            echo "PASS $label (uid $running)"
        else
            echo "FAIL $label: runs as $running, want $uid; not its own: $owners"
            FAILED=1
        fi
    else
        echo "FAIL $label: did not start"
        docker logs "$NAME" 2>&1 | tail -3 | sed 's/^/    /'
        FAILED=1
    fi
    docker rm -f "$NAME" >/dev/null 2>&1
}

# Paths as Docker creates them: missing on the host, so the daemon makes them root-owned.
check "fresh root-owned bind" 1000 -v "$WORK/fresh:/data"

docker volume rm "$NAME" >/dev/null 2>&1
check "named volume" 1000 -v "$NAME:/data"
docker volume rm "$NAME" >/dev/null 2>&1

mkdir -p "$WORK/truenas"
docker run --rm -v "$WORK/truenas:/d" --entrypoint chown "$IMAGE" 568:568 /d 2>/dev/null \
    || docker run --rm -u 0 -v "$WORK/truenas:/d" --entrypoint chown "$IMAGE" 568:568 /d
check "--user 568:568 on its own directory" 568 --user 568:568 -v "$WORK/truenas:/data"

# What 0.12.0 left behind when the first Unraid template ran it as root.
docker run --rm -u 0 -v "$WORK/asroot:/data" --entrypoint sh "$IMAGE" -c \
    'mkdir -p /data/addons/kept && echo "{\"repos\": []}" > /data/repos.json && echo x > /data/addons/kept/file'
check "data written as root before" 1000 -v "$WORK/asroot:/data"
docker run --rm -u 0 -v "$WORK/asroot:/data" --entrypoint sh "$IMAGE" -c 'test -f /data/addons/kept/file' \
    && echo "PASS earlier files kept" || { echo "FAIL earlier files lost"; FAILED=1; }

docker run --rm -u 0 -v "$WORK:/w" --entrypoint rm "$IMAGE" -rf /w/fresh /w/truenas /w/asroot >/dev/null 2>&1
rm -rf "$WORK"
exit $FAILED
