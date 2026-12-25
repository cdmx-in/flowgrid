// Help: what the words mean, what each role can do, the pipeline file, and the usual problems.
// Written for a person who has just been given a login, not for the person who installed Flowgrid.
import { useState } from "react";
import { ACTIONS, allows, ROLES, roleName, summary } from "./roles";
import { PIPELINE_EXAMPLE, WAITING } from "./helptext";
import { Link, Title } from "./ui";
import { Section } from "./userui";

const toc = [
  ["started", "Getting started"], ["roles", "What each role can do"], ["pipeline", "The pipeline file"],
  ["problems", "Common problems"], ["keys", "Keyboard"], ["more", "More"],
] as const;

/** The path a request takes, as boxes: nothing connects to a runner, runners call the server. */
function Diagram() {
  const parts = [
    ["Your repository", "holds the code and, for GitHub projects, the pipeline file"],
    ["Project", "is how Flowgrid knows the repository"],
    ["Run", "is one build of one commit, or one you start by hand"],
    ["Runner", "is a machine that asks the server for work"],
    ["Steps", "run one after another, each in its own container"],
  ];
  return (
    <figure className="flow">
      <ol>
        {parts.map(([name, text], i) => (
          <li key={name}>
            <span className="flow-n" aria-hidden="true">{i + 1}</span>
            <b>{name}</b>
            <span>{text}</span>
          </li>
        ))}
      </ol>
      <figcaption className="muted">In this order. The runner calls the server, never the other way round, so a runner can sit behind a firewall.</figcaption>
    </figure>
  );
}

function CopyExample() {
  const [done, setDone] = useState(false);
  // Only a secure page has a clipboard. Elsewhere the text is selected by hand.
  if (!navigator.clipboard) return null;
  return (
    <button type="button" onClick={() => navigator.clipboard.writeText(PIPELINE_EXAMPLE).then(() => setDone(true))}>
      {done ? "Copied" : "Copy the example"}
    </button>
  );
}

function Roles() {
  return (
    <ul className="cards roles">
      {ROLES.map((role) => (
        <li key={role} className="ucard">
          <h3><span className="badge">{roleName[role]}</span></h3>
          <p>{summary[role]}</p>
          <ul className="can">
            {ACTIONS.map((a) => {
              const yes = allows(role, a);
              return (
                <li key={a.id} className={yes ? "yes" : "no"}>
                  <svg className="icon" viewBox="0 0 24 24" aria-hidden="true"><path d={yes ? "m5 12.5 4.5 4.5L19 7.500" : "M6 6l12 12M18 6 6 18"} /></svg>
                  <span className="sr">{yes ? "Can " : "Cannot "}</span>{a.label}
                </li>
              );
            })}
          </ul>
        </li>
      ))}
    </ul>
  );
}

export function Help() {
  return (
    <div className="up help">
      <Title>Help</Title>
      <nav className="tabs utabs" aria-label="On this page">
        {toc.map(([id, label]) => <a key={id} href={`#${id}`}>{label}</a>)}
      </nav>

      <Section id="started" title="Getting started">
        <p>Flowgrid builds your code when it changes, and when you ask. Five words are enough to read every page:</p>
        <Diagram />
        <dl className="kv ucard">
          <dt>Project</dt><dd>A repository Flowgrid builds. It has a name, the runner labels it needs, and a pipeline. You see only the projects you were added to.</dd>
          <dt>Pipeline</dt><dd>The list of steps to run, in a short file named <code>.flowgrid.yml</code>. A project connected through GitHub keeps it in the repository. A project added by a web address keeps it in Flowgrid, where a maintainer edits it.</dd>
          <dt>Run</dt><dd>One execution of the pipeline for one commit. It is <b>queued</b> until a runner takes it, <b>running</b> while its steps run, and ends as succeeded, failed, timed out, cancelled or lost. A run of a pull request from a fork is <b>skipped</b>: nothing is executed.</dd>
          <dt>Runner</dt><dd>A machine, set up by an administrator, that fetches queued runs from the server and runs them. It needs the labels the project asks for.</dd>
          <dt>Step</dt><dd>One container with an image and a script. Steps run in order and stop at the first failure. Every run begins with a <code>checkout</code> step that fetches the code.</dd>
        </dl>
        <p>Your <Link to="/">home page</Link> shows what needs attention first. To run something yourself, open a project and press <b>Run now</b> (operators and above).</p>
      </Section>

      <Section id="roles" title="What each role can do">
        <p>A role is given per project by an administrator. Each includes the one before it. Administrators can do everything, everywhere. <Link to="/account#access">Your access</Link> lists yours.</p>
        <Roles />
      </Section>

      <Section id="pipeline" title="The pipeline file" aside={<CopyExample />}>
        <p>A pipeline is a short YAML file. This example runs one step in a Rust container:</p>
        <pre className="ucard code" tabIndex={0} aria-label="Pipeline file example"><code>{PIPELINE_EXAMPLE}</code></pre>
        <ul className="bullets">
          <li>Steps run in order, each in its own container, and the run stops at the first one that fails.</li>
          <li><code>image</code> needs <code>/bin/sh</code>. In real use, pin the image by digest.</li>
          <li><code>timeout</code> is optional, in <code>s</code>, <code>m</code> or <code>h</code>, and at most the server&rsquo;s limit (1 hour by default).</li>
          <li>Unknown keys, anchors, aliases, tags and files over 64 KiB are refused, with the line. <code>flowgrid lint</code> says the same before you push.</li>
          <li><code>when</code> limits a step to branches, tags, triggers or changed paths, such as <code>when: {"{ branch: main, paths: src/** }"}</code>. All that it names must hold. A step left out says why on the run&rsquo;s page.</li>
          <li>A commit message with <code>[skip ci]</code> or <code>[ci skip]</code> builds nothing: the run is listed as skipped, and no status is sent to GitHub or Bitbucket.</li>
          <li>Every step sees <code>CI=true</code>, <code>FLOWGRID_COMMIT</code>, <code>FLOWGRID_RUN_NUMBER</code>, <code>FLOWGRID_RUN_URL</code>, and by trigger <code>FLOWGRID_BRANCH</code> (branches and pull requests), <code>FLOWGRID_TAG</code> or <code>FLOWGRID_PR_NUMBER</code>. They are values, not text pasted into your script.</li>
        </ul>
      </Section>

      <Section id="problems" title="Common problems">
        <details className="ucard">
          <summary>My run is stuck in <i>queued</i></summary>
          <p>The run page says what it waits for, after <q>Waiting:</q>. So does your home page. What the words mean:</p>
          <dl className="kv">
            {WAITING.map(([words, what]) => <div key={words}><dt><code>{words}</code></dt><dd>{what}</dd></div>)}
          </dl>
          <p>Only an administrator can change runners. Tell them the project and the words you see.</p>
        </details>
        <details className="ucard">
          <summary>My run failed at checkout</summary>
          <p>Open the run and the <b>checkout</b> step: it holds the message from <code>git</code> itself. The usual causes:</p>
          <ul className="bullets">
            <li>The address of the repository is wrong, or the repository is private and the project has no access to it.</li>
            <li>The runner cannot reach the host that has the code (a firewall, or a proxy the runner was not told about).</li>
            <li>The commit is not in the shallow copy. A checkout takes only the newest commit unless the pipeline says <code>clone: {"{ depth: 0 }"}</code> for the full history.</li>
          </ul>
        </details>
        <details className="ucard">
          <summary>I cannot see a project</summary>
          <p>You only see projects you were added to. A project you may not see looks the same as one that does not exist. Ask an administrator to add you, then reload the page.</p>
        </details>
        <details className="ucard">
          <summary>There is no <i>Run now</i> button</summary>
          <p>Starting a run needs the operator role or above. And a project connected through GitHub runs when someone pushes, opens a pull request or tags, and has no button.</p>
        </details>
      </Section>

      <Section id="keys" title="Keyboard">
        <p>Flowgrid has no keyboard shortcuts of its own. Everything works with <kbd>Tab</kbd>, <kbd>Shift</kbd>+<kbd>Tab</kbd>, <kbd>Enter</kbd> and <kbd>Space</kbd>, and the first <kbd>Tab</kbd> on a page offers <b>Skip to content</b>. One place behaves differently:</p>
        <ul className="bullets">
          <li>In the pipeline editor, <kbd>Tab</kbd> types two spaces and <kbd>Enter</kbd> keeps the indentation of the line above. <kbd>Esc</kbd>, then <kbd>Tab</kbd>, leaves the editor.</li>
        </ul>
      </Section>

      <Section id="more" title="More">
        <ul className="bullets">
          <li><Link to="/help/api">API reference</Link>, for scripts and tools.</li>
          <li><Link to="/account">Your account</Link>: password, sessions, preferences.</li>
        </ul>
      </Section>
    </div>
  );
}
