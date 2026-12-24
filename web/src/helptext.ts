// Text of the help page that a test compares with the README, so that the two cannot drift.

/** The pipeline file example of docs/GETTING_STARTED.md, word for word. */
export const PIPELINE_EXAMPLE = `# .flowgrid.yml
clone: { depth: 0 }        # optional. Default 1, shallow. 0 is the full history
cache: [.cargo-home]       # optional. Kept for the next run of the same branch, tag or PR
steps:                     # in order, each in its own container, stopping at the first failure
  - name: test
    image: rust:1-slim     # pin by digest in real use. Needs /bin/sh
    run: CARGO_HOME=$PWD/.cargo-home cargo test --locked
    timeout: 30m           # optional: s, m or h, at most the server's --max-step-timeout (1h)
    artifacts: [target/nextest, "*.log"]   # optional: files to download from the run
`;

/** What a queued run says it waits for, and what to do about it. The words are the server's own
 *  (`why_waiting` in `src/server/queue.rs`), so that what the run page says can be looked up here. */
export const WAITING: [string, string][] = [
  ["no runner is registered", "Nobody has registered a runner yet. An administrator does that under Runners."],
  ["no runner serves this project", "Every runner is dedicated to other projects. An administrator can give one of them this project, or register another runner."],
  ["no runner is online", "Runners exist, but none has been heard from in the last minute. Check that the runner service is running on its machine."],
  ["no online runner has every label: …", "The project asks for runner labels (for example arm64) that no online runner has. Either start a runner with all of them, or remove a label from the project."],
  ["every matching runner is paused", "An administrator paused them. Resume one on the Runners page."],
  ["every matching runner is busy", "Nothing is wrong: the run starts as soon as a runner has a free place."],
];
