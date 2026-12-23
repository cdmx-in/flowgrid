#!/bin/sh
# RPM has no purge: the credential in /var/lib/flowgrid-runner is left for you to delete.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || true
fi
exit 0
