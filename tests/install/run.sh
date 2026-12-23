#!/usr/bin/env bash
# The runner install flow for real: a throwaway MillGate server on the loopback address, and the
# install script run in throwaway containers of several distributions (docker run --network host,
# so that no Docker network is created) against it, with real registration tokens.
#
#   [RUNNER_BINARY=...] tests/install/run.sh MILLGATE_BINARY PACKAGE_DIR [ubuntu debian rocky alma alpine]
#
# MILLGATE_BINARY is a built `millgate`, which runs the server. PACKAGE_DIR holds the packages made
# from the binary that RUNNER_BINARY names (default: MILLGATE_BINARY, which must then be the static
# one). make-fixtures.sh makes the sets that an upgrade, a rebuild of the same version and a
# rollback are tried with: the server's package directory is a live one that a container swaps,
# and the server lists what is there. There is no systemd in the containers: the packages' scripts are watched calling a stand-in systemctl.
# Needs docker, curl, python3. Ports: PORT (default 8199), and INNER_PORT (default 8204) for the corrupted-download test.
set -euo pipefail
BIN=$(readlink -f "${1:?usage: run.sh MILLGATE_BINARY PACKAGE_DIR [families]}")
PKGS=$(readlink -f "${2:?usage: run.sh MILLGATE_BINARY PACKAGE_DIR [families]}")
RUNNER_BINARY=${RUNNER_BINARY:-$BIN}
shift 2
FAMILIES=${*:-ubuntu debian rocky alma alpine}
PORT=${PORT:-8199}
INNER=${INNER_PORT:-8204}
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
SERVER_PID=""
PROXY_PID=""
failed=0

# shellcheck disable=SC2329 # run by the trap below
cleanup() {
  [ -z "$SERVER_PID" ] || kill "$SERVER_PID" 2>/dev/null || true
  [ -z "$PROXY_PID" ] || kill "$PROXY_PID" 2>/dev/null || true
  docker ps -aq --filter 'name=millgate-installtest-' | xargs -r docker rm -f >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

# The images, by digest: a test of an installer must not change when a tag moves.
image() {
  case $1 in
    ubuntu) echo ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09 ;;
    debian) echo debian:12@sha256:b67460dbc208490b4a9bc304fbf64bdbba683ac535343686e2fe5639eeffd9e6 ;;
    rocky) echo rockylinux:9@sha256:03303863808e9cd79f0c58c833db3e5f9cde9f2abe16804a267b05dc54af86e4 ;;
    alma) echo almalinux:9@sha256:02df05719ef287ebd0df0a1eedb9172a00bd70703aed7b25660e426b8e0d6047 ;;
    alpine) echo alpine:3.25@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e ;;
    *) return 1 ;;
  esac
}
manager() { case $1 in ubuntu | debian) echo deb ;; rocky | alma) echo rpm ;; alpine) echo tar ;; esac; }

stop_server() {
  [ -z "$SERVER_PID" ] || { kill "$SERVER_PID" 2>/dev/null || true; wait "$SERVER_PID" 2>/dev/null || true; }
  SERVER_PID=""
  [ -z "$PROXY_PID" ] || { kill "$PROXY_PID" 2>/dev/null || true; wait "$PROXY_PID" 2>/dev/null || true; }
  PROXY_PID=""
}

# start_server LISTEN_PORT EXTERNAL_URL PACKAGE_DIR: a fresh data directory, an admin, a session.
start_server() {
  stop_server
  rm -rf "$WORK/data"
  local args=(server --data-dir "$WORK/data" --listen "127.0.0.1:$1" --package-dir "$3")
  [ -z "$2" ] || args+=(--external-url "$2")
  "$BIN" "${args[@]}" >"$WORK/server.log" 2>&1 &
  SERVER_PID=$!
  for _ in $(seq 100); do curl -fs "http://127.0.0.1:$1/api/v1/session" >/dev/null 2>&1 && break; sleep 0.1; done
  local setup
  setup=$(grep -o 'mgsetup_[0-9a-f]*' "$WORK/server.log" | head -1)
  ORIGIN=${2:-http://127.0.0.1:$1}
  BASE=http://127.0.0.1:$1
  curl -fsS -H "Origin: $ORIGIN" -H 'content-type: application/json' \
    -d "{\"token\":\"$setup\",\"email\":\"admin@example.com\",\"password\":\"correct horse battery\"}" "$BASE/api/v1/setup" >/dev/null
  COOKIE=$(curl -fsS -i -H "Origin: $ORIGIN" -H 'content-type: application/json' \
    -d '{"email":"admin@example.com","password":"correct horse battery"}' "$BASE/api/v1/login" |
    tr -d '\r' | sed -n 's/^set-cookie: \(millgate_session=[^;]*\).*/\1/Ip' | head -1)
}

tokens() { # how many
  for _ in $(seq "$1"); do
    curl -fsS -H "Origin: $ORIGIN" -H "Cookie: $COOKIE" -H 'content-type: application/json' -d '{}' "$BASE/api/v1/runners/token" |
      grep -o 'mgreg_[0-9a-f]*'
  done | tr '\n' ' '
}

# in_container PHASE FAMILY SERVER_URL [FETCH_URL]
in_container() {
  local phase=$1 family=$2 server=$3 fetch=${4:-$3} name img
  img=$(image "$family")
  set_live v1
  name=millgate-installtest-$phase-$family
  echo "=== $phase on $family ($img)"
  if docker run --rm --network host --name "$name" \
    -v "$HERE/scenarios.sh:/t/scenarios.sh:ro" -v "$LIVE:/live" -v "$WORK/sets:/sets:ro" \
    -e MG_SERVER="$server" -e MG_FETCH="$fetch" -e MG_TOKENS="$(tokens 8)" \
    -e MG_V1="$V1" -e MG_V2="$V2" -e MG_V1_BIN="${V1%%~*}" -e MG_V2_BIN="${V2%%~*}" \
    "$img" sh /t/scenarios.sh "$phase" "$(manager "$family")"; then :; else failed=1; fi
}

read -r V1 V2 < <("$HERE/make-fixtures.sh" "$RUNNER_BINARY" "$PKGS" "$WORK/sets")
LIVE=$WORK/live
mkdir "$LIVE"
# What the server offers is what is in LIVE. A scenario swaps it for another set.
# The server keeps its listing for a few seconds, so this waits them out.
set_live() { rm -f "${LIVE:?}"/*; cp "$WORK/sets/$1"/* "$LIVE"/; sleep 4; }
set_live v1
PKGS=$LIVE
echo "versions on the server: $V1 and, later, $V2"

# Servers that really are the server: the same binary, different settings.
echo "### main: the install flow against $PKGS"
start_server "$PORT" "http://127.0.0.1:$PORT" "$PKGS"
for family in $FAMILIES; do in_container main "$family" "http://127.0.0.1:$PORT"; done

echo "### refuse: a configured address that is plain http on another host"
start_server "$PORT" "http://192.168.1.20:8080" "$PKGS"
in_container refuse ubuntu "http://192.168.1.20:8080" "http://127.0.0.1:$PORT"

echo "### unset: no configured address at all"
start_server "$PORT" "" "$PKGS"
in_container unset ubuntu "http://127.0.0.1:$PORT" "http://127.0.0.1:$PORT"

echo "### empty: a server with no packages"
mkdir "$WORK/empty"
start_server "$PORT" "http://127.0.0.1:$PORT" "$WORK/empty"
in_container empty ubuntu "http://127.0.0.1:$PORT"

echo "### tamper: a download damaged on its way, behind a proxy on $PORT"
start_server "$INNER" "http://127.0.0.1:$PORT" "$PKGS"
python3 "$HERE/tamper.py" "$PORT" "$INNER" &
PROXY_PID=$!
sleep 0.5
for family in ubuntu rocky; do
  case " $FAMILIES " in *" $family "*) in_container tamper "$family" "http://127.0.0.1:$PORT" ;; esac
done

if [ "$failed" -eq 0 ]; then echo "ALL PASSED"; else echo "SOMETHING FAILED"; fi
exit "$failed"
