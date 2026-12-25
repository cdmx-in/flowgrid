import assert from "node:assert/strict";
import { test } from "node:test";
import { readFileSync } from "node:fs";
import {
  acknowledgeList, actionLabel, actionTone, ariaSort, canApply, CANCELLED, findingCount, flagLabel, listed, needAck, previewMatches, scanStopped, startLabel, testMode, toggleAllAck, classLabel, clampPage, clearVisible, codeOptions, countBy, csvCell, csvRow, filtered, filterJobs,
  findingCodes, findingGroup, findingLabel, importable, invertVisible, needsToken, nextSort, nextSteps, noFilters, optionsOf,
  pageCount, pageSlice, pageState, pct, planCounts, prune, ranked, rangeLabel, reportName, resumeStep, runnerLabels, sameSet,
  scanPercent, selectionCounts, selectVisible, sortBy, sortFindings, toggle, toggleIn, togglePage, urlProblem, when, whyNot, worst,
} from "../src/jenkins.ts";

const finding = (code, severity = "info", line = null) => ({ code, severity, title: "", explain: "", suggestion: "", line, preview: null });
const job = (id, over = {}) => ({
  id, path: `team/job-${id}`, kind: "freestyle", class: "ready", status: "draft_ready", disabled: false, scm_url: "https://git.example/r",
  labels: [], suggested_labels: [], plugins: [], findings: [], project_id: null, has_draft: true, draft_edited: false,
  placeholder_image: false, ...over,
});

test("finding codes read as sentences", () => {
  assert.equal(findingLabel("unsupported_plugin:foo"), "Unsupported plugin: foo");
  assert.equal(findingLabel("groovy_scripted"), "Groovy scripted");
  assert.equal(findingLabel("node_label:a:b"), "Node label: a:b");
  assert.equal(findingLabel("scm_not_https"), "SCM not HTTPS");
  assert.equal(findingLabel("github_webhook_trigger"), "GitHub webhook trigger");
  assert.equal(findingGroup("credentials_binding:string"), "credentials_binding");
  assert.equal(findingGroup("windows_batch"), "windows_batch");
});

test("the worst finding decides, and comes first", () => {
  const list = [finding("a", "info"), finding("b", "fatal", 4), finding("c", "warn"), finding("d", "fatal", 2)];
  assert.equal(worst(list), "fatal");
  assert.equal(worst([]), null);
  assert.deepEqual(sortFindings(list).map((f) => f.code), ["d", "b", "c", "a"]);
  assert.deepEqual(list.map((f) => f.code), ["a", "b", "c", "d"], "the input is not reordered");
});

test("finding codes are counted once per job, most common first", () => {
  const jobs = [
    job(1, { findings: [finding("x"), finding("x"), finding("y")] }),
    job(2, { findings: [finding("x")] }),
    job(3, { findings: [finding("z")] }),
  ];
  assert.deepEqual(findingCodes(jobs), [{ code: "x", jobs: 2 }, { code: "y", jobs: 1 }, { code: "z", jobs: 1 }]);
});

test("filters combine, and search needs every word", () => {
  const jobs = [
    job(1, { path: "Web/Deploy site", scm_url: "", class: "manual", kind: "scripted_pipeline", findings: [finding("groovy_scripted", "fatal")] }),
    job(2, { path: "web/build", labels: ["linux"], plugins: ["git"], status: "imported" }),
    job(3, { path: "tools/lint", scm_url: "https://git.example/lint", suggested_labels: ["arm"] }),
  ];
  const ids = (f) => filterJobs(jobs, { ...noFilters, ...f }).map((j) => j.id);
  assert.deepEqual(ids({}), [1, 2, 3]);
  assert.deepEqual(ids({ cls: ["manual"] }), [1]);
  assert.deepEqual(ids({ cls: ["manual", "ready"] }), [1, 2, 3], "several values mean any of them");
  assert.deepEqual(ids({ kind: ["freestyle"] }), [2, 3]);
  assert.deepEqual(ids({ status: ["imported"] }), [2]);
  assert.deepEqual(ids({ code: ["groovy_scripted"] }), [1]);
  assert.deepEqual(ids({ code: ["nothing", "groovy_scripted"] }), [1]);
  assert.deepEqual(ids({ search: "WEB" }), [1, 2]);
  assert.deepEqual(ids({ search: "web linux" }), [2]);
  assert.deepEqual(ids({ search: "git" }), [2, 3], "plugin and repository are searched");
  assert.deepEqual(ids({ search: "arm" }), [3]);
  assert.deepEqual(ids({ search: "groovy" }), [1], "so are finding codes");
  assert.deepEqual(ids({ search: "  " }), [1, 2, 3]);
  assert.deepEqual(ids({ cls: ["ready"], search: "web" }), [2]);
  assert.equal(filtered(noFilters), false);
  assert.equal(filtered({ ...noFilters, search: " " }), false);
  assert.equal(filtered({ ...noFilters, kind: ["other"] }), true);
  assert.deepEqual(toggleIn(["a"], "b"), ["a", "b"]);
  assert.deepEqual(toggleIn(["a", "b"], "a"), ["b"]);
});

test("filter options carry the counts of the jobs", () => {
  const jobs = [job(1, { class: "manual", findings: [finding("x")] }), job(2), job(3, { findings: [finding("x"), finding("y")] })];
  assert.deepEqual(countBy(jobs, (j) => j.class), { manual: 1, ready: 2 });
  const opts = optionsOf(classLabel, countBy(jobs, (j) => j.class), { ready: "hint" });
  assert.deepEqual(opts.map((o) => [o.value, o.count]), [["ready", 2], ["ready_with_notes", 0], ["partial", 0], ["manual", 1]]);
  assert.equal(opts[0].description, "hint");
  assert.deepEqual(codeOptions(jobs), [{ value: "x", label: "X", count: 2 }, { value: "y", label: "Y", count: 1 }]);
});

test("jobs sort by a column, and ties keep to the path", () => {
  const jobs = [
    job(1, { path: "b/x", class: "manual", findings: [finding("a"), finding("b")] }),
    job(2, { path: "A/y", class: "ready", kind: "multibranch" }),
    job(3, { path: "a/x", class: "partial", findings: [finding("a")] }),
  ];
  const ids = (key, dir = "asc") => sortBy(jobs, { key, dir }).map((j) => j.id);
  assert.deepEqual(ids("path"), [3, 2, 1], "without regard to case");
  assert.deepEqual(ids("path", "desc"), [1, 2, 3]);
  assert.deepEqual(ids("class"), [2, 3, 1], "by how much converts, not by the alphabet");
  assert.deepEqual(ids("findings", "desc"), [1, 3, 2]);
  assert.deepEqual(ids("kind"), [3, 1, 2], "freestyle, freestyle, multibranch");
  assert.deepEqual(jobs.map((j) => j.id), [1, 2, 3], "the input is not reordered");
});

test("a header click flips its column or starts another", () => {
  const sort = { key: "path", dir: "asc" };
  assert.deepEqual(nextSort(sort, "path"), { key: "path", dir: "desc" });
  assert.deepEqual(nextSort(nextSort(sort, "path"), "path"), { key: "path", dir: "asc" });
  assert.deepEqual(nextSort(sort, "kind"), { key: "kind", dir: "asc" });
  assert.deepEqual(nextSort(sort, "findings"), { key: "findings", dir: "desc" });
  assert.equal(ariaSort(sort, "path"), "ascending");
  assert.equal(ariaSort({ key: "path", dir: "desc" }, "path"), "descending");
  assert.equal(ariaSort(sort, "kind"), "none");
});

test("pages", () => {
  assert.equal(pageCount(0, 25), 1);
  assert.equal(pageCount(25, 25), 1);
  assert.equal(pageCount(26, 25), 2);
  assert.equal(pageCount(312, 25), 13);
  assert.equal(pageCount(5, 0), 5, "a size of nothing is a size of one");
  assert.equal(clampPage(0, 312, 25), 1);
  assert.equal(clampPage(-4, 312, 25), 1);
  assert.equal(clampPage(99, 312, 25), 13);
  assert.equal(clampPage(Number.NaN, 312, 25), 1);
  assert.equal(clampPage(2.9, 312, 25), 2);
  const list = Array.from({ length: 60 }, (_, i) => i);
  assert.deepEqual(pageSlice(list, 1, 25), list.slice(0, 25));
  assert.deepEqual(pageSlice(list, 3, 25), list.slice(50));
  assert.deepEqual(pageSlice(list, 9, 25), list.slice(50), "a page past the end is the last");
  assert.deepEqual(pageSlice([], 1, 25), []);
  assert.equal(rangeLabel(1, 25, 312), "Showing 1 to 25 of 312");
  assert.equal(rangeLabel(13, 25, 312), "Showing 301 to 312 of 312");
  assert.equal(rangeLabel(99, 25, 312), "Showing 301 to 312 of 312");
  assert.equal(rangeLabel(1, 25, 1), "Showing 1 to 1 of 1");
  assert.equal(rangeLabel(1, 25, 0), "Showing 0 of 0");
});

test("the time is a date and a 12-hour clock", () => {
  const at = (s) => when(s, { timeZone: "UTC" });
  assert.equal(at(1797955500), "22 Dec 2026, 4:05 PM");
  assert.equal(at(1797898020), "22 Dec 2026, 12:07 AM");
  assert.equal(at(1797946200), "22 Dec 2026, 1:30 PM");
  assert.equal(when(1797955500, { timeZone: "Asia/Kolkata" }), "22 Dec 2026, 9:35 PM");
  assert.equal(when(null), "Not yet");
  assert.equal(when(0), "Not yet");
  assert.equal(when(Number.NaN), "Not yet");
});

test("only a draftable, unimported, non-manual job can be picked, and the reason is given", () => {
  assert.equal(importable(job(1)), true);
  assert.equal(importable(job(1, { class: "manual" })), false);
  assert.equal(importable(job(1, { has_draft: false })), false);
  assert.equal(importable(job(1, { status: "imported" })), false);
  assert.equal(importable(job(1, { class: "partial" })), true);
  assert.equal(whyNot(job(1, { status: "imported", class: "manual" })), "Already imported");
  assert.equal(whyNot(job(1, { class: "manual" })), "Needs manual work");
  assert.equal(whyNot(job(1, { has_draft: false })), "No draft");
  assert.equal(whyNot(job(1)), "");
});

test("selection helpers touch only what is visible and importable", () => {
  const all = [job(1), job(2), job(3, { class: "manual" }), job(4), job(5, { status: "imported" })];
  const visible = all.slice(0, 4);
  let sel = selectVisible(new Set([5]), visible);
  assert.deepEqual([...sel].sort(), [1, 2, 4, 5], "manual stays out, earlier choices stay");
  sel = toggle(sel, 2);
  assert.deepEqual([...sel].sort(), [1, 4, 5]);
  assert.deepEqual([...toggle(sel, 2)].sort(), [1, 2, 4, 5]);
  sel = invertVisible(sel, visible);
  assert.deepEqual([...sel].sort(), [2, 5], "1 and 4 off, 2 on, 3 never, 5 is not visible");
  sel = clearVisible(sel, visible);
  assert.deepEqual([...sel], [5]);
  assert.deepEqual([...prune(new Set([1, 3, 5, 99]), all)], [1], "gone, manual and imported ids are dropped");
});

test("the page checkbox covers the pickable rows of a page", () => {
  const rows = [job(1), job(2), job(3, { class: "manual" })];
  assert.equal(pageState(new Set(), rows), "none");
  assert.equal(pageState(new Set([1]), rows), "some");
  assert.equal(pageState(new Set([1, 2]), rows), "all", "the manual row does not count");
  assert.equal(pageState(new Set(), [job(3, { class: "manual" })]), "none");
  assert.deepEqual([...togglePage(new Set([9]), rows)].sort(), [1, 2, 9]);
  assert.deepEqual([...togglePage(new Set([1, 2, 9]), rows)], [9], "all picked: they all go, other pages stay");
  assert.deepEqual([...togglePage(new Set([1, 9]), rows)].sort(), [1, 2, 9]);
});

test("counts of a selection", () => {
  const jobs = [
    job(1, { findings: [finding("possible_secret:token", "warn", 3)] }),
    job(2, { scm_url: "", placeholder_image: true }),
    job(3),
  ];
  assert.deepEqual(selectionCounts(jobs, new Set([1, 2])), { selected: 2, withSecrets: 1, withoutSource: 1, needImage: 1 });
  assert.deepEqual(selectionCounts(jobs, new Set()), { selected: 0, withSecrets: 0, withoutSource: 0, needImage: 0 });
});

test("percentages and rankings", () => {
  assert.equal(pct(1, 3), 33);
  assert.equal(pct(2, 3), 67);
  assert.equal(pct(5, 0), 0);
  assert.equal(pct(9, 3), 100);
  assert.deepEqual(ranked({ b: 2, a: 2, c: 5, d: 0 }), [["c", 5], ["a", 2], ["b", 2]]);
  assert.equal(scanPercent({ state: "running", done: 1, total: 4 }), 25);
  assert.equal(scanPercent({ state: "done", done: 0, total: 0 }), 100);
  assert.equal(scanPercent({ state: "running", done: 0, total: 0 }), 0);
});

const item = (job_id, action) => ({
  job_id, path: "p", action, project_name: "p", repo_url: "", labels: [], steps: 1, flags: [], project_id: null, reason: "",
});
const plan = (over = {}) => ({ dry_run: true, plan: "abc", will_create: 2, created: 0, items: [item(1, "create"), item(2, "create"), item(3, "name_taken")], ...over });

test("a plan is counted by action", () => {
  const items = [...plan().items, item(4, "needs_acknowledgement"), item(5, "needs_acknowledgement")];
  assert.deepEqual(planCounts(items), { create: 2, already_imported: 0, name_taken: 1, no_draft: 0, invalid_draft: 0, needs_acknowledgement: 2 });
  assert.equal(actionLabel.already_imported, "Already imported");
  assert.equal(actionLabel.needs_acknowledgement, "Has secret text");
  assert.equal(actionTone.needs_acknowledgement, "warn");
  assert.equal(flagLabel.secret_redacted, "Secret text removed");
});

test("the agreed jobs are those that are both agreed and selected", () => {
  assert.deepEqual(acknowledgeList(new Set([3, 9, 1]), new Set([1, 2, 3])), [1, 3], "9 is not selected, so it is not sent");
  assert.deepEqual(acknowledgeList(new Set(), new Set([1, 2])), []);
  assert.deepEqual(acknowledgeList(new Set([1]), new Set()), []);
});

test("ticking all affects the shown jobs only, and a second tick undoes it", () => {
  const waiting = [item(4, "needs_acknowledgement"), item(5, "needs_acknowledgement")];
  assert.deepEqual([...toggleAllAck(new Set([9]), waiting)].sort(), [4, 5, 9]);
  assert.deepEqual([...toggleAllAck(new Set([4, 9]), waiting)].sort(), [4, 5, 9], "one ticked: the rest are ticked");
  assert.deepEqual([...toggleAllAck(new Set([4, 5, 9]), waiting)], [9], "all ticked: they go, others stay");
  assert.deepEqual(needAck([...waiting, item(1, "create")]).map((i) => i.job_id), [4, 5]);
});

test("apply is allowed for the exact selection and agreements that were previewed", () => {
  const sel = new Set([2, 1, 3]);
  const preview = { plan: plan(), ids: [1, 2, 3], ack: [] };
  assert.equal(canApply(preview, sel), true);
  assert.equal(canApply(undefined, sel), false);
  assert.equal(canApply(preview, new Set([1, 2])), false, "one fewer");
  assert.equal(canApply(preview, new Set([1, 2, 4])), false, "one different");
  const none = { plan: plan({ items: [item(3, "name_taken"), item(4, "needs_acknowledgement")] }), ids: [1, 2, 3], ack: [] };
  assert.equal(canApply(none, sel), false, "nothing would be created");
  assert.equal(canApply({ plan: plan({ dry_run: false }), ids: [1, 2, 3], ack: [] }, sel), false, "a plan already applied");
  // Jobs that wait for an agreement are listed, not created: the rest may still be applied.
  const mixed = { plan: plan({ items: [item(1, "create"), item(2, "needs_acknowledgement")] }), ids: [1, 2, 3], ack: [] };
  assert.equal(canApply(mixed, sel), true);
  // An agreement given after the preview makes it stale, and so does taking one back.
  assert.equal(canApply(mixed, sel, new Set([2])), false);
  assert.equal(previewMatches(mixed, sel, new Set([2])), false);
  const agreed = { ...mixed, ack: [2] };
  assert.equal(canApply(agreed, sel, new Set([2])), true);
  assert.equal(canApply(agreed, sel, new Set()), false);
  assert.equal(canApply(agreed, sel, new Set([2, 9])), true, "an agreement for a job that is not selected is not sent, so it changes nothing");
  assert.equal(sameSet([1, 2], [2, 1]), true);
  assert.equal(sameSet([1, 1], [1, 2]), false);
});

test("a stopped scan says what happened", () => {
  assert.equal(scanStopped({ error: CANCELLED }), "The scan was cancelled by an admin.");
  assert.equal(scanStopped({ error: "Jenkins refused the user name or token (401)" }), "The scan failed: Jenkins refused the user name or token (401)");
  assert.equal(scanStopped({ error: "" }), "The scan failed: no reason was given");
  assert.equal(startLabel(null), "Start the scan");
  assert.equal(startLabel({ state: "running", error: "" }), "Start the scan");
  assert.equal(startLabel({ state: "failed", error: CANCELLED }), "Scan again");
  assert.equal(startLabel({ state: "failed", error: "x" }), "Retry the scan");
  assert.equal(startLabel({ state: "done", error: "" }), "Scan again");
});

test("plain http is tested only once it is saved", () => {
  assert.equal(testMode("http://jenkins.example", false), "save-and-test");
  assert.equal(testMode("http://jenkins.example", true), "test");
  assert.equal(testMode("https://jenkins.example", false), "test");
  assert.equal(testMode("https://jenkins.example", true), "test");
  assert.equal(testMode("", false), "test");
});

test("the 'more findings' marker is not counted, and comes last", () => {
  const more = finding("more_findings", "info");
  const list = [more, finding("a", "info"), finding("b", "fatal"), finding("c", "warn")];
  assert.deepEqual(sortFindings(list).map((f) => f.code), ["b", "c", "a", "more_findings"]);
  assert.deepEqual(listed(list).map((f) => f.code), ["a", "b", "c"]);
  assert.equal(findingCount(list), "3+ findings");
  assert.equal(findingCount(listed(list)), "3 findings");
  assert.equal(findingCount([finding("a")]), "1 finding");
  assert.equal(findingLabel("more_findings"), "More findings");
  assert.equal(findingLabel("jenkins_variable"), "Jenkins variable");
  const jobs = [job(1, { findings: [more, finding("a"), finding("b")] }), job(2, { findings: [finding("a"), finding("b"), finding("c")] })];
  assert.deepEqual(sortBy(jobs, { key: "findings", dir: "desc" }).map((j) => j.id), [2, 1], "the marker does not make a job look worse");
});

test("csv cells are quoted, and never read as a formula", () => {
  assert.equal(csvCell("plain"), "plain");
  assert.equal(csvCell('a "b", c'), '"a ""b"", c"');
  assert.equal(csvCell("line\nbreak"), '"line\nbreak"');
  assert.equal(csvCell("=HYPERLINK(1)"), "'=HYPERLINK(1)");
  assert.equal(csvCell("-1+1"), "'-1+1");
  assert.equal(csvCell("@sum"), "'@sum");
  assert.equal(csvCell(7), "7");
  assert.equal(csvRow(["a", "b,c", 3]), 'a,"b,c",3');
});

test("report file names are safe", () => {
  assert.equal(reportName("Our Jenkins (prod)", "markdown"), "our-jenkins-prod-migration.md");
  assert.equal(reportName("../../etc/passwd", "csv"), "etc-passwd-migration.csv");
  assert.equal(reportName("!!!", "csv"), "jenkins-migration.csv");
  assert.ok(reportName("x".repeat(300), "csv").length < 60);
});

test("runner labels come from imported jobs only", () => {
  const jobs = [job(1, { project_id: 4, suggested_labels: ["linux", "gpu"] }), job(2, { suggested_labels: ["arm"] }), job(3, { project_id: 5, suggested_labels: ["linux"] })];
  assert.deepEqual(runnerLabels(jobs), ["gpu", "linux"]);
  assert.ok(nextSteps(["gpu", "linux"])[0].text.includes("gpu, linux"));
  assert.ok(nextSteps([])[0].text.includes("Register a runner"));
  assert.ok(nextSteps([]).some((s) => s.text.includes("never shows")));
});

test("what a saved connection needs", () => {
  assert.equal(needsToken({ has_token: false }, ""), true);
  assert.equal(needsToken({ has_token: false }, "t"), false);
  assert.equal(needsToken({ has_token: true }, ""), false);
  const done = { state: "done", phase: "", done: 3, total: 3, requests: 9, error: "", started_at: 1, finished_at: 2 };
  assert.equal(resumeStep({ scan: done, jobs: 3 }), 2);
  assert.equal(resumeStep({ scan: done, jobs: 0 }), 1);
  assert.equal(resumeStep({ scan: null, jobs: 0 }), 1);
  assert.equal(resumeStep({ scan: { ...done, state: "failed" }, jobs: 3 }), 1);
});

test("https is required and plain http is named", () => {
  assert.equal(urlProblem("https://jenkins.example"), "");
  assert.equal(urlProblem(" https://jenkins.example:8443/ci "), "");
  assert.equal(urlProblem("http://jenkins.example"), "plain");
  assert.equal(urlProblem("HTTP://x"), "plain");
  for (const bad of ["", "https://", "ftp://x", "jenkins.example", "https://user@host", "file:///etc"]) assert.equal(urlProblem(bad), "invalid", bad);
});

test("the Jenkins pages use no native dropdown, no browser dialog, no inline style", () => {
  const files = ["jenkins-page.tsx", "jenkins.ts", "jenkins.css", "migrate-select.tsx", "migrate-dialog.tsx"];
  const forbidden = [
    [/<select/, "<select"], [/<option/, "<option"], [/(^|[^A-Za-z])confirm\(/, "confirm("], [/(^|[^A-Za-z])alert\(/, "alert("],
    [/(^|[^A-Za-z])prompt\(/, "prompt("], [/\bstyle="/, 'style="'], [/text-transform:\s*uppercase/, "text-transform: uppercase"],
    [/dangerouslySetInnerHTML/, "dangerouslySetInnerHTML"], [/innerHTML/, "innerHTML"], [/type="radio"/, 'type="radio"'],
  ];
  for (const file of files) {
    const text = readFileSync(new URL(`../src/${file}`, import.meta.url), "utf8");
    for (const [pattern, name] of forbidden) assert.ok(!pattern.test(text), `${file} contains ${name}`);
  }
});

