// Asking the AI assistant about a run, and showing what it said. The answer is text from a model
// that read untrusted logs: it is drawn as React text, never as markup, links or images.
import { useState } from "react";
import { api, type Explanation } from "./api";
import { Icon } from "./icons";
import { Alert, useAction } from "./ui";

function Answer({ got }: { got: Explanation }) {
  if (got.known) return <p>{got.known}</p>;
  return (
    <>
      {got.answer.map((p, i) => (p.quote
        ? <blockquote key={i}><code>{p.text}</code></blockquote>
        : <p key={i}>{p.text}</p>))}
      {got.cut && <p className="muted">The answer was cut off at the model's length limit.</p>}
      <p className="muted explain-by">
        Answered by {got.model}. It can be wrong.{" "}
        {got.redactions > 0 && `Hidden before sending: ${got.redactions}.`}
      </p>
      <details>
        <summary>What was sent</summary>
        <pre className="code" tabIndex={0} aria-label="What was sent to the model">{got.sent}</pre>
      </details>
    </>
  );
}

/** The button, and under it the answer once asked. Nothing is sent until it is pressed. */
export function Explain({ runId, about, label }: { runId: number; about: "failure"; label: string }) {
  const action = useAction();
  const [got, setGot] = useState<Explanation>();
  return (
    <div className="explain">
      <button type="button" disabled={action.busy} onClick={() => action.run(async () => {
        setGot(await api<Explanation>(`/runs/${runId}/explain`, { about }));
      })}>
        <Icon name="sparkle" />{action.busy ? "Asking…" : got ? "Ask again" : label}
      </button>
      <Alert>{action.error}</Alert>
      <div aria-live="polite">{got && <div className="card explain-answer"><Answer got={got} /></div>}</div>
    </div>
  );
}
