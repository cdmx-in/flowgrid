# Packaging

What turns the one `millgate` binary into something a host can install.

| File | What it is |
|---|---|
| `nfpm.yaml` | The description of the runner package. [nfpm](https://nfpm.goreleaser.com) writes the `.deb` and the `.rpm` from it |
| `build.sh` | Builds the `.deb`, the `.rpm`, the `millgate-linux-<arch>.tar.gz` archive and `SHA256SUMS` from a built binary |
| `millgate-runner.service` | The runner's systemd unit. The packages install it as it is. The archive's copy names `/usr/local/bin/millgate` instead, which `build.sh` rewrites |
| `runner.env` | The settings file the packages install as `/etc/millgate/runner.env` (a conffile, kept on upgrade) |
| `runner-README.txt` | The short document in the package's doc directory |
| `scripts/` | The maintainer scripts: `deb-*` for dpkg, `rpm-*` for the RPM scriptlets |
| `millgate-server.service` | A unit for the server run as a native service. Not packaged: the server is a container image |

## How a user gets them

The server serves them itself, at `/install/` (see [ARCHITECTURE.md](../docs/ARCHITECTURE.md#runner-install-files)),
so that a runner is always the version of the server it talks to. The Runners page shows the
commands for the formats and architectures the server has, with the token filled in.
`/install/runner.sh` is the script that does the same in one line.

## What the packages hold

| Path | Mode | Notes |
|---|---|---|
| `/usr/bin/millgate` | 0755 | The same static binary as the server's |
| `/lib/systemd/system/millgate-runner.service` (deb), `/usr/lib/systemd/system/…` (rpm) | 0644 | Not enabled and not started by the package: a new install has no registration |
| `/etc/millgate/runner.env` | 0640 | `config\|noreplace`. Commented placeholders, such as `HTTPS_PROXY`, `MILLGATE_RUNTIME` and `MILLGATE_RUN_SUBNETS`. Nothing secret |
| `/var/lib/millgate-runner/` | 0700 | Empty. `runner.json`, the credential, is created by `millgate runner register` and is not part of the package |
| `/usr/share/doc/millgate-runner/README`, the licence | 0644 | Apache-2.0 |

Everything is owned by `root:root`. The package declares **no** hard dependency: a container
runtime is a *recommendation* (`docker.io | docker-ce | moby-engine | podman-docker`, and the same in
RPM's boolean form), because there are several to choose from and the install script checks for one.
Note that `apt install` and `dnf install` install recommendations by default: the install script
and the commands on the Runners page turn that off (`--no-install-recommends`,
`install_weak_deps=False`), so that no Docker is installed behind anyone's back.

## Versions

The program's version is the Cargo package's (`millgate --version`). A build that is not a release
adds `~git<commit time>.<short commit>` (the Dockerfile argument `MILLGATE_BUILD`, which CI sets): the
`~` makes it older than the release it leads up to, and the number after `git` makes each build newer than
the one before, so that `apt` and `dnf` see an upgrade. The same commit gives the same version and the
same bytes. Without `MILLGATE_BUILD` the version is the program's own, and the install script also puts a
package in again when its program differs from the installed one. The server offers one version of each
format and architecture: the newest in its directory.

## Scripts

| | Install | Upgrade | Remove | Purge |
|---|---|---|---|---|
| deb | `postinst`: `daemon-reload` | `postinst`: `daemon-reload`, `try-restart --no-block` | `prerm`: `disable --now`. `postrm`: `daemon-reload` | `postrm`: also deletes `/var/lib/millgate-runner` and `/etc/millgate/ca.pem`. dpkg deletes the conffile |
| rpm | `%post`: `daemon-reload` | `%post`: `daemon-reload`, `try-restart --no-block` | `%preun`: `disable --now`. `%postun`: `daemon-reload` | RPM has no purge: the credential stays until you delete it |

All of it only when systemd is running (`/run/systemd/system` exists), so installing into an image
or a container works. `try-restart` restarts a service that is running and does nothing otherwise.
`--no-block`, because the unit's stop is a drain: the runner finishes its current runs first, for up
to `TimeoutStopSec` (one hour), and the package manager must not wait for that. `runner.json` is
never part of the package, so no upgrade can take it. Stopping is a drain, so `prerm` and `%preun` say
that they wait up to an hour for the runs in progress. RPM saves a settings file that you changed as
`/etc/millgate/runner.env.rpmsave` when the package is removed; dpkg keeps it on remove and deletes it on purge.

## Build

In the image build, from the `packages` stage of the [Dockerfile](../Dockerfile): it runs
`build.sh` on the binary the build stage made, for the architecture it runs on, and the final image carries the
result in `/usr/share/millgate/packages/`. By hand:

```sh
docker run --rm --entrypoint sh -v "$PWD:/src:ro" -v "$PWD/target/release:/bin-in:ro" -v "$PWD/out:/out" \
  -e SOURCE_DATE_EPOCH=$(git log -1 --format=%ct) \
  goreleaser/nfpm:v2.49.2@sha256:e99e1949b642d2062086ad5d26e83259ff063ee5e05d7dfec2d031af6d3e9c61 \
  -c 'cd /src && sh packaging/build.sh /bin-in/millgate /out'
```

**One tool for both formats.** nfpm is a single static Go program that writes `.deb` and `.rpm`
(and more) from one YAML file, with no `dpkg-deb`, `rpmbuild` or distribution tools in the build.
It is pinned by the digest of its image (the same style as the other base images), version
v2.49.2. The archive is made with `tar` and `gzip -n`, because nfpm does not write archives.
Rejected: `fpm` (Ruby and its gems, and it calls `rpmbuild`), `cargo-deb` and `cargo-generate-rpm`
(two tools, and they would build from source on the host of the build), Debian's and Fedora's own
build tools (one container per format).

**Reproducible.** Every timestamp is `SOURCE_DATE_EPOCH` (the Dockerfile's default is 0; CI passes the commit
time), owners are root, entries are in a fixed order, and the RPM's build host is a constant.
Two builds of one binary give byte-identical files. Checked by running `build.sh` twice in two
containers with different host names; see [STATUS.md](../docs/STATUS.md). The *binary* itself is
not claimed to be reproducible: a `cargo build` is out of scope here.

## Architectures

The `packages` stage runs on the architecture of the image, so an image built for `linux/amd64`
carries amd64 packages and an image built for `linux/arm64` carries arm64 packages. `docker buildx
build --platform linux/amd64,linux/arm64` gives two images under one tag, and **each of them
holds only its own architecture's files**. The server serves what its directory holds: the
manifest lists exactly those files. To offer both from one server, mount the other
architecture's files, taken from the other image, into the directory (or another, with
`MILLGATE_PACKAGE_DIR`):

```sh
docker create --name arm --platform linux/arm64 ghcr.io/cdmx-in/millgate:<version> && docker cp arm:/usr/share/millgate/packages ./arm64-packages && docker rm arm
docker run … -v ./arm64-packages:/usr/share/millgate/packages-arm64:ro -e MILLGATE_PACKAGE_DIR=… 
```

The simplest is to copy both sets into one directory on the host and mount that directory over
`/usr/share/millgate/packages`. File names carry the architecture, so they do not collide, with one
exception: the archive is `millgate-linux-<arch>.tar.gz` for the version of its own server, and
packages of two versions of one architecture cannot be mixed up by name. Offer files of the
version of the server only. A server accepts runners of its own protocol version and the previous one.

## Not here yet

Signing (a GPG key for the packages and for the repository metadata), an `apt` or `yum`
repository, and publishing to a registry. See [SECURITY.md](../docs/SECURITY.md#runner-install-files-and-packages).
