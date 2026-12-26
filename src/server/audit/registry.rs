//! The catalogue of every action and event, and the one place that turns a stored row into
//! words. A definition says what a thing is called, how serious it is, which icon draws it,
//! the sentence it makes, and how each changed field is shown. The UI draws what this says:
//! it holds no sentences of its own. Text is never HTML: a sentence is a list of parts, and
//! the UI renders the parts as React text.

use super::types::{
    ActorKind, Category, Icon, Stream, TargetKind, Tone, ValueType, ValueType as V,
};
use serde::Serialize;

/// One field of an action whose before and after are shown.
#[derive(Clone, Copy, Debug)]
pub struct Field {
    pub name: &'static str,
    pub label: &'static str,
    pub format: ValueType,
}

const fn f(name: &'static str, label: &'static str, format: ValueType) -> Field {
    Field {
        name,
        label,
        format,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Def {
    pub id: &'static str,
    /// The thing in a few words, for a list of things to filter by: "Disabled a user".
    pub title: &'static str,
    pub stream: Stream,
    pub category: Category,
    pub tone: Tone,
    pub icon: Icon,
    /// What the action is done to, if anything.
    #[cfg_attr(not(test), allow(dead_code))]
    pub target: Option<TargetKind>,
    /// The sentence. `{actor}`, `{target}`, `{project}`, `{value}`, `{count}`,
    /// `{count:ordinal}`, `{duration}`, `{address}` and `{fields}` are the placeholders.
    pub text: &'static str,
    pub fields: &'static [Field],
    /// A save that changes nothing records nothing.
    pub needs_changes: bool,
    /// The field whose new value is `{value}`, and the one whose number is `{count}`.
    pub value_field: Option<&'static str>,
    pub count_field: Option<&'static str>,
}

// One call for each thing the logs know: its parts are what a definition is made of.
#[allow(clippy::too_many_arguments)]
const fn d(
    stream: Stream,
    id: &'static str,
    title: &'static str,
    category: Category,
    tone: Tone,
    icon: Icon,
    target: Option<TargetKind>,
    text: &'static str,
) -> Def {
    Def {
        id,
        title,
        stream,
        category,
        tone,
        icon,
        target,
        text,
        fields: &[],
        needs_changes: false,
        value_field: None,
        count_field: None,
    }
}

impl Def {
    const fn value_of(mut self, field: &'static str) -> Self {
        self.value_field = Some(field);
        self
    }
    const fn count_of(mut self, field: &'static str) -> Self {
        self.count_field = Some(field);
        self
    }
    const fn fields(mut self, fields: &'static [Field]) -> Self {
        self.fields = fields;
        self
    }
    const fn needs_changes(mut self) -> Self {
        self.needs_changes = true;
        self
    }
}

use Category::{Auth, Integrations, Projects, Runners, Runs, Security, Settings, System, Users};
use Icon as I;
use Stream::{Audit, Event};
use TargetKind as T;
use Tone::{Danger, Info, Neutral, Success, Warning};

const F_PASSWORD: &[Field] = &[f("password", "Password", V::Secret)];
const F_PROJECT_SECRET: &[Field] = &[
    f("name", "Name", V::Text),
    f("only_for", "Only for", V::List),
    f("value", "Value", V::Secret),
];
const F_REGISTRY: &[Field] = &[
    f("registry", "Registry", V::Text),
    f("username", "User name", V::Text),
    f("password", "Password or token", V::Secret),
    f("projects", "Projects", V::List),
];
const F_GRANT: &[Field] = &[f("pull", "May pull", V::Text)];
const F_DISABLED: &[Field] = &[f("disabled", "Disabled", V::Bool)];
const F_ADMIN: &[Field] = &[f("admin", "Administrator", V::Bool)];
const F_ROLE: &[Field] = &[f("role", "Access", V::Role)];
const F_EMAIL: &[Field] = &[f("email", "Email", V::Text)];
const F_NAME: &[Field] = &[f("name", "Name", V::Text)];
const F_USER: &[Field] = &[
    f("email", "Email", V::Text),
    f("name", "Name", V::Text),
    f("admin", "Administrator", V::Bool),
    f("password", "Password", V::Secret),
];
const F_PROJECT: &[Field] = &[
    f("name", "Name", V::Text),
    f("repo_url", "Repository", V::Text),
    f("labels", "Runner labels", V::List),
    f("pipeline", "Pipeline", V::Diff),
    f("pipeline_sha256", "Pipeline version (SHA-256)", V::Text),
];
const F_SETTINGS: &[Field] = &[
    f("name", "Name", V::Text),
    f("repo_url", "Repository", V::Text),
    f("labels", "Runner labels", V::List),
    f("ai_allowed", "AI assistant allowed", V::Bool),
    f("security_gate", "Security check", V::Bool),
];
const F_CONNECTED: &[Field] = &[
    f("repo_url", "Repository", V::Text),
    // The names only. A field with "secret" in its name would have its value left out.
    f(
        "limited_to_default_branch",
        "Now only for the default branch",
        V::List,
    ),
];
const F_PIPELINE: &[Field] = &[
    f("pipeline", "Pipeline", V::Diff),
    f("pipeline_sha256", "Pipeline version (SHA-256)", V::Text),
];
const F_SCOPE: &[Field] = &[
    f("dedicated", "Dedicated", V::Bool),
    f("projects", "Projects", V::List),
];
const F_PAUSED: &[Field] = &[f("paused", "Paused", V::Bool)];
const F_REVOKED: &[Field] = &[f("revoked", "Revoked", V::Bool)];
const F_TOKEN: &[Field] = &[f("scope", "Scope", V::Text), f("pool", "Pool", V::Text)];
const F_SIGNIN: &[Field] = &[f("local_signin", "Password sign-in", V::Bool)];
const F_RETENTION: &[Field] = &[
    f("event_retention_days", "Event retention (days)", V::Number),
    f("event_max_rows", "Most events kept", V::Number),
    f("audit_retention_days", "Audit retention (days)", V::Number),
];
const F_GITHUB: &[Field] = &[f("slug", "App", V::Text)];
const F_SETUP: &[Field] = &[f("email", "Email", V::Text)];
const F_ATTEMPTS: &[Field] = &[f("attempts", "Failed attempts in 10 minutes", V::Number)];
const F_AI: &[Field] = &[
    f("enabled", "Switched on", V::Bool),
    f("base_url", "Address", V::Text),
    f("allow_plain_http", "Plain http accepted", V::Bool),
    f("model", "Model", V::Text),
    f("key", "Key", V::Secret),
];
const F_ASKED: &[Field] = &[
    f("about", "About", V::Text),
    f("model", "Model", V::Text),
    f("bytes", "Bytes sent", V::Number),
    f("redactions", "Things hidden", V::Number),
    f("model_usage", "Tokens used", V::Number),
];
const F_EXCEPTED: &[Field] = &[f("reason", "Reason", V::Text)];
const F_JUDGED: &[Field] = &[
    f("finding", "Finding", V::Text),
    f("model", "Model", V::Text),
    f("bytes", "Bytes sent", V::Number),
    f("redactions", "Things hidden", V::Number),
    f("model_usage", "Tokens used", V::Number),
];
const F_EXPORT: &[Field] = &[f("format", "Format", V::Text)];
const F_BROKEN: &[Field] = &[f("broken_entry", "First broken entry", V::Number)];
const F_PRUNE: &[Field] = &[
    f("through_entry", "Through entry", V::Number),
    f("entries_removed", "Entries removed", V::Number),
];

/// Every definition. The completeness test in `tests.rs` holds this to its rules.
pub static DEFS: &[Def] = &[
    // ---- The audit log: who changed what, and who was refused.
    d(
        Audit,
        "auth.setup_completed",
        "Setup completed",
        Auth,
        Success,
        I::ShieldCheck,
        Some(T::User),
        "The first admin {target} was created during setup",
    )
    .fields(F_SETUP),
    d(
        Audit,
        "auth.login",
        "Signed in",
        Auth,
        Success,
        I::LogIn,
        None,
        "{actor} signed in",
    ),
    d(
        Audit,
        "auth.login_failed",
        "Sign-in failed",
        Auth,
        Warning,
        I::ShieldAlert,
        Some(T::User),
        "Sign-in failed for {target} from {address} ({count:ordinal} attempt in 10 minutes)",
    )
    .fields(F_ATTEMPTS)
    .count_of("attempts"),
    d(
        Audit,
        "auth.lockout",
        "Locked out",
        Auth,
        Danger,
        I::Lock,
        Some(T::User),
        "Sign-in for {target} is locked for 10 minutes after repeated failures from {address}",
    ),
    d(
        Audit,
        "auth.logout",
        "Signed out",
        Auth,
        Neutral,
        I::LogOut,
        None,
        "{actor} signed out",
    ),
    d(
        Audit,
        "auth.password_changed",
        "Changed own password",
        Auth,
        Info,
        I::Key,
        Some(T::User),
        "{actor} changed their password",
    )
    .fields(F_PASSWORD),
    d(
        Audit,
        "auth.password_change_failed",
        "Wrong password when changing it",
        Auth,
        Warning,
        I::Key,
        Some(T::User),
        "{actor} gave a wrong current password when changing their password",
    ),
    d(
        Audit,
        "user.created",
        "Created a user",
        Users,
        Success,
        I::UserPlus,
        Some(T::User),
        "{actor} created the user {target}",
    )
    .fields(F_USER),
    d(
        Audit,
        "user.disabled",
        "Disabled a user",
        Users,
        Warning,
        I::UserOff,
        Some(T::User),
        "{actor} disabled the user {target}",
    )
    .fields(F_DISABLED),
    d(
        Audit,
        "user.enabled",
        "Enabled a user",
        Users,
        Success,
        I::User,
        Some(T::User),
        "{actor} enabled the user {target}",
    )
    .fields(F_DISABLED),
    d(
        Audit,
        "user.admin_granted",
        "Made a user an admin",
        Users,
        Warning,
        I::Shield,
        Some(T::User),
        "{actor} made {target} an admin",
    )
    .fields(F_ADMIN),
    d(
        Audit,
        "user.admin_revoked",
        "Took the admin role from a user",
        Users,
        Warning,
        I::Shield,
        Some(T::User),
        "{actor} took the admin role from {target}",
    )
    .fields(F_ADMIN),
    d(
        Audit,
        "user.password_reset",
        "Reset a user's password",
        Users,
        Warning,
        I::Key,
        Some(T::User),
        "{actor} reset the password of {target}",
    )
    .fields(F_PASSWORD),
    d(
        Audit,
        "member.added",
        "Gave access to a project",
        Users,
        Success,
        I::UserPlus,
        Some(T::User),
        "{actor} gave {target} access to {project} as {value}",
    )
    .fields(F_ROLE)
    .value_of("role"),
    d(
        Audit,
        "member.role_changed",
        "Changed access to a project",
        Users,
        Info,
        I::Users,
        Some(T::User),
        "{actor} changed the access of {target} to {project} to {value}",
    )
    .fields(F_ROLE)
    .value_of("role")
    .needs_changes(),
    d(
        Audit,
        "member.removed",
        "Removed access to a project",
        Users,
        Warning,
        I::UserOff,
        Some(T::User),
        "{actor} removed {target} from {project}",
    )
    .fields(F_ROLE),
    d(
        Audit,
        "project.created",
        "Created a project",
        Projects,
        Success,
        I::FolderPlus,
        Some(T::Project),
        "{actor} created the project {target}",
    )
    .fields(F_PROJECT),
    d(
        Audit,
        "project.updated",
        "Changed project settings",
        Projects,
        Info,
        I::Settings,
        Some(T::Project),
        "{actor} changed {fields} of {target}",
    )
    .fields(F_SETTINGS)
    .needs_changes(),
    d(
        Audit,
        "finding.excepted",
        "Made a security exception",
        Projects,
        Warning,
        I::Ban,
        Some(T::Project),
        "{actor} made an exception for a security finding of {target}",
    )
    .fields(F_EXCEPTED),
    d(
        Audit,
        "finding.exception_removed",
        "Removed a security exception",
        Projects,
        Info,
        I::Settings,
        Some(T::Project),
        "{actor} removed a security exception of {target}",
    ),
    d(
        Audit,
        "finding.rated",
        "Answered the AI about a finding",
        Projects,
        Info,
        I::Activity,
        Some(T::Project),
        "{actor} said whether the AI was right about a finding of {target}",
    ),
    d(
        Audit,
        "project.pipeline_changed",
        "Changed a pipeline",
        Projects,
        Info,
        I::FileCode,
        Some(T::Project),
        "{actor} changed the pipeline of {target}",
    )
    .fields(F_PIPELINE)
    .needs_changes(),
    d(
        Audit,
        "project.github_connected",
        "Connected a repository",
        Projects,
        Success,
        I::Github,
        Some(T::Project),
        "{actor} connected the repository {target}",
    )
    .fields(F_SETTINGS),
    d(
        Audit,
        "run.triggered",
        "Started a run",
        Runs,
        Info,
        I::Play,
        Some(T::Run),
        "{actor} started run {target} of {project}",
    ),
    d(
        Audit,
        "run.cancel_requested",
        "Cancelled a run",
        Runs,
        Warning,
        I::Ban,
        Some(T::Run),
        "{actor} cancelled run {target} of {project}",
    ),
    d(
        Audit,
        "secret.created",
        "Added a secret",
        Security,
        Success,
        I::Key,
        Some(T::Project),
        "{actor} added the secret {value} to {project}",
    )
    .fields(F_PROJECT_SECRET)
    .value_of("name"),
    d(
        Audit,
        "secret.replaced",
        "Replaced a secret",
        Security,
        Warning,
        I::Key,
        Some(T::Project),
        "{actor} replaced the secret {value} of {project}",
    )
    .fields(F_PROJECT_SECRET)
    .value_of("name"),
    d(
        Audit,
        "secret.deleted",
        "Deleted a secret",
        Security,
        Warning,
        I::Trash,
        Some(T::Project),
        "{actor} deleted the secret {value} of {project}",
    )
    .fields(F_PROJECT_SECRET)
    .value_of("name"),
    d(
        Audit,
        "registry.created",
        "Added a registry login",
        Security,
        Success,
        I::Key,
        Some(T::Integration),
        "{actor} added the registry login {target}",
    )
    .fields(F_REGISTRY),
    d(
        Audit,
        "registry.replaced",
        "Replaced a registry login",
        Security,
        Warning,
        I::Key,
        Some(T::Integration),
        "{actor} replaced the registry login {target}",
    )
    .fields(F_REGISTRY),
    d(
        Audit,
        "registry.deleted",
        "Deleted a registry login",
        Security,
        Warning,
        I::Trash,
        Some(T::Integration),
        "{actor} deleted the registry login {target}",
    )
    .fields(F_REGISTRY),
    d(
        Audit,
        "registry.granted",
        "Granted a registry login",
        Security,
        Warning,
        I::Key,
        Some(T::Integration),
        "{actor} let {project} pull with the registry login {target}",
    )
    .fields(F_GRANT),
    d(
        Audit,
        "registry.revoked",
        "Revoked a registry login",
        Security,
        Info,
        I::Key,
        Some(T::Integration),
        "{actor} stopped {project} pulling with the registry login {target}",
    )
    .fields(F_GRANT),
    d(
        Audit,
        "artifact.deleted",
        "Removed kept files",
        Runs,
        Warning,
        I::Trash,
        Some(T::Run),
        "{actor} removed kept files of run {target} of {project}",
    ),
    d(
        Audit,
        "runner.registered",
        "Registered a runner",
        Runners,
        Success,
        I::Server,
        Some(T::Runner),
        "{actor} registered",
    ),
    d(
        Audit,
        "runner.token_created",
        "Created a registration token",
        Runners,
        Info,
        I::Key,
        None,
        "{actor} created a {value} runner registration token",
    )
    .fields(F_TOKEN)
    .value_of("scope"),
    d(
        Audit,
        "runner.paused",
        "Paused a runner",
        Runners,
        Warning,
        I::Pause,
        Some(T::Runner),
        "{actor} paused runner {target}",
    )
    .fields(F_PAUSED)
    .needs_changes(),
    d(
        Audit,
        "runner.resumed",
        "Resumed a runner",
        Runners,
        Success,
        I::Play,
        Some(T::Runner),
        "{actor} resumed runner {target}",
    )
    .fields(F_PAUSED)
    .needs_changes(),
    d(
        Audit,
        "runner.revoked",
        "Revoked a runner",
        Runners,
        Danger,
        I::Ban,
        Some(T::Runner),
        "{actor} revoked runner {target}",
    )
    .fields(F_REVOKED)
    .needs_changes(),
    d(
        Audit,
        "runner.scope_changed",
        "Changed a runner's projects",
        Runners,
        Info,
        I::Settings,
        Some(T::Runner),
        "{actor} changed which projects runner {target} serves",
    )
    .fields(F_SCOPE)
    .needs_changes(),
    d(
        Audit,
        "github.connect_started",
        "Started connecting GitHub",
        Integrations,
        Info,
        I::Github,
        None,
        "{actor} started connecting GitHub",
    ),
    d(
        Audit,
        "github.app_connected",
        "Connected the GitHub app",
        Integrations,
        Success,
        I::Github,
        Some(T::GithubApp),
        "{actor} connected the GitHub app {target}",
    )
    .fields(F_GITHUB),
    d(
        Audit,
        "settings.log_retention_changed",
        "Changed log retention",
        Settings,
        Info,
        I::Settings,
        Some(T::Setting),
        "{actor} changed the log retention settings",
    )
    .fields(F_RETENTION)
    .needs_changes(),
    d(
        Audit,
        "settings.signin_changed",
        "Changed how people sign in",
        Settings,
        Warning,
        I::Key,
        Some(T::Setting),
        "{actor} changed how people sign in",
    )
    .fields(F_SIGNIN)
    .needs_changes(),
    d(
        Audit,
        "access.denied",
        "Refused a change",
        Security,
        Warning,
        I::ShieldAlert,
        Some(T::Project),
        "{actor} tried to change {target} without permission",
    ),
    d(
        Audit,
        "access.denials_suppressed",
        "Refusals counted, not listed",
        Security,
        Warning,
        I::ShieldAlert,
        None,
        "{actor} was refused again and again: the rest of this hour is counted in the event log",
    ),
    d(
        Audit,
        "audit.exported",
        "Exported the audit log",
        Security,
        Info,
        I::Download,
        Some(T::AuditLog),
        "{actor} exported the audit log as {value}",
    )
    .fields(F_EXPORT)
    .value_of("format"),
    d(
        Audit,
        "audit.chain_broken",
        "Chain broken",
        Security,
        Danger,
        I::ShieldAlert,
        Some(T::AuditLog),
        "The audit log chain is broken at entry {value}",
    )
    .fields(F_BROKEN)
    .value_of("broken_entry"),
    d(
        Audit,
        "audit.pruned",
        "Pruned the audit log",
        Security,
        Info,
        I::Scissors,
        Some(T::AuditLog),
        "{count} audit entries up to entry {value} were pruned",
    )
    .fields(F_PRUNE)
    .value_of("through_entry")
    .count_of("entries_removed"),
    // ---- The event log: what happened in the system.
    d(
        Event,
        "run.created",
        "Run created",
        Runs,
        Info,
        I::Rocket,
        Some(T::Run),
        "Run {target} of {project} was created ({value})",
    ),
    d(
        Event,
        "run.started",
        "Run started",
        Runs,
        Info,
        I::Play,
        Some(T::Run),
        "{actor} started run {target} of {project}",
    ),
    d(
        Event,
        "run.secrets_sent",
        "Secrets sent to a runner",
        Security,
        Info,
        I::Key,
        Some(T::Run),
        "{actor} was given {value} for run {target} of {project}",
    ),
    d(
        Event,
        "run.succeeded",
        "Run succeeded",
        Runs,
        Success,
        I::CheckCircle,
        Some(T::Run),
        "Run {target} of {project} succeeded after {duration}",
    ),
    d(
        Event,
        "run.failed",
        "Run failed",
        Runs,
        Danger,
        I::XCircle,
        Some(T::Run),
        "Run {target} of {project} failed after {duration}",
    ),
    d(
        Event,
        "run.timed_out",
        "Run timed out",
        Runs,
        Warning,
        I::Clock,
        Some(T::Run),
        "Run {target} of {project} timed out after {duration}",
    ),
    d(
        Event,
        "run.cancelled",
        "Run cancelled",
        Runs,
        Neutral,
        I::Ban,
        Some(T::Run),
        "Run {target} of {project} was cancelled after {duration}",
    ),
    d(
        Event,
        "run.lost",
        "Run lost",
        Runs,
        Danger,
        I::AlertTriangle,
        Some(T::Run),
        "Run {target} of {project} was lost after {duration}",
    ),
    d(
        Event,
        "run.skipped",
        "Run skipped",
        Runs,
        Neutral,
        I::Skip,
        Some(T::Run),
        "Run {target} of {project} was skipped: {value}",
    ),
    d(
        Event,
        "runner.registered",
        "Runner registered",
        Runners,
        Success,
        I::Server,
        Some(T::Runner),
        "Runner {target} registered",
    ),
    d(
        Event,
        "runner.online",
        "Runner came online",
        Runners,
        Success,
        I::Wifi,
        Some(T::Runner),
        "Runner {target} came online",
    ),
    d(
        Event,
        "runner.offline",
        "Runner went offline",
        Runners,
        Warning,
        I::WifiOff,
        Some(T::Runner),
        "Runner {target} went offline",
    ),
    d(
        Event,
        "runner.paused",
        "Runner paused",
        Runners,
        Warning,
        I::Pause,
        Some(T::Runner),
        "Runner {target} was paused by {actor}",
    ),
    d(
        Event,
        "runner.resumed",
        "Runner resumed",
        Runners,
        Success,
        I::Play,
        Some(T::Runner),
        "Runner {target} was resumed by {actor}",
    ),
    d(
        Event,
        "runner.revoked",
        "Runner revoked",
        Runners,
        Danger,
        I::Ban,
        Some(T::Runner),
        "Runner {target} was revoked by {actor}",
    ),
    d(
        Event,
        "poll.failed",
        "Polling failed",
        Projects,
        Warning,
        I::AlertTriangle,
        Some(T::Project),
        "Polling of {target} started failing: {value}",
    ),
    d(
        Event,
        "poll.recovered",
        "Polling recovered",
        Projects,
        Success,
        I::CheckCircle,
        Some(T::Project),
        "Polling of {target} recovered",
    ),
    d(
        Event,
        "forge.rate_limited",
        "Rate limit reached",
        Integrations,
        Warning,
        I::Clock,
        Some(T::Integration),
        "The GitHub rate limit was reached: polling is paused for {duration}",
    ),
    d(
        Event,
        "forge.rate_limit_ended",
        "Rate limit ended",
        Integrations,
        Success,
        I::CheckCircle,
        Some(T::Integration),
        "The GitHub rate limit ended: polling resumed",
    ),
    d(
        Event,
        "webhook.rejected",
        "Webhook rejected",
        Security,
        Danger,
        I::ShieldAlert,
        Some(T::Webhook),
        "{count} webhook deliveries from {address} were rejected: {value}",
    ),
    d(
        Event,
        "integration.failed",
        "Integration failed",
        Integrations,
        Danger,
        I::Plug,
        Some(T::Integration),
        "{target} is failing: {value}",
    ),
    d(
        Event,
        "integration.recovered",
        "Integration recovered",
        Integrations,
        Success,
        I::Plug,
        Some(T::Integration),
        "{target} recovered",
    ),
    d(
        Event,
        "auth.signed_in",
        "Signed in",
        Auth,
        Success,
        I::LogIn,
        None,
        "{actor} signed in",
    ),
    d(
        Event,
        "auth.signed_out",
        "Signed out",
        Auth,
        Neutral,
        I::LogOut,
        None,
        "{actor} signed out",
    ),
    d(
        Event,
        "auth.locked_out",
        "Locked out",
        Auth,
        Danger,
        I::Lock,
        Some(T::User),
        "Sign-in for {target} is locked after repeated failures from {address}",
    ),
    d(
        Event,
        "auth.unknown_user_attempts",
        "Unknown user attempts",
        Auth,
        Warning,
        I::ShieldAlert,
        None,
        "{count} sign-in attempts with unknown emails from {address}",
    ),
    d(
        Event,
        "auth.sessions_ended",
        "Sessions ended",
        Auth,
        Info,
        I::LogOut,
        Some(T::User),
        "{count} sessions of {target} were ended: {value}",
    ),
    d(
        Event,
        "access.denied",
        "Access refused",
        Security,
        Warning,
        I::ShieldAlert,
        Some(T::Project),
        "{actor} tried to open {target} without access",
    ),
    d(
        Event,
        "system.started",
        "Server started",
        System,
        Info,
        I::Activity,
        Some(T::System),
        "Flowgrid started ({value})",
    ),
    d(
        Event,
        "system.setup_completed",
        "Setup completed",
        System,
        Success,
        I::ShieldCheck,
        Some(T::User),
        "{target} was set up as the first admin",
    ),
    d(
        Event,
        "system.events_pruned",
        "Old events removed",
        System,
        Neutral,
        I::Scissors,
        None,
        "{count} old events were removed",
    ),
    d(
        Event,
        "system.artifacts_expired",
        "Old kept files removed",
        System,
        Neutral,
        I::Scissors,
        None,
        "{count} old sets of kept files were removed",
    ),
    d(
        Event,
        "audit.verified",
        "Audit log verified",
        Security,
        Success,
        I::ShieldCheck,
        Some(T::AuditLog),
        "The audit log was verified up to entry {value}",
    ),
    d(
        Event,
        "audit.chain_broken",
        "Chain broken",
        Security,
        Danger,
        I::ShieldAlert,
        Some(T::AuditLog),
        "The audit log chain is broken at entry {value}",
    ),
    // What the other parts of the program write: single sign-on, API tokens, sessions, notifications,
    // Bitbucket, Jenkins and log shipping.
    d(
        Audit,
        "token.created",
        "Made an API token",
        Auth,
        Info,
        I::Key,
        Some(T::ApiToken),
        "{actor} made an API token for {target}",
    ),
    d(
        Audit,
        "token.revoked",
        "Revoked an API token",
        Auth,
        Warning,
        I::Ban,
        Some(T::ApiToken),
        "{actor} revoked an API token of {target}",
    ),
    d(
        Audit,
        "token.revoked_all",
        "Revoked API tokens",
        Auth,
        Warning,
        I::Ban,
        Some(T::User),
        "{actor} revoked the API tokens of {target}",
    ),
    d(
        Audit,
        "token.expired_used",
        "Used an expired API token",
        Security,
        Warning,
        I::ShieldAlert,
        Some(T::User),
        "An expired API token of {target} was used",
    ),
    d(
        Audit,
        "token.no_expiry_allowed",
        "Allowed API tokens without an expiry",
        Settings,
        Warning,
        I::Settings,
        Some(T::Setting),
        "{actor} allowed API tokens that never expire",
    ),
    d(
        Audit,
        "token.no_expiry_disallowed",
        "Stopped API tokens without an expiry",
        Settings,
        Info,
        I::Settings,
        Some(T::Setting),
        "{actor} stopped allowing API tokens that never expire",
    ),
    d(
        Audit,
        "session.revoked",
        "Signed out a session",
        Auth,
        Info,
        I::LogOut,
        Some(T::Session),
        "{actor} signed out a session of {target}",
    ),
    d(
        Audit,
        "session.others_revoked",
        "Signed out other sessions",
        Auth,
        Info,
        I::LogOut,
        Some(T::User),
        "{actor} signed out their other sessions",
    ),
    d(
        Audit,
        "session.all_revoked",
        "Signed out every session",
        Auth,
        Info,
        I::LogOut,
        Some(T::User),
        "{actor} signed out every session of {target}",
    ),
    d(
        Audit,
        "auth.sso_login",
        "Signed in with single sign-on",
        Auth,
        Info,
        I::LogIn,
        Some(T::User),
        "{actor} signed in with single sign-on",
    ),
    d(
        Audit,
        "auth.sso_login_failed",
        "Single sign-on was refused",
        Auth,
        Warning,
        I::ShieldAlert,
        Some(T::User),
        "A single sign-on attempt was refused",
    ),
    d(
        Audit,
        "user.sso_created",
        "Created a user at first sign-in",
        Users,
        Info,
        I::UserPlus,
        Some(T::User),
        "{target} was created at the first sign-in with single sign-on",
    ),
    d(
        Audit,
        "user.sso_linked",
        "Linked a sign-in provider",
        Users,
        Info,
        I::Plug,
        Some(T::User),
        "{target} was linked to a single sign-on provider",
    ),
    d(
        Audit,
        "user.sso_unlinked",
        "Unlinked a sign-in provider",
        Users,
        Warning,
        I::Ban,
        Some(T::User),
        "{actor} unlinked a single sign-on provider from {target}",
    ),
    d(
        Audit,
        "sso.provider_created",
        "Added a single sign-on provider",
        Integrations,
        Info,
        I::Plug,
        Some(T::SsoProvider),
        "{actor} added a single sign-on provider",
    ),
    d(
        Audit,
        "sso.provider_updated",
        "Changed a single sign-on provider",
        Integrations,
        Info,
        I::Settings,
        Some(T::SsoProvider),
        "{actor} changed a single sign-on provider",
    ),
    d(
        Audit,
        "sso.provider_deleted",
        "Deleted a single sign-on provider",
        Integrations,
        Warning,
        I::Trash,
        Some(T::SsoProvider),
        "{actor} deleted a single sign-on provider",
    ),
    d(
        Audit,
        "user.email_changed",
        "Set a user's email",
        Users,
        Info,
        I::User,
        Some(T::User),
        "{actor} set the email of {target}",
    )
    .fields(F_EMAIL),
    d(
        Audit,
        "user.name_changed",
        "Set a user's name",
        Users,
        Info,
        I::User,
        Some(T::User),
        "{actor} set the name of {target}",
    )
    .fields(F_NAME),
    d(
        Audit,
        "notification.channel_added",
        "Added a notification channel",
        Integrations,
        Info,
        I::Plug,
        Some(T::NotificationChannel),
        "{actor} added the notification channel",
    ),
    d(
        Audit,
        "notification.channel_changed",
        "Changed a notification channel",
        Integrations,
        Info,
        I::Settings,
        Some(T::NotificationChannel),
        "{actor} changed the notification channel",
    ),
    d(
        Audit,
        "notification.channel_deleted",
        "Deleted a notification channel",
        Integrations,
        Warning,
        I::Trash,
        Some(T::NotificationChannel),
        "{actor} deleted the notification channel",
    ),
    d(
        Audit,
        "notification.channel_tested",
        "Sent a test notification",
        Integrations,
        Info,
        I::Rocket,
        Some(T::NotificationChannel),
        "{actor} sent a test notification to",
    ),
    d(
        Audit,
        "notification.project_subscribed",
        "Changed what a project is told",
        Projects,
        Info,
        I::Settings,
        Some(T::Project),
        "{actor} changed which notifications {target} sends",
    ),
    d(
        Audit,
        "notification.project_unsubscribed",
        "Stopped a project's notifications",
        Projects,
        Info,
        I::Ban,
        Some(T::Project),
        "{actor} stopped a notification channel for {target}",
    ),
    d(
        Audit,
        "bitbucket.connected",
        "Connected Bitbucket",
        Integrations,
        Info,
        I::Plug,
        Some(T::Integration),
        "{actor} connected a Bitbucket workspace",
    ),
    d(
        Audit,
        "bitbucket.clone_token_set",
        "Set the Bitbucket clone token",
        Integrations,
        Info,
        I::Key,
        Some(T::Integration),
        "{actor} set the token that runners clone Bitbucket repositories with",
    ),
    d(
        Audit,
        "bitbucket.clone_fallback_accepted",
        "Let runners clone with the access token",
        Integrations,
        Warning,
        I::ShieldAlert,
        Some(T::Integration),
        "{actor} let runners clone Bitbucket repositories with the access token",
    ),
    d(
        Audit,
        "bitbucket.clone_fallback_withdrawn",
        "Stopped giving runners the access token",
        Integrations,
        Info,
        I::Ban,
        Some(T::Integration),
        "{actor} stopped giving runners the Bitbucket access token",
    ),
    d(
        Audit,
        "project.connected",
        "Connected a project to a repository",
        Projects,
        Warning,
        I::Plug,
        Some(T::Project),
        "{actor} connected {target} to a repository",
    )
    .fields(F_CONNECTED)
    .needs_changes(),
    d(
        Audit,
        "project.disconnected",
        "Disconnected a project from its repository",
        Projects,
        Warning,
        I::Plug,
        Some(T::Project),
        "{actor} disconnected {target} from its repository",
    ),
    d(
        Audit,
        "ai.settings_changed",
        "Changed the AI assistant",
        Integrations,
        Warning,
        I::Settings,
        Some(T::Integration),
        "{actor} changed the AI assistant's settings",
    )
    .fields(F_AI),
    d(
        Audit,
        "ai.tested",
        "Tested the AI assistant",
        Integrations,
        Info,
        I::Activity,
        Some(T::Integration),
        "{actor} tested the connection to the AI assistant",
    ),
    d(
        Audit,
        "ai.asked",
        "Asked the AI assistant",
        Integrations,
        Info,
        I::Activity,
        Some(T::Run),
        "{actor} asked the AI assistant about run {target} of {project}",
    )
    .fields(F_ASKED),
    d(
        Audit,
        "ai.judged",
        "Asked the AI about a finding",
        Integrations,
        Info,
        I::Activity,
        Some(T::Run),
        "{actor} asked the AI assistant about a finding of run {target} of {project}",
    )
    .fields(F_JUDGED),
    d(
        Audit,
        "jenkins.connection_added",
        "Added a Jenkins connection",
        Integrations,
        Info,
        I::Plug,
        Some(T::Integration),
        "{actor} added a Jenkins connection",
    ),
    d(
        Audit,
        "jenkins.connection_changed",
        "Changed a Jenkins connection",
        Integrations,
        Info,
        I::Settings,
        Some(T::Integration),
        "{actor} changed a Jenkins connection",
    ),
    d(
        Audit,
        "jenkins.connection_removed",
        "Removed a Jenkins connection",
        Integrations,
        Warning,
        I::Trash,
        Some(T::Integration),
        "{actor} removed a Jenkins connection",
    ),
    d(
        Audit,
        "jenkins.connection_tested",
        "Tested a Jenkins connection",
        Integrations,
        Info,
        I::Activity,
        Some(T::Integration),
        "{actor} tested a Jenkins connection",
    ),
    d(
        Audit,
        "jenkins.scan_started",
        "Started a Jenkins scan",
        Integrations,
        Info,
        I::Play,
        Some(T::Integration),
        "{actor} started a scan of a Jenkins server",
    ),
    d(
        Audit,
        "jenkins.scan_cancelled",
        "Cancelled a Jenkins scan",
        Integrations,
        Warning,
        I::Ban,
        Some(T::Integration),
        "{actor} cancelled a scan of a Jenkins server",
    ),
    d(
        Audit,
        "jenkins.imported",
        "Imported Jenkins jobs",
        Integrations,
        Info,
        I::Download,
        Some(T::Integration),
        "{actor} imported Jenkins jobs",
    ),
    d(
        Audit,
        "jenkins.draft_changed",
        "Edited a Jenkins job's draft",
        Integrations,
        Info,
        I::FileCode,
        Some(T::Integration),
        "{actor} edited the draft pipeline of a Jenkins job",
    ),
    d(
        Audit,
        "log_shipping.settings_changed",
        "Changed log shipping settings",
        Settings,
        Info,
        I::Settings,
        Some(T::LogShipper),
        "{actor} changed the log shipping settings",
    ),
    d(
        Audit,
        "log_shipping.switched",
        "Switched log shipping",
        Settings,
        Info,
        I::Pause,
        Some(T::LogShipper),
        "{actor} switched log shipping",
    ),
    d(
        Audit,
        "log_shipping.reset",
        "Reset log shipping",
        Settings,
        Warning,
        I::Refresh,
        Some(T::LogShipper),
        "{actor} reset log shipping: everything is shipped again",
    ),
    d(
        Audit,
        "log_shipping.tested",
        "Tested the OpenSearch connection",
        Settings,
        Info,
        I::Activity,
        Some(T::LogShipper),
        "{actor} tested the OpenSearch connection",
    ),
    d(
        Audit,
        "log_shipping.template_installed",
        "Prepared the OpenSearch index template",
        Settings,
        Info,
        I::Settings,
        Some(T::LogShipper),
        "{actor} prepared the OpenSearch index template",
    ),
    d(
        Audit,
        "log_shipping.retention_set",
        "Set the OpenSearch retention policy",
        Settings,
        Warning,
        I::Clock,
        Some(T::LogShipper),
        "{actor} set the OpenSearch retention policy",
    ),
    d(
        Audit,
        "log_shipping.index_created",
        "Created the first OpenSearch index",
        Settings,
        Info,
        I::Hash,
        Some(T::LogShipper),
        "{actor} created the first OpenSearch index",
    ),
    d(
        Audit,
        "log_shipping.test_event_sent",
        "Sent a test event to OpenSearch",
        Settings,
        Info,
        I::Rocket,
        Some(T::LogShipper),
        "{actor} sent a test event to OpenSearch",
    ),
    d(
        Audit,
        "log_shipping.test_event_removed",
        "Removed the test event from OpenSearch",
        Settings,
        Info,
        I::Trash,
        Some(T::LogShipper),
        "{actor} removed the test event from OpenSearch",
    ),
];

pub fn find(stream: Stream, id: &str) -> Option<&'static Def> {
    DEFS.iter().find(|d| d.stream == stream && d.id == id)
}

/// Names the first callers of `audit::record` used, and the id each became. Rows written
/// with an old name are shown as the new one.
const LEGACY: &[(&str, &str)] = &[
    ("setup", "auth.setup_completed"),
    ("login", "auth.login"),
    ("login_failed", "auth.login_failed"),
    ("password_changed", "auth.password_changed"),
    ("user_created", "user.created"),
    ("user_disabled", "user.disabled"),
    ("user_enabled", "user.enabled"),
    ("admin_granted", "user.admin_granted"),
    ("admin_revoked", "user.admin_revoked"),
    ("password_reset", "user.password_reset"),
    ("member_set", "member.role_changed"),
    ("member_removed", "member.removed"),
    ("project_added", "project.created"),
    ("project_changed", "project.updated"),
    ("pipeline_changed", "project.pipeline_changed"),
    ("run_started", "run.triggered"),
    ("run_cancelled", "run.cancel_requested"),
    ("runner_token_created", "runner.token_created"),
    ("runner_registered", "runner.registered"),
    ("runner_paused", "runner.paused"),
    ("runner_resumed", "runner.resumed"),
    ("runner_revoked", "runner.revoked"),
    ("runner_scope_set", "runner.scope_changed"),
    ("token_created", "token.created"),
    ("token_revoked", "token.revoked"),
    ("tokens_revoked_all", "token.revoked_all"),
    ("token_expired_use", "token.expired_used"),
    ("api_no_expiry_enabled", "token.no_expiry_allowed"),
    ("api_no_expiry_disabled", "token.no_expiry_disallowed"),
    ("session_revoked", "session.revoked"),
    ("sessions_revoked_others", "session.others_revoked"),
    ("sso_login", "auth.sso_login"),
    ("sso_login_failed", "auth.sso_login_failed"),
    ("sso_user_created", "user.sso_created"),
    ("sso_identity_linked", "user.sso_linked"),
    ("sso_identity_unlinked", "user.sso_unlinked"),
    ("sso_provider_created", "sso.provider_created"),
    ("sso_provider_updated", "sso.provider_updated"),
    ("sso_provider_deleted", "sso.provider_deleted"),
    ("user_email_set", "user.email_changed"),
    ("channel_added", "notification.channel_added"),
    ("channel_changed", "notification.channel_changed"),
    ("channel_deleted", "notification.channel_deleted"),
    ("channel_tested", "notification.channel_tested"),
    ("notifications_set", "notification.project_subscribed"),
    ("notifications_removed", "notification.project_unsubscribed"),
    ("bitbucket_connected", "bitbucket.connected"),
    ("bitbucket_clone_token_set", "bitbucket.clone_token_set"),
    (
        "bitbucket_clone_fallback_accepted",
        "bitbucket.clone_fallback_accepted",
    ),
    (
        "bitbucket_clone_fallback_withdrawn",
        "bitbucket.clone_fallback_withdrawn",
    ),
    ("project_disconnected", "project.disconnected"),
    ("jenkins_connection_added", "jenkins.connection_added"),
    ("jenkins_connection_changed", "jenkins.connection_changed"),
    ("jenkins_connection_removed", "jenkins.connection_removed"),
    ("jenkins_connection_tested", "jenkins.connection_tested"),
    ("jenkins_scan_started", "jenkins.scan_started"),
    ("jenkins_scan_cancelled", "jenkins.scan_cancelled"),
    ("jenkins_import", "jenkins.imported"),
    ("jenkins_draft_changed", "jenkins.draft_changed"),
    ("log_shipping_settings", "log_shipping.settings_changed"),
    ("log_shipping_switch", "log_shipping.switched"),
    ("log_shipping_reset", "log_shipping.reset"),
    ("log_shipping_tested", "log_shipping.tested"),
    ("log_shipping_template", "log_shipping.template_installed"),
    ("log_shipping_retention", "log_shipping.retention_set"),
    ("log_shipping_index", "log_shipping.index_created"),
    ("log_shipping_test_event", "log_shipping.test_event_sent"),
    (
        "log_shipping_test_event_removed",
        "log_shipping.test_event_removed",
    ),
];

/// The id to store: an old name becomes its new id, anything else stays as given.
pub fn canonical(id: &str) -> &str {
    LEGACY
        .iter()
        .find(|(old, _)| *old == id)
        .map_or(id, |(_, new)| new)
}

/// The category of an id that is not registered, guessed from its first word so that a
/// filter on categories still finds the entries other code writes.
pub fn guess_category(id: &str) -> Category {
    let first = id.split(['.', '_']).next().unwrap_or("");
    match first {
        "auth" | "login" | "logout" | "sso" | "password" | "session" | "setup" => Auth,
        "user" | "member" | "role" | "group" => Users,
        "project" | "pipeline" | "poll" => Projects,
        "runner" => Runners,
        "run" => Runs,
        "webhook" | "notification" | "notify" | "channel" | "opensearch" | "logship" | "log"
        | "github" | "integration" | "forge" | "token" => Integrations,
        "settings" | "setting" | "config" => Settings,
        "access" | "audit" | "security" => Security,
        _ => System,
    }
}

/// `project.something_changed` becomes "Project something changed".
pub fn humanize(id: &str) -> String {
    let words = id.replace(['.', '_'], " ");
    let mut chars = words.trim().chars();
    chars
        .next()
        .map_or_else(String::new, |c| c.to_uppercase().chain(chars).collect())
}

// ---- Words for numbers.

/// 192 seconds is "3 min 12 s", and 600 is "10 min".
pub fn human_duration(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, secs % 3600 / 60, secs % 60);
    match (h, m, s) {
        (0, 0, s) => format!("{s} s"),
        (0, m, 0) => format!("{m} min"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, 0, _) => format!("{h} h"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

#[allow(clippy::cast_precision_loss)]
pub fn human_bytes(bytes: i64) -> String {
    const KIB: f64 = 1024.0;
    let b = bytes.max(0) as f64;
    if b < KIB {
        format!("{bytes} B")
    } else if b < KIB * KIB {
        format!("{:.1} KiB", b / KIB)
    } else {
        format!("{:.1} MiB", b / KIB / KIB)
    }
}

pub fn ordinal(n: i64) -> String {
    let suffix = match (n % 100, n % 10) {
        (11..=13, _) => "th",
        (_, 1) => "st",
        (_, 2) => "nd",
        (_, 3) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// A stored value in words, for the text of an export. The UI formats the same values
/// itself, with the same rules.
pub fn format_value(kind: ValueType, value: Option<&str>) -> String {
    let Some(value) = value else {
        return "(none)".to_owned();
    };
    match kind {
        ValueType::Bool => (if value == "true" { "On" } else { "Off" }).to_owned(),
        ValueType::Duration => value
            .parse()
            .map_or_else(|_| value.to_owned(), human_duration),
        ValueType::Bytes => value.parse().map_or_else(|_| value.to_owned(), human_bytes),
        ValueType::List => {
            if value.is_empty() {
                "(empty)".to_owned()
            } else {
                value.split('\n').collect::<Vec<_>>().join(", ")
            }
        }
        ValueType::Secret => "changed".to_owned(),
        ValueType::LongText => format!("{} lines", value.lines().count()),
        ValueType::Diff => {
            let (added, removed) = value.lines().fold((0, 0), |(a, r), l| {
                (
                    a + i32::from(l.starts_with('+')),
                    r + i32::from(l.starts_with('-')),
                )
            });
            format!("{added} lines added, {removed} removed")
        }
        ValueType::Text | ValueType::Number | ValueType::Role => value.to_owned(),
    }
}

// ---- Sentences.

/// What a sentence is about, as the log stored it, and whether it still exists.
#[derive(Clone, Debug)]
pub struct Party {
    pub kind: &'static str,
    pub id: Option<i64>,
    pub name: String,
    pub exists: bool,
    /// What it is called now, if that is not what it was called then.
    pub current: Option<String>,
    /// The name the account has given itself, if it has one. A user's only.
    pub display: Option<String>,
}

impl Party {
    pub fn new(kind: &str, id: Option<i64>, name: &str) -> Self {
        Party {
            kind: ActorKind::parse(kind).map_or_else(
                || TargetKind::parse(kind).map_or("system", TargetKind::as_str),
                ActorKind::as_str,
            ),
            id,
            name: name.to_owned(),
            exists: true,
            current: None,
            display: None,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub actor: Option<Party>,
    pub target: Option<Party>,
    pub project: Option<Party>,
    pub value: String,
    pub value_kind: &'static str,
    pub count: Option<i64>,
    pub duration: Option<i64>,
    pub address: Option<String>,
    /// The labels of the fields that changed.
    pub fields: Vec<String>,
}

/// A piece of a sentence. The UI renders text as text, an entity as a link or a chip, and a
/// value in the style of its kind.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Part {
    Text {
        text: String,
    },
    Entity {
        kind: &'static str,
        id: Option<i64>,
        label: String,
        link: Option<String>,
        exists: bool,
        current: Option<String>,
        /// What is shown in place of `label`, which stays the address the log recorded.
        display: Option<String>,
    },
    Value {
        kind: &'static str,
        text: String,
    },
}

fn text(t: impl Into<String>) -> Part {
    Part::Text { text: t.into() }
}

fn value(kind: &'static str, t: impl Into<String>) -> Part {
    Part::Value {
        kind,
        text: t.into(),
    }
}

/// The page of a thing, if it exists and the reader may open it.
fn link(kind: &str, id: Option<i64>, exists: bool, admin: bool) -> Option<String> {
    let id = id?;
    match (kind, exists) {
        ("project", true) => Some(format!("/projects/{id}")),
        ("run", true) => Some(format!("/runs/{id}")),
        ("user", true) if admin => Some("/settings/users".to_owned()),
        ("runner", true) if admin => Some("/runners".to_owned()),
        _ => None,
    }
}

fn entity(p: &Party, admin: bool, fallback: &str) -> Part {
    let label = match (p.kind, p.name.is_empty(), p.id) {
        (_, false, _) => p.name.clone(),
        (_, true, Some(id)) if p.kind != "user" => format!("#{id}"),
        _ => fallback.to_owned(),
    };
    Part::Entity {
        kind: p.kind,
        id: p.id,
        label,
        link: link(p.kind, p.id, p.exists, admin),
        exists: p.exists,
        current: p.current.clone(),
        display: p.display.clone(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ph {
    Actor,
    Target,
    Project,
    Value,
    Count,
    CountOrdinal,
    Duration,
    Address,
    Fields,
}

fn placeholder(name: &str) -> Option<Ph> {
    Some(match name {
        "actor" => Ph::Actor,
        "target" => Ph::Target,
        "project" => Ph::Project,
        "value" => Ph::Value,
        "count" => Ph::Count,
        "count:ordinal" => Ph::CountOrdinal,
        "duration" => Ph::Duration,
        "address" => Ph::Address,
        "fields" => Ph::Fields,
        _ => return None,
    })
}

enum Tok<'a> {
    Lit(&'a str),
    Ph(Ph),
}

/// `Err` names the first placeholder that is not one of ours, or a brace that is not closed.
fn tokens(template: &str) -> Result<Vec<Tok<'_>>, String> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        if open > 0 {
            out.push(Tok::Lit(&rest[..open]));
        }
        let close = rest[open..]
            .find('}')
            .ok_or_else(|| format!("an open brace in {template:?}"))?;
        let name = &rest[open + 1..open + close];
        out.push(Tok::Ph(
            placeholder(name).ok_or_else(|| format!("the placeholder {{{name}}}"))?,
        ));
        rest = &rest[open + close + 1..];
    }
    if rest.contains('}') {
        return Err(format!("a stray brace in {template:?}"));
    }
    if !rest.is_empty() {
        out.push(Tok::Lit(rest));
    }
    Ok(out)
}

/// `Ok` if every placeholder of the template is one that exists.
#[cfg(test)]
pub fn check_template(template: &str) -> Result<(), String> {
    tokens(template).map(drop)
}

fn join_labels(labels: &[String]) -> String {
    let lower: Vec<String> = labels.iter().map(|l| l.to_lowercase()).collect();
    match lower.as_slice() {
        [] => "settings".to_owned(),
        [one] => one.clone(),
        [init @ .., last] => format!("{} and {last}", init.join(", ")),
    }
}

fn actor_part(actor: Option<&Party>, admin: bool) -> Part {
    let Some(a) = actor else {
        return text("Someone");
    };
    match a.kind {
        "system" => Part::Entity {
            kind: "system",
            id: None,
            label: "System".to_owned(),
            link: None,
            exists: true,
            current: None,
            display: None,
        },
        "anonymous" => Part::Entity {
            kind: "anonymous",
            id: None,
            label: "Someone".to_owned(),
            link: None,
            exists: true,
            current: None,
            display: None,
        },
        // A runner does things in a sentence, so it says what it is.
        "runner" => match entity(a, admin, "A runner") {
            Part::Entity { label, .. } if !a.name.is_empty() => Part::Entity {
                kind: a.kind,
                id: a.id,
                label: format!("Runner {label}"),
                link: link(a.kind, a.id, a.exists, admin),
                exists: a.exists,
                current: a.current.clone(),
                display: None,
            },
            other => other,
        },
        _ => entity(a, admin, "A user"),
    }
}

/// The sentence of `template` for these facts. `admin`: whether the reader may follow links
/// to users and runners.
pub fn render(template: &str, facts: &Facts, admin: bool) -> Vec<Part> {
    let mut parts: Vec<Part> = Vec::new();
    // A template that fails the completeness test never reaches here in a build that passes.
    for tok in tokens(template).unwrap_or_default() {
        match tok {
            Tok::Lit(l) => parts.push(text(l)),
            Tok::Ph(ph) => parts.push(match ph {
                Ph::Actor => actor_part(facts.actor.as_ref(), admin),
                Ph::Target => facts.target.as_ref().map_or_else(
                    || text("something"),
                    |t| entity(t, admin, "an unknown user"),
                ),
                Ph::Project => facts
                    .project
                    .as_ref()
                    .map_or_else(|| text("a project"), |p| entity(p, admin, "a project")),
                Ph::Value => value(
                    if facts.value_kind.is_empty() {
                        "text"
                    } else {
                        facts.value_kind
                    },
                    if facts.value.is_empty() {
                        "unknown"
                    } else {
                        &facts.value
                    },
                ),
                Ph::Count => value("count", facts.count.unwrap_or(1).to_string()),
                Ph::CountOrdinal => value("count", ordinal(facts.count.unwrap_or(1))),
                Ph::Duration => value("duration", human_duration(facts.duration.unwrap_or(0))),
                Ph::Address => value(
                    "address",
                    facts
                        .address
                        .clone()
                        .unwrap_or_else(|| "an unknown address".to_owned()),
                ),
                Ph::Fields => value("text", format!("the {}", join_labels(&facts.fields))),
            }),
        }
    }
    merge(parts)
}

/// The sentence of an id nobody registered: the id in words, and what it was done to.
pub fn render_fallback(id: &str, facts: &Facts, admin: bool) -> Vec<Part> {
    let mut parts = vec![text(humanize(id))];
    if let Some(t) = &facts.target {
        parts.push(text(": "));
        parts.push(entity(t, admin, "an unknown target"));
    }
    if let Some(a) = &facts.actor
        && !matches!(a.kind, "system" | "anonymous")
    {
        parts.push(text(" (by "));
        parts.push(entity(a, admin, "a user"));
        parts.push(text(")"));
    }
    merge(parts)
}

fn merge(parts: Vec<Part>) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    for part in parts {
        if let (Some(Part::Text { text: last }), Part::Text { text: next }) =
            (out.last_mut(), &part)
        {
            last.push_str(next);
        } else {
            out.push(part);
        }
    }
    out
}

/// The sentence as plain text, for exports and other consumers.
pub fn plain(parts: &[Part]) -> String {
    parts
        .iter()
        .map(|p| match p {
            Part::Text { text } | Part::Value { text, .. } => text.as_str(),
            Part::Entity { label, display, .. } => display.as_ref().unwrap_or(label).as_str(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_and_ordinals_read_like_people_say_them() {
        assert_eq!(human_duration(192), "3 min 12 s");
        assert_eq!(human_duration(600), "10 min");
        assert_eq!(human_duration(45), "45 s");
        assert_eq!(human_duration(3600), "1 h");
        assert_eq!(human_duration(3900), "1 h 5 min");
        assert_eq!(human_duration(-5), "0 s");
        assert_eq!(ordinal(1), "1st");
        assert_eq!(ordinal(2), "2nd");
        assert_eq!(ordinal(3), "3rd");
        assert_eq!(ordinal(11), "11th");
        assert_eq!(ordinal(12), "12th");
        assert_eq!(ordinal(22), "22nd");
        assert_eq!(ordinal(103), "103rd");
        assert_eq!(human_bytes(2 * 1024 * 1024), "2.0 MiB");
    }

    #[test]
    fn an_unregistered_id_is_still_a_sentence() {
        assert_eq!(
            humanize("project.something_changed"),
            "Project something changed"
        );
        assert_eq!(humanize("sso_login"), "Sso login");
        assert_eq!(humanize(""), "");
        let parts = render_fallback("project.something_changed", &Facts::default(), true);
        assert_eq!(plain(&parts), "Project something changed");
    }

    #[test]
    fn templates_with_unknown_placeholders_are_found() {
        assert!(check_template("{actor} did {target}").is_ok());
        assert!(check_template("{actor} did {nobody}").is_err());
        assert!(check_template("{actor").is_err());
        assert!(check_template("actor}").is_err());
    }
}
