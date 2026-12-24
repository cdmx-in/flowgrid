#!/bin/sh
# Runs inside a throwaway container, as root, against a real Flowgrid server on the host's
# loopback (docker run --network host). Started by run.sh, which sets the environment:
#   FG_SERVER   the server's address, as the install script has it baked in
#   FG_TOKENS   fresh registration tokens, separated by spaces, used once each
# Arguments: PHASE FAMILY, where FAMILY is deb, rpm or tar (the host's package manager).
# Prints "ok" and "FAIL" lines and exits non-zero if anything failed.
set -u
PHASE=${1:?phase}
FAMILY=${2:?family}
SERVER=${FG_SERVER:?}
# Where the install script is fetched from. It is the server's address, except when a test
# gives the script of a server whose configured address is another.
FETCH=${FG_FETCH:-$SERVER}
# The older and the newer version that the server offers, to try an upgrade.
V1=${FG_V1:?}
V2=${FG_V2:?}
# What `flowgrid --version` says of each: the package versions may have a build suffix.
V1_BIN=${FG_V1_BIN:?}
V2_BIN=${FG_V2_BIN:?}
# The archive's version is its program's, so that is what --version names for it.
case $2 in tar) PIN1=$V1_BIN ;; *) PIN1=$V1 ;; esac
PASSED=0
FAILED=0

ok() { PASSED=$((PASSED + 1)); printf 'ok   %s\n' "$1"; }
bad() { FAILED=$((FAILED + 1)); printf 'FAIL %s\n' "$1"; }
# has TEXT NEEDLE: the needle, literally, is in the text. No process is started: a needle that is a
# token would be on its command line, where the sampler below finds it and reports the installer.
has() { case $1 in *"$2"*) return 0 ;; *) return 1 ;; esac; }
check() { if "$@"; then ok "$DESC"; else bad "$DESC"; fi; }
expect() { DESC=$1; shift; check "$@"; }
says() {
  DESC=$1
  if has "$2" "$3"; then
    ok "$1"
  else
    bad "$1 (wanted: $3)"
    printf '%s\n' "$2" | sed 's/^/       | /' | tail -15
    # A status that is not the one wanted: what the installer said.
    case $3 in rc=*) printf '%s\n' "${OUT:-}" | tail -12 | sed 's/^/       | out: /' ;; esac
  fi
}
lacks() { DESC=$1; if has "$2" "$3"; then bad "$1 (found: $3)"; else ok "$1"; fi; }
token() { n=$1; # shellcheck disable=SC2086
  set -- $FG_TOKENS; eval "printf '%s' \"\${$n}\""; }
exists() { [ -e "$1" ]; }
absent() { [ ! -e "$1" ]; }
mode() { [ "$(stat -c '%a %U:%G' "$1" 2>/dev/null)" = "$2" ]; }
same() { [ "$1" = "$2" ]; }

pkg_installed() {
  case $FAMILY in
    deb) dpkg-query -W -f='${Status}' flowgrid-runner 2>/dev/null | grep -q 'install ok installed' ;;
    rpm) rpm -q flowgrid-runner >/dev/null 2>&1 ;;
    *) [ -x /usr/local/bin/flowgrid ] ;;
  esac
}
installed_version() { flowgrid --version 2>/dev/null | cut -d' ' -f2; }
unit_file() {
  case $FAMILY in deb) echo /lib/systemd/system/flowgrid-runner.service ;; rpm) echo /usr/lib/systemd/system/flowgrid-runner.service ;; *) echo /etc/systemd/system/flowgrid-runner.service ;; esac
}
# -q: the .curlrc that these scenarios plant is for the installer to ignore, and not for this.
fetch() { if command -v curl >/dev/null 2>&1; then curl -q -fsSL -o "$2" "$1"; else wget -q -O "$2" "$1"; fi; }
# What the server offers is what is in /live. A swap gives it another set, and waits out the
# few seconds that the server keeps its listing.
swap() { rm -f /live/*; cp "/sets/$1"/* /live/; sleep 4; }
pkg_version() {
  case $FAMILY in
    deb) dpkg-query -W -f='${Version}' flowgrid-runner 2>/dev/null ;;
    rpm) rpm -q --qf '%{VERSION}-%{RELEASE}' flowgrid-runner 2>/dev/null ;;
  esac
}

prepare() {
  case $FAMILY in
    rpm)
      # The Rocky image leaves documentation out of every package. This one has some to check.
      sed -i '/^tsflags=nodocs/d' /etc/dnf/dnf.conf 2>/dev/null
      ;;
    deb)
      export DEBIAN_FRONTEND=noninteractive
      # The Ubuntu image leaves documentation out of every package. This one has some to check.
      rm -f /etc/dpkg/dpkg.cfg.d/excludes /etc/dpkg/dpkg.cfg.d/docker
      apt-get update -qq >/dev/null 2>&1
      apt-get install -y -qq curl ca-certificates >/dev/null 2>&1 || { echo "cannot install curl"; exit 2; }
      ;;
  esac
  # A Docker that answers, so that the check passes. Scenarios that want otherwise change it.
  # shellcheck disable=SC2016 # the script written must keep its own $1
  printf '#!/bin/sh\n[ "$1" = info ] && exit 0\nexit 0\n' >/usr/local/bin/docker
  chmod 755 /usr/local/bin/docker
  fetch "$FETCH/install/runner.sh" /tmp/runner.sh || { echo "cannot fetch the install script from $SERVER"; exit 2; }
  # What a ps in another shell would have shown, sampled for the whole run.
  (while :; do for f in /proc/[0-9]*/cmdline; do tr '\0' ' ' <"$f" 2>/dev/null; echo; done; done >>/tmp/ps-samples 2>/dev/null) &
  SAMPLER=$!
}

# A fake systemd: the directory that says one is running, and a systemctl that only writes down
# what it was asked. The scripts in the packages and the installer are then seen doing the right calls.
fake_systemd() {
  mkdir -p /run/systemd/system
  [ -x /usr/bin/systemctl ] && [ ! -e /usr/bin/systemctl.real ] && mv /usr/bin/systemctl /usr/bin/systemctl.real
  printf '#!/bin/sh\necho "systemctl $*" >>/tmp/systemctl.log\nexit 0\n' >/usr/bin/systemctl
  chmod 755 /usr/bin/systemctl
  : >/tmp/systemctl.log
}

# run [env-assignment-free] args...: the installer, with its output in OUT and status in RC.
# TMPDIR points at a directory that anyone may write to: the installer must not use it.
run() { OUT=$(TMPDIR=/tmp/evil sh /tmp/runner.sh "$@" 2>&1); RC=$?; }
run_with() { t=$1; shift; OUT=$(TMPDIR=/tmp/evil FLOWGRID_TOKEN=$t sh /tmp/runner.sh "$@" 2>&1); RC=$?; }

purge() { FLOWGRID_TOKEN='' sh /tmp/runner.sh --uninstall --purge >/dev/null 2>&1; }

summary() {
  kill "$SAMPLER" 2>/dev/null
  # No token was ever in a command line that a ps could have shown, the installer's own
  # included: the one that a scenario gives to --token is not a real one (it is refused).
  leaked=0
  for n in 1 2 3 4 5 6 7 8; do
    t=$(token "$n")
    [ -n "$t" ] || continue
    lines=$(grep -F -- "$t" /tmp/ps-samples 2>/dev/null | sort -u)
    if [ -n "$lines" ]; then
      leaked=1
      # What carried it, with the token itself hidden.
      printf '%s\n' "$lines" | sed "s/$t/<token>/g" | head -3 | sed 's/^/       leaked in: /'
    fi
  done
  DESC="no registration token appeared in a sampled command line ($(wc -l </tmp/ps-samples) samples)"
  check same "$leaked" 0
  printf '\n%s %s: %s passed, %s failed\n' "$PHASE" "$FAMILY" "$PASSED" "$FAILED"
  [ "$FAILED" -eq 0 ]
}

main_phase() {
  T1=$(token 1); T2=$(token 2); T3=$(token 3); T4=$(token 4)

  # Nothing is run before the whole script is there: a script cut off in the middle is a
  # syntax error, and does nothing.
  head -c 4000 /tmp/runner.sh >/tmp/cut.sh
  FLOWGRID_TOKEN=$T4 sh /tmp/cut.sh >/dev/null 2>&1; rc=$?
  expect "a script cut off in transit fails without doing anything" test "$rc" -ne 0
  expect "  and installed nothing" sh -c '! [ -e /var/lib/flowgrid-runner ] && ! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'

  # --- No curl: BusyBox wget is not a substitute, and the installer says so before it does anything.
  if [ "$FAMILY" = tar ]; then
    run_with "$T4" --no-start
    expect "no curl, only BusyBox wget: exit status is not 0" test "$RC" -ne 0
    says "  says it needs curl" "$OUT" "need curl"
    expect "  installed nothing" sh -c '! [ -e /usr/local/bin/flowgrid ] && ! [ -e /var/lib/flowgrid-runner ]'
    apk add --no-cache curl ca-certificates >/dev/null 2>&1
  fi

  # --- What the person's and root's own setup must not change. A .curlrc that sends every download
  # to a proxy that is not there, and a TMPDIR that is anyone's.
  printf 'proxy = "http://127.0.0.1:9"\n' >/root/.curlrc
  mkdir -p /tmp/evil
  chmod 1777 /tmp/evil

  # --- A fresh install, pinned to the version on offer, with options, and no systemd here.
  run_with "$T1" --no-start --name testbox --labels linux,test --capacity 2 --version "$PIN1"
  says "fresh install: exit status 0" "rc=$RC" "rc=0"
  says "  checks the SHA-256 before installing" "$OUT" "Verified "
  says "  says what it did" "$OUT" "Flowgrid runner: done."
  says "  Docker is found and answers" "$OUT" "docker  : reachable"
  says "  does not start the service when told not to" "$OUT" "not started (--no-start)"
  lacks "  never prints the token" "$OUT" "$T1"
  expect "  the package is installed" pkg_installed
  case $FAMILY in tar) BIN=/usr/local/bin/flowgrid ;; *) BIN=/usr/bin/flowgrid ;; esac
  expect "  the program is root-owned and mode 0755" mode "$BIN" "755 root:root"
  says "  it is the version asked for" "$(installed_version)" "$V1_BIN"
  expect "  a .curlrc that names a dead proxy changed nothing (the installer runs curl with -q)" test "$RC" -eq 0
  expect "  nothing was made in the TMPDIR, and nothing was left in /tmp" sh -c '[ -z "$(ls -A /tmp/evil)" ] && ! ls -d /tmp/flowgrid-install.* >/dev/null 2>&1'
  if [ "$FAMILY" != tar ]; then says "  the package manager has the version of the package" "$(pkg_version)" "$V1-1"; fi
  expect "  the credential file is mode 0600" mode /var/lib/flowgrid-runner/runner.json "600 root:root"
  expect "  the data directory is mode 0700" mode /var/lib/flowgrid-runner "700 root:root"
  says "  the credential holds the server and the capacity" "$(cat /var/lib/flowgrid-runner/runner.json)" '"capacity": 2'
  lacks "  and the token is not in it" "$(cat /var/lib/flowgrid-runner/runner.json)" "$T1"
  if [ "$FAMILY" != tar ]; then
    expect "  the unit file is mode 0644" mode "$(unit_file)" "644 root:root"
    says "  the unit runs the packaged program" "$(cat "$(unit_file)")" "ExecStart=/usr/bin/flowgrid runner run"
    says "  the unit reads the optional settings file" "$(cat "$(unit_file)")" "EnvironmentFile=-/etc/flowgrid/runner.env"
    expect "  the settings file is mode 0640" mode /etc/flowgrid/runner.env "640 root:root"
    expect "  the settings file holds no secret" sh -c '! grep -Eq "fgreg_|fgr_|PRIVATE KEY|password" /etc/flowgrid/runner.env'
    expect "  the readme and licence are installed" sh -c 'ls /usr/share/doc/flowgrid-runner/README >/dev/null && { ls /usr/share/doc/flowgrid-runner/copyright /usr/share/licenses/flowgrid-runner/LICENSE 2>/dev/null | grep -q .; }'
    expect "  the licence is the Apache-2.0 text" sh -c 'grep -rq "Apache License" /usr/share/doc/flowgrid-runner /usr/share/licenses/flowgrid-runner 2>/dev/null'
    expect "  nothing was enabled or started (no systemd here, and no registration was assumed)" absent /etc/systemd/system/multi-user.target.wants/flowgrid-runner.service
    expect "  no file of the package holds a secret" sh -c 'files=$(case '"$FAMILY"' in deb) dpkg -L flowgrid-runner;; *) rpm -ql flowgrid-runner;; esac); for f in $files; do [ -f "$f" ] && [ "$f" != /usr/bin/flowgrid ] && grep -Eq "fgreg_[0-9a-f]|fgr_[0-9a-f]{20}|PRIVATE KEY" "$f" && exit 1; done; exit 0'
    case $FAMILY in
      deb) expect "  dpkg -V finds nothing changed" sh -c '[ -z "$(dpkg -V flowgrid-runner)" ]' ;;
      rpm) expect "  rpm -V finds nothing changed" sh -c '[ -z "$(rpm -V --nomtime flowgrid-runner)" ]' ;;
    esac
  else
    expect "  no systemd, so no unit was installed" absent /etc/systemd/system/flowgrid-runner.service
  fi

  # --- The same command again: nothing to register, nothing to change.
  before=$(cksum </var/lib/flowgrid-runner/runner.json)
  run --no-start --version "$PIN1"
  says "re-run, same version: exit status 0" "rc=$RC" "rc=0"
  says "  keeps the credential" "$OUT" "keeping the credential"
  expect "  and leaves it byte for byte as it was" same "$(cksum </var/lib/flowgrid-runner/runner.json)" "$before"
  lacks "  and asks for no token" "$OUT" "no registration token"

  # --- A new build of the same version: the version number is the same, the program is not.
  fake_systemd
  if [ "$FAMILY" != tar ]; then echo '# a change made by hand' >>/etc/flowgrid/runner.env; fi
  was=$(sha256sum "$BIN" | cut -d' ' -f1)
  swap v1x
  run --no-start
  says "a new build of the same version: exit status 0" "rc=$RC" "rc=0"
  expect "  the program on the host is the new build" test "$(sha256sum "$BIN" | cut -d' ' -f1)" != "$was"
  if [ "$FAMILY" != tar ]; then
    says "  the package was put in again, though apt and dnf call it the same version" "$OUT" "installing it again"
    says "  the version is still the same" "$(pkg_version)" "$V1-1"
  fi
  expect "  the credential is untouched" same "$(cksum </var/lib/flowgrid-runner/runner.json)" "$before"
  run --no-start
  lacks "  run once more with nothing new, it does not put it in again" "$OUT" "installing it again"

  # --- Upgrade: a newer version, with systemd, and a changed settings file.
  swap v2
  : >/tmp/systemctl.log
  run --no-start
  says "upgrade by running it again: exit status 0" "rc=$RC" "rc=0"
  says "  now the newer version is installed" "$(installed_version)" "$V2_BIN"
  if [ "$FAMILY" != tar ]; then says "  the package manager has it too" "$(pkg_version)" "$V2-1"; fi
  expect "  the credential is untouched" same "$(cksum </var/lib/flowgrid-runner/runner.json)" "$before"
  if [ "$FAMILY" != tar ]; then
    says "  a hand-edited settings file is kept" "$(cat /etc/flowgrid/runner.env)" "# a change made by hand"
    says "  systemd is told to reload its units" "$(cat /tmp/systemctl.log)" "systemctl daemon-reload"
    says "  a running service is restarted, without waiting for its runs" "$(cat /tmp/systemctl.log)" "systemctl try-restart --no-block flowgrid-runner.service"
    lacks "  the package itself never enables the service" "$(cat /tmp/systemctl.log)" "systemctl enable"
  fi

  # --- The server went back to an older version. A host that has the newer one is not taken back
  # by running the same command: only by asking for that version.
  swap v1
  run --no-start
  expect "the server offers an older version than the host has: exit status is not 0" test "$RC" -ne 0
  says "  says which to ask for" "$OUT" "--version"
  says "  and the host still has the newer program" "$(installed_version)" "$V2_BIN"
  run --no-start --version "$PIN1"
  says "asked for the older version by name: exit status 0" "rc=$RC" "rc=0"
  says "  the older version is back" "$(installed_version)" "$V1_BIN"
  if [ "$FAMILY" != tar ]; then says "  the package manager agrees" "$(pkg_version)" "$V1-1"; fi
  swap v2
  run --no-start
  says "and the next run without a version goes up again" "$(installed_version)" "$V2_BIN"

  # --- Starting: without --no-start, with a (pretend) systemd.
  : >/tmp/systemctl.log
  run
  says "run again without --no-start: exit status 0" "rc=$RC" "rc=0"
  says "  the service is enabled and started" "$(cat /tmp/systemctl.log)" "systemctl enable --now flowgrid-runner"
  says "  and the summary says so" "$OUT" "enabled and started"

  # --- Removal keeps what was registered.
  : >/tmp/systemctl.log
  run --uninstall
  says "uninstall: exit status 0" "rc=$RC" "rc=0"
  expect "  the package is gone" sh -c '! { case '"$FAMILY"' in deb) dpkg-query -W -f="\${Status}" flowgrid-runner 2>/dev/null | grep -q "install ok installed";; rpm) rpm -q flowgrid-runner >/dev/null 2>&1;; *) [ -x /usr/local/bin/flowgrid ];; esac; }'
  expect "  the program is gone" sh -c '! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'
  expect "  the unit file is gone" absent "$(unit_file)"
  expect "  the credential is still there" exists /var/lib/flowgrid-runner/runner.json
  says "  the service was stopped and disabled first" "$(cat /tmp/systemctl.log)" "systemctl disable --now flowgrid-runner"
  says "  says to revoke it on the server" "$OUT" "revoke it on the Runners page"
  if [ "$FAMILY" = deb ]; then
    expect "  the settings file stays on a plain remove" exists /etc/flowgrid/runner.env
  fi

  # --- Install again: the credential is still there, so no token is needed.
  run --no-start
  says "reinstall without a token, credential kept: exit status 0" "rc=$RC" "rc=0"
  says "  keeps the credential" "$OUT" "keeping the credential"
  expect "  still byte for byte" same "$(cksum </var/lib/flowgrid-runner/runner.json)" "$before"

  # --- Purge deletes it.
  run --uninstall --purge
  says "uninstall --purge: exit status 0" "rc=$RC" "rc=0"
  expect "  the credential and its directory are gone" absent /var/lib/flowgrid-runner
  expect "  the settings file is gone" absent /etc/flowgrid/runner.env
  expect "  nothing of the package is left" absent "$(unit_file)"

  # --- --token is refused, in both forms, before anything is installed, and what followed it is
  # not echoed. (Not a real token: a real one would be in a sampled command line, as the summary checks.)
  NOT_A_TOKEN=fgreg_not_a_real_token_0123456789abcdef
  for form in separate joined; do
    if [ "$form" = separate ]; then run --no-start --token "$NOT_A_TOKEN"; else run --no-start "--token=$NOT_A_TOKEN"; fi
    expect "--token ($form): exit status is not 0" test "$RC" -ne 0
    says "  says that it is not accepted, and to use FLOWGRID_TOKEN" "$OUT" "--token is not accepted"
    says "  and what to do" "$OUT" "Set FLOWGRID_TOKEN in the environment"
    lacks "  the value is not echoed" "$OUT" "$NOT_A_TOKEN"
    expect "  nothing was installed or registered" absent /var/lib/flowgrid-runner/runner.json
  done

  # --- A second host: the token in the environment, and it stays out of the output.
  run_with "$T2" --no-start --name second
  says "fresh install with the token in the environment: exit status 0" "rc=$RC" "rc=0"
  lacks "  the token is not echoed" "$OUT" "$T2"
  expect "  registered" exists /var/lib/flowgrid-runner/runner.json
  purge

  # --- A token that was used already.
  run_with "$T1" --no-start
  expect "a used token: exit status is not 0" test "$RC" -ne 0
  says "  says registration failed, in plain words" "$OUT" "registration failed"
  says "  and what to do" "$OUT" "make a new one on the Runners page"
  expect "  no credential file is left behind" absent /var/lib/flowgrid-runner/runner.json
  lacks "  the token is not echoed" "$OUT" "$T1"
  purge

  # --- No token at all, and nothing registered.
  run --no-start
  expect "no token and no credential: exit status is not 0" test "$RC" -ne 0
  says "  says so before installing anything" "$OUT" "no registration token"
  expect "  and installed nothing" sh -c '! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'

  # --- A version the server does not have.
  run_with "$T3" --no-start --version 9.9.9
  expect "a version the server lacks: exit status is not 0" test "$RC" -ne 0
  if [ "$FAMILY" = tar ]; then
    says "  says what the archive holds" "$OUT" "the archive holds version"
  else
    says "  lists what the server does offer" "$OUT" "It offers:"
  fi
  expect "  installed nothing" sh -c '! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'

  # --- --purge belongs to --uninstall.
  run --purge
  expect "--purge without --uninstall: exit status is not 0" test "$RC" -ne 0
  says "  says why" "$OUT" "goes with --uninstall"

  # --- A name that starts with a dash is a name.
  run_with "$T4" --no-start --name=-dash
  says "a name that starts with a dash: exit status 0" "rc=$RC" "rc=0"
  purge

  # --- Options with a bad value.
  run_with "$T3" --capacity 99
  expect "a capacity out of range: exit status is not 0" test "$RC" -ne 0
  run_with "$T3" --labels 'a b;c'
  expect "labels with a ; in them: exit status is not 0" test "$RC" -ne 0
  run_with "$T3" --frobnicate
  says "an unknown option is named" "$OUT" "unknown option '--frobnicate'"

  # --- Install only.
  run --no-register
  says "--no-register: exit status 0" "rc=$RC" "rc=0"
  expect "  installed" pkg_installed
  expect "  no credential" absent /var/lib/flowgrid-runner/runner.json
  says "  tells how to register" "$OUT" "runner register --server $SERVER"
  purge

  # --- Docker missing, and Docker not answering: a warning, not a stop.
  rm -f /usr/local/bin/docker
  command -v docker >/dev/null 2>&1 && mv "$(command -v docker)" /tmp/docker.real
  run --no-register
  says "no Docker: the install still goes through" "rc=$RC" "rc=0"
  says "  and warns, in plain words" "$OUT" "Docker was not found"
  says "  and the summary does not say ready" "$OUT" "NOT READY"
  purge
  printf '#!/bin/sh\nexit 1\n' >/usr/local/bin/docker; chmod 755 /usr/local/bin/docker
  run --no-register
  says "Docker that does not answer: the install goes through" "rc=$RC" "rc=0"
  says "  and warns" "$OUT" "its daemon did not answer"
  purge
  printf '#!/bin/sh\nexit 0\n' >/usr/local/bin/docker

  # --- A CPU the packages are not built for.
  mkdir -p /tmp/shim
  real_uname=$(command -v uname)
  # shellcheck disable=SC2016 # the script written must keep its own $1 and $@
  printf '#!/bin/sh\n[ "$1" = -m ] && { echo armv7l; exit 0; }\nexec %s "$@"\n' "$real_uname" >/tmp/shim/uname
  chmod 755 /tmp/shim/uname
  OUT=$(PATH=/tmp/shim:$PATH FLOWGRID_TOKEN=$T3 sh /tmp/runner.sh --no-start 2>&1); RC=$?
  expect "an unsupported CPU: exit status is not 0" test "$RC" -ne 0
  says "  names the CPU and what exists" "$OUT" "unsupported CPU architecture 'armv7l'"
  expect "  installed nothing" sh -c '! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'

  # --- Who may run it.
  if [ "$FAMILY" = deb ]; then
    apt-get install -y -qq sudo >/dev/null 2>&1
    useradd -m tester 2>/dev/null
    echo 'tester ALL=(ALL) NOPASSWD:ALL' >/etc/sudoers.d/tester
    chmod 440 /etc/sudoers.d/tester
    chmod 644 /tmp/runner.sh
    # The token goes in su's environment, and not in its arguments. The person's own .curlrc and
    # TMPDIR are as hostile as root's, and sudo is asked to pass on the token only.
    printf 'proxy = "http://127.0.0.1:9"\n' >/home/tester/.curlrc
    OUT=$(TMPDIR=/tmp/evil FLOWGRID_TOKEN=$T3 su -m tester -c "sh /tmp/runner.sh --no-start --name viasudo" 2>&1); RC=$?
    says "an ordinary user with sudo: exit status 0" "rc=$RC" "rc=0"
    [ "$RC" -eq 0 ] || printf '%s\n' "$OUT" | tail -12 | sed 's/^/       | /'
    expect "  nothing was made in the person's TMPDIR, and nothing was left in /tmp" sh -c '[ -z "$(ls -A /tmp/evil)" ] && ! ls -d /tmp/flowgrid-install.* >/dev/null 2>&1'
    expect "  the install happened as root: the package is root's" mode "$BIN" "755 root:root"
    expect "  the package is installed and the credential is root's" mode /var/lib/flowgrid-runner/runner.json "600 root:root"
    lacks "  the token is not in the output" "$OUT" "$T3"
    purge
  fi
  if [ "$FAMILY" = rpm ]; then
    useradd -m tester 2>/dev/null
    chmod 644 /tmp/runner.sh
    OUT=$(FLOWGRID_TOKEN=xxx su -m tester -c "sh /tmp/runner.sh --no-start" 2>&1); RC=$?
    expect "an ordinary user without sudo: exit status is not 0" test "$RC" -ne 0
    says "  says it needs root" "$OUT" "this needs root"
  fi

  # --- The other format, on a host that has a package manager.
  if [ "$FAMILY" = rpm ]; then
    # apt and dpkg as extra packages (EPEL has both) do not make it a Debian host.
    mkdir -p /tmp/aptshim && printf '#!/bin/sh\nexit 1\n' >/tmp/aptshim/apt-get && cp /tmp/aptshim/apt-get /tmp/aptshim/dpkg
    chmod 755 /tmp/aptshim/*
    OUT=$(PATH=/tmp/aptshim:$PATH FLOWGRID_TOKEN=$(token 5) sh /tmp/runner.sh --no-start --name alsoapt 2>&1); RC=$?
    says "an rpm host that also has apt: exit status 0" "rc=$RC" "rc=0"
    expect "  the rpm package is the one installed" rpm -q flowgrid-runner
    purge
    run_with "$T3" --no-start --format tar --version "$V2_BIN" --name astar
    says "--format tar on an rpm host: exit status 0" "rc=$RC" "rc=0"
    expect "  the program is in /usr/local/bin" mode /usr/local/bin/flowgrid "755 root:root"
    expect "  the unit is in /etc/systemd/system, with that path" sh -c 'grep -q "ExecStart=/usr/local/bin/flowgrid runner run" /etc/systemd/system/flowgrid-runner.service'
    expect "  and mode 0644" mode /etc/systemd/system/flowgrid-runner.service "644 root:root"
    expect "  the rpm database knows nothing of it" sh -c '! rpm -q flowgrid-runner >/dev/null 2>&1'
    run_with x --format tar --version "$V1_BIN" --no-register
    expect "  a version the archive does not hold is refused" test "$RC" -ne 0
    run --uninstall --purge
    expect "  removal takes the tar files away" sh -c '! [ -e /usr/local/bin/flowgrid ] && ! [ -e /etc/systemd/system/flowgrid-runner.service ]'
  fi
  if [ "$FAMILY" = tar ]; then
    : # the whole main phase above already ran on the archive
  fi

  # --- The package files, as the server serves them.
  inspect
}

inspect() {
  case $(uname -m) in aarch64) DEBARCH=arm64 RPMARCH=aarch64 ;; *) DEBARCH=amd64 RPMARCH=x86_64 ;; esac
  export DEBARCH RPMARCH
  case $FAMILY in
    deb)
      fetch "$SERVER/install/packages/flowgrid-runner_${V2}_${DEBARCH}.deb" /tmp/p.deb
      printf '\n--- dpkg-deb -I\n'; dpkg-deb -I /tmp/p.deb
      printf '\n--- dpkg-deb -c\n'; dpkg-deb -c /tmp/p.deb
      expect "deb: the control file recommends a container runtime, and depends on nothing" sh -c 'dpkg-deb -f /tmp/p.deb Recommends | grep -q docker.io && [ -z "$(dpkg-deb -f /tmp/p.deb Depends)" ]'
      expect "deb: every file is owned by root" sh -c '! dpkg-deb -c /tmp/p.deb | awk "{print \$2}" | grep -Ev "^(root/root|0/0)$" | grep -q .'
      expect "deb: runner.env is the one conffile" sh -c '[ "$(dpkg-deb -I /tmp/p.deb conffiles)" = /etc/flowgrid/runner.env ]'
      expect "deb: postinst, prerm and postrm are there and are valid shell" sh -c 'd=$(mktemp -d) && dpkg-deb -e /tmp/p.deb "$d" && for s in postinst prerm postrm; do sh -n "$d/$s" || exit 1; done'
      ;;
    rpm)
      fetch "$SERVER/install/packages/flowgrid-runner-${V2}-1.${RPMARCH}.rpm" /tmp/p.rpm
      printf '\n--- rpm -qpl --scripts -K\n'; rpm -qpl --scripts /tmp/p.rpm; rpm -K /tmp/p.rpm
      expect "rpm: the digests check out" sh -c 'rpm -K /tmp/p.rpm | grep -q "digests OK"'
      expect "rpm: every file is owned by root" sh -c '! rpm -qp --qf "[%{FILEUSERNAME}:%{FILEGROUPNAME}\n]" /tmp/p.rpm | grep -qv "^root:root$"'
      expect "rpm: runner.env is config and noreplace" sh -c 'rpm -qp --qf "[%{FILENAMES} %{FILEFLAGS:fflags}\n]" /tmp/p.rpm | grep -q "^/etc/flowgrid/runner.env cn$"'
      expect "rpm: a container runtime is recommended, none required" sh -c 'rpm -qp --recommends /tmp/p.rpm | grep -q docker && ! rpm -qp --requires /tmp/p.rpm | grep -qi docker'
      expect "rpm: the licence is flagged" sh -c 'rpm -qpL /tmp/p.rpm | grep -q LICENSE'
      ;;
    tar)
      fetch "$SERVER/install/packages/flowgrid-linux-${DEBARCH}.tar.gz" /tmp/p.tgz
      printf '\n--- tar -tvzf\n'; tar -tvzf /tmp/p.tgz
      expect "tar: the binary, the unit and the licence, in one directory" sh -c 'tar -tzf /tmp/p.tgz | sort | tr "\n" " " | grep -q "flowgrid-linux-$DEBARCH/ flowgrid-linux-$DEBARCH/LICENSE flowgrid-linux-$DEBARCH/flowgrid flowgrid-linux-$DEBARCH/flowgrid-runner.service"'
      ;;
  esac
}

tamper_phase() {
  # The server is behind a proxy that damages a package on its way. The list of checksums is
  # not touched, so the one thing that can notice is the installer.
  T1=$(token 1)
  fetch "$SERVER/__tamper/on" /dev/null
  run_with "$T1" --no-start
  expect "a corrupted download: exit status is not 0" test "$RC" -ne 0
  says "  says the checksum does not match" "$OUT" "checksum mismatch"
  says "  and that nothing was installed" "$OUT" "Nothing was installed"
  expect "  nothing was installed" sh -c '! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'
  expect "  and nothing was registered" absent /var/lib/flowgrid-runner/runner.json
  lacks "  the token is not echoed" "$OUT" "$T1"
  fetch "$SERVER/__tamper/off" /dev/null
  run_with "$T1" --no-start
  says "the same install, with the proxy not interfering: exit status 0" "rc=$RC" "rc=0"
  [ "$RC" -eq 0 ] || printf '%s\n' "$OUT" | tail -8
  purge
}

refuse_phase() {
  # The server was configured with this address, whatever the browser asked for.
  T1=$(token 1)
  run_with "$T1" --no-start
  expect "a server with a plain-http address that is not loopback: exit status is not 0" test "$RC" -ne 0
  says "  says why, in plain words" "$OUT" "plain http"
  says "  and what to do about it" "$OUT" "FLOWGRID_EXTERNAL_URL"
  says "  and names the private CA way out" "$OUT" "--ca-file"
  expect "  installed nothing" sh -c '! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'
  lacks "  the token is not echoed" "$OUT" "$T1"
}

unset_phase() {
  T1=$(token 1)
  run_with "$T1" --no-start
  expect "a server that does not know its own address: exit status is not 0" test "$RC" -ne 0
  says "  the script says to set FLOWGRID_EXTERNAL_URL" "$OUT" "FLOWGRID_EXTERNAL_URL"
  expect "  installed nothing" sh -c '! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'
}

empty_phase() {
  T1=$(token 1)
  run_with "$T1" --no-start
  expect "a server with no packages: exit status is not 0" test "$RC" -ne 0
  says "  says it cannot read the package list, and why that may be" "$OUT" "may have no runner packages"
  expect "  installed nothing" sh -c '! [ -e /usr/bin/flowgrid ] && ! [ -e /usr/local/bin/flowgrid ]'
}

prepare
case $PHASE in
  main) main_phase ;;
  tamper) tamper_phase ;;
  refuse) refuse_phase ;;
  unset) unset_phase ;;
  empty) empty_phase ;;
  *) echo "unknown phase $PHASE"; exit 2 ;;
esac
summary
