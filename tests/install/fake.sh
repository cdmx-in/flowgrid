#!/usr/bin/env bash
# The install script against a fake server (fake-server.py): no Flowgrid and no database, and a
# fake `flowgrid` in the archive that writes down how it was called. Runs in an Alpine
# container with --network host. Checks that a checksum mismatch aborts, that plain http on
# another host is refused, that a redirect is not followed, that --server is accepted and --token
# refused, and that the token is neither echoed nor on any command line the script starts.
# Needs docker, python3. Port: FAKE_PORT (8205).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
PORT=${FAKE_PORT:-8205}
ALPINE=alpine:3.25@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e
WORK=$(mktemp -d)
PID=""
failed=0
trap '[ -z "$PID" ] || kill "$PID" 2>/dev/null; rm -rf "$WORK"' EXIT

case $(uname -m) in aarch64) ARCH=arm64 ;; *) ARCH=amd64 ;; esac
dir=$WORK/flowgrid-linux-$ARCH
mkdir -p "$dir"
cat >"$dir/flowgrid" <<'FAKE'
#!/bin/sh
# Writes down what it was called with, and whether the token was in its environment.
case $1 in
  --version) echo "flowgrid 9.9.9" ;;
  runner)
    echo "$*" >>/tmp/fake-flowgrid.argv
    [ -n "${FLOWGRID_TOKEN:-}" ] && echo token-in-environment >>/tmp/fake-flowgrid.env
    mkdir -p /var/lib/flowgrid-runner
    echo '{}' >/var/lib/flowgrid-runner/runner.json
    chmod 600 /var/lib/flowgrid-runner/runner.json
    echo "registered as runner 1: /var/lib/flowgrid-runner/runner.json"
    ;;
esac
FAKE
chmod 755 "$dir/flowgrid"
printf '[Service]\nExecStart=/usr/local/bin/flowgrid runner run\n' >"$dir/flowgrid-runner.service"
echo licence >"$dir/LICENSE"
tar -C "$WORK" -czf "$WORK/flowgrid-linux-$ARCH.tar.gz" "flowgrid-linux-$ARCH"

# phase, address the server claims, mode
run_phase() {
  local phase=$1 claimed=$2 mode=$3
  : >"$WORK/requests"
  python3 "$HERE/fake-server.py" "$PORT" "$claimed" "$mode" "$WORK/flowgrid-linux-$ARCH.tar.gz" "$ROOT/src/server/install_runner.sh" "$WORK/requests" &
  PID=$!
  for _ in $(seq 50); do curl -fs "http://127.0.0.1:$PORT/install/runner.sh" >/dev/null 2>&1 && break; sleep 0.1; done
  echo "=== $phase (the server claims $claimed)"
  if docker run --rm --network host --name "flowgrid-installtest-fake-$phase" -v "$HERE/fake-scenarios.sh:/t/fake-scenarios.sh:ro" \
    -e FG_URL="http://127.0.0.1:$PORT" "$ALPINE" sh /t/fake-scenarios.sh "$phase"; then :; else failed=1; fi
  kill "$PID" 2>/dev/null || true
  wait "$PID" 2>/dev/null || true
  PID=""
  case $phase in redirect_*)
    # It must not have gone where it was sent.
    if grep -q '^/elsewhere/' "$WORK/requests"; then echo "FAIL the script followed a redirect"; failed=1; else echo "ok   no redirect was followed"; fi ;;
  esac
  if [ "$phase" = refuse ]; then
    # It must have refused before it asked for a package.
    if grep -q '/install/packages/' "$WORK/requests"; then echo "FAIL the script asked for a package of a server it refuses"; failed=1; else echo "ok   no package was requested from the refused server"; fi
  fi
}

run_phase good "http://127.0.0.1:$PORT" good
run_phase badsum "http://127.0.0.1:$PORT" badsum
run_phase dup "http://127.0.0.1:$PORT" dup
run_phase slash "http://127.0.0.1:$PORT" slash
run_phase redirect_sums "http://127.0.0.1:$PORT" redirect_sums
run_phase redirect_package "http://127.0.0.1:$PORT" redirect_package
run_phase refuse "http://192.168.1.20:8080" good
if [ "$failed" -eq 0 ]; then echo "ALL PASSED"; else echo "SOMETHING FAILED"; fi
exit "$failed"
