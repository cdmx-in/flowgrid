// The runner's built-in `zscan` and `qa-sephire` steps: start a run on the service, then, unless
// told not to wait, follow it to its end. The address and the key are the runner operator's; only
// the id of the profile or plan comes from the pipeline, and the parser checked its characters.
const { MG_TOOL, MG_URL, MG_KEY, MG_TARGET, MG_WAIT, MG_KIND, MG_FAIL_ON, MG_POLL = "10" } = process.env;
const base = MG_URL.replace(/\/+$/, "");
const id = encodeURIComponent(MG_TARGET);
const sleep = () => new Promise((done) => setTimeout(done, Number(MG_POLL) * 1000));
const say = (text) => console.log(`flowgrid: ${text}`);

async function call(path, init) {
  // A redirect is an error: it would take the key to another address.
  const reply = await fetch(base + path, {
    ...init, redirect: "error", signal: AbortSignal.timeout(30_000),
    headers: { "X-API-Key": MG_KEY, "Content-Type": "application/json" },
  });
  const text = await reply.text();
  if (!reply.ok) throw Object.assign(new Error(`${path}: HTTP ${reply.status} ${text.slice(0, 500)}`), { status: reply.status });
  return JSON.parse(text);
}

/** Asks until the run is over. An outage or a rate limit is waited out, a refusal is not. */
async function follow(read) {
  for (let misses = 0, last = ""; ;) {
    await sleep();
    try {
      const run = await read();
      misses = 0;
      if (run.status !== last) say(`status ${(last = run.status)}`);
      if (["completed", "failed", "cancelled"].includes(run.status)) return run;
    } catch (error) {
      const refused = error.status >= 400 && error.status < 500 && error.status !== 429;
      if (refused || ++misses >= 30) throw error;
      say(`no answer, asking again: ${error.message}`);
    }
  }
}

async function zscan() {
  const code = MG_KIND === "code";
  const scan = await call(`/api/v1/${code ? "code-scan-profiles" : "scan-profiles"}/${id}/execute`, { method: "POST" });
  const scans = code ? "code-scans" : "scans";
  say(`scan started: ${base}/${scans}/${scan.id}`);
  // ZScan answers 201 and leaves a web scan `pending` when it could not queue it.
  if (!code && scan.status === "pending") throw new Error("ZScan made the scan but did not queue it");
  if (MG_WAIT === "false") return true;
  const run = await follow(() => call(`/api/v1/${scans}/${encodeURIComponent(scan.id)}${code ? "" : "/progress"}`));
  const levels = ["critical", "high", "medium", "low"];
  say(levels.map((level) => `${level} ${run[`${level}_count`] ?? 0}`).join(", "));
  if (run.status !== "completed") return false;
  const found = levels.slice(0, levels.indexOf(MG_FAIL_ON) + 1).reduce((sum, level) => sum + (run[`${level}_count`] ?? 0), 0);
  if (found) say(`${found} finding(s) of severity ${MG_FAIL_ON} or higher`);
  return !found;
}

async function qaSephire() {
  const { data } = await call(`/api/test-plans/${id}/execute`, { method: "POST", body: JSON.stringify({ useDefaultConfig: true }) });
  const started = data.execution.id;
  say(`test run started: ${base}/test-plans/${id}/runs/${started}`);
  if (MG_WAIT === "false") return true;
  const run = await follow(async () => {
    const found = (await call(`/api/test-plans/${id}/executions`)).data.find((e) => e.id === started);
    if (!found) throw new Error(`run ${started} is not in the plan's list`);
    return found;
  });
  say(`${run.passedTests} passed, ${run.failedTests} failed, ${run.skippedTests} skipped of ${run.totalTests}`);
  // A plan with no cases also says `completed`: that is not a pass.
  return run.status === "completed" && run.totalTests > 0;
}

(MG_TOOL === "zscan" ? zscan() : qaSephire()).then(
  (passed) => { process.exitCode = passed ? 0 : 1; },
  (error) => { say(error.cause ? `${error.message}: ${error.cause.message}` : error.message); process.exitCode = 1; },
);
