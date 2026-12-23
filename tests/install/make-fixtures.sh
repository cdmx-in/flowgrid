#!/usr/bin/env bash
# The package sets that an upgrade, a rebuild and a rollback are tried with, from the real
# packages of one build. Built by the same build.sh, in the same pinned nfpm image.
#
#   make-fixtures.sh RUNNER_BINARY PACKAGE_DIR OUT_DIR
#
# OUT_DIR/v1   PACKAGE_DIR's .deb, .rpm and .tar.gz files
# OUT_DIR/v1x  the same version, built again from a binary that differs by one byte: what a new
#              build of the same version number looks like
# OUT_DIR/v2   a newer version: the version string of the binary raised by one in the last place
#              (same length, so nothing in the binary moves) and a later build suffix
# Prints the package versions of v1 and v2, for example `0.0.0~git1700000000.abc1234 0.0.1~git1700000100.fixture`.
set -euo pipefail
BIN=$(readlink -f "${1:?usage: make-fixtures.sh RUNNER_BINARY PACKAGE_DIR OUT_DIR}")
IN=$(readlink -f "${2:?}")
OUT=${3:?}
NFPM=${NFPM_IMAGE:-goreleaser/nfpm:v2.49.2@sha256:e99e1949b642d2062086ad5d26e83259ff063ee5e05d7dfec2d031af6d3e9c61}
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

old=$("$BIN" --version | cut -d' ' -f2)
new=$(echo "$old" | awk -F. -v OFS=. '{ $NF = $NF + 1; print }')
[ "${#old}" -eq "${#new}" ] || { echo "make-fixtures: $old and $new differ in length" >&2; exit 1; }

# The package version of the real packages, and the build suffix it has, if any.
for deb in "$IN"/flowgrid-runner_*_*.deb; do break; done
v1=${deb##*/flowgrid-runner_}
v1=${v1%_*.deb}
suffix=""
case $v1 in *~*) suffix=${v1#*~} ;; esac
epoch=${SOURCE_DATE_EPOCH:-0}

mkdir -p "$OUT/v1" "$OUT/v1x" "$OUT/v2" "$WORK/bin-x" "$WORK/bin-2"
cp "$IN"/*.deb "$IN"/*.rpm "$IN"/*.tar.gz "$OUT/v1/"

# Same version, other content.
cp "$BIN" "$WORK/bin-x/flowgrid"
printf '\0' >>"$WORK/bin-x/flowgrid"
chmod 755 "$WORK/bin-x/flowgrid"
# A newer version.
OLD=$old NEW=$new perl -pe 's/\Q$ENV{OLD}\E/$ENV{NEW}/g' "$BIN" >"$WORK/bin-2/flowgrid"
chmod 755 "$WORK/bin-2/flowgrid"
[ "$("$WORK/bin-2/flowgrid" --version | cut -d' ' -f2)" = "$new" ] || { echo "make-fixtures: the patched binary does not say $new" >&2; exit 1; }
[ "$("$WORK/bin-x/flowgrid" --version | cut -d' ' -f2)" = "$old" ] || { echo "make-fixtures: the changed binary does not say $old" >&2; exit 1; }

build() { # binary directory, build suffix, output directory
  docker run --rm --entrypoint sh -v "$ROOT:/src:ro" -v "$1:/bin-in:ro" -v "$3:/out" \
    -e SOURCE_DATE_EPOCH="$epoch" -e FLOWGRID_BUILD="$2" "$NFPM" -c 'cd /src && sh packaging/build.sh /bin-in/flowgrid /out' >/dev/null
  rm -f "$3/SHA256SUMS"
}
build "$WORK/bin-x" "$suffix" "$OUT/v1x"
later=""
if [ -n "$suffix" ]; then later="git$((epoch + 100)).fixture"; fi
build "$WORK/bin-2" "$later" "$OUT/v2"
echo "$v1 $new${later:+~$later}"
