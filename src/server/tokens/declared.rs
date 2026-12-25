//! Which routes an API token may use. Every route of the route table is named here, with
//! `None`, `Read` or `Write`, and a test fails for one that is missing: a new route is closed to
//! tokens until someone opens it on purpose. A route that is not found here is closed too.
//!
//! `Write` means a token of write scope. A role is still needed on top: the route's own
//! `Need`, judged against the user's role as it is now.

use axum::http::Method;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TokenUse {
    /// Refused, whoever the token belongs to.
    None,
    /// A token of either scope.
    Read,
    /// A token of write scope.
    Write,
}

use TokenUse::{None as No, Read, Write};

/// Method, path as in `routes()`, and what a token may do there.
pub const DECLARED: &[(&str, &str, TokenUse)] = &[
    // The UI: static files. They hold no data and need no credential.
    ("GET", "/", No),
    ("GET", "/login", No),
    ("GET", "/setup", No),
    ("GET", "/projects/new", No),
    ("GET", "/projects/{id}", No),
    ("GET", "/projects/{id}/edit", No),
    ("GET", "/runs/{id}", No),
    ("GET", "/runners", No),
    ("GET", "/settings", No),
    ("GET", "/settings/users", No),
    ("GET", "/settings/audit", No),
    ("GET", "/github", No),
    ("GET", "/github/handoff", No),
    ("GET", "/health", No),
    // Liveness, readiness and the metrics page: public, or behind their own secret.
    ("GET", "/healthz", No),
    ("GET", "/readyz", No),
    ("GET", "/metrics", No),
    // The user portal and the admin portal.
    ("GET", "/projects", No),
    ("GET", "/jobs", No),
    ("GET", "/account", No),
    ("GET", "/account/{*page}", No),
    ("GET", "/help", No),
    ("GET", "/help/{*page}", No),
    ("GET", "/mgmt", No),
    ("GET", "/mgmt/integrations/github", No),
    ("GET", "/mgmt/{*page}", No),
    ("GET", "/projects/{id}/activity", No),
    ("GET", "/projects/{id}/activity/{event}", No),
    ("GET", "/assets/{file}", No),
    // The runner packages and the install script: files, not data.
    ("GET", "/install/manifest.json", No),
    ("GET", "/install/SHA256SUMS", No),
    ("GET", "/install/packages/{file}", No),
    ("GET", "/install/runner.sh", No),
    ("GET", "/github/created", No),
    // Sessions, accounts and people: a token is never a way to change who may do what.
    ("GET", "/api/v1/session", No),
    ("POST", "/api/v1/login", No),
    ("POST", "/api/v1/logout", No),
    ("POST", "/api/v1/setup", No),
    ("POST", "/api/v1/password", No),
    ("GET", "/api/v1/users", No),
    ("POST", "/api/v1/users", No),
    ("POST", "/api/v1/users/{id}", No),
    ("POST", "/api/v1/users/{id}/access", No),
    ("GET", "/api/v1/users/{id}/avatar", No),
    ("GET", "/api/v1/audit", No),
    // The audit log and the event log: who changed what, and what happened. Admins, and members for their own projects.
    ("GET", "/api/v1/audit/integrity", No),
    ("GET", "/api/v1/audit/facets", No),
    ("POST", "/api/v1/audit/verify", No),
    ("POST", "/api/v1/audit/export", No),
    ("GET", "/api/v1/audit/{id}", No),
    ("GET", "/api/v1/events", No),
    ("GET", "/api/v1/events/{id}", No),
    ("GET", "/api/v1/projects/{id}/events", No),
    ("GET", "/api/v1/projects/{id}/events/{event}", No),
    ("GET", "/api/v1/settings/logs", No),
    ("POST", "/api/v1/settings/logs", No),
    // Log shipping: admin work, never for a token.
    ("GET", "/api/v1/shipping", No),
    ("POST", "/api/v1/shipping/settings", No),
    ("POST", "/api/v1/shipping/switch", No),
    ("POST", "/api/v1/shipping/reset", No),
    ("POST", "/api/v1/shipping/test", No),
    ("POST", "/api/v1/shipping/inspect", No),
    ("POST", "/api/v1/shipping/template", No),
    ("POST", "/api/v1/shipping/retention", No),
    ("POST", "/api/v1/shipping/index", No),
    ("POST", "/api/v1/shipping/test-event", No),
    ("POST", "/api/v1/shipping/test-event/remove", No),
    // Moving from Jenkins: admin work, never for a token.
    ("GET", "/api/v1/jenkins/connections", No),
    ("POST", "/api/v1/jenkins/connections", No),
    ("POST", "/api/v1/jenkins/test", No),
    ("POST", "/api/v1/jenkins/connections/{id}/remove", No),
    ("GET", "/api/v1/jenkins/connections/{id}/scan", No),
    ("POST", "/api/v1/jenkins/connections/{id}/scan", No),
    ("POST", "/api/v1/jenkins/connections/{id}/scan/cancel", No),
    ("GET", "/api/v1/jenkins/connections/{id}/jobs", No),
    ("POST", "/api/v1/jenkins/connections/{id}/import", No),
    ("GET", "/api/v1/jenkins/connections/{id}/report", No),
    ("GET", "/api/v1/jenkins/jobs/{id}", No),
    ("POST", "/api/v1/jenkins/jobs/{id}/draft", No),
    // Single sign-on: the person has no session yet (public), and the admin's own settings.
    ("GET", "/api/auth/oidc/{id}/start", No),
    ("GET", "/api/auth/oidc/{id}/callback", No),
    ("GET", "/api/v1/sso/providers", No),
    ("POST", "/api/v1/sso/providers", No),
    ("POST", "/api/v1/sso/providers/{id}", No),
    ("POST", "/api/v1/sso/providers/{id}/check", No),
    ("POST", "/api/v1/sso/providers/{id}/delete", No),
    ("GET", "/api/v1/sso/identities", No),
    ("POST", "/api/v1/sso/identities/{id}/unlink", No),
    ("GET", "/api/v1/settings/signin", No),
    ("POST", "/api/v1/settings/signin", No),
    // Bitbucket, and the webhook of a repository (public, and proven by the forge's signature).
    ("GET", "/api/v1/bitbucket", No),
    ("POST", "/api/v1/bitbucket/connect", No),
    ("POST", "/api/v1/bitbucket/projects", No),
    ("POST", "/api/v1/bitbucket/clone-token", No),
    ("POST", "/api/v1/bitbucket/clone-fallback", No),
    ("POST", "/api/v1/projects/{id}/connect", No),
    ("POST", "/api/v1/projects/{id}/disconnect", No),
    ("POST", "/api/v1/hooks/{key}", No),
    // Where finished runs are reported: admin work, and a project's choice of channels.
    ("GET", "/api/v1/channels", No),
    ("POST", "/api/v1/channels", No),
    ("POST", "/api/v1/channels/{id}", No),
    ("POST", "/api/v1/channels/{id}/delete", No),
    ("POST", "/api/v1/channels/{id}/test", No),
    ("GET", "/api/v1/projects/{id}/notifications", No),
    ("POST", "/api/v1/projects/{id}/notifications", No),
    ("GET", "/api/v1/health/stats", No),
    // The dashboard and the user's own sessions: for the person at the browser, not for a script.
    ("GET", "/api/v1/home", No),
    ("GET", "/api/v1/account/sessions", No),
    ("GET", "/api/v1/account/sign-ins", No),
    ("POST", "/api/v1/account/sessions/{id}/revoke", No),
    ("POST", "/api/v1/account/sessions/revoke_others", No),
    ("GET", "/api/v1/users/{id}/sessions", No),
    ("POST", "/api/v1/users/{id}/sessions/revoke_all", No),
    ("POST", "/api/v1/users/{id}/sessions/{session}/revoke", No),
    // Tokens themselves: one cannot make, list or revoke another.
    ("GET", "/api/v1/tokens", No),
    ("POST", "/api/v1/tokens", No),
    ("POST", "/api/v1/tokens/{id}/revoke", No),
    ("POST", "/api/v1/tokens/revoke-all", No),
    ("GET", "/api/v1/admin/tokens", No),
    ("POST", "/api/v1/admin/tokens/{id}/revoke", No),
    ("POST", "/api/v1/admin/api-settings", No),
    // What the API offers.
    ("GET", "/api/v1/openapi.json", No),
    ("GET", "/api/v1/me", Read),
    ("GET", "/api/v1/projects", Read),
    // Secrets: a value only goes in, and by a person with a session.
    ("GET", "/api/v1/projects/{id}/secrets", No),
    ("POST", "/api/v1/projects/{id}/secrets", No),
    ("POST", "/api/v1/projects/{id}/secrets/{name}/delete", No),
    // Registry logins are admin work, and a password only goes in by a person with a session.
    ("GET", "/api/v1/registries", No),
    ("POST", "/api/v1/registries", No),
    ("POST", "/api/v1/registries/{id}", No),
    ("POST", "/api/v1/registries/{id}/delete", No),
    ("POST", "/api/v1/registries/{id}/grants", No),
    (
        "POST",
        "/api/v1/registries/{id}/grants/{project}/delete",
        No,
    ),
    ("GET", "/api/v1/projects/{id}/registries", No),
    ("GET", "/api/v1/projects/{id}", Read),
    ("GET", "/api/v1/projects/{id}/runs", Read),
    ("POST", "/api/v1/projects/{id}/runs", Write),
    // The runs of every project the token reaches, by the same scope as the page of one project.
    ("GET", "/api/v1/runs", Read),
    ("GET", "/api/v1/runs/{id}", Read),
    // The whole log of a step, which the run itself shows only the newest part of.
    ("GET", "/api/v1/runs/{id}/steps/{idx}/log", Read),
    // A stream that outlives the request: it would have to ask the token again as it goes.
    ("GET", "/api/v1/runs/{id}/events", No),
    ("POST", "/api/v1/runs/{id}/cancel", Write),
    ("GET", "/api/v1/runs/{id}/timing", Read),
    // The security check. Running one again is starting a run. Exceptions are a person's own
    // decision, signed in: no token makes one.
    ("GET", "/api/v1/runs/{id}/findings", Read),
    ("POST", "/api/v1/runs/{id}/rerun", Write),
    ("GET", "/api/v1/projects/{id}/findings", Read),
    (
        "POST",
        "/api/v1/projects/{id}/findings/{finding}/exception",
        No,
    ),
    (
        "POST",
        "/api/v1/projects/{id}/findings/{finding}/exception/remove",
        No,
    ),
    (
        "POST",
        "/api/v1/projects/{id}/findings/{finding}/rating",
        No,
    ),
    // The files a step kept. Removing them stays in the UI.
    ("GET", "/api/v1/runs/{id}/steps/{idx}/artifact", Read),
    ("POST", "/api/v1/runs/{id}/steps/{idx}/artifact/delete", No),
    // The AI assistant: its connection is admin work.
    ("GET", "/api/v1/ai/settings", No),
    ("POST", "/api/v1/ai/settings", No),
    ("POST", "/api/v1/ai/test", No),
    // Agents: a read token may call it, and its tools that change something ask for write scope.
    ("POST", "/mcp", Read),
    // Sends data of a run out and may cost money: not for scripts.
    ("POST", "/api/v1/runs/{id}/explain", No),
    // What runs and where: admin work, not offered to tokens.
    ("POST", "/api/v1/projects", No),
    ("POST", "/api/v1/projects/{id}/settings", No),
    ("POST", "/api/v1/pipeline/validate", No),
    ("POST", "/api/v1/projects/{id}/pipeline", No),
    ("POST", "/api/v1/projects/{id}/pipeline/validate", No),
    ("GET", "/api/v1/runners", No),
    ("POST", "/api/v1/runners/token", No),
    ("POST", "/api/v1/runners/{id}/pause", No),
    ("POST", "/api/v1/runners/{id}/resume", No),
    ("POST", "/api/v1/runners/{id}/revoke", No),
    ("POST", "/api/v1/runners/{id}/projects", No),
    ("GET", "/api/v1/github", No),
    ("POST", "/api/v1/github/connect", No),
    ("POST", "/api/v1/github/projects", No),
    // Runners have credentials of their own.
    ("POST", "/api/v1/runner/register", No),
    ("POST", "/api/v1/runner/claim", No),
    ("POST", "/api/v1/runner/heartbeat", No),
    ("POST", "/api/v1/runner/runs/{id}/steps/{idx}/log", No),
    ("POST", "/api/v1/runner/runs/{id}/steps/{idx}", No),
    ("POST", "/api/v1/runner/runs/{id}/steps/{idx}/report", No),
    ("POST", "/api/v1/runner/runs/{id}/steps/{idx}/artifact", No),
    ("POST", "/api/v1/runner/runs/{id}/finish", No),
];

/// What a token may do on this route. Anything not declared is `None`.
pub fn declared(method: &Method, path: &str) -> TokenUse {
    DECLARED
        .iter()
        .find(|(m, p, _)| *m == method.as_str() && *p == path)
        .map_or(No, |(_, _, usage)| *usage)
}
