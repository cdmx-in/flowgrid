#!/bin/sh
# Inside an Alpine container, as root, against fake-server.py. Argument: PHASE, one of
# good, badsum, dup, slash, refuse. MG_URL is the server's address, MG_LOG a file the host reads afterwards.
set -u
PHASE=$1
URL=${MG_URL:?}
PASSED=0
FAILED=0
ok() { PASSED=$((PASSED + 1)); printf 'ok   %s\n' "$1"; }
bad() { FAILED=$((FAILED + 1)); printf 'FAIL %s\n' "$1"; }
has() { printf '%s' "$1" | grep -qF -- "$2"; }
says() { if has "$2" "$3"; then ok "$1"; else bad "$1 (wanted: $3)"; printf '%s\n' "$2" | sed 's/^/       | /' | tail -8; fi; }
lacks() { if has "$2" "$3"; then bad "$1 (found: $3)"; else ok "$1"; fi; }
expect() { d=$1; shift; if "$@"; then ok "$d"; else bad "$d"; fi; }

TOKEN_A=mgreg_aaaa1111aaaa1111aaaa1111aaaa1111
TOKEN_B=mgreg_bbbb2222bbbb2222bbbb2222bbbb2222
wget -q -O /tmp/runner.sh "$URL/install/runner.sh" || { echo "cannot fetch the script"; exit 2; }
# The installer needs curl, and BusyBox wget is not a substitute (the scenarios of run.sh show that).
apk add --no-cache curl ca-certificates >/dev/null 2>&1 || { echo "cannot add curl"; exit 2; }
(while :; do for f in /proc/[0-9]*/cmdline; do tr '\0' ' ' <"$f" 2>/dev/null; echo; done; done >>/tmp/ps-samples 2>/dev/null) &
SAMPLER=$!
nothing_installed() { [ ! -e /usr/local/bin/millgate ] && [ ! -e /var/lib/millgate-runner/runner.json ]; }

case $PHASE in
good)
  OUT=$(MILLGATE_TOKEN=$TOKEN_A sh /tmp/runner.sh --server "$URL/" --no-start --name fake --labels a,b --capacity 3 2>&1); RC=$?
  expect "install and register: exit status 0" test "$RC" -eq 0
  says "  --server naming this server is accepted (a trailing slash too)" "$OUT" "MillGate runner: done."
  says "  the checksum was checked" "$OUT" "Verified millgate-linux-"
  lacks "  the token is not in the script's own output" "$OUT" "$TOKEN_A"
  expect "  the program is installed" test -x /usr/local/bin/millgate
  says "  millgate runner register was run with the server and the options" "$(cat /tmp/fake-millgate.argv)" "runner register --server=$URL --capacity=3 --name=fake --labels=a,b"
  lacks "  the token is not in its arguments" "$(cat /tmp/fake-millgate.argv)" "$TOKEN_A"
  says "  the token reached it in its environment" "$(cat /tmp/fake-millgate.env 2>/dev/null)" "token-in-environment"
  expect "  the credential file exists, mode 600" sh -c '[ "$(stat -c %a /var/lib/millgate-runner/runner.json)" = 600 ]'
  # Another run, now with a systemd (pretended), no --no-start, and --token: the service is started.
  rm -f /var/lib/millgate-runner/runner.json /tmp/fake-millgate.argv
  mkdir -p /run/systemd/system
  printf '#!/bin/sh\necho "systemctl $*" >>/tmp/systemctl.log\n' >/usr/bin/systemctl; chmod 755 /usr/bin/systemctl
  OUT=$(sh /tmp/runner.sh --token "$TOKEN_B" 2>&1); RC=$?
  expect "install with --token and a systemd: exit status 0" test "$RC" -eq 0
  lacks "  the token is not in the script's own output" "$OUT" "$TOKEN_B"
  lacks "  nor in the arguments of millgate" "$(cat /tmp/fake-millgate.argv)" "$TOKEN_B"
  says "  the service is enabled and started" "$(cat /tmp/systemctl.log)" "systemctl enable --now millgate-runner"
  # Not the server this script belongs to.
  OUT=$(MILLGATE_TOKEN=$TOKEN_A sh /tmp/runner.sh --server http://elsewhere.example --no-start 2>&1); RC=$?
  expect "--server naming another server: exit status is not 0" test "$RC" -ne 0
  says "  says the installer belongs to this one" "$OUT" "belongs to $URL"
  lacks "  and does not echo the token" "$OUT" "$TOKEN_A"
  ;;
badsum)
  rm -f /tmp/fake-millgate.argv
  OUT=$(MILLGATE_TOKEN=$TOKEN_A sh /tmp/runner.sh --no-start 2>&1); RC=$?
  expect "a download that does not match its checksum: exit status is not 0" test "$RC" -ne 0
  says "  says so" "$OUT" "checksum mismatch"
  says "  and that nothing was installed" "$OUT" "Nothing was installed"
  expect "  nothing was installed or registered" nothing_installed
  expect "  millgate was never run" test ! -e /tmp/fake-millgate.argv
  lacks "  the token is not echoed" "$OUT" "$TOKEN_A"
  ;;
dup)
  OUT=$(MILLGATE_TOKEN=$TOKEN_A sh /tmp/runner.sh --no-start 2>&1); RC=$?
  expect "a list with two packages of one kind: exit status is not 0" test "$RC" -ne 0
  says "  does not guess which, and says to name the version" "$OUT" "more than one"
  expect "  installed nothing" nothing_installed
  ;;
slash)
  OUT=$(MILLGATE_TOKEN=$TOKEN_A sh /tmp/runner.sh --no-start 2>&1); RC=$?
  expect "a list with a name that has a slash in it: exit status is not 0" test "$RC" -ne 0
  says "  says so" "$OUT" "slash"
  expect "  installed nothing" nothing_installed
  ;;
refuse)
  OUT=$(MILLGATE_TOKEN=$TOKEN_A sh /tmp/runner.sh --no-start 2>&1); RC=$?
  expect "a server that is plain http and not loopback: exit status is not 0" test "$RC" -ne 0
  says "  says why" "$OUT" "plain http"
  says "  and what to do" "$OUT" "MILLGATE_EXTERNAL_URL"
  expect "  nothing was installed" nothing_installed
  lacks "  the token is not echoed" "$OUT" "$TOKEN_A"
  ;;
esac

kill "$SAMPLER" 2>/dev/null
if grep -F -- "$TOKEN_A" /tmp/ps-samples | grep -qv '^sh /tmp/runner.sh'; then bad "the token was in a sampled command line"; else ok "the token was in no sampled command line ($(wc -l </tmp/ps-samples) samples)"; fi
# --token puts the second token on the script's own command line, by the person's choice: only there.
if grep -F -- "$TOKEN_B" /tmp/ps-samples | grep -v '^sh /tmp/runner.sh ' | grep -q .; then bad "the --token token was on another command line"; else ok "the --token token was only on the installer's own command line"; fi
printf '%s: %s passed, %s failed\n' "$PHASE" "$PASSED" "$FAILED"
[ "$FAILED" -eq 0 ]
