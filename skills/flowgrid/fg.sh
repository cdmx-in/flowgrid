#!/bin/sh
# One request to a Flowgrid server: fg.sh PATH [curl options]. PATH starts after /api/v1.
# The token reaches curl on stdin, so it is on no command line (`ps`) and in no output.
set +x
set -eu
: "${FLOWGRID_URL:?is not set}" "${FLOWGRID_TOKEN:?is not set}"
path=${1:?usage: fg.sh /path [curl options]}
shift
printf 'Authorization: Bearer %s\n' "$FLOWGRID_TOKEN" |
  curl -gsS --fail-with-body -H @- "${FLOWGRID_URL%/}/api/v1$path" "$@"
