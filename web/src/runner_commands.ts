// What the "Register a runner" panel works out before it draws anything: how to quote a value for
// a shell, whether the server's address is one a runner will accept, which package formats exist,
// and the commands themselves. No imports and no DOM, so that `npm test` runs it as it is.

export type Kind = "deb" | "rpm" | "tar";
export type Arch = "amd64" | "arm64";

/** One line of `/install/manifest.json`. */
export interface PackageFile {
  kind: Kind; arch: Arch; version: string; name: string; size: number; sha256: string;
}
export interface Manifest {
  version: string; protocol: number; external_url: string | null; files: PackageFile[];
}

/** The systemd unit and the package share this name. */
export const SERVICE = "millgate-runner";
/** How often the panel looks for the new runner, and when it gives up. */
export const WATCH_MS = 10 * 60 * 1000;
export const POLL_MS = 3000;

const PLAIN = /^[A-Za-z0-9_@%+=:,./-]+$/;

/**
 * One shell word that stands for exactly `value`. Plain values stay bare, so that the commands
 * read as a person would write them. Everything else goes between single quotes, where nothing
 * is special, and a quote itself becomes `'\''`. An empty value is `''`, never nothing.
 */
export function shellQuote(value: string): string {
  if (PLAIN.test(value)) return value;
  return "'" + value.replaceAll("'", "'\\''") + "'";
}

/** What a runner makes of the server's address. */
export type Safety = "https" | "loopback" | "insecure" | "unset";

const isLoopbackHost = (host: string) =>
  host === "localhost" || host === "[::1]" || /^127(\.\d{1,3}){3}$/.test(host);

/**
 * `unset` is the server not knowing its own address (MILLGATE_EXTERNAL_URL). A runner takes plain
 * http only for a loopback address, which is the runner's own rule in `check_server`.
 */
export function classifyUrl(url: string | null | undefined): Safety {
  if (!url) return "unset";
  let parsed: URL;
  try { parsed = new URL(url); } catch { return "unset"; }
  if (parsed.protocol === "https:") return "https";
  if (parsed.protocol === "http:") return isLoopbackHost(parsed.hostname) ? "loopback" : "insecure";
  return "insecure";
}

/** What to show for the server's address: the commands are ready only for these two. */
export const ready = (safety: Safety) => safety === "https" || safety === "loopback";

/**
 * The address that goes into the commands, and how safe it is: the one the server was configured
 * with (`external_url`), else the caller's own, else the browser's. Only a configured one is
 * trusted: without it the server will not give out its install script, and the result is `unset`.
 */
export function serverAddress(manifest: Manifest | undefined, fallback: string): { url: string; safety: Safety } {
  if (!manifest) return { url: fallback, safety: classifyUrl(fallback) };
  const url = manifest.external_url ?? fallback;
  return { url, safety: manifest.external_url ? classifyUrl(url) : "unset" };
}

export interface Tab { id: Kind; label: string; archs: Arch[]; files: PackageFile[] }

const LABELS: Record<Kind, string> = {
  deb: "Debian and Ubuntu",
  rpm: "RHEL, Rocky, Alma and Fedora",
  tar: "Other Linux (binary)",
};

/** Only the formats the server really has, each with the architectures it has them for. */
export function tabsFor(files: PackageFile[]): Tab[] {
  return (["deb", "rpm", "tar"] as const).flatMap((id) => {
    const mine = files.filter((f) => f.kind === id);
    if (!mine.length) return [];
    const archs = (["amd64", "arm64"] as const).filter((a) => mine.some((f) => f.arch === a));
    return [{ id, label: LABELS[id], archs, files: mine }];
  });
}

/**
 * dpkg's order for versions, which is also RPM's close enough: runs of letters and signs by
 * character with `~` before anything, runs of digits as numbers. So 0.9.0 < 0.10.0 < 0.10.1 and
 * 1.0~rc1 < 1.0. Negative, zero or positive, as for `sort`. The same rule is in the server.
 */
export function compareVersions(a: string, b: string): number {
  const order = (c: string | undefined) =>
    c === undefined || /\d/.test(c) ? 0 : c === "~" ? -1 : /[A-Za-z]/.test(c) ? c.charCodeAt(0) : c.charCodeAt(0) + 256;
  let i = 0;
  let j = 0;
  while (i < a.length || j < b.length) {
    while ((i < a.length && !/\d/.test(a[i])) || (j < b.length && !/\d/.test(b[j]))) {
      const d = order(a[i]) - order(b[j]);
      if (d) return d;
      i++;
      j++;
    }
    const x = /^\d*/.exec(a.slice(i))![0];
    const y = /^\d*/.exec(b.slice(j))![0];
    i += x.length;
    j += y.length;
    const nx = x.replace(/^0+/, "");
    const ny = y.replace(/^0+/, "");
    if (nx.length !== ny.length) return nx.length - ny.length;
    if (nx !== ny) return nx < ny ? -1 : 1;
  }
  return 0;
}

/**
 * The file to show for this architecture. The server offers one version of each, so this is that
 * one. If there were several, the newest: never the first one that is listed.
 */
export function fileFor(tab: Tab, arch: Arch): PackageFile | undefined {
  const mine = tab.files.filter((f) => f.arch === arch);
  const from = mine.length ? mine : tab.files.filter((f) => f.arch === tab.archs[0]);
  return from.reduce<PackageFile | undefined>((best, f) => (!best || compareVersions(f.version, best.version) > 0 ? f : best), undefined);
}

/** What the person typed. Empty means "leave it out". */
export interface Options { name: string; labels: string; capacity: string; caFile: string }
export const NO_OPTIONS: Options = { name: "", labels: "", capacity: "", caFile: "" };
export type Problems = Partial<Record<keyof Options, string>>;

/**
 * The options that are fit to use, and what is wrong with the rest. A value with a problem is
 * left out of the commands rather than put in wrong. The limits are the runner's and the server's.
 */
export function checkOptions(input: Options): { options: Options; problems: Problems } {
  const options = { ...NO_OPTIONS };
  const problems: Problems = {};
  const name = input.name.trim();
  if (/[\u0000-\u001f\u007f]/.test(name) || [...name].length > 64) {
    problems.name = "Up to 64 characters, with no control characters";
  } else options.name = name;

  const labels = input.labels.split(/[\s,]+/).filter(Boolean).map((l) => l.toLowerCase());
  if (labels.length > 16 || labels.some((l) => !/^[a-z0-9._-]+$/.test(l) || l.length > 32)) {
    problems.labels = "At most 16 labels of a-z, 0-9, dot, hyphen and underscore";
  } else options.labels = [...new Set(labels)].sort().join(",");

  const capacity = input.capacity.trim();
  if (capacity && !(/^\d{1,2}$/.test(capacity) && +capacity >= 1 && +capacity <= 64)) {
    problems.capacity = "A whole number from 1 to 64";
  } else if (capacity && +capacity !== 1) options.capacity = String(+capacity);

  const ca = input.caFile.trim();
  if (ca && !(ca.startsWith("/") && !/[\u0000-\u001f\u007f]/.test(ca))) {
    problems.caFile = "An absolute path on the runner host, such as /etc/ssl/millgate-ca.pem";
  } else options.caFile = ca;
  return { options, problems };
}

/** Where the install script puts a private CA, so that the service can read it. */
export const CA_DEST = "/etc/millgate/ca.pem";

/** `--name`, `--labels` and `--capacity`, for the install script and for `register` alike. */
const optionFlags = (o: Options): string[] => [
  ...(o.name ? ["--name", shellQuote(o.name)] : []),
  ...(o.labels ? ["--labels", shellQuote(o.labels)] : []),
  ...(o.capacity ? ["--capacity", o.capacity] : []),
];

/** What stands for the token while there is none: the command is shown, to be filled in. */
export const TOKEN_HERE = "<token>";
const tokenWord = (token: string | undefined) => (token ? shellQuote(token) : TOKEN_HERE);

/**
 * `curl` as it is used here: `-q` first, so that no .curlrc decides anything, and for an https
 * address only https and TLS 1.2 or later, also after a redirect. A private CA is needed from the
 * first download on.
 */
const curl = (flags: string, safety: Safety, o: Options) =>
  ["curl", "-q", flags,
    ...(safety === "https" ? ["--proto", "'=https'", "--tlsv1.2"] : []),
    ...(o.caFile ? ["--cacert", shellQuote(o.caFile)] : [])].join(" ");

/** The download of the script itself. */
const fetchScript = (server: string, o: Options, safety: Safety) =>
  `${curl("-fsSL", safety, o)} ${shellQuote(server + "/install/runner.sh")}`;

/** Passes the token on and nothing else of the person's environment (not TMPDIR, not CURL_HOME). */
const SUDO = "sudo --preserve-env=MILLGATE_TOKEN";

/**
 * `curl … /install/runner.sh | MILLGATE_TOKEN=… sudo --preserve-env=MILLGATE_TOKEN sh`. With a token
 * it installs, registers and starts the service. The token is in the environment of sudo, and not
 * in its arguments, which every user of the host can read with `ps`. Without one it only installs.
 */
export function quickInstall(server: string, token: string | undefined, o: Options, safety: Safety): string {
  const args = [...(token ? [] : ["--no-register"]), ...optionFlags(o), ...(o.caFile ? ["--ca-file", shellQuote(o.caFile)] : [])];
  const env = token ? `MILLGATE_TOKEN=${shellQuote(token)} ${SUDO}` : "sudo";
  return `${fetchScript(server, o, safety)} | ${env} sh${args.length ? ` -s -- ${args.join(" ")}` : ""}`;
}

/**
 * For a sudo older than 1.8.21, which has no --preserve-env=LIST: `env` hands the token over in
 * the arguments of sudo, where `ps` shows it for as long as the install runs. Not -E: that gives a
 * root process the person's whole environment.
 */
export function quickInstallOldSudo(server: string, token: string, o: Options, safety: Safety): string {
  const args = [...optionFlags(o), ...(o.caFile ? ["--ca-file", shellQuote(o.caFile)] : [])];
  return `${fetchScript(server, o, safety)} | sudo env MILLGATE_TOKEN=${shellQuote(token)} sh${args.length ? ` -s -- ${args.join(" ")}` : ""}`;
}

/** The same script again, without a token: to upgrade (the credential stays) or to remove. */
export function scriptCommand(server: string, o: Options, safety: Safety, args: string[] = []): string {
  return `${fetchScript(server, o, safety)} | sudo sh${args.length ? ` -s -- ${args.join(" ")}` : ""}`;
}

export interface Step { title: string; note?: string; code: string }

const downloads = (server: string, file: PackageFile, safety: Safety, o: Options) => {
  const get = curl("-fsSLO", safety, o);
  return [`${get} ${shellQuote(`${server}/install/packages/${file.name}`)}`,
    `${get} ${shellQuote(`${server}/install/SHA256SUMS`)}`].join("\n");
};

/** `millgate runner register`, with the token in the environment of `sudo`, as above. */
export function registerCommand(server: string, token: string | undefined, o: Options, program: string): string {
  return [`MILLGATE_TOKEN=${tokenWord(token)}`, SUDO, program, "runner", "register", "--server", shellQuote(server),
    ...optionFlags(o), ...(o.caFile ? ["--ca-file", CA_DEST] : [])].join(" ");
}

const verify = (file: PackageFile): Step => ({
  title: "Check the download",
  note: `It must print “${file.name}: OK”. If it does not, stop: the file is not what the server lists.`,
  code: "sha256sum -c --ignore-missing SHA256SUMS",
});

/** Step 1 by hand: download, check, install. Docker is recommended by the packages and never installed by these. */
export function installSteps(kind: Kind, file: PackageFile, server: string, safety: Safety, o: Options): Step[] {
  const get: Step = {
    title: "Download the package and the checksums",
    note: "Both come from this server.",
    code: downloads(server, file, safety, o),
  };
  if (kind === "deb") {
    return [get, verify(file), {
      title: "Install it",
      note: "Docker is recommended by the package, not installed by this command.",
      code: `sudo apt install --no-install-recommends ./${file.name}`,
    }];
  }
  if (kind === "rpm") {
    return [get, verify(file), {
      title: "Install it",
      note: "Docker is recommended by the package, not installed by this command. On an older system use yum install in place of dnf install.",
      code: `sudo dnf install --setopt=install_weak_deps=False ./${file.name}`,
    }];
  }
  const dir = `millgate-linux-${file.arch}`;
  return [get, verify(file), {
    title: "Unpack it and install the files",
    note: "The binary goes to /usr/local/bin and the unit to /etc/systemd/system.",
    code: [`tar -xzf ${shellQuote(file.name)}`,
      `sudo install -m 0755 ${dir}/millgate /usr/local/bin/millgate`,
      `sudo install -m 0644 ${dir}/millgate-runner.service /etc/systemd/system/${SERVICE}.service`,
      "sudo systemctl daemon-reload"].join("\n"),
  }];
}

/** The program as `sudo` finds it: it does not search /usr/local/bin everywhere. */
export const programFor = (kind: Kind | "quick") => (kind === "tar" ? "/usr/local/bin/millgate" : "millgate");

/** Step 2: register. With a private CA, the certificate is first put where the service can read it. */
export function registerSteps(server: string, token: string | undefined, o: Options, program: string): Step[] {
  const ca: Step[] = o.caFile ? [{
    title: "Put the CA certificate where the service can read it",
    note: "The service has no access to home directories.",
    code: `sudo install -D -m 0644 ${shellQuote(o.caFile)} ${CA_DEST}`,
  }] : [];
  return [...ca, {
    title: "Register with the token",
    note: "The token goes in the environment, so that it is not in the process list. It works once.",
    code: registerCommand(server, token, o, program),
  }];
}

/** Step 3: run it. */
export const serviceSteps = (): Step[] => [
  { title: "Start the service", code: `sudo systemctl enable --now ${SERVICE}` },
  { title: "See that it runs", note: "The runner then shows up in the list of runners.", code: `systemctl status ${SERVICE}\njournalctl -u ${SERVICE} -f` },
];

/** The manual upgrade for one format. */
export function upgradeSteps(kind: Kind, file: PackageFile, server: string, safety: Safety, o: Options): Step[] {
  const get: Step = { title: "Download and check the new package", code: `${downloads(server, file, safety, o)}\nsha256sum -c --ignore-missing SHA256SUMS` };
  const install = kind === "deb"
    ? `sudo apt install --no-install-recommends ./${file.name}`
    : kind === "rpm"
      ? `sudo dnf install --setopt=install_weak_deps=False ./${file.name}`
      : [`tar -xzf ${shellQuote(file.name)}`,
        `sudo install -m 0755 millgate-linux-${file.arch}/millgate /usr/local/bin/millgate`,
        `sudo systemctl restart ${SERVICE}`].join("\n");
  return [get, { title: "Install it over the old one", note: "The credential stays. A running service restarts when its current runs have finished.", code: install }];
}

export function removeSteps(kind: Kind): Step {
  if (kind === "deb") return { title: "Remove the package", note: "The credential stays unless you purge.", code: `sudo apt remove ${SERVICE}\nsudo apt purge ${SERVICE}` };
  if (kind === "rpm") return { title: "Remove the package", note: "The credential in /var/lib/millgate-runner stays: delete it yourself.", code: `sudo dnf remove ${SERVICE}` };
  return {
    title: "Remove the files",
    note: "The credential in /var/lib/millgate-runner stays: delete it yourself.",
    code: `sudo systemctl disable --now ${SERVICE}\nsudo rm /usr/local/bin/millgate /etc/systemd/system/${SERVICE}.service\nsudo systemctl daemon-reload`,
  };
}

/** A file size for people: 6.3 MB. */
export function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

/** What `/api/v1/runners` returns, as far as the panel looks. */
export interface RunnerLike { id: number; name: string; status: string; revoked: boolean }

/** The first runner that was not in the list when the token was made. */
export const newRunner = <T extends RunnerLike>(known: number[], runners: T[]): T | undefined =>
  runners.find((r) => !known.includes(r.id) && !r.revoked);

export const isOnline = (r: RunnerLike) => r.status.startsWith("online");
