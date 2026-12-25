// Generated from migrations/0001_init.sql by `UPDATE_ENTITIES=1 cargo test --bin flowgrid entity_tests`.
// Do not edit by hand: a test fails when this file and the schema differ.

// Generated code: most of it is not used yet, and every table has its entity anyway.
#![allow(dead_code, unused_imports)]

pub mod ai_settings;
pub mod api_settings;
pub mod api_token_projects;
pub mod api_tokens;
pub mod artifacts;
pub mod audit_chain;
pub mod audit_changes;
pub mod audit_entries;
pub mod bitbucket_clone_scopes;
pub mod bitbucket_workspace;
pub mod event_states;
pub mod events;
pub mod findings;
pub mod github_app;
pub mod jenkins_connections;
pub mod jenkins_job_facts;
pub mod jenkins_job_findings;
pub mod jenkins_job_labels;
pub mod jenkins_job_plugins;
pub mod jenkins_jobs;
pub mod jenkins_node_labels;
pub mod jenkins_nodes;
pub mod jenkins_plugins;
pub mod jenkins_scan_notes;
pub mod jenkins_scans;
pub mod log_settings;
pub mod log_shipping_destinations;
pub mod log_shipping_step_offsets;
pub mod log_shipping_streams;
pub mod members;
pub mod notify_channel_projects;
pub mod notify_channel_recipients;
pub mod notify_channels;
pub mod notify_outbox;
pub mod notify_outbox_deliveries;
pub mod notify_subscriptions;
pub mod project_bitbucket_sources;
pub mod project_former_url_sources;
pub mod project_github_sources;
pub mod project_hooks;
pub mod project_labels;
pub mod project_polls;
pub mod project_refs;
pub mod project_secret_refs;
pub mod project_secrets;
pub mod project_url_sources;
pub mod projects;
pub mod registration_tokens;
pub mod registry_grants;
pub mod registry_logins;
pub mod run_findings;
pub mod runner_labels;
pub mod runner_projects;
pub mod runners;
pub mod runs;
pub mod sessions;
pub mod signin_settings;
pub mod sso_provider_domains;
pub mod sso_provider_groups;
pub mod sso_provider_scopes;
pub mod sso_providers;
pub mod steps;
pub mod user_avatars;
pub mod user_identities;
pub mod users;

/// What each entity says of its table, for the test that compares them with the schema.
#[cfg(test)]
pub(in crate::server::db) fn described() -> Vec<super::entity_tests::Described> {
    use super::entity_tests::describe;
    vec![
        describe::<ai_settings::Entity>(),
        describe::<api_settings::Entity>(),
        describe::<api_token_projects::Entity>(),
        describe::<api_tokens::Entity>(),
        describe::<artifacts::Entity>(),
        describe::<audit_chain::Entity>(),
        describe::<audit_changes::Entity>(),
        describe::<audit_entries::Entity>(),
        describe::<bitbucket_clone_scopes::Entity>(),
        describe::<bitbucket_workspace::Entity>(),
        describe::<event_states::Entity>(),
        describe::<events::Entity>(),
        describe::<findings::Entity>(),
        describe::<github_app::Entity>(),
        describe::<jenkins_connections::Entity>(),
        describe::<jenkins_job_facts::Entity>(),
        describe::<jenkins_job_findings::Entity>(),
        describe::<jenkins_job_labels::Entity>(),
        describe::<jenkins_job_plugins::Entity>(),
        describe::<jenkins_jobs::Entity>(),
        describe::<jenkins_node_labels::Entity>(),
        describe::<jenkins_nodes::Entity>(),
        describe::<jenkins_plugins::Entity>(),
        describe::<jenkins_scan_notes::Entity>(),
        describe::<jenkins_scans::Entity>(),
        describe::<log_settings::Entity>(),
        describe::<log_shipping_destinations::Entity>(),
        describe::<log_shipping_step_offsets::Entity>(),
        describe::<log_shipping_streams::Entity>(),
        describe::<members::Entity>(),
        describe::<notify_channel_projects::Entity>(),
        describe::<notify_channel_recipients::Entity>(),
        describe::<notify_channels::Entity>(),
        describe::<notify_outbox::Entity>(),
        describe::<notify_outbox_deliveries::Entity>(),
        describe::<notify_subscriptions::Entity>(),
        describe::<project_bitbucket_sources::Entity>(),
        describe::<project_former_url_sources::Entity>(),
        describe::<project_github_sources::Entity>(),
        describe::<project_hooks::Entity>(),
        describe::<project_labels::Entity>(),
        describe::<project_polls::Entity>(),
        describe::<project_refs::Entity>(),
        describe::<project_secret_refs::Entity>(),
        describe::<project_secrets::Entity>(),
        describe::<project_url_sources::Entity>(),
        describe::<projects::Entity>(),
        describe::<registration_tokens::Entity>(),
        describe::<registry_grants::Entity>(),
        describe::<registry_logins::Entity>(),
        describe::<run_findings::Entity>(),
        describe::<runner_labels::Entity>(),
        describe::<runner_projects::Entity>(),
        describe::<runners::Entity>(),
        describe::<runs::Entity>(),
        describe::<sessions::Entity>(),
        describe::<signin_settings::Entity>(),
        describe::<sso_provider_domains::Entity>(),
        describe::<sso_provider_groups::Entity>(),
        describe::<sso_provider_scopes::Entity>(),
        describe::<sso_providers::Entity>(),
        describe::<steps::Entity>(),
        describe::<user_avatars::Entity>(),
        describe::<user_identities::Entity>(),
        describe::<users::Entity>(),
    ]
}
