millgate-runner
===============

The MillGate runner: it takes runs from a MillGate server and runs each step in a container on
this host. Nothing connects to it; it calls the server.

Installed here
  /usr/bin/millgate                       the program (the server is the same binary)
  millgate-runner.service                 the systemd unit. Not enabled, not started
  /etc/millgate/runner.env                settings: proxy, container runtime. Kept on upgrade
  /var/lib/millgate-runner/               the runner's credential (runner.json), mode 0700

Needs a container runtime: Docker Engine, or a compatible one such as podman-docker with its
socket enabled. The package only recommends it, because there are several to choose from.

Start using it
  1. On the server's Runners page choose "New registration token".
  2. MILLGATE_TOKEN=<token> sudo --preserve-env=MILLGATE_TOKEN millgate runner register --server https://<server>
  3. sudo systemctl enable --now millgate-runner
  4. systemctl status millgate-runner      journalctl -u millgate-runner -f

The token is read from the environment so that it is never on a command line. The server must
be reached over https, except on the loopback address; for a private CA add --ca-file.

Upgrade: install the new package over the old one. The credential and runner.env stay, and a
running service restarts once its current runs have finished.

Remove: the credential stays unless you purge (apt purge millgate-runner) or delete
/var/lib/millgate-runner. Revoke the runner on the server's Runners page too.

Documentation: https://github.com/cdmx-in/millgate  (README, docs/ARCHITECTURE.md)
Licence: Apache-2.0
