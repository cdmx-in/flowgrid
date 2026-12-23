#!/bin/sh
# MillGate runner installer. The server fills in its own address (MILLGATE_EXTERNAL_URL) and
# serves this file at /install/runner.sh. Read it before you run it:
#
#   curl -fsSL SERVER/install/runner.sh | MILLGATE_TOKEN=<token> sudo --preserve-env=MILLGATE_TOKEN sh
#   curl -fsSL SERVER/install/runner.sh | sudo sh -s -- --uninstall
#
# It downloads the runner package from the same server, checks its SHA-256 against the
# server's SHA256SUMS, installs it, registers this host with the one-time token and starts the
# service. The token is read from the environment, never put on a command line. Nothing runs
# until the whole file has been downloaded: all work is in main, called on the last line.
#
# Why --preserve-env=MILLGATE_TOKEN and not -E: -E hands the whole environment of the person
# to a root process, TMPDIR and CURL_HOME among it. Before sudo 1.8.21 use
# `sudo env MILLGATE_TOKEN=<token> sh`, which shows the token to `ps` while it runs.
set -eu
# Byte-wise character ranges and English messages, whatever the host's locale.
LC_ALL=C
export LC_ALL

SERVER='@MILLGATE_SERVER@'
DATA_DIR=/var/lib/millgate-runner
ETC_DIR=/etc/millgate
CA_DEST=/etc/millgate/ca.pem
UNIT=millgate-runner

STEP="starting"
TMP=""

say() { printf '%s\n' "$*"; }
warn() { printf 'warning: %s\n' "$*" >&2; }
die() {
  printf 'error: %s\n' "$*" >&2
  exit 1
}
have() { command -v "$1" >/dev/null 2>&1; }

cleanup() {
  status=$?
  if [ -n "$TMP" ]; then as_root rm -rf "$TMP"; fi
  if [ "$status" -ne 0 ]; then
    printf 'The MillGate runner install stopped while: %s (exit status %s).\n' "$STEP" "$status" >&2
  fi
}

usage() {
  say "MillGate runner installer for $SERVER"
  say ""
  say "Usage: sh runner.sh [options]"
  say "  The one-time registration token is read from the environment, as MILLGATE_TOKEN. A"
  say "  --token option is refused: a token on the command line is shown to every user of this"
  say "  host by ps, and kept in your shell history."
  say "  --server URL       must be this server's address, $SERVER. It exists so that a"
  say "                     command that names the server is checked, not obeyed"
  say "  --name NAME        name shown in the UI (default: this host's name)"
  say "  --labels A,B       labels that runs can ask for"
  say "  --capacity N       runs at once, 1 to 64 (default 1)"
  say "  --ca-file FILE     PEM certificate authority of the server, for a private CA"
  say "  --version V        install only if the server offers exactly this version. It is also"
  say "                     the way to go back to it from a newer one"
  say "  --format deb|rpm|tar   use this package format instead of the detected one"
  say "  --no-register      install only"
  say "  --no-start         register, but do not enable and start the service"
  say "  --uninstall        stop and remove the runner, keeping $DATA_DIR"
  say "  --purge            only with --uninstall: also delete the credential and settings"
  say "  --help             this text"
  say ""
  say "Run it again to upgrade: the credential in $DATA_DIR is kept."
}

need_value() { [ $# -ge 2 ] || die "$1 needs a value (see --help)"; }

parse_args() {
  TOKEN=${MILLGATE_TOKEN:-}
  # Children (apt, dnf, their scripts) must not inherit it.
  unset MILLGATE_TOKEN
  ASKED_SERVER=""
  NAME=""
  LABELS=""
  CAPACITY=1
  CA_FILE=""
  WANT_VERSION=""
  FORMAT=""
  NO_START=0
  NO_REGISTER=0
  UNINSTALL=0
  PURGE=0
  while [ $# -gt 0 ]; do
    case $1 in
      # Never echo what follows it: that is the token.
      --token | --token=*) die "--token is not accepted: a token on the command line is shown to every user of this host by ps and kept in your shell history. Set MILLGATE_TOKEN in the environment instead, for example: MILLGATE_TOKEN=<token> sudo --preserve-env=MILLGATE_TOKEN sh runner.sh" ;;
      --server) need_value "$@"; ASKED_SERVER=$2; shift 2 ;;
      --server=*) ASKED_SERVER=${1#--server=}; shift ;;
      --name) need_value "$@"; NAME=$2; shift 2 ;;
      --name=*) NAME=${1#--name=}; shift ;;
      --labels) need_value "$@"; LABELS=$2; shift 2 ;;
      --labels=*) LABELS=${1#--labels=}; shift ;;
      --capacity) need_value "$@"; CAPACITY=$2; shift 2 ;;
      --capacity=*) CAPACITY=${1#--capacity=}; shift ;;
      --ca-file) need_value "$@"; CA_FILE=$2; shift 2 ;;
      --ca-file=*) CA_FILE=${1#--ca-file=}; shift ;;
      --version) need_value "$@"; WANT_VERSION=$2; shift 2 ;;
      --version=*) WANT_VERSION=${1#--version=}; shift ;;
      --format) need_value "$@"; FORMAT=$2; shift 2 ;;
      --format=*) FORMAT=${1#--format=}; shift ;;
      --no-register) NO_REGISTER=1; shift ;;
      --no-start) NO_START=1; shift ;;
      --uninstall) UNINSTALL=1; shift ;;
      --purge) PURGE=1; shift ;;
      -h | --help) usage; exit 0 ;;
      *) die "unknown option '$1' (see --help)" ;;
    esac
  done
}

validate_args() {
  # The address in this script is the one the server was configured with. A different one
  # on the command line is not followed: that would send the token and the downloads elsewhere.
  if [ -n "$ASKED_SERVER" ] && [ "${ASKED_SERVER%/}" != "$SERVER" ]; then
    die "this installer belongs to $SERVER, and --server says ${ASKED_SERVER%/}. Download the installer from the server you mean: curl -fsSL ${ASKED_SERVER%/}/install/runner.sh"
  fi
  case $CAPACITY in '' | *[!0-9]*) die "--capacity must be a number from 1 to 64" ;; esac
  if [ "$CAPACITY" -lt 1 ] || [ "$CAPACITY" -gt 64 ]; then
    die "--capacity must be a number from 1 to 64"
  fi
  case $LABELS in
    *[!a-z0-9,._-]*) die "--labels: comma-separated words of a-z, 0-9, '-', '_' and '.'" ;;
  esac
  case $NAME in *[[:cntrl:]]*) die "--name must not contain control characters" ;; esac
  if [ "${#NAME}" -gt 64 ]; then die "--name is longer than 64 characters"; fi
  case $WANT_VERSION in
    *[!0-9A-Za-z.+~-]*) die "--version: letters, digits and . + ~ - only" ;;
  esac
  case $FORMAT in
    '' | deb | rpm | tar) ;;
    *) die "--format must be deb, rpm or tar" ;;
  esac
  if [ "$PURGE" -eq 1 ] && [ "$UNINSTALL" -eq 0 ]; then
    die "--purge deletes the credential and the settings, so it goes with --uninstall and with nothing else"
  fi
  if [ -n "$CA_FILE" ]; then
    # A name that starts with a dash is a path here, never an option of the commands it is given to.
    case $CA_FILE in /*) ;; *) CA_FILE=./$CA_FILE ;; esac
    [ -r "$CA_FILE" ] || die "cannot read the CA file $CA_FILE"
    grep -q -e 'BEGIN CERTIFICATE' -- "$CA_FILE" || die "$CA_FILE is not a PEM certificate"
  fi
}

# Loopback only, spelled out: a host name that merely starts with 127. does not count.
is_loopback() {
  rest=${1#*://}
  host=${rest%%/*}
  case $host in
    '[::1]' | '[::1]':* | localhost | localhost:*) return 0 ;;
  esac
  host=${host%%:*}
  case $host in
    '' | *[!0-9.]*) return 1 ;;
    127.*.*.*) return 0 ;;
  esac
  return 1
}

check_server_url() {
  case $SERVER in
    https://*) PROTO='=https' ;;
    http://*)
      if is_loopback "$SERVER"; then
        PROTO='=http,https'
      else
        die "this server is addressed as $SERVER, which is plain http. A runner sends its credential to the server and refuses plain http except on loopback. Ask the administrator to set MILLGATE_EXTERNAL_URL to an https address (a TLS proxy in front, or --tls-cert and --tls-key on the server). For a private CA, keep https and pass --ca-file."
      fi
      ;;
    *) die "this installer has no usable server address: download it from your MillGate server's /install/runner.sh" ;;
  esac
}

need_root() {
  if [ "$(id -u)" -eq 0 ]; then
    SUDO=0
  elif have sudo; then
    SUDO=1
  else
    die "this needs root: run it as root, or install sudo"
  fi
}

as_root() {
  if [ "$SUDO" -eq 1 ]; then sudo "$@"; else "$@"; fi
}

have_systemd() { [ -d /run/systemd/system ]; }

registered() { as_root test -e "$DATA_DIR/runner.json"; }

need_tools() {
  # BusyBox wget cannot be held to https or to a CA, and a wget without that is not used at all.
  have curl || die "need curl to download the package. It is in every distribution's repository; wget is not used"
  have sha256sum || have shasum || die "need sha256sum (or shasum) to verify the download"
  have mktemp || die "need mktemp"
  have install || die "need install (coreutils)"
}

# Read as root: the file is in a directory that only root can change.
sha256() {
  if have sha256sum; then as_root sha256sum "$1" | cut -d' ' -f1; else as_root shasum -a 256 "$1" | cut -d' ' -f1; fi
}

# fetch URL DEST SECONDS: https only (plain http on loopback, for a local trial), with the server's
# private CA when given. No redirect is followed: the package list and the packages come from
# this server's own address, the one it was configured with, and not from wherever an answer
# points, so that a redirect cannot move the downloads (and the checksums that vouch for them)
# to another host. Only a 200 counts. SECONDS bounds the whole transfer of one attempt, so that
# a server that stalls cannot hold the install for ever. -q first: no .curlrc, of the person's
# or of root, decides anything here. Run as root, into the directory of root's.
fetch() {
  set -- -q --proto "$PROTO" --tlsv1.2 -fsS --retry 3 --connect-timeout 20 --max-time "$3" -w '%{http_code}' -o "$2" "$1"
  if [ -n "$CA_FILE" ]; then set -- "$@" --cacert "$CA_FILE"; fi
  code=$(as_root curl "$@") || return 1
  [ "$code" = 200 ] && return 0
  case $code in
    3??) warn "the server answered with a redirect (HTTP $code). Redirects are not followed: the downloads must come from $SERVER itself" ;;
    *) warn "the server answered with HTTP $code, not 200" ;;
  esac
  return 1
}

fetch_or_die() {
  fetch "$1" "$2" "$3" || die "cannot download $1. Is the server reachable from this host over https, and is its certificate trusted here (see --ca-file)?"
}

detect_platform() {
  [ "$(uname -s)" = Linux ] || die "MillGate runners run on Linux only (this is $(uname -s))"
  case $(uname -m) in
    x86_64 | amd64) ARCH=amd64; RPMARCH=x86_64 ;;
    aarch64 | arm64) ARCH=arm64; RPMARCH=aarch64 ;;
    *) die "unsupported CPU architecture '$(uname -m)': runner packages exist for x86_64 (amd64) and aarch64 (arm64) only" ;;
  esac
  FORMAT_AUTO=0
  if [ -z "$FORMAT" ]; then
    FORMAT_AUTO=1
    # A Red Hat system may carry apt and dpkg as extra packages: the package database that owns
    # the system's own files is the one to use.
    if have rpm && { have dnf || have yum; } && rpm -qf /etc/os-release >/dev/null 2>&1; then
      FORMAT=rpm
    elif have dpkg && have apt-get; then
      FORMAT=deb
    elif have rpm && { have dnf || have yum; }; then
      FORMAT=rpm
    else
      FORMAT=tar
    fi
  fi
  PM=""
  case $FORMAT in
    deb) { have dpkg && have apt-get; } || die "--format deb needs dpkg and apt-get" ;;
    rpm)
      if have rpm && have dnf; then PM=dnf
      elif have rpm && have yum; then PM=yum
      else die "--format rpm needs rpm and dnf or yum"; fi
      ;;
    tar) have tar || die "need tar to unpack the binary archive"; have gzip || die "need gzip to unpack the binary archive" ;;
  esac
}

# Sets FILE, SUM and FILE_VERSION from SHA256SUMS for $FORMAT, and OFFER to everything the server
# lists. The server offers one version of each format and CPU. More than one match is not
# chosen between here: it would be a guess, and a wrong one is a downgrade.
# SEEN is 1 when the server has this format for this CPU at any version.
select_file() {
  FILE=""
  SUM=""
  FILE_VERSION=""
  OFFER=""
  SEEN=0
  MATCHES=0
  while read -r sum name; do
    [ -n "$name" ] || continue
    # A package of this server has letters, digits and . _ + ~ - in its name and nothing else.
    case $name in
      *[!A-Za-z0-9._+~-]*) die "SHA256SUMS has a name with characters that no package of this server has, a slash for one: $name" ;;
    esac
    OFFER="$OFFER $name"
    found=0
    version=""
    case $FORMAT:$name in
      deb:millgate-runner_*_"$ARCH".deb)
        found=1; version=${name#millgate-runner_}; version=${version%_"$ARCH".deb} ;;
      rpm:millgate-runner-*."$RPMARCH".rpm)
        found=1; version=${name#millgate-runner-}; version=${version%."$RPMARCH".rpm}; version=${version%-*} ;;
      tar:millgate-linux-"$ARCH".tar.gz) found=1 ;;
    esac
    [ "$found" -eq 1 ] || continue
    SEEN=1
    if [ -n "$WANT_VERSION" ] && [ -n "$version" ] && [ "$version" != "$WANT_VERSION" ]; then continue; fi
    case $sum in '' | *[!0-9a-f]*) die "SHA256SUMS has a malformed line for $name" ;; esac
    [ "${#sum}" -eq 64 ] || die "SHA256SUMS has a malformed line for $name"
    MATCHES=$((MATCHES + 1))
    FILE=$name
    SUM=$sum
    FILE_VERSION=$version
  done <"$TMP/SHA256SUMS"
  if [ "$MATCHES" -gt 1 ]; then
    die "this server offers more than one $FORMAT package for $ARCH:$OFFER. Say which with --version"
  fi
}

choose_package() {
  STEP="reading the server's package list"
  fetch "$SERVER/install/SHA256SUMS" "$TMP/SHA256SUMS" 60 || die "cannot read the package list at $SERVER/install/SHA256SUMS. The server may be unreachable from this host, its certificate may not be trusted here (see --ca-file), or it may have no runner packages."
  select_file
  # Another format only when there is none of this one, not when its version was not found.
  if [ -z "$FILE" ] && [ "$SEEN" -eq 0 ] && [ "$FORMAT_AUTO" -eq 1 ] && [ "$FORMAT" != tar ]; then
    warn "this server has no $FORMAT package for $ARCH, using the binary archive instead"
    FORMAT=tar
    PM=""
    { have tar && have gzip; } || die "need tar and gzip to unpack the binary archive"
    select_file
  fi
  if [ -z "$FILE" ]; then
    if [ -z "$OFFER" ]; then die "this server offers no runner packages"; fi
    die "this server has no $FORMAT package for $ARCH${WANT_VERSION:+ at version $WANT_VERSION}. It offers:$OFFER"
  fi
}

download_and_verify() {
  STEP="downloading $FILE"
  fetch_or_die "$SERVER/install/packages/$FILE" "$TMP/$FILE" 900
  STEP="checking the SHA-256 of $FILE"
  got=$(sha256 "$TMP/$FILE")
  if [ "$got" != "$SUM" ]; then
    die "checksum mismatch for $FILE: the server lists $SUM but the download is $got. Nothing was installed. Try again, and tell the administrator if it repeats."
  fi
  say "Verified $FILE (sha256 $SUM)"
}

# True when this host has the very version that the package is, and its program is not the one in
# the package: a package built again under the same number. apt and dnf call that "already
# installed", so it is put in again on purpose. A package of another version is a plain install,
# which they know how to do, up or down.
differs_from_installed() {
  case $FORMAT in
    deb)
      dpkg-query -W -f='${Status}' millgate-runner 2>/dev/null | grep -q 'install ok installed' || return 1
      [ "$(dpkg-query -W -f='${Version}' millgate-runner 2>/dev/null)" = "$FILE_VERSION-1" ] || return 1
      as_root dpkg-deb -e "$TMP/$FILE" "$TMP/control" || return 1
      packed=$(awk '$2 == "usr/bin/millgate" { print $1 }' "$TMP/control/md5sums")
      here=$(as_root md5sum /usr/bin/millgate 2>/dev/null | cut -d' ' -f1)
      ;;
    rpm)
      rpm -q millgate-runner >/dev/null 2>&1 || return 1
      [ "$(rpm -q --qf '%{VERSION}-%{RELEASE}' millgate-runner 2>/dev/null)" = "$FILE_VERSION-1" ] || return 1
      packed=$(rpm -qp --dump "$TMP/$FILE" 2>/dev/null | awk '$1 == "/usr/bin/millgate" { print $4 }')
      here=$(as_root sha256sum /usr/bin/millgate 2>/dev/null | cut -d' ' -f1)
      ;;
    *) return 1 ;;
  esac
  [ -n "$packed" ] && [ -n "$here" ] && [ "$packed" != "$here" ]
}

older_than_installed() {
  die "this host has version $1 and the server offers $FILE_VERSION-1, which is older. Nothing was changed. To go back to the older one on purpose, run this again with --version $FILE_VERSION"
}

# What the package manager says is installed, against what the server offers: a newer one is not
# replaced by an older one unless --version asked for it.
check_installed_version() {
  case $FORMAT in
    deb) have_version=$(dpkg-query -W -f='${Version}' millgate-runner 2>/dev/null || true) ;;
    rpm) have_version=$(rpm -q --qf '%{VERSION}-%{RELEASE}' millgate-runner 2>/dev/null || true) ;;
    *) return 0 ;;
  esac
  if [ "$have_version" != "$FILE_VERSION-1" ]; then older_than_installed "$have_version"; fi
}

install_package() {
  STEP="installing $FILE"
  case $FORMAT in
    deb)
      # Never a downgrade by surprise: only when --version named the version.
      set -- install -y --no-install-recommends -o Dpkg::Options::=--force-confold
      if [ -n "$WANT_VERSION" ]; then set -- "$@" --allow-downgrades; fi
      if differs_from_installed; then
        say "The program on this host differs from the one in the package: installing it again."
        set -- "$@" --reinstall
      fi
      as_root env DEBIAN_FRONTEND=noninteractive apt-get "$@" "$TMP/$FILE" ||
        die "apt could not install $FILE. If this host has a newer version, apt will not go back without being told: run this again with --version $FILE_VERSION"
      check_installed_version
      BIN=/usr/bin/millgate
      ;;
    rpm)
      # dnf installs an older file over a newer package without a word, so the order is asked of rpm.
      if [ -z "$WANT_VERSION" ] && rpm -q millgate-runner >/dev/null 2>&1; then
        have_version=$(rpm -q --qf '%{VERSION}-%{RELEASE}' millgate-runner 2>/dev/null)
        if [ "$(rpm --eval "%{lua: print(rpm.vercmp(\"$have_version\", \"$FILE_VERSION-1\"))}" 2>/dev/null)" = 1 ]; then
          older_than_installed "$have_version"
        fi
      fi
      verb=install
      if differs_from_installed; then
        say "The program on this host differs from the one in the package: installing it again."
        verb=reinstall
      fi
      if [ "$PM" = dnf ]; then
        as_root dnf "$verb" -y --setopt=install_weak_deps=False "$TMP/$FILE"
      else
        as_root yum "$verb" -y "$TMP/$FILE"
      fi
      if [ -n "$WANT_VERSION" ] && [ "$(rpm -q --qf '%{VERSION}-%{RELEASE}' millgate-runner 2>/dev/null)" != "$FILE_VERSION-1" ]; then
        as_root "$PM" downgrade -y "$TMP/$FILE"
      fi
      check_installed_version
      BIN=/usr/bin/millgate
      ;;
    tar)
      as_root mkdir "$TMP/unpacked"
      as_root tar -xzf "$TMP/$FILE" -C "$TMP/unpacked"
      src=$TMP/unpacked/millgate-linux-$ARCH
      if [ ! -f "$src/millgate" ] || [ ! -f "$src/millgate-runner.service" ]; then
        die "the archive $FILE is not laid out as this installer expects"
      fi
      if [ -n "$WANT_VERSION" ]; then
        has=$("$src/millgate" --version | cut -d' ' -f2)
        [ "$has" = "$WANT_VERSION" ] || die "the archive holds version $has, not $WANT_VERSION. Nothing was installed."
      fi
      # The archive has no version in its name, so the one on this host is asked: an older archive
      # does not replace a newer program unless --version asked for it. (sort -V where there is one.)
      if [ -x /usr/local/bin/millgate ] && [ -z "$WANT_VERSION" ]; then
        old=$(/usr/local/bin/millgate --version 2>/dev/null | cut -d' ' -f2)
        new=$("$src/millgate" --version | cut -d' ' -f2)
        if [ -n "$old" ] && [ "$old" != "$new" ] && [ "$(printf '%s\n%s\n' "$old" "$new" | sort -V 2>/dev/null | tail -n 1)" = "$old" ]; then
          die "this host has version $old and the server offers $new, which is older. Nothing was changed. To go back to the older one on purpose, run this again with --version $new"
        fi
      fi
      as_root install -d -m 0755 /usr/local/bin
      as_root install -m 0755 "$src/millgate" /usr/local/bin/millgate
      as_root install -d -m 0700 "$DATA_DIR"
      if have_systemd; then
        as_root install -d -m 0755 /etc/systemd/system
        as_root install -m 0644 "$src/millgate-runner.service" "/etc/systemd/system/$UNIT.service"
        as_root systemctl daemon-reload
      fi
      BIN=/usr/local/bin/millgate
      ;;
  esac
  VERSION_LINE=$("$BIN" --version 2>&1 || true)
}

docker_answers() {
  if have timeout; then as_root timeout 20 docker info >/dev/null 2>&1; else as_root docker info >/dev/null 2>&1; fi
}

check_docker() {
  STEP="checking for Docker"
  DOCKER_NOTE=""
  if ! have docker; then
    DOCKER_NOTE="Docker was not found. The runner runs every step in a container and cannot run jobs without Docker Engine or a compatible runtime (podman-docker, with its socket enabled). Install one, for example from https://docs.docker.com/engine/install/ ."
  elif ! docker_answers; then
    DOCKER_NOTE="Docker is installed but its daemon did not answer. Start it (sudo systemctl enable --now docker) before the runner takes jobs."
  fi
  if [ -n "$DOCKER_NOTE" ]; then warn "$DOCKER_NOTE"; fi
}

install_ca() {
  [ -n "$CA_FILE" ] || return 0
  STEP="installing the CA file"
  # The service has no access to home directories, so it gets a copy it can read.
  as_root install -d -m 0755 "$ETC_DIR"
  as_root install -m 0644 -- "$CA_FILE" "$CA_DEST"
}

# The token goes to the registration command through its environment, in a subshell, so that
# it is neither in the process list nor left in this shell.
register_runner() {
  REGISTERED_NOW=0
  if registered; then
    say "This host is already registered: keeping the credential in $DATA_DIR/runner.json${TOKEN:+ (the token was not used)}"
    return 0
  fi
  if [ "$NO_REGISTER" -eq 1 ]; then return 0; fi
  STEP="registering with $SERVER"
  # --name=VALUE, so that a value that starts with a dash is not taken for an option.
  set -- runner register "--server=$SERVER" "--capacity=$CAPACITY"
  if [ -n "$NAME" ]; then set -- "$@" "--name=$NAME"; fi
  if [ -n "$LABELS" ]; then set -- "$@" "--labels=$LABELS"; fi
  if [ -n "$CA_FILE" ]; then set -- "$@" "--ca-file=$CA_DEST"; fi
  if (
    MILLGATE_TOKEN=$TOKEN
    export MILLGATE_TOKEN
    if [ "$SUDO" -eq 1 ]; then
      exec sudo --preserve-env=MILLGATE_TOKEN "$BIN" "$@"
    else
      exec "$BIN" "$@"
    fi
  ); then
    REGISTERED_NOW=1
  else
    die "registration failed (the message above says why). The package is installed. A registration token works once and expires after an hour: make a new one on the Runners page and run this installer again."
  fi
}

start_service() {
  START_NOTE=""
  if [ "$NO_START" -eq 1 ]; then
    START_NOTE="not started (--no-start). Start it with: sudo systemctl enable --now $UNIT"
  elif ! registered; then
    START_NOTE="not started: this host is not registered yet"
  elif ! have_systemd; then
    START_NOTE="not started: systemd is not running here. Start the runner under your own init with: sudo $BIN runner run"
  else
    STEP="starting the service"
    as_root systemctl enable --now "$UNIT"
    START_NOTE="enabled and started"
  fi
}

installed_how() {
  if have dpkg-query && [ "$(dpkg-query -W -f='${Status}' millgate-runner 2>/dev/null || true)" = "install ok installed" ]; then
    echo deb
  elif have rpm && rpm -q millgate-runner >/dev/null 2>&1; then
    echo rpm
  elif [ -x /usr/local/bin/millgate ]; then
    echo tar
  fi
}

uninstall() {
  STEP="removing the runner"
  how=$(installed_how)
  if have_systemd; then
    say "Stopping the runner. It lets the runs in progress finish first: this waits up to 1 hour."
    as_root systemctl disable --now "$UNIT" >/dev/null 2>&1 || true
  fi
  case $how in
    deb)
      if [ "$PURGE" -eq 1 ]; then verb=purge; else verb=remove; fi
      as_root env DEBIAN_FRONTEND=noninteractive apt-get "$verb" -y millgate-runner
      ;;
    rpm)
      if have dnf; then as_root dnf remove -y millgate-runner; else as_root yum remove -y millgate-runner; fi
      ;;
    tar)
      as_root rm -f /usr/local/bin/millgate "/etc/systemd/system/$UNIT.service"
      if have_systemd; then as_root systemctl daemon-reload; fi
      ;;
    *) say "No MillGate runner installation was found." ;;
  esac
  if [ "$PURGE" -eq 1 ]; then
    as_root rm -rf "$DATA_DIR" "$ETC_DIR/runner.env" "$CA_DEST"
    as_root rmdir "$ETC_DIR" >/dev/null 2>&1 || true
    say "Deleted the credential and settings."
  else
    say "Kept $DATA_DIR (the credential) and $ETC_DIR. Add --purge to delete them."
  fi
  say "The runner is still listed on the server: revoke it on the Runners page so that its credential stops working."
}

summary() {
  say ""
  say "MillGate runner: done."
  say "  program : ${VERSION_LINE:-unknown} ($BIN)"
  say "  package : $FILE, SHA-256 verified"
  say "  server  : $SERVER"
  say "  service : $START_NOTE"
  if [ -n "$DOCKER_NOTE" ]; then say "  docker  : NOT READY, see the warning above"; else say "  docker  : reachable"; fi
  say ""
  say "Next:"
  if [ "$REGISTERED_NOW" -eq 1 ]; then say "  The runner now appears on the server's Runners page."; fi
  say "  Check it:   systemctl status $UNIT"
  say "  Its log:    journalctl -u $UNIT -f"
  say "  Settings:   $ETC_DIR/runner.env (HTTPS_PROXY, MILLGATE_RUNTIME), then: sudo systemctl restart $UNIT"
  if [ "$NO_REGISTER" -eq 1 ] && ! registered; then
    say "  Register:   MILLGATE_TOKEN=<token> sudo --preserve-env=MILLGATE_TOKEN $BIN runner register --server $SERVER"
  fi
}

main() {
  # Nothing below may read the rest of the script from a pipe.
  exec </dev/null
  umask 022
  # Not the person's: the work directory is named below, and apt and dnf have their own.
  unset TMPDIR
  trap cleanup EXIT
  trap 'exit 129' HUP
  trap 'exit 130' INT
  trap 'exit 143' TERM
  parse_args "$@"
  validate_args
  need_root
  if [ "$UNINSTALL" -eq 1 ]; then
    uninstall
    return 0
  fi
  check_server_url
  need_tools
  detect_platform
  if [ "$NO_REGISTER" -eq 0 ] && [ -z "$TOKEN" ] && ! registered; then
    die "no registration token. Create one on the server's Runners page, then pass it as MILLGATE_TOKEN in the environment, or use --no-register to install only."
  fi
  # Made by root, in /tmp, whatever TMPDIR says: everything below is read and installed as root
  # from a directory that nobody else can write to.
  TMP=$(as_root mktemp -d /tmp/millgate-install.XXXXXX)
  # apt and dnf read the package as another user.
  as_root chmod 755 "$TMP"
  choose_package
  download_and_verify
  install_package
  check_docker
  install_ca
  register_runner
  start_service
  summary
}

main "$@"
