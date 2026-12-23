#!/bin/sh
# $1 is how many copies remain: 0 when the package is being removed, 1 on an upgrade.
if [ "${1:-1}" -eq 0 ] && [ -d /run/systemd/system ]; then
    # Stops after the runs in progress are done, up to the unit's TimeoutStopSec.
    echo "flowgrid-runner: stopping the service. It lets the runs in progress finish first: this waits up to 1 hour."
    systemctl disable --now flowgrid-runner.service || true
fi
exit 0
