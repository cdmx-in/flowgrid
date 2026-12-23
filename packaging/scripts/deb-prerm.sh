#!/bin/sh
# $1 is remove, upgrade, deconfigure or failed-upgrade.
set -e
case "$1" in
remove | deconfigure)
    if [ -d /run/systemd/system ]; then
        # Stops after the runs in progress are done, up to the unit's TimeoutStopSec.
        echo "flowgrid-runner: stopping the service. It lets the runs in progress finish first: this waits up to 1 hour."
        systemctl disable --now flowgrid-runner.service || true
    fi
    ;;
esac
exit 0
