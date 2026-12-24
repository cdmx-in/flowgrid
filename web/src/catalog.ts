// The built-in steps (`uses:`) as the forms offer them. The server checks what is given (src/pipeline.rs).

/** `on_failure:` of any step. "stop" is what a step does when nothing is written. */
export const ON_FAILURE = [
  { value: "stop", label: "Stop the run" },
  { value: "continue", label: "Continue, run still fails" },
  { value: "ignore", label: "Ignore the failure" },
];
/** What a step that does not stop the run says about itself, else "". */
export const failureChip = (on?: string) => (on === "continue" ? "Continues on failure" : on === "ignore" ? "Failure ignored" : "");

/**
 * One key of `with:`. `wrong`: what the dialog says under a field the browser does not take. `options`: value and label. `multiple`: the value is the chosen ones, comma separated.
 * `yesNo`: a checkbox, "true" or "false"; `yesNo` is what it is when not given, and that is not written.
 */
export interface Input {
  key: string; label: string; required?: boolean; placeholder?: string; hint?: string;
  type?: "url"; pattern?: string; wrong?: string; options?: [string, string][]; multiple?: boolean; area?: boolean; yesNo?: boolean;
}
export type Stage = "QA" | "Security" | "Notify";
/** `about` is one line for the list of types. `note` is what the form says besides. */
export interface StepType { uses: string; name: string; stage: Stage; icon: string; about: string; note?: string; inputs: Input[]; headers?: boolean }

export const STAGES: Stage[] = ["QA", "Security", "Notify"];

// ZScan and QA Sephire: the runner starts a run on the service (src/runner/trigger.js).
const ID = "[A-Za-z0-9\\-]{1,64}";
const WAIT: Input = { key: "wait", label: "Wait for the result", yesNo: true, hint: "When not waiting, the step passes as soon as the run has started." };

export const TYPES: StepType[] = [
  { uses: "api-test", name: "API tests", stage: "QA", icon: "plug", about: "Runs a Postman collection with Newman.", inputs: [
    { key: "collection", label: "Collection", required: true, placeholder: "tests/api.postman_collection.json", hint: "A Postman collection in the repository." },
    { key: "environment", label: "Environment", placeholder: "tests/staging.postman_environment.json" },
  ] },
  { uses: "browser-test", name: "Browser tests", stage: "QA", icon: "monitor", about: "Runs npm ci, then npx playwright test.", inputs: [
    { key: "version", label: "Playwright version", required: true, placeholder: "1.56.1", pattern: "\\d+\\.\\d+\\.\\d+", wrong: "Enter a version, such as 1.56.1.", hint: "The version the project depends on." },
    { key: "directory", label: "Directory", placeholder: "." },
  ] },
  { uses: "qa-sephire", name: "QA Sephire test plan", stage: "QA", icon: "check_circle", about: "Runs a test plan in QA Sephire.",
    note: "The address and API key are set on the runner host, not here: FLOWGRID_QASEPHIRE_URL and FLOWGRID_QASEPHIRE_KEY. The plan runs with its saved settings, so it needs a default agent there.", inputs: [
      { key: "plan", label: "Test plan id", required: true, pattern: ID, wrong: "Enter an id: letters, digits and hyphens." },
      WAIT,
    ] },
  { uses: "secret-scan", name: "Secret scan", stage: "Security", icon: "key", about: "Looks for committed secrets with Gitleaks. Nothing to set.", inputs: [] },
  { uses: "dependency-scan", name: "Dependency scan", stage: "Security", icon: "shield_alert", about: "Looks for known vulnerabilities in dependencies with Trivy.", inputs: [
    { key: "severity", label: "Severity", multiple: true, placeholder: "High and critical", options: [["UNKNOWN", "Unknown"], ["LOW", "Low"], ["MEDIUM", "Medium"], ["HIGH", "High"], ["CRITICAL", "Critical"]] },
  ] },
  { uses: "code-scan", name: "Code scan", stage: "Security", icon: "shield_check", about: "Scans the code with Semgrep.", inputs: [
    { key: "ruleset", label: "Ruleset", placeholder: "p/default", hint: "A registry ruleset (p/name) or a file in the repository." },
  ] },
  { uses: "zscan", name: "ZScan", stage: "Security", icon: "search", about: "Runs a scan profile in ZScan.",
    note: "The address and API key are set on the runner host, not here: FLOWGRID_ZSCAN_URL and FLOWGRID_ZSCAN_KEY.", inputs: [
      { key: "profile", label: "Scan profile id", required: true, pattern: ID, wrong: "Enter an id: letters, digits and hyphens." },
      { key: "kind", label: "Kind of scan", placeholder: "Web app scan", options: [["web", "Web app scan"], ["code", "Code scan"]] },
      { key: "fail_on", label: "Fail the step at", placeholder: "High", options: [["critical", "Critical"], ["high", "High"], ["medium", "Medium"], ["low", "Low"], ["none", "Never for findings"]] },
      WAIT,
    ] },
  { uses: "webhook", name: "Webhook", stage: "Notify", icon: "link", headers: true,
    about: "Sends an HTTP request. After a failed step it runs only where that step continues or ignores its failure.", inputs: [
      { key: "url", label: "URL", required: true, type: "url", pattern: "https?://.+", wrong: "Enter an http or https address.", placeholder: "https://hooks.example.com/x" },
      { key: "method", label: "Method", placeholder: "POST", options: ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD"].map((m) => [m, m]) },
      { key: "expect", label: "Expected status", pattern: "\\d{3}", wrong: "Three digits, such as 204.", placeholder: "Any 2xx" },
      { key: "body", label: "Body", area: true },
    ] },
];

export const typeOf = (uses: string) => TYPES.find((t) => t.uses === uses);
