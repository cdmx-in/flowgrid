#!/bin/sh
# $1 is remove, purge, upgrade, failed-upgrade, abort-install, abort-upgrade or disappear.
set -e
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
fi
if [ "$1" = purge ]; then
    # What this host registered and configured goes only when it is asked for: not on remove,
    # not on upgrade. dpkg itself deletes the runner.env conffile on purge.
    rm -rf /var/lib/flowgrid-runner
    rm -f /etc/flowgrid/ca.pem
    rmdir /etc/flowgrid 2>/dev/null || true
fi
exit 0
