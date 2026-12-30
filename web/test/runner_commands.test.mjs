import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { test } from "node:test";
import {
  checkOptions, classifyUrl, compareVersions, fileFor, formatSize, installSteps, isOnline, newRunner, NO_OPTIONS, programFor, quickInstall,
  quickInstallOldSudo, ready, registerCommand, registerSteps, removeSteps, scriptCommand, serverAddress, serviceSteps, shellQuote, tabsFor,
  upgradeSteps,
} from "../src/runner_commands.ts";

const SERVER = "https://ci.example";
const TOKEN = "fgreg_0123456789abcdef";
const file = (kind, arch, name) => ({ kind, arch, version: "0.0.0", name, size: 1, sha256: "0".repeat(64) });
const DEB = file("deb", "amd64", "flowgrid-runner_0.0.0_amd64.deb");
const DEB_ARM = file("deb", "arm64", "flowgrid-runner_0.0.0_arm64.deb");
const RPM = file("rpm", "amd64", "flowgrid-runner-0.0.0-1.x86_64.rpm");
const TAR = file("tar", "amd64", "flowgrid-linux-amd64.tar.gz");
const all = (o = {}) => ({ ...NO_OPTIONS, ...o });

/** What a real shell makes of `word`. */
const shellSays = (word) => execFileSync("sh", ["-c", `printf %s ${word}`], { encoding: "utf8" });

const hostile = [
  "plain", "two words", "it's", "'", "''", "'; touch /tmp/pwned; '", "$(id)", "`id`", "${HOME}", "$HOME",
  'say "hi"', "back\\slash", "star*", "q?", "[a]", "a;b", "a&b", "a|b", "a>b", "a<b", "(x)", "{x}", "#c", "~", "!x",
  "line\nbreak", "tab\there", " leading", "trailing ", "ünïcödé", "日本語", "emoji 🚀", "-leading-dash", "a=b", "",
];

test("shellQuote leaves plain words alone and gives every other value back exactly", () => {
  assert.equal(shellQuote("build-host.1"), "build-host.1");
  assert.equal(shellQuote("https://ci.example:8443/x"), "https://ci.example:8443/x");
  assert.equal(shellQuote(""), "''");
  assert.equal(shellQuote("two words"), "'two words'");
  assert.equal(shellQuote("it's"), "'it'\\''s'");
  assert.equal(shellQuote("$(id)"), "'$(id)'");
  assert.equal(shellQuote("a\nb"), "'a\nb'");
  for (const value of hostile) {
    assert.equal(shellSays(shellQuote(value)), value, JSON.stringify(value));
  }
});

test("shellQuote never lets a value end its own quotes", () => {
  for (const value of hostile) {
    const word = shellQuote(value);
    // Whatever the value holds, the shell reads one word, and nothing runs.
    const out = execFileSync("sh", ["-c", `set -- ${word} && printf %s "$#"`], { encoding: "utf8" });
    assert.equal(out, "1", JSON.stringify(value));
  }
});

test("classifyUrl: what a runner will accept", () => {
  for (const [url, expected] of [
    ["https://ci.example", "https"],
    ["https://ci.example:8443", "https"],
    ["http://localhost:8080", "loopback"],
    ["http://127.0.0.1:5184", "loopback"],
    ["http://127.9.9.9", "loopback"],
    ["http://[::1]:8080", "loopback"],
    ["http://192.168.1.20:8080", "insecure"],
    ["http://ci.example", "insecure"],
    ["http://localhost.example", "insecure"],
    ["http://127.0.0.1.evil.example", "insecure"],
    ["http://0.0.0.0:8080", "insecure"],
    ["ftp://ci.example", "insecure"],
    ["", "unset"],
    [null, "unset"],
    [undefined, "unset"],
    ["not a url", "unset"],
  ]) assert.equal(classifyUrl(url), expected, String(url));
  assert.equal(ready("https"), true);
  assert.equal(ready("loopback"), true);
  assert.equal(ready("insecure"), false);
  assert.equal(ready("unset"), false);
});

test("serverAddress: the configured address, else the browser's, and which is which", () => {
  const manifest = (external_url) => ({ version: "0.0.0", protocol: 2, external_url, files: [DEB] });
  // The configured address wins over the caller's and the browser's.
  assert.deepEqual(serverAddress(manifest("https://ci.example"), "http://192.168.1.20:8080"),
    { url: "https://ci.example", safety: "https" });
  assert.deepEqual(serverAddress(manifest("http://192.168.1.20:8080"), "http://192.168.1.20:8080"),
    { url: "http://192.168.1.20:8080", safety: "insecure" });
  // Unset: the page falls back to the browser's address, and says that it did.
  assert.deepEqual(serverAddress(manifest(null), "https://where.i.am"), { url: "https://where.i.am", safety: "unset" });
  assert.deepEqual(serverAddress(manifest(null), "http://localhost:5184"), { url: "http://localhost:5184", safety: "unset" });
  // No packages, so no manifest: judged by the browser's address alone.
  assert.deepEqual(serverAddress(undefined, "http://192.168.1.20:8080"), { url: "http://192.168.1.20:8080", safety: "insecure" });
});

test("tabsFor shows only the formats and architectures that exist", () => {
  assert.deepEqual(tabsFor([]), []);
  const tabs = tabsFor([TAR, DEB_ARM, DEB, RPM]);
  assert.deepEqual(tabs.map((t) => [t.id, t.label, t.archs]), [
    ["deb", "Debian and Ubuntu", ["amd64", "arm64"]],
    ["rpm", "RHEL, Rocky, Alma and Fedora", ["amd64"]],
    ["tar", "Other Linux (binary)", ["amd64"]],
  ]);
  assert.deepEqual(tabsFor([RPM]).map((t) => t.id), ["rpm"]);
  assert.deepEqual(tabsFor([DEB_ARM]).map((t) => t.archs), [["arm64"]]);
  const [deb] = tabs;
  assert.equal(fileFor(deb, "arm64").name, DEB_ARM.name);
  assert.equal(fileFor(deb, "amd64").name, DEB.name);
  // An architecture the format does not have falls back to what it has.
  assert.equal(fileFor(tabsFor([RPM])[0], "arm64").name, RPM.name);
});

test("checkOptions keeps what is fit and says what is not", () => {
  assert.deepEqual(checkOptions(NO_OPTIONS), { options: NO_OPTIONS, problems: {} });
  assert.deepEqual(checkOptions(all({ name: "  build host 7  ", labels: "Linux, gpu  linux", capacity: "4", caFile: "/etc/ssl/ca.pem" })), {
    options: { name: "build host 7", labels: "gpu,linux", capacity: "4", caFile: "/etc/ssl/ca.pem" },
    problems: {},
  });
  // One is the default, so it is left out.
  assert.equal(checkOptions(all({ capacity: "1" })).options.capacity, "");
  const bad = checkOptions(all({ name: "a\nb", labels: "UP per!", capacity: "0", caFile: "relative.pem" }));
  assert.deepEqual(Object.keys(bad.problems).sort(), ["caFile", "capacity", "labels", "name"]);
  assert.deepEqual(bad.options, NO_OPTIONS);
  for (const capacity of ["65", "-1", "1.5", "x", "999", "01x"]) {
    assert.ok(checkOptions(all({ capacity })).problems.capacity, capacity);
  }
  assert.ok(checkOptions(all({ name: "x".repeat(65) })).problems.name);
  assert.ok(checkOptions(all({ labels: Array.from({ length: 17 }, (_, i) => "l" + i).join(",") })).problems.labels);
  assert.ok(checkOptions(all({ caFile: "/etc/ca\n.pem" })).problems.caFile);
  // Quotes are fine in a name: the quoting deals with them.
  assert.equal(checkOptions(all({ name: "it's me" })).options.name, "it's me");
});

test("the quick install command, as shown", () => {
  // An https address: only https, TLS 1.2 or later, and no .curlrc.
  assert.equal(quickInstall(SERVER, TOKEN, NO_OPTIONS, "https"),
    "curl -q -fsSL --proto '=https' --tlsv1.2 https://ci.example/install/runner.sh | FLOWGRID_TOKEN=fgreg_0123456789abcdef sudo --preserve-env=FLOWGRID_TOKEN sh");
  assert.equal(quickInstall(SERVER, TOKEN, all({ name: "build host", labels: "linux,gpu", capacity: "2" }), "https"),
    "curl -q -fsSL --proto '=https' --tlsv1.2 https://ci.example/install/runner.sh | FLOWGRID_TOKEN=fgreg_0123456789abcdef sudo --preserve-env=FLOWGRID_TOKEN sh -s -- --name 'build host' --labels linux,gpu --capacity 2");
  assert.equal(quickInstall("https://ci.example:8443", TOKEN, all({ caFile: "/etc/ssl/ca.pem" }), "https"),
    "curl -q -fsSL --proto '=https' --tlsv1.2 --cacert /etc/ssl/ca.pem https://ci.example:8443/install/runner.sh | FLOWGRID_TOKEN=fgreg_0123456789abcdef sudo --preserve-env=FLOWGRID_TOKEN sh -s -- --ca-file /etc/ssl/ca.pem");
  // Loopback http, for a trial: those flags would make curl refuse.
  assert.equal(quickInstall("http://localhost:5184", TOKEN, NO_OPTIONS, "loopback"),
    "curl -q -fsSL http://localhost:5184/install/runner.sh | FLOWGRID_TOKEN=fgreg_0123456789abcdef sudo --preserve-env=FLOWGRID_TOKEN sh");
});

test("an old sudo gets a command that works, and the reason it is not the first one", () => {
  assert.equal(quickInstallOldSudo(SERVER, TOKEN, all({ name: "x" }), "https"),
    "curl -q -fsSL --proto '=https' --tlsv1.2 https://ci.example/install/runner.sh | sudo env FLOWGRID_TOKEN=fgreg_0123456789abcdef sh -s -- --name x");
  // -E is not offered anywhere.
  for (const command of [quickInstall(SERVER, TOKEN, NO_OPTIONS, "https"), registerCommand(SERVER, TOKEN, NO_OPTIONS, "flowgrid")]) {
    assert.ok(!/sudo -E/.test(command), command);
  }
});

test("without a token the commands show where it goes", () => {
  assert.equal(quickInstall(SERVER, undefined, NO_OPTIONS, "https"),
    "curl -q -fsSL --proto '=https' --tlsv1.2 https://ci.example/install/runner.sh | FLOWGRID_TOKEN=<token> sudo --preserve-env=FLOWGRID_TOKEN sh");
  assert.equal(quickInstall(SERVER, "", all({ labels: "gpu" }), "https"),
    "curl -q -fsSL --proto '=https' --tlsv1.2 https://ci.example/install/runner.sh | FLOWGRID_TOKEN=<token> sudo --preserve-env=FLOWGRID_TOKEN sh -s -- --labels gpu");
  assert.equal(registerCommand(SERVER, undefined, NO_OPTIONS, "flowgrid"),
    "FLOWGRID_TOKEN=<token> sudo --preserve-env=FLOWGRID_TOKEN flowgrid runner register --server https://ci.example");
});

test("the upgrade and removal commands carry no token", () => {
  assert.equal(scriptCommand(SERVER, NO_OPTIONS, "https"),
    "curl -q -fsSL --proto '=https' --tlsv1.2 https://ci.example/install/runner.sh | sudo sh");
  assert.equal(scriptCommand(SERVER, NO_OPTIONS, "https", ["--uninstall"]),
    "curl -q -fsSL --proto '=https' --tlsv1.2 https://ci.example/install/runner.sh | sudo sh -s -- --uninstall");
  assert.equal(scriptCommand(SERVER, all({ caFile: "/ca.pem" }), "https", ["--uninstall", "--purge"]),
    "curl -q -fsSL --proto '=https' --tlsv1.2 --cacert /ca.pem https://ci.example/install/runner.sh | sudo sh -s -- --uninstall --purge");
});

test("step 1 by hand for Debian and Ubuntu, as shown", () => {
  const steps = installSteps("deb", DEB, SERVER, "https", all({ name: "build host" }));
  assert.deepEqual(steps.map((s) => s.title), ["Download the package and the checksums", "Check the download", "Install it"]);
  assert.deepEqual(steps.map((s) => s.code), [
    "curl -q -fsSLO --proto '=https' --tlsv1.2 https://ci.example/install/packages/flowgrid-runner_0.0.0_amd64.deb\n" +
      "curl -q -fsSLO --proto '=https' --tlsv1.2 https://ci.example/install/SHA256SUMS",
    "sha256sum -c --ignore-missing SHA256SUMS",
    "sudo apt install --no-install-recommends ./flowgrid-runner_0.0.0_amd64.deb",
  ]);
});

test("step 1 by hand for RHEL, Rocky, Alma and Fedora, as shown", () => {
  const steps = installSteps("rpm", RPM, SERVER, "https", NO_OPTIONS);
  assert.equal(steps[0].code.split("\n")[0],
    "curl -q -fsSLO --proto '=https' --tlsv1.2 https://ci.example/install/packages/flowgrid-runner-0.0.0-1.x86_64.rpm");
  assert.equal(steps[2].code, "sudo dnf install --setopt=install_weak_deps=False ./flowgrid-runner-0.0.0-1.x86_64.rpm");
});

test("step 1 by hand for the binary archive, as shown", () => {
  // Plain http on loopback: no https-only flags, or curl would refuse.
  const steps = installSteps("tar", TAR, "http://127.0.0.1:8199", "loopback", all({ caFile: "/home/me/ca.pem" }));
  assert.deepEqual(steps.map((s) => s.title), ["Download the package and the checksums", "Check the download", "Unpack it and install the files"]);
  assert.equal(steps[0].code,
    "curl -q -fsSLO --cacert /home/me/ca.pem http://127.0.0.1:8199/install/packages/flowgrid-linux-amd64.tar.gz\n" +
      "curl -q -fsSLO --cacert /home/me/ca.pem http://127.0.0.1:8199/install/SHA256SUMS");
  assert.equal(steps[2].code, [
    "tar -xzf flowgrid-linux-amd64.tar.gz",
    "sudo install -m 0755 flowgrid-linux-amd64/flowgrid /usr/local/bin/flowgrid",
    "sudo install -m 0644 flowgrid-linux-amd64/flowgrid-runner.service /etc/systemd/system/flowgrid-runner.service",
    "sudo systemctl daemon-reload",
  ].join("\n"));
});

test("step 2 registers with the token in the environment, and step 3 starts the service", () => {
  const options = all({ name: "build host", labels: "linux", capacity: "2" });
  assert.deepEqual(registerSteps(SERVER, TOKEN, options, programFor("deb")).map((s) => s.code), [
    "FLOWGRID_TOKEN=fgreg_0123456789abcdef sudo --preserve-env=FLOWGRID_TOKEN flowgrid runner register --server https://ci.example --name 'build host' --labels linux --capacity 2",
  ]);
  // A private CA is copied where the service can read it, and that copy is the one used.
  const withCa = registerSteps("http://127.0.0.1:8199", TOKEN, all({ caFile: "/home/me/ca.pem" }), programFor("tar"));
  assert.deepEqual(withCa.map((s) => s.title), ["Put the CA certificate where the service can read it", "Register with the token"]);
  assert.equal(withCa[0].code, "sudo install -D -m 0644 /home/me/ca.pem /etc/flowgrid/ca.pem");
  // sudo does not search /usr/local/bin on every distribution.
  assert.equal(withCa[1].code,
    "FLOWGRID_TOKEN=fgreg_0123456789abcdef sudo --preserve-env=FLOWGRID_TOKEN /usr/local/bin/flowgrid runner register --server http://127.0.0.1:8199 --ca-file /etc/flowgrid/ca.pem");
  assert.equal(programFor("quick"), "flowgrid");
  assert.deepEqual(serviceSteps().map((s) => s.code), [
    "sudo systemctl enable --now flowgrid-runner",
    "systemctl status flowgrid-runner\njournalctl -u flowgrid-runner -f",
  ]);
  // No token yet: the same command, to be filled in.
  assert.equal(registerSteps(SERVER, undefined, NO_OPTIONS, "flowgrid")[0].code,
    "FLOWGRID_TOKEN=<token> sudo --preserve-env=FLOWGRID_TOKEN flowgrid runner register --server https://ci.example");
});

test("upgrade and removal for each format", () => {
  assert.deepEqual(upgradeSteps("deb", DEB, SERVER, "https", NO_OPTIONS).map((s) => s.code), [
    "curl -q -fsSLO --proto '=https' --tlsv1.2 https://ci.example/install/packages/flowgrid-runner_0.0.0_amd64.deb\n" +
      "curl -q -fsSLO --proto '=https' --tlsv1.2 https://ci.example/install/SHA256SUMS\nsha256sum -c --ignore-missing SHA256SUMS",
    "sudo apt install --no-install-recommends ./flowgrid-runner_0.0.0_amd64.deb",
  ]);
  assert.match(upgradeSteps("tar", TAR, SERVER, "https", NO_OPTIONS)[1].code, /systemctl restart flowgrid-runner/);
  assert.equal(removeSteps("deb").code, "sudo apt remove flowgrid-runner\nsudo apt purge flowgrid-runner");
  assert.equal(removeSteps("rpm").code, "sudo dnf remove flowgrid-runner");
  assert.match(removeSteps("tar").code, /^sudo systemctl disable --now flowgrid-runner\n/);
});

test("the token is never a flag, and every command is valid shell", () => {
  const options = all({ name: "it's \"odd\" $(id) `x`; rm -rf /", labels: "a,b", capacity: "3", caFile: "/tmp/it's ca.pem" });
  const commands = [
    quickInstall(SERVER, TOKEN, options, "https"),
    quickInstall(SERVER, TOKEN, options, "loopback"),
    scriptCommand(SERVER, options, "https"),
    scriptCommand(SERVER, options, "https", ["--uninstall"]),
    quickInstall(SERVER, undefined, options, "https"),
    registerCommand(SERVER, TOKEN, options, "flowgrid"),
    ...["deb", "rpm", "tar"].flatMap((kind) => {
      const f = { deb: DEB, rpm: RPM, tar: TAR }[kind];
      return [
        ...installSteps(kind, f, SERVER, "https", options),
        ...registerSteps(SERVER, TOKEN, options, programFor(kind)),
        ...serviceSteps(),
        ...upgradeSteps(kind, f, SERVER, "https", options),
        removeSteps(kind),
      ].map((s) => s.code);
    }),
  ];
  for (const command of commands) {
    assert.ok(!/--token/.test(command), command);
    // Parses, which a stray quote would not. A placeholder in angle brackets is a redirection to sh.
    execFileSync("sh", ["-n", "-c", command.replaceAll("<token>", "TOKEN")]);
  }
  // A command that carries the token carries it as an environment assignment of sudo, and once.
  for (const command of commands.filter((c) => c.includes(TOKEN))) {
    assert.equal(command.split(TOKEN).length, 2);
    // In the environment of sudo, not in its arguments, where `ps` shows it to everyone.
    assert.match(command, /(^|\| )FLOWGRID_TOKEN=fgreg_0123456789abcdef sudo --preserve-env=FLOWGRID_TOKEN /);
    assert.ok(!/sudo [^|]*fgreg_/.test(command), command);
  }
});

test("a hostile option stays one argument of the command that receives it", () => {
  for (const name of hostile.filter((v) => v && !/[\u0000-\u001f]/.test(v))) {
    const { options, problems } = checkOptions(all({ name }));
    if (problems.name) continue;
    const command = quickInstall(SERVER, TOKEN, options, "https");
    const args = command.slice(command.indexOf(" sh -s -- ") + " sh -s -- ".length);
    // The shell splits what follows `--` into the words the install script would receive.
    const received = execFileSync("sh", ["-c", `set -- ${args}; printf '%s\\n' "$@"`], { encoding: "utf8" });
    assert.equal(received, `--name\n${options.name}\n`, JSON.stringify(name));
  }
});

test("newRunner finds the runner that was not there before the token", () => {
  const runner = (id, status = "offline", revoked = false) => ({ id, name: "r" + id, status, revoked });
  assert.equal(newRunner([1, 2], [runner(1), runner(2)]), undefined);
  assert.equal(newRunner([1, 2], [runner(1), runner(2), runner(3)]).id, 3);
  assert.equal(newRunner([], [runner(1)]).id, 1);
  // A revoked one is not a new connection.
  assert.equal(newRunner([1], [runner(1), runner(2, "revoked", true)]), undefined);
  assert.equal(isOnline(runner(1, "online")), true);
  assert.equal(isOnline(runner(1, "online, paused")), true);
  assert.equal(isOnline(runner(1, "offline")), false);
});

test("formatSize", () => {
  assert.equal(formatSize(900), "900 bytes");
  assert.equal(formatSize(2048), "2.0 KB");
  assert.equal(formatSize(6_600_000), "6.3 MB");
});

test("versions of different lengths are ordered by number, not by text", () => {
  for (const [a, b] of [
    ["0.9.0", "0.10.0"], ["0.10.0", "0.10.1"], ["0.9.0", "0.10.1"], ["1.2", "1.10"], ["2.0.0", "10.0.0"],
    ["1.0", "1.0.1"], ["1.0~rc1", "1.0"], ["0.0.0~git1700000000.abc1234", "0.0.0"],
    ["0.0.0~git99.abc", "0.0.0~git100.abc"], ["0.0.0~git1700000000.abc1234", "0.0.0~git1700000100.abc1234"],
  ]) {
    assert.ok(compareVersions(a, b) < 0, `${a} before ${b}`);
    assert.ok(compareVersions(b, a) > 0, `${b} after ${a}`);
  }
  assert.equal(compareVersions("1.0", "1.0"), 0);
  assert.equal(compareVersions("1.00", "1.0"), 0);
});

test("fileFor shows the newest version, whatever the order of the list", () => {
  const deb = (version, arch = "amd64") => ({ ...DEB, arch, version, name: `flowgrid-runner_${version}_${arch}.deb` });
  const list = [deb("0.9.0"), deb("0.10.1"), deb("0.10.0"), deb("0.9.0", "arm64")];
  for (const order of [list, [...list].reverse(), [list[2], list[0], list[3], list[1]]]) {
    const [tab] = tabsFor(order);
    assert.equal(fileFor(tab, "amd64").version, "0.10.1");
    assert.equal(fileFor(tab, "arm64").version, "0.9.0");
  }
  // A build before its release is older than the release.
  const [tab] = tabsFor([deb("0.1.0"), deb("0.1.0~git1.abc")]);
  assert.equal(fileFor(tab, "amd64").version, "0.1.0");
});
