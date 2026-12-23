#!/usr/bin/env bash
# The runner as a systemd service on a real machine: installed by the script the server serves,
# registered, run, stopped while a run is going, started again, killed, and uninstalled.
#
# It installs a package and enables a service on THIS machine, so it is for a throwaway one (CI):
#   FLOWGRID_THROWAWAY_HOST=yes tests/install/systemd.sh FLOWGRID_BINARY PACKAGE_DIR
set -euo pipefail
if [ "${FLOWGRID_THROWAWAY_HOST:-}" != yes ]; then
  echo "refused: this installs a runner on this machine. Set FLOWGRID_THROWAWAY_HOST=yes on a throwaway one."
  exit 2
fi
bin=$(readlink -f "${1:?usage: systemd.sh FLOWGRID_BINARY PACKAGE_DIR}")
packages=$(readlink -f "${2:?usage: systemd.sh FLOWGRID_BINARY PACKAGE_DIR}")
unit=flowgrid-runner
url=http://127.0.0.1:18091
alpine=alpine@sha256:49340b346798875b5592e5d420241f2f9cfba5f47e62ebb1446a1b34734e898f
login='{"email":"admin@example.com","password":"correct horse battery"}'
work=$(mktemp -d)
auth=()

"$bin" server --data-dir "$work/data" --listen 127.0.0.1:18091 --external-url "$url" --package-dir "$packages" \
  >"$work/server.log" 2>&1 &
server=$!
finish() {
  rc=$?
  if [ "$rc" != 0 ]; then
    echo "--- runner journal"
    sudo journalctl -u "$unit" --no-pager -n 60 || true
    echo "--- server log"
    tail -30 "$work/server.log"
  fi
  kill "$server" 2>/dev/null || true
  exit "$rc"
}
trap finish EXIT

api() { # METHOD PATH [JSON]
  curl -fsS -X "$1" -H "origin: $url" -H 'content-type: application/json' "${auth[@]}" ${3:+--data "$3"} "$url$2"
}
state() { api GET "/api/v1/runs/$1" | jq -r .state; }
wait_state() { # RUN STATE SECONDS
  local now=
  for _ in $(seq "$3"); do
    now=$(state "$1")
    [ "$now" = "$2" ] && return 0
    case $now in failure | lost | cancelled | timed_out) break ;; esac
    sleep 1
  done
  echo "run $1 is $now, not $2"
  return 1
}
start() { api POST "/api/v1/projects/$project/runs" '{}' | jq -r .id; }
say() { printf '\n== %s\n' "$*"; }

for _ in $(seq 40); do
  api GET /api/v1/session >/dev/null 2>&1 && break
  sleep 0.5
done
token=$(grep -o '"setup_token":"[^"]*"' "$work/server.log" | head -1 | cut -d'"' -f4)
api POST /api/v1/setup "$(jq -c --arg token "$token" '. + {token: $token}' <<<"$login")" >/dev/null
cookie=$(curl -fsS -D - -o /dev/null -H "origin: $url" -H 'content-type: application/json' --data "$login" "$url/api/v1/login" |
  tr -d '\r' | sed -n 's/^set-cookie: *\([^;]*\).*/\1/Ip')
auth=(-H "cookie: $cookie")

say "install with the server's script, and register"
curl -fsS "$url/install/runner.sh" -o "$work/runner.sh"
FLOWGRID_TOKEN=$(api POST /api/v1/runners/token '{}' | jq -r .token)
export FLOWGRID_TOKEN
sudo --preserve-env=FLOWGRID_TOKEN sh "$work/runner.sh"
unset FLOWGRID_TOKEN
systemctl is-enabled --quiet "$unit"
systemctl is-active --quiet "$unit"

project=$(api POST /api/v1/projects "$(jq -nc --arg image "$alpine" '{
  name: "p", repo_url: "https://github.com/octocat/Hello-World", labels: "",
  pipeline: ({steps: [{name: "one", image: $image, run: "echo started; sleep 20"}]} | tojson)
}')" | jq -r .id)

say "a run passes"
wait_state "$(start)" success 180

say "stopping the service lets the run finish, and takes no new one"
run=$(start)
wait_state "$run" running 120
sudo systemctl stop "$unit"
[ "$(state "$run")" = success ]
next=$(start)
sleep 5
[ "$(state "$next")" = queued ]

say "started again it takes the waiting run, with the credential it kept"
sudo systemctl start "$unit"
wait_state "$next" success 180

say "killed, systemd starts it again"
sudo systemctl kill --signal=SIGKILL "$unit"
sleep 2
for _ in $(seq 40); do
  systemctl is-active --quiet "$unit" && break
  sleep 1
done
wait_state "$(start)" success 180

say "uninstall"
sudo sh "$work/runner.sh" --uninstall --purge
if systemctl cat "$unit" >/dev/null 2>&1; then
  echo "the unit is still there"
  exit 1
fi
sudo test ! -e /var/lib/flowgrid-runner
echo "systemd: all passed"
