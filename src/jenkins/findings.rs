//! What the analysis found out about a job, as coded findings: a stable code, a severity, and
//! plain words for the explanation and for the Flowgrid alternative. The words live here and
//! nowhere else: the web page, the CLI and the reports all print what this file says.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    /// Worth knowing, nothing to do.
    Info,
    /// The draft covers the job, but check this.
    Warn,
    /// The draft leaves something out that the job needs.
    Blocker,
    /// No faithful draft exists.
    Fatal,
}

impl Severity {
    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Info => "info",
            Severity::Warn => "warn",
            Severity::Blocker => "blocker",
            Severity::Fatal => "fatal",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "info" => Severity::Info,
            "warn" => Severity::Warn,
            "blocker" => Severity::Blocker,
            "fatal" => Severity::Fatal,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Class {
    Ready,
    ReadyWithNotes,
    Partial,
    Manual,
}

impl Class {
    pub fn as_str(self) -> &'static str {
        match self {
            Class::Ready => "ready",
            Class::ReadyWithNotes => "ready_with_notes",
            Class::Partial => "partial",
            Class::Manual => "manual",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "ready" => Class::Ready,
            "ready_with_notes" => Class::ReadyWithNotes,
            "partial" => Class::Partial,
            "manual" => Class::Manual,
            _ => return None,
        })
    }

    pub fn label(self) -> &'static str {
        match self {
            Class::Ready => "Ready",
            Class::ReadyWithNotes => "Ready with notes",
            Class::Partial => "Partial",
            Class::Manual => "Manual",
        }
    }
}

/// The worst finding decides.
pub fn classify(findings: &[Finding]) -> Class {
    match findings.iter().map(|f| f.severity).max() {
        None | Some(Severity::Info) => Class::Ready,
        Some(Severity::Warn) => Class::ReadyWithNotes,
        Some(Severity::Blocker) => Class::Partial,
        Some(Severity::Fatal) => Class::Manual,
    }
}

/// `name` or `name:argument`, with free text for the person reading it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub code: String,
    pub severity: Severity,
    /// A line of the draft when there is one, else of the script. Only for `possible_secret`
    /// and for problems in a script.
    pub line: Option<u32>,
    /// Masked, four characters at most.
    pub preview: Option<String>,
    pub detail: String,
}

impl Finding {
    pub fn new(code: impl Into<String>, severity: Severity, detail: impl Into<String>) -> Self {
        Finding {
            code: code.into(),
            severity,
            line: None,
            preview: None,
            // Text of a job that a finding quotes, the options of a docker agent among it, may
            // hold a secret: a finding is stored, shown and written to a report.
            detail: clean(&super::scan::redact(&detail.into())),
        }
    }

    pub fn at(mut self, line: u32) -> Self {
        self.line = Some(line);
        self
    }

    pub fn name(&self) -> &str {
        self.code.split_once(':').map_or(&self.code, |(n, _)| n)
    }

    pub fn arg(&self) -> &str {
        self.code.split_once(':').map_or("", |(_, a)| a)
    }
}

/// The branch a job builds. A manual run in Flowgrid clones the default branch, which is
/// usually `main` or `master`; any other name is something to check.
pub fn branch_finding(name: &str) -> Finding {
    let usual = matches!(name, "main" | "master" | "HEAD");
    let severity = if usual {
        Severity::Info
    } else {
        Severity::Warn
    };
    Finding::new("scm_branch", severity, format!("the branch {name}"))
}

/// One line, no control characters, bounded: it came from a Jenkins server.
pub fn clean(text: &str) -> String {
    let one: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(300)
        .collect();
    one.trim().to_owned()
}

#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct View {
    pub code: String,
    pub severity: Severity,
    pub title: String,
    pub explain: String,
    pub suggestion: String,
    pub line: Option<u32>,
    pub preview: Option<String>,
}

/// Every code that has words. A test keeps this list, the words and the golden samples in step.
#[cfg(test)]
pub const CODES: &[&str] = &[
    "config_unreadable",
    "disabled_job",
    "matrix_job",
    "unsupported_job_type",
    "groovy_scripted",
    "groovy_unreadable",
    "groovy_code",
    "shared_library",
    "jenkinsfile_in_repository",
    "multibranch_discovery",
    "unsupported_plugin",
    "unsupported_builder",
    "unsupported_wrapper",
    "unsupported_step",
    "unsupported_directive",
    "unsupported_agent",
    "unsupported_trigger",
    "windows_batch",
    "credentials_binding",
    "scm_credentials",
    "scm_not_https",
    "scm_unsupported",
    "scm_missing",
    "scm_multiple",
    "scm_branch",
    "scm_extension",
    "scm_poll_builtin",
    "github_webhook_trigger",
    "cron_trigger_not_supported_yet",
    "upstream_trigger",
    "downstream_trigger",
    "parameters_not_supported_yet",
    "post_actions",
    "parallel_stages",
    "input_step",
    "when_condition",
    "artifacts_not_supported_yet",
    "test_reports_not_supported",
    "notification_step",
    "retry_not_supported_yet",
    "dropped_step",
    "checkout_step",
    "options_unmapped",
    "tools_block",
    "node_label",
    "node_label_expression",
    "timeout_mapped",
    "timeout_exceeds_limit",
    "jenkins_variable",
    "more_findings",
    "shebang_ignored",
    "groovy_interpolation",
    "environment_interpolated",
    "env_name_invalid",
    "possible_secret",
    "image_required",
    "image_not_valid",
    "docker_agent_args",
    "docker_agent_dockerfile",
    "step_name_adjusted",
    "too_many_steps",
    "script_too_large",
    "no_steps",
    "draft_not_faithful",
];

type Words = (&'static str, &'static str, &'static str);

/// Title, explanation and the Flowgrid alternative. `{arg}` and `{detail}` are replaced.
fn words(name: &str) -> Words {
    match name {
        "config_unreadable" => (
            "Its configuration cannot be read",
            "Jenkins sent a configuration that is not usable: {detail}.",
            "Open the job in Jenkins and write its pipeline by hand.",
        ),
        "disabled_job" => (
            "Disabled in Jenkins",
            "The job is switched off in Jenkins, so nobody has been building it.",
            "Import it only if you want it back. Flowgrid has no disabled state yet: do not run it.",
        ),
        "matrix_job" => (
            "Matrix job",
            "A matrix job builds every combination of its axes. Flowgrid has no matrix, and which combinations exist is only known to Jenkins.",
            "Make one project per combination, or one step per combination, by hand. Matrix builds are planned for later.",
        ),
        "unsupported_job_type" => (
            "Job type with no equivalent",
            "This job type ({arg}) is not one Flowgrid knows.",
            "Describe what it does as steps in .flowgrid.yml by hand.",
        ),
        "groovy_scripted" => (
            "Scripted pipeline (Groovy)",
            "A scripted pipeline is a program. Flowgrid does not run Groovy and does not guess what a program does.",
            "Rewrite it as steps in .flowgrid.yml. Shell commands move over unchanged.",
        ),
        "groovy_unreadable" => (
            "Pipeline script not readable",
            "The script could not be read as a declarative pipeline: {detail}.",
            "Rewrite it as steps in .flowgrid.yml.",
        ),
        "groovy_code" => (
            "Groovy code in the pipeline",
            "The pipeline runs Groovy code at {detail}. Its result cannot be known without running it.",
            "Move the logic into a shell script in the repository and call it from a step.",
        ),
        "shared_library" => (
            "Shared library",
            "The pipeline loads a shared Groovy library, whose steps are not in the job.",
            "Replace the library calls with a script in the repository or a container step. Flowgrid has no shared libraries.",
        ),
        "jenkinsfile_in_repository" => (
            "The pipeline is in the repository",
            "The steps live in a Jenkinsfile in the repository, which the Jenkins API does not give out. The draft is a skeleton with the repository and a step that fails until you fill it in.",
            "Write the steps in .flowgrid.yml (declarative Jenkinsfiles that only call sh convert almost line by line), then replace the skeleton step.",
        ),
        "multibranch_discovery" => (
            "Multibranch project",
            "Jenkins makes one job per branch, tag and pull request. Flowgrid has one project per repository and builds the refs it finds. {detail}",
            "Connect the repository under Settings, GitHub so that pushes and pull requests build by polling. A project added by URL builds by hand only.",
        ),
        "unsupported_plugin" => (
            "Plugin without an equivalent",
            "The job uses the plugin {arg}. Flowgrid has no plugins, so what it does is not carried over.",
            "Do the same in a step: a command in a container image that has the tool.",
        ),
        "unsupported_builder" => (
            "Build step that is not a shell command",
            "The job has a build step of type {arg}, which is not a shell script. Its settings live in Jenkins and are not guessed.",
            "Write the equivalent command in a step, for example mvn or gradle in a Maven or Gradle image.",
        ),
        "unsupported_wrapper" => (
            "Build wrapper without an equivalent",
            "The job wraps its build with {arg}. What the wrapper sets up around the build is not carried over.",
            "Do what it does inside the step, or use an image that has it.",
        ),
        "unsupported_step" => (
            "Pipeline step without an equivalent",
            "The pipeline calls the step {arg}, which comes from Jenkins or a plugin. Flowgrid does not guess what it does.",
            "Replace it with a command in a step, or remove it if it only reports.",
        ),
        "unsupported_directive" => (
            "Pipeline directive without an equivalent",
            "The pipeline uses the directive {arg}, which Flowgrid does not have.",
            "Do it in the steps, or leave it out if it only tunes Jenkins.",
        ),
        "unsupported_agent" => (
            "Agent type without an equivalent",
            "The pipeline asks for an agent of type {arg}.",
            "Run the steps in an image on a runner with a matching label.",
        ),
        "unsupported_trigger" => (
            "Trigger without an equivalent",
            "The job is started by {arg}, which Flowgrid does not have.",
            "Start it by hand or from the repository's pushes.",
        ),
        "windows_batch" => (
            "Windows batch or PowerShell step",
            "The job has a Windows step ({arg}). Flowgrid runs steps in Linux containers with /bin/sh, so this cannot be carried over.",
            "Rewrite it as a shell script, or keep this job on Jenkins until Flowgrid has Windows runners (not planned for v0.1).",
        ),
        "credentials_binding" => (
            "Uses Jenkins credentials",
            "The job binds Jenkins credentials ({arg}): {detail}. Jenkins never gives out the secret values, so they cannot be imported, and Flowgrid steps cannot receive secrets yet.",
            "Create the secrets in Flowgrid by hand and rotate them while you are at it. Until step secrets exist (Phase 3) the build needs another way to reach them.",
        ),
        "scm_credentials" => (
            "Repository needs credentials",
            "The job clones with a Jenkins credential, so the repository is probably private. A project added by URL can only clone anonymously.",
            "Connect the repository through the GitHub integration so that Flowgrid gets a read token.",
        ),
        "scm_not_https" => (
            "Repository address is not https",
            "The repository address is not a plain https address ({detail}). A project can only clone from https without a user name or password.",
            "The project is created without a source: add an https address later, or connect the repository through the GitHub integration.",
        ),
        "scm_unsupported" => (
            "Source control other than git",
            "The job gets its code from {arg}, which Flowgrid does not support. Only git is read.",
            "Move the code to a git repository, or keep this job on Jenkins.",
        ),
        "scm_missing" => (
            "No repository",
            "The job does not check out any repository.",
            "The project is created without a source. Add the repository address before the first run.",
        ),
        "scm_multiple" => (
            "More than one checkout",
            "The job checks out more than one repository or directory ({detail}). A Flowgrid project clones one repository, once, before the first step.",
            "Clone the others in a step, or make one project per repository.",
        ),
        "scm_branch" => (
            "Branch selection",
            "The job builds {detail}. A manual run in Flowgrid builds the repository's default branch, and there is no per-project branch filter yet.",
            "Check that the default branch is the one you want. Connect the repository under Settings, GitHub for branch, tag and pull request builds.",
        ),
        "scm_extension" => (
            "Git option not carried over",
            "The git checkout uses the option {arg}. Flowgrid's clone is fixed and hardened.",
            "Do what the option does in a step, for example git submodule update. Submodules and LFS are planned for v0.2.",
        ),
        "scm_poll_builtin" => (
            "Polling needs the GitHub connection",
            "The job polls the repository for changes. Flowgrid polls only repositories connected under Settings, GitHub. A project made by URL, as the importer makes it, is never polled: it builds by hand only.",
            "Connect the repository through the GitHub integration to get builds on push.",
        ),
        "github_webhook_trigger" => (
            "Push trigger needs the GitHub connection",
            "The job starts from a GitHub push webhook. Flowgrid polls instead, and only repositories connected under Settings, GitHub. A project made by URL is never polled: it builds by hand only.",
            "Connect the repository through the GitHub integration. Signed webhooks are planned for v0.2.",
        ),
        "cron_trigger_not_supported_yet" => (
            "Scheduled build",
            "The job runs on a schedule ({detail}). Flowgrid has no schedules yet.",
            "Start it from a cron job on a host with the Flowgrid API, or wait for schedules (v0.2).",
        ),
        "upstream_trigger" => (
            "Triggered by another job",
            "The job starts when other jobs finish ({detail}). Flowgrid has no job chaining.",
            "Merge the work into one pipeline, or start this project from the other's last step through the API.",
        ),
        "downstream_trigger" => (
            "Starts other jobs",
            "When it finishes the job starts other jobs ({detail}). Flowgrid has no job chaining, so they would not run.",
            "Merge the work into one pipeline, or call the API from the last step.",
        ),
        "parameters_not_supported_yet" => (
            "Build parameters",
            "The job takes parameters ({detail}). Flowgrid has no build parameters yet. String, text, boolean and choice defaults are carried into the steps as environment variables, which is what a polled build would have got.",
            "Wait for parameters (v0.2), or make one project per variant.",
        ),
        "post_actions" => (
            "Post-build actions",
            "Things that happen after the build are not carried over: {detail}. Where they deploy, push or clean up, the job does less than before.",
            "Put commands that must always run into the last step. Notifications come in v0.2.",
        ),
        "parallel_stages" => (
            "Parallel stages",
            "The pipeline runs branches in parallel ({detail}). The draft lists them one after another.",
            "That is correct but slower. Parallel steps are planned for v0.3.",
        ),
        "input_step" => (
            "Waits for a person",
            "The pipeline pauses for approval ({detail}). Flowgrid has approvals on deploy environments only.",
            "Put the guarded work in a deploy job with an approving environment (Phase 4).",
        ),
        "when_condition" => (
            "Stage conditions",
            "A stage only runs when {detail}. Flowgrid has no stage conditions yet, so the draft runs the stage every time.",
            "Do not import before checking: a deploy stage would run on every build. Conditions for branch, tag and event are planned.",
        ),
        "artifacts_not_supported_yet" => (
            "Archived artifacts",
            "The job keeps files from the build ({detail}). The draft does not keep them.",
            "Add `artifacts:` with those paths to the step that makes them. A directory is kept with everything in it.",
        ),
        "test_reports_not_supported" => (
            "Test reports",
            "The job publishes test or HTML reports ({detail}). Flowgrid shows logs only.",
            "Print the results in the log, or wait for test reports (later).",
        ),
        "notification_step" => (
            "Notifications",
            "The job sends messages ({detail}). Flowgrid has no notifications yet.",
            "Notifications are planned for v0.2. Meanwhile a step can call a webhook with curl.",
        ),
        "retry_not_supported_yet" => (
            "Retry",
            "Part of the job is retried when it fails ({detail}). The draft runs it once.",
            "Retry is planned for v0.2.",
        ),
        "dropped_step" => (
            "Step with no effect on the build",
            "The step {arg} is not carried over: it only prints, or Jenkins does it for you.",
            "Nothing to do. Every Flowgrid run starts from a fresh workspace.",
        ),
        "checkout_step" => (
            "Checkout step",
            "The pipeline checks out its source itself ({detail}). Flowgrid clones the project's repository before the first step.",
            "Nothing to do for the first checkout, unless it uses options that are not read here.",
        ),
        "options_unmapped" => (
            "Job option not carried over",
            "The option {arg} changes how Jenkins runs the job and has no equivalent in Flowgrid.",
            "Check whether you need it. Build retention is a server-wide setting in Flowgrid.",
        ),
        "tools_block" => (
            "Tool installers",
            "The pipeline asks Jenkins to install tools ({detail}). Flowgrid uses the step's image as the toolchain.",
            "Pick an image that has them.",
        ),
        "node_label" => (
            "Runs on nodes with a label",
            "The job runs only on Jenkins nodes with the label {arg}.",
            "Register a Flowgrid runner with the label {arg} (suggested runner label: {detail}).",
        ),
        "node_label_expression" => (
            "Label expression",
            "The job selects nodes with an expression ({detail}). Flowgrid runners need all listed labels and has no 'or' or 'not'.",
            "Pick the labels the project needs and put them in the project's runner labels.",
        ),
        "timeout_mapped" => (
            "Timeout carried over",
            "The job's timeout ({detail}) became the timeout of each step. In Jenkins it limited the whole job, so the job can now run longer than that in total.",
            "Check the numbers.",
        ),
        "timeout_exceeds_limit" => (
            "Timeout longer than a step may run",
            "The job's timeout ({detail}) is longer than the one hour a step may take by default, so the draft has none.",
            "Raise the server's --max-step-timeout and add timeout: to the step.",
        ),
        "jenkins_variable" => (
            "Uses Jenkins variables",
            "The script reads {detail}. Jenkins sets these for every build and Flowgrid does not, so the script would see them empty. Where they decide what the script does, it would do something else.",
            "Use the Flowgrid names (FLOWGRID_RUN_NUMBER, FLOWGRID_COMMIT, FLOWGRID_BRANCH, FLOWGRID_TAG, FLOWGRID_RUN_URL) or set the variable in the step.",
        ),
        "more_findings" => (
            "And more",
            "{detail} further findings of lower severity are not listed.",
            "",
        ),
        "shebang_ignored" => (
            "Interpreter line",
            "The script starts with an interpreter line ({detail}). Jenkins honoured it and did not add -e. Flowgrid runs every step with /bin/sh -e: it ignores the line and stops at the first failing command.",
            "Use an image whose /bin/sh is enough and make the script safe under -e, or start the work with the interpreter, for example bash script.sh.",
        ),
        "groovy_interpolation" => (
            "Groovy placeholders in a script",
            "The script has Groovy placeholders ($name or ${...}). Jenkins filled them in before the shell saw the text. The draft keeps the text as written, so the shell sees them instead.",
            "Check each one: environment variables work the same way, Jenkins-only variables do not.",
        ),
        "environment_interpolated" => (
            "Environment value not carried over",
            "The value of {arg} is built with Groovy, so it is not carried over.",
            "Set it in the step, with a shell expression.",
        ),
        "env_name_invalid" => (
            "Environment name not carried over",
            "The name {arg} cannot be a shell variable, so it is missing from the steps.",
            "Rename it in the step.",
        ),
        "possible_secret" => (
            "Possible secret in the script",
            "A line looks like a secret ({detail}). Flowgrid took the text out and put __REDACTED_SECRET__ in its place, in the draft, in the report and in the files it writes, so none of them holds it. The step cannot work until the real value is given to it. Importing the job is refused unless you accept that.",
            "Create a Flowgrid secret and rotate the credential: it was written in a script, so treat it as exposed.",
        ),
        "image_required" => (
            "Choose an image",
            "Jenkins ran the steps on a node, not in a container. Flowgrid runs every step in an image, so the draft has a placeholder.",
            "Pick an image with the tools the steps need, then run the first build.",
        ),
        "image_not_valid" => (
            "Image name not usable",
            "The image name ({detail}) is not one Flowgrid accepts.",
            "Pick an image and write it in the draft.",
        ),
        "docker_agent_args" => (
            "Docker options not carried over",
            "The docker agent has extra options ({detail}). Flowgrid does not take free-form docker arguments: they are how privileged flags get in.",
            "Do without them, or ask for the specific feature.",
        ),
        "docker_agent_dockerfile" => (
            "Image built from a Dockerfile",
            "The agent builds an image from a Dockerfile first. Flowgrid takes an image name.",
            "Build and push the image once, then name it in the step.",
        ),
        "step_name_adjusted" => (
            "Step name shortened",
            "A step name was changed to fit ({detail}).",
            "Rename the step if you like.",
        ),
        "too_many_steps" => (
            "Too many steps",
            "The job has more than 32 steps even after merging.",
            "Split it into several projects.",
        ),
        "script_too_large" => (
            "Script too large",
            "A shell script is longer than 16 KiB or the whole file would pass 64 KiB.",
            "Put the script into the repository and call it from the step.",
        ),
        "no_steps" => (
            "Nothing to run",
            "The job has no shell step that can be carried over.",
            "Describe the build by hand.",
        ),
        "draft_not_faithful" => (
            "No faithful draft",
            "A draft would not say exactly what the job says, so none was made.",
            "Write the pipeline by hand.",
        ),
        _ => ("Finding", "{detail}", ""),
    }
}

fn fill(text: &str, finding: &Finding, suggested: &str) -> String {
    let detail = if suggested.is_empty() {
        &finding.detail
    } else {
        suggested
    };
    text.replace("{arg}", finding.arg())
        .replace("{detail}", detail)
}

/// Wording for the few arguments that come up so often that the general text would be vague.
fn special(name: &str, arg: &str) -> Option<(&'static str, &'static str)> {
    Some(match (name, arg) {
        ("unsupported_builder", "SSHBuilder" | "BapSshBuilderPlugin") => (
            "The job runs commands on another host over SSH, through a Jenkins plugin. The host, the commands and the credential are in Jenkins' own settings, so they are not carried over.",
            "Install a Flowgrid runner on that host so that the commands run there (deploy jobs, Phase 4), or call ssh from a step with a key kept as a Flowgrid secret.",
        ),
        ("unsupported_builder", "Maven" | "Gradle" | "Ant") => (
            "The job builds with a Jenkins tool installation of {arg}. Which version and settings it uses is in Jenkins' global configuration.",
            "Run mvn, gradle or ant in a step whose image has it, with the same arguments.",
        ),
        ("unsupported_wrapper", "NodeJSBuildWrapper") => (
            "The job installs Node.js through a Jenkins tool installer before the build.",
            "Use a node image as the step's image, of the version the installer gave.",
        ),
        _ => return None,
    })
}

pub fn view(finding: &Finding) -> View {
    let (title, mut explain, mut suggestion) = words(finding.name());
    if let Some((e, s)) = special(finding.name(), finding.arg()) {
        (explain, suggestion) = (e, s);
    }
    // The runner label suggestion is the `detail` of a node label finding, and is also what
    // the text quotes.
    View {
        code: finding.code.clone(),
        severity: finding.severity,
        title: title.to_owned(),
        explain: fill(explain, finding, ""),
        suggestion: fill(suggestion, finding, ""),
        line: finding.line,
        preview: finding.preview.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worst_finding_decides_the_class() {
        let f = |s| Finding::new("x", s, "");
        assert_eq!(classify(&[]), Class::Ready);
        assert_eq!(classify(&[f(Severity::Info)]), Class::Ready);
        assert_eq!(
            classify(&[f(Severity::Info), f(Severity::Warn)]),
            Class::ReadyWithNotes
        );
        assert_eq!(
            classify(&[f(Severity::Blocker), f(Severity::Warn)]),
            Class::Partial
        );
        assert_eq!(
            classify(&[f(Severity::Fatal), f(Severity::Info)]),
            Class::Manual
        );
    }

    #[test]
    fn words_fill_in_and_text_from_jenkins_is_cleaned() {
        let found = Finding::new("unsupported_plugin:foo-bar", Severity::Warn, "a\nb\u{7}c");
        let v = view(&found);
        assert!(v.explain.contains("foo-bar"), "{}", v.explain);
        assert_eq!(found.detail, "a b c");
        let node = Finding::new("node_label:Linux X", Severity::Info, "linux-x");
        assert!(view(&node).suggestion.contains("linux-x"));
        assert_eq!(
            view(&Finding::new("nothing", Severity::Info, "d")).explain,
            "d"
        );
    }
}
