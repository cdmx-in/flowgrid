// How to get Flowgrid onto a host that does not have it: one line that does it all, or by hand as
// three steps (install, register, run as a service). One component for two places: the dialog that
// shows a new registration token (`token` given), and the panel that is always on the Runners page
// (no token yet: Copy on a command that needs one makes it). The commands come from
// runner_commands.ts, which has the tests.
import { createContext, useCallback, useContext, useEffect, useId, useRef, useState } from "react";
import { api, type Runner } from "./api";
import {
  addLabels, type Arch, checkOptions, fileFor, formatSize, installSteps, isOnline, type Kind, type Manifest, newRunner,
  NO_OPTIONS, type Options, POLL_MS, programFor, quickInstall, ready, registerCommand, registerSteps, removeSteps,
  type Safety, scriptCommand, serverAddress, serviceSteps, type Step, type Tab, tabsFor, TOKEN_HERE, upgradeSteps,
  validLabel, WATCH_MS,
} from "./runner_commands";
import { Alert, labelClass } from "./ui";
import "./runner_install.css";

type Loaded =
  | { state: "loading" }
  | { state: "none" }
  | { state: "failed"; message: string }
  | { state: "ready"; manifest: Manifest };

/** The server's list of packages. No packages is an answer (404), not a failure. */
function useManifest(): Loaded {
  const [loaded, setLoaded] = useState<Loaded>({ state: "loading" });
  useEffect(() => {
    let live = true;
    const done = (next: Loaded) => { if (live) setLoaded(next); };
    fetch("/install/manifest.json")
      .then(async (response): Promise<Loaded> => {
        if (response.status === 404) return { state: "none" };
        if (!response.ok) return { state: "failed", message: `the server answered ${response.status}` };
        return { state: "ready", manifest: (await response.json()) as Manifest };
      })
      .catch((error: Error): Loaded => ({ state: "failed", message: error.message }))
      .then(done);
    return () => { live = false; };
  }, []);
  return loaded;
}

/**
 * Watches the runner list for the runner that the token is for: every 3 s while the page is
 * visible, for 10 minutes. The first look is the baseline, taken as the token appears, so that
 * only a runner that registers afterwards counts.
 */
function useNewRunner(token: string | undefined) {
  const [runner, setRunner] = useState<Runner>();
  const [gaveUp, setGaveUp] = useState(false);
  useEffect(() => {
    if (!token) return;
    setRunner(undefined);
    setGaveUp(false);
    const started = Date.now();
    let known: number[] | undefined;
    let following: number | undefined;
    let timer: ReturnType<typeof setInterval> | undefined;
    const stop = () => { if (timer) clearInterval(timer); timer = undefined; };
    const look = async () => {
      if (document.hidden) return;
      if (Date.now() - started > WATCH_MS) { setGaveUp(true); stop(); return; }
      try {
        const list = await api<Runner[]>("/runners");
        if (!known) { known = list.map((r) => r.id); return; }
        const hit = following === undefined ? newRunner(known, list) : list.find((r) => r.id === following);
        if (!hit) return;
        following = hit.id;
        setRunner(hit);
        if (isOnline(hit)) stop();
      } catch { /* the page's own list shows the error */ }
    };
    look();
    timer = setInterval(look, POLL_MS);
    return stop;
  }, [token]);
  return { runner, gaveUp };
}

/** Puts `text` on the clipboard. A page served over plain http has no clipboard API, so it falls back to a hidden field. */
async function copyText(text: string): Promise<boolean> {
  try {
    if (navigator.clipboard) { await navigator.clipboard.writeText(text); return true; }
  } catch { /* refused: try the old way */ }
  const back = document.activeElement as HTMLElement | null;
  const field = document.createElement("textarea");
  field.value = text;
  field.readOnly = true;
  field.className = "sr";
  document.body.append(field);
  field.select();
  let done = false;
  try { done = document.execCommand("copy"); } catch { /* not allowed either */ }
  field.remove();
  back?.focus();
  return done;
}

type Say = (message: string) => void;

/** What Copy puts on the clipboard for a command: the command itself, or the same with a token made for it. */
const Fill = createContext<(code: string) => string | Promise<string>>((code) => code);
/** True while an option is wrong: the command would leave it out, so it is not to be copied. */
const Invalid = createContext(false);
/** A token lives an hour. An older one than this is not copied again. */
const STALE_MS = 50 * 60 * 1000;

/** A command, wrapped to the width of the block, with its own copy button. `label` is what the button and the announcement name. */
function Code({ code, label, say }: { code: string; label: string; say: Say }) {
  const [copied, setCopied] = useState(false);
  const block = useRef<HTMLElement>(null);
  const fill = useContext(Fill);
  const invalid = useContext(Invalid);
  const copy = async () => {
    // Only wait when there is something to wait for: a browser may refuse a copy that comes late.
    const filled = fill(code);
    const text = typeof filled === "string" ? filled : await filled.catch(() => undefined);
    if (text === undefined) return; // the panel says why
    if (await copyText(text)) {
      setCopied(true);
      say(`Copied ${label}`);
      setTimeout(() => setCopied(false), 2000);
    } else {
      // Nothing could write to the clipboard: select the text, and the person presses Ctrl+C.
      if (block.current) getSelection()?.selectAllChildren(block.current);
      say(`Selected ${label}. Press Ctrl+C to copy`);
    }
  };
  return (
    <div className="ri-code">
      <pre><code ref={block}>{code}</code></pre>
      <button type="button" onClick={copy} disabled={invalid} aria-label={`Copy ${label}`}>{copied ? "Copied" : "Copy"}</button>
    </div>
  );
}

function Blocks({ steps, say, prefix }: { steps: Step[]; say: Say; prefix: string }) {
  return (
    <div className="ri-blocks">
      {steps.map((step, i) => (
        <div key={i}>
          <h5>{step.title}</h5>
          {step.note && <p className="muted">{step.note}</p>}
          <Code code={step.code} label={`${prefix}: ${step.title.toLowerCase()}`} say={say} />
        </div>
      ))}
    </div>
  );
}

const WAYS_OUT = (
  <ol>
    <li>Put a TLS proxy in front of the server and set <code>FLOWGRID_EXTERNAL_URL</code> to its https address, such as <code>https://flowgrid.example.internal</code>. Then restart the server.</li>
    <li>Start the server with <code>--tls-cert</code> and <code>--tls-key</code>, and set <code>FLOWGRID_EXTERNAL_URL</code> to the https address that reaches it.</li>
    <li>Use a private certificate authority: keep https, and pass the runner its certificate with <code>--ca-file</code>. The options below have a field for the file.</li>
  </ol>
);

function Warning({ safety, url, id }: { safety: Safety; url: string; id: string }) {
  if (ready(safety)) return null;
  return (
    <div className="ri-notice is-bad" role="alert" id={id}>
      <h4>{safety === "unset" ? "This server does not know its own address" : "Runners refuse this address"}</h4>
      {safety === "unset" ? (
        <p><code>FLOWGRID_EXTERNAL_URL</code> is not set, so these commands use the address of your browser, <code>{url}</code>. The server will not hand out its install script until it knows the address that runners should use. Runners also refuse plain http on any host but their own loopback address.</p>
      ) : (
        <p>The server is at <code>{url}</code>, which is plain http. A runner sends its credential to the server, so it refuses plain http on any host but its own loopback address. These commands would fail on another machine.</p>
      )}
      <p>Ways out:</p>
      {WAYS_OUT}
    </div>
  );
}

/** `id` is for a field with buttons of its own: inside a <label>, a click on the name would press the first. */
function Field({ label, hint, error, id, children }: { label: string; hint: string; error?: string; id?: string; children: React.ReactNode }) {
  const Box = id ? "div" : "label";
  return (
    <Box className="ri-field">
      {id ? <label htmlFor={id}>{label}</label> : <span>{label}</span>}
      {children}
      <small id={id && `${id}-hint`} className={error ? "is-bad" : undefined}>{error ?? hint}</small>
    </Box>
  );
}

/** Labels as coloured tags: Enter, a comma or a space adds one, Backspace in an empty box takes the last. `value` is the tags joined by commas. */
function Tags({ id, value, onChange, invalid }: { id: string; value: string; onChange: (value: string) => void; invalid: boolean }) {
  const [draft, setDraft] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const tags = value ? value.split(",") : [];
  const add = (text: string) => { onChange(addLabels(value, text)); setDraft(""); };
  const remove = (tag: string) => { onChange(tags.filter((t) => t !== tag).join(",")); input.current?.focus(); };
  return (
    <div className={invalid ? "ri-tags is-bad" : "ri-tags"} onClick={(e) => { if (e.target === e.currentTarget) input.current?.focus(); }}>
      {tags.map((tag) => (
        <span key={tag} className={`tag ${validLabel(tag) ? labelClass(tag) : "bad"}`}>
          {tag}
          <button type="button" aria-label={`Remove label ${tag}`} onClick={() => remove(tag)}>×</button>
        </span>
      ))}
      <input id={id} ref={input} value={draft} autoComplete="off" autoCapitalize="none" spellCheck={false}
        aria-invalid={invalid || undefined} aria-describedby={`${id}-hint`}
        onChange={(e) => { if (/[\s,]/.test(e.target.value)) add(e.target.value); else setDraft(e.target.value); }}
        onKeyDown={(e) => {
          if (e.key === "Enter") { e.preventDefault(); add(draft); }
          else if (e.key === "Backspace" && !draft && tags.length) { e.preventDefault(); remove(tags[tags.length - 1]); }
        }}
        onBlur={() => { if (draft) add(draft); }} />
    </div>
  );
}

function Status({ runner, gaveUp }: { runner?: Runner; gaveUp: boolean }) {
  const online = runner && isOnline(runner);
  return (
    <p className={`ri-status ${online ? "is-ok" : "is-wait"}`} role="status">
      <svg className="ri-icon" viewBox="0 0 24 24" aria-hidden="true">
        {online ? <path d="M5 12.500l4.500 4.500L19 7.500" /> : <circle cx="12" cy="12" r="7" />}
      </svg>
      {online ? <span>Runner <strong>{runner.name}</strong> connected</span>
        : runner ? <span>Runner <strong>{runner.name}</strong> is registered. Waiting for it to start.</span>
          : gaveUp ? <span>Stopped watching after 10 minutes. The list of runners still updates by itself.</span>
            : <span>Waiting for the runner to connect. This updates by itself.</span>}
    </p>
  );
}

const ARCH_LABEL: Record<Arch, string> = { amd64: "amd64 (x86_64)", arm64: "arm64 (aarch64)" };
type TabId = "quick" | Kind;

function Tabs({ tabs, tab, setTab, panel }: { tabs: { id: TabId; label: string }[]; tab: TabId; setTab: (id: TabId) => void; panel: string }) {
  const id = useId();
  const refs = useRef<Record<string, HTMLButtonElement | null>>({});
  const move = (e: React.KeyboardEvent) => {
    const at = tabs.findIndex((t) => t.id === tab);
    const to = e.key === "ArrowRight" ? (at + 1) % tabs.length
      : e.key === "ArrowLeft" ? (at + tabs.length - 1) % tabs.length
        : e.key === "Home" ? 0 : e.key === "End" ? tabs.length - 1 : -1;
    if (to < 0) return;
    e.preventDefault();
    setTab(tabs[to].id);
    refs.current[tabs[to].id]?.focus();
  };
  return (
    <div className="ri-tabs" role="tablist" aria-label="How to install" onKeyDown={move}>
      {tabs.map((t) => (
        <button key={t.id} type="button" role="tab" id={`${id}-${t.id}`} aria-selected={t.id === tab}
          aria-controls={panel} tabIndex={t.id === tab ? 0 : -1}
          ref={(el) => { refs.current[t.id] = el; }} onClick={() => setTab(t.id)}>
          {t.label}
        </button>
      ))}
    </div>
  );
}

/** One of the three numbered steps. */
function Part({ title, children, dim }: { title: string; children: React.ReactNode; dim?: boolean }) {
  return (
    <li className={dim ? "ri-dim" : undefined}>
      <h4>{title}</h4>
      {children}
    </li>
  );
}

function Flow({ manifest, server, token, say, status }: { manifest: Manifest; server?: string; token?: string; say: Say; status?: React.ReactNode }) {
  const ids = useId();
  const tabs = tabsFor(manifest.files);
  const [tab, setTab] = useState<TabId>("quick");
  const [arch, setArch] = useState<Arch>("amd64");
  const [typed, setTyped] = useState<Options>(NO_OPTIONS);
  const { options, problems } = checkOptions(typed);
  const invalid = Object.keys(problems).length > 0;
  const { url, safety } = serverAddress(manifest, server ?? location.origin);
  const go = ready(safety);
  const current: Tab | undefined = tabs.find((t) => t.id === tab);
  const file = current && fileFor(current, current.archs.includes(arch) ? arch : current.archs[0]);
  const bind = (key: keyof Options) => ({
    value: typed[key], onChange: (e: React.ChangeEvent<HTMLInputElement>) => setTyped({ ...typed, [key]: e.target.value }),
    "aria-invalid": problems[key] ? true : undefined,
  });
  const host = (() => { try { return new URL(url).host; } catch { return url; } })();
  const program = programFor(tab);
  const panel = `${ids}-panel`;
  const quick = tab === "quick";
  return (
    <>
      <div className="ri-needs">
        <h4>What the runner host needs</h4>
        <ul>
          <li>Linux on amd64 or arm64, with systemd for the service, and root or <code>sudo</code></li>
          <li>Docker or a compatible runtime, installed and running. The runner runs every step in a container</li>
          <li>Outbound HTTPS to <code>{host}</code>. No inbound port, and nothing connects to the runner</li>
        </ul>
      </div>
      <Warning safety={safety} url={url} id={`${ids}-warning`} />
      <fieldset className="ri-options">
        <legend>Options, all optional</legend>
        <Field label="Name" hint="Shown in the list. Default: the host's name" error={problems.name}>
          <input {...bind("name")} maxLength={80} autoComplete="off" />
        </Field>
        <Field label="Labels" hint="Press Enter or comma after each" error={problems.labels} id={`${ids}-labels`}>
          <Tags id={`${ids}-labels`} value={typed.labels} onChange={(labels) => setTyped((t) => ({ ...t, labels }))} invalid={Boolean(problems.labels)} />
        </Field>
        <Field label="Capacity" hint="Runs at once, 1 to 64. Default 1" error={problems.capacity}>
          <input {...bind("capacity")} type="number" min={1} max={64} step={1} inputMode="numeric" placeholder="1" autoComplete="off"
            onKeyDown={(e) => { if (e.key.length === 1 && !/\d/.test(e.key) && !e.ctrlKey && !e.metaKey) e.preventDefault(); }} />
        </Field>
        <Field label="CA file on the host" hint="Only for a private CA: an absolute path" error={problems.caFile}>
          <input {...bind("caFile")} autoComplete="off" spellCheck={false} placeholder="/etc/ssl/flowgrid-ca.pem" />
        </Field>
      </fieldset>
      {!go && <p className="ri-notready"><strong>Not ready to run.</strong> Fix the address above first: the commands below are shown dimmed.</p>}
      {invalid && <p className="ri-notready" role="status">Fix the marked field to copy the commands.</p>}
      <Invalid.Provider value={invalid}>
      <ol className="ri-flow">
        <Part title={quick ? "Install, register and start" : "Install the runner"} dim={!go}>
          <Tabs tabs={[{ id: "quick", label: "Quick install" }, ...tabs]} tab={tab} setTab={setTab} panel={panel} />
          <div className="ri-tabpanel" role="tabpanel" id={panel} aria-describedby={go ? undefined : `${ids}-warning`}>
            {quick ? (
              <>
                <Code code={quickInstall(url, token, options, safety)} label="the quick install command" say={say} />
                <p className="muted">
                  It downloads the package from this server, checks its SHA-256 against the server's list, installs it, registers the host with the token and starts the service.
                  It checks for Docker and warns if it is missing, and never installs it. Piping a script into a shell means trusting this server and the connection to it: <a href="/install/runner.sh">read the script</a> first, or use the other tabs.
                </p>
              </>
            ) : current && file && (
              <>
                <p className="ri-package">
                  <span>Version <strong>{file.version}</strong>, <code>{file.name}</code>, {formatSize(file.size)}</span>
                  {current.archs.length > 1 && (
                    <span className="ri-arch" role="group" aria-label="CPU architecture of the runner host">
                      {current.archs.map((a) => (
                        <button key={a} type="button" aria-pressed={file.arch === a} onClick={() => setArch(a)}>{ARCH_LABEL[a]}</button>
                      ))}
                    </span>
                  )}
                </p>
                <Blocks steps={installSteps(current.id, file, url, safety, options)} say={say} prefix={current.label} />
              </>
            )}
          </div>
        </Part>
        {!quick && (
          <>
            <Part title="Register this host" dim={!go}>
              <Blocks steps={registerSteps(url, token, options, program)} say={say} prefix="Register" />
            </Part>
            <Part title="Run it as a service" dim={!go}>
              <Blocks steps={serviceSteps()} say={say} prefix="Service" />
            </Part>
          </>
        )}
      </ol>
      </Invalid.Provider>
      {status}
      <details className="ri-more">
        <summary>Upgrade a runner</summary>
        <p className="muted">Install the new version over the old one. The credential in <code>/var/lib/flowgrid-runner</code> stays, and a running service restarts when its current runs have finished. Upgrade the server first: it accepts the current and the previous runner version only.</p>
        <h5>With the script</h5>
        <Code code={scriptCommand(url, options, safety)} label="the upgrade command" say={say} />
        {current && file && (<><h5>By hand</h5><Blocks steps={upgradeSteps(current.id, file, url, safety, options)} say={say} prefix="Upgrade" /></>)}
      </details>
      <details className="ri-more">
        <summary>Remove a runner</summary>
        <p className="muted">Then revoke the runner in the list of runners, so that its credential stops working on the server.</p>
        <h5>With the script</h5>
        <Code code={scriptCommand(url, options, safety, ["--uninstall"])} label="the remove command" say={say} />
        <p className="muted">Add <code>--purge</code> after <code>--uninstall</code> to delete the credential and the settings as well.</p>
        <h5>By hand</h5>
        <Blocks steps={[removeSteps(current?.id ?? "deb")]} say={say} prefix="Remove" />
      </details>
    </>
  );
}

/** The server has no packages, or they could not be listed: the one command that still works, for a host that has the binary. */
function Bare({ loaded, server, token, say }: { loaded: Exclude<Loaded, { state: "loading" } | { state: "ready" }>; server?: string; token?: string; say: Say }) {
  const url = server ?? location.origin;
  const safety = serverAddress(undefined, url).safety;
  const id = useId();
  return (
    <>
      <div className="ri-notice is-warn">
        <h4>{loaded.state === "failed" ? "Could not read the package list" : "This server has no runner packages"}</h4>
        {loaded.state === "failed" ? <p>{loaded.message}. You can still register a host that already has the <code>flowgrid</code> binary.</p> : (
          <p>The server image carries the packages for its own CPU architecture, and a build from source carries none. Put the <code>.deb</code>, <code>.rpm</code> and <code>flowgrid-linux-&lt;arch&gt;.tar.gz</code> files in the directory named by <code>FLOWGRID_PACKAGE_DIR</code> (default <code>/usr/share/flowgrid/packages</code>), or install the <code>flowgrid</code> binary on the runner host yourself and register it:</p>
        )}
      </div>
      <Warning safety={safety} url={url} id={id} />
      <div className={ready(safety) ? undefined : "ri-dim"}>
        <Code code={registerCommand(url, token, NO_OPTIONS, "flowgrid")} label="the register command" say={say} />
      </div>
    </>
  );
}

/**
 * The whole way to a working runner. `server` is the address to use when the server has not been
 * told its own (FLOWGRID_EXTERNAL_URL): the browser's, by default. A configured address always
 * wins, and an unset one is said to be a problem. `token` is the one-time registration token, if
 * the caller made one. Without it, Copy makes one for a shared build runner. Either way it appears
 * only in the commands that are meant to be copied.
 */
export function RunnerInstall({ server, token: given, dedicated }: { server?: string; token?: string; dedicated?: boolean }) {
  const loaded = useManifest();
  const [made, setMade] = useState<{ token: string; at: number }>();
  const [failed, setFailed] = useState("");
  const making = useRef<Promise<string>>(undefined);
  const token = given ?? made?.token;
  const { runner, gaveUp } = useNewRunner(token);
  const make = async () => {
    setFailed("");
    try {
      const { token } = await api<{ token: string }>("/runners/token", { restricted: false, pool: "build" });
      setMade({ token, at: Date.now() });
      return token;
    } catch (error) {
      setFailed((error as Error).message);
      throw error;
    } finally {
      making.current = undefined;
    }
  };
  const fill = (code: string) => {
    const mark = `FLOWGRID_TOKEN=${made?.token ?? TOKEN_HERE}`;
    // A token is spent once its runner is there.
    const good = made && !runner && Date.now() - made.at < STALE_MS;
    const manifest = loaded.state === "ready" ? loaded.manifest : undefined;
    if (given || good || !code.includes(mark) || !ready(serverAddress(manifest, server ?? location.origin).safety)) return code;
    return (making.current ??= make()).then((fresh) => code.replace(mark, `FLOWGRID_TOKEN=${fresh}`));
  };
  const [said, setSaid] = useState("");
  const say = useCallback((message: string) => {
    setSaid(message);
    setTimeout(() => setSaid(""), 3000);
  }, []);
  const status = token && <Status runner={runner} gaveUp={gaveUp} />;
  // A token made by Copy: its status goes under the steps, so that the button does not move away.
  const below = given ? undefined : status;
  return (
    <section className="ri" aria-label="Install and register a runner">
      <p>
        {given
          ? "Single use, valid for one hour, shown once."
          : "Copy makes a registration token and puts it in the command: single use, valid for one hour. It is for a build runner that takes every project. For security checks or a dedicated runner, use New registration token."}
        {dedicated && " This runner is dedicated: it takes no project until you pick its projects in the list of runners."}
      </p>
      {given && status}
      <p className="sr" role="status" aria-live="polite">{said}</p>
      {failed && <Alert>Could not make a token: {failed}</Alert>}
      <Fill.Provider value={fill}>
      {loaded.state === "loading" ? <p className="muted">Looking for the runner packages…</p>
          : loaded.state === "ready" ? <Flow manifest={loaded.manifest} server={server} token={token} say={say} status={below} />
          : <><Bare loaded={loaded} server={server} token={token} say={say} />{below}</>}
      </Fill.Provider>
    </section>
  );
}
