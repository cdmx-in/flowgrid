#!/bin/sh
# $1 is how many copies of the package are installed afterwards: 1 for a first install,
# 2 for an upgrade.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
    # Not enabled or started on a first install: there is no registration yet. A running
    # service gets the new binary once its current runs have finished (the unit drains on
    # stop), without making this command wait for them.
    if [ "${1:-1}" -ge 2 ]; then
        systemctl try-restart --no-block millgate-runner.service || true
    fi
fi
exit 0
