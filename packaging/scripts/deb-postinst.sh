#!/bin/sh
# $1 is "configure". $2 is the version that was configured before, on an upgrade.
set -e
if [ "$1" = configure ] && [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
    # A new install has no registration yet, so it is neither enabled nor started. A service
    # that is running gets the new binary once its current runs have finished (the unit drains
    # on stop), without making this command wait for them.
    if [ -n "${2:-}" ]; then
        systemctl try-restart --no-block flowgrid-runner.service || true
    fi
fi
exit 0
