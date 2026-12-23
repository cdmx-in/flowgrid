#!/bin/sh
# Builds the runner packages from a built binary: a .deb, an .rpm, a binary archive and
# SHA256SUMS, for the architecture of that binary. Run by the Dockerfile's `packages` stage,
# and by hand with nfpm and a GNU or BusyBox tar:
#
#   packaging/build.sh <flowgrid binary> <output directory>
#
# The files do not depend on when or where they are built: every timestamp is
# SOURCE_DATE_EPOCH (default 0), owners are root, and entries are in a fixed order, so two
# builds of the same binary give identical files.
set -eu
umask 022

bin=${1:?usage: build.sh <flowgrid binary> <output directory>}
out=${2:?usage: build.sh <flowgrid binary> <output directory>}
here=$(cd "$(dirname "$0")" && pwd)
root=$(dirname "$here")
epoch=${SOURCE_DATE_EPOCH:-0}
export SOURCE_DATE_EPOCH="$epoch"

case $(uname -m) in
x86_64) ARCH=amd64 RPMARCH=x86_64 ;;
aarch64 | arm64) ARCH=arm64 RPMARCH=aarch64 ;;
*) echo "build.sh: no packages for $(uname -m)" >&2; exit 1 ;;
esac
VERSION=$("$bin" --version | cut -d' ' -f2)
# A build that is not a release says so in its version, so that a package manager sees a new
# one each time: FLOWGRID_BUILD is `git<commit time>.<short commit>`. The tilde sorts it before
# the release it leads up to, and after the builds before it. The same commit gives the same
# version, so the same bytes. Without it the version is the program's own.
PACKAGE_VERSION=$VERSION
case ${FLOWGRID_BUILD:-} in
'') ;;
*[!0-9A-Za-z.]*) echo "build.sh: FLOWGRID_BUILD may hold only letters, digits and dots" >&2; exit 1 ;;
*) PACKAGE_VERSION="$VERSION~$FLOWGRID_BUILD" ;;
esac
FLOWGRID_BIN=$bin
export ARCH PACKAGE_VERSION FLOWGRID_BIN

mkdir -p "$out"
cd "$root"
nfpm package --config packaging/nfpm.yaml --packager deb --target "$out/flowgrid-runner_${PACKAGE_VERSION}_${ARCH}.deb"
nfpm package --config packaging/nfpm.yaml --packager rpm --target "$out/flowgrid-runner-${PACKAGE_VERSION}-1.${RPMARCH}.rpm"

# The archive: the binary, the unit with the archive's install path, and the licence.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
dir=$work/flowgrid-linux-$ARCH
mkdir "$dir"
chmod 0755 "$dir"
install -m 0755 "$bin" "$dir/flowgrid"
sed 's#/usr/bin/flowgrid#/usr/local/bin/flowgrid#' packaging/flowgrid-runner.service >"$dir/flowgrid-runner.service"
chmod 0644 "$dir/flowgrid-runner.service"
install -m 0644 LICENSE "$dir/LICENSE"
touch -d "@$epoch" "$dir" "$dir"/*
cd "$work"
# Named one by one, in this order: BusyBox tar has no --sort.
printf '%s\n' "flowgrid-linux-$ARCH" "flowgrid-linux-$ARCH/LICENSE" "flowgrid-linux-$ARCH/flowgrid" \
    "flowgrid-linux-$ARCH/flowgrid-runner.service" >list
set -- -cf - --no-recursion --numeric-owner -T list
if tar --version 2>/dev/null | grep -q 'GNU tar'; then
    set -- "$@" --owner=0 --group=0 --mtime="@$epoch"
fi
tar "$@" | gzip -9n >"$out/flowgrid-linux-$ARCH.tar.gz"

cd "$out"
# Only these files, whatever else the directory holds.
sha256sum flowgrid-runner_*.deb flowgrid-runner-*.rpm flowgrid-linux-*.tar.gz | LC_ALL=C sort -k2 >SHA256SUMS
