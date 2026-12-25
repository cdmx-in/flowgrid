-- One realistic row (or a few) in every table of the schema, for the introspection tests in
-- schema_tests.rs. Placeholders only: hosts are *.invalid, secrets are an empty sealed blob.
-- Order follows the foreign keys.

INSERT INTO users (id, email, password_hash, is_admin) VALUES
  (1, 'admin@example.invalid', 'hash-placeholder', 1),
  (2, 'dev@example.invalid', '', 0);
INSERT INTO user_avatars (user_id, mime, image, hash) VALUES (2, 'image/png', x'00', 'hash-placeholder');

INSERT INTO sso_providers (id, name, kind, issuer_url, client_id, client_secret, create_users, link_by_email, enabled, created_at)
  VALUES (1, 'Company', 'generic', 'https://sso.example.invalid', 'client-placeholder', x'00', 1, 1, 1, 1700000000);
INSERT INTO sso_provider_scopes (sso_provider_id, position, scope) VALUES (1, 0, 'openid'), (1, 1, 'email');
INSERT INTO sso_provider_domains (sso_provider_id, position, domain) VALUES (1, 0, 'example.invalid');
INSERT INTO sso_provider_groups (sso_provider_id, role, position, name) VALUES (1, 'allowed', 0, 'Engineering'), (1, 'admin', 0, 'CI admins');
INSERT INTO user_identities (id, user_id, sso_provider_id, issuer_url, sub, email, created_at, last_login_at)
  VALUES (1, 2, 1, 'https://sso.example.invalid', 'subject-1', 'dev@example.invalid', 1700000000, 1700000100);
INSERT INTO sessions (token_hash, user_id, expires_at, user_agent, client_address) VALUES
  ('session-hash-1', 1, 1700043200, 'test', '192.0.2.1');
INSERT INTO sessions (token_hash, user_id, expires_at, sso_provider_id, id_token) VALUES
  ('session-hash-2', 2, 1700043200, 1, x'00');

INSERT INTO github_app (id, github_app_id, slug, github_client_id, private_key)
  VALUES (1, 4242, 'flowgrid-test', 'client-placeholder', x'00');
INSERT INTO bitbucket_workspace (id, slug, token, clone_token, clone_fallback_at)
  VALUES (1, 'acme', x'00', x'00', 0);
INSERT INTO bitbucket_clone_scopes (bitbucket_workspace_id, position, scope) VALUES (1, 0, 'repository');

-- A project of each kind. The database makes the url source row and the poll rows.
INSERT INTO projects (id, name) VALUES (1, 'by-url');
UPDATE project_url_sources SET repo_url = 'https://git.example.invalid/team/by-url',
  pipeline = 'steps: [{name: build, image: alpine, run: "true"}]' WHERE project_id = 1;
INSERT INTO projects (id, name, source_kind) VALUES (2, 'acme/on-github', 'github');
INSERT INTO project_github_sources (project_id, github_repo_id, github_installation_id, full_name)
  VALUES (2, 1001, 9, 'acme/on-github');
INSERT INTO projects (id, name, source_kind) VALUES (3, 'acme/on-bitbucket', 'bitbucket');
INSERT INTO project_bitbucket_sources (project_id, bitbucket_repo_uuid, full_name)
  VALUES (3, '{00000000-0000-0000-0000-000000000001}', 'acme/on-bitbucket');
UPDATE project_polls SET baselined = 1, poll_error = 'GitHub answered 502' WHERE project_id = 2;
-- Connected in place: it was added by URL, with steps of its own.
INSERT INTO project_former_url_sources (project_id, pipeline)
  VALUES (2, 'steps: [{name: build, image: alpine, run: "true"}]');
INSERT INTO project_labels (project_id, label) VALUES (1, 'linux'), (1, 'arm64'), (2, 'linux');
INSERT INTO project_hooks (project_id, hook_key, hook_secret, forge_hook_id, last_delivery_at)
  VALUES (2, 'hook-key-placeholder', x'00', '77', 1700000500);
INSERT INTO project_refs (project_id, kind, ref_name, sha) VALUES
  (2, 'branch', 'main', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa'),
  (2, 'tag', 'v1', 'bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb'),
  (2, 'pr', '7', 'cccccccccccccccccccccccccccccccccccccccc');
INSERT INTO members (user_id, project_id, role) VALUES (2, 1, 'maintainer'), (2, 2, 'viewer');

INSERT INTO project_secrets (id, project_id, name, value, updated_at, updated_by_user_id)
  VALUES (1, 2, 'DEPLOY_KEY', x'00', 1700000000, 2);
INSERT INTO project_secret_refs (project_secret_id, kind, pattern) VALUES (1, 'branch', 'main'), (1, 'tag', 'v*');

INSERT INTO registry_logins (id, registry, username, password, updated_at, updated_by_user_id)
  VALUES (1, 'ghcr.io', 'acme-bot', x'00', 1700000000, 1), (2, 'docker.io', 'acme', x'00', 1700000000, 2);
INSERT INTO registry_grants (project_id, registry, registry_login_id, pull)
  VALUES (1, 'ghcr.io', 1, 'acme/*'), (2, 'ghcr.io', 1, 'acme/app'), (2, 'docker.io', 2, '*');

INSERT INTO runners (id, name, capacity, credential_hash, protocol_version, restricted, last_seen_at)
  VALUES (1, 'build-01', 2, 'credential-hash-1', 2, 1, 1700000200);
INSERT INTO runner_labels (runner_id, label) VALUES (1, 'linux'), (1, 'arm64'), (1, 'gpu');
INSERT INTO runner_projects (runner_id, project_id) VALUES (1, 1);
INSERT INTO registration_tokens (token_hash, restricted, expires_at) VALUES ('registration-hash', 0, 1700003600);

INSERT INTO runs (id, project_id, number, state, kind, ref_name, branch, sha, author, message, job, runner_id,
                  lease_expires_at, status_sent, created_at, started_at)
  VALUES (1, 1, 1, 'running', 'manual', '', '', '', 'Dev', 'by hand', '{"steps":[]}', 1,
          1700000300, '', 1700000000, 1700000010);
INSERT INTO runs (id, project_id, number, state, kind, ref_name, branch, sha, created_at, finished_at, status_sent)
  VALUES (2, 2, 1, 'success', 'branch', 'main', 'main', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
          1700000000, 1700000050, 'success');
INSERT INTO runs (id, project_id, number, state, created_at, available_at) VALUES (3, 1, 2, 'queued', 1700000060, 1700000070);
INSERT INTO steps (run_id, step_index, name, state, exit_code) VALUES
  (1, 0, 'checkout', 'success', 0), (1, 1, 'build', 'running', NULL), (2, 0, 'checkout', 'success', 0);
INSERT INTO artifacts (id, run_id, step_index, name, sha256, size, created_at) VALUES
  (1, 1, 1, 'build', '0000000000000000000000000000000000000000000000000000000000000000', 10, 1700000100);

INSERT INTO api_tokens (id, user_id, name, public_id, secret_hash, scope, all_projects, expires_at, created_at, last_used_at, last_used_address)
  VALUES (1, 2, 'ci script', 'abcdefghijkl', '0000000000000000000000000000000000000000000000000000000000000000',
          'read', 0, 1800000000, 1700000000, 1700000100, '192.0.2.7');
INSERT INTO api_token_projects (api_token_id, project_id) VALUES (1, 1);

INSERT INTO notify_channels (id, name, kind, secret, chat_hint) VALUES (1, 'team chat', 'chat', x'00', 'abcd');
INSERT INTO notify_channels (id, name, kind, secret, mail_host, mail_port, mail_tls, mail_username, mail_from)
  VALUES (2, 'team mail', 'email', x'00', 'smtp.example.invalid', 587, 'starttls', 'ci', 'ci@example.invalid');
INSERT INTO notify_channels (id, name, kind, secret, whatsapp_phone_number_id, whatsapp_template, whatsapp_language)
  VALUES (3, 'team phone', 'whatsapp', x'00', '100000000000001', 'flowgrid_run_finished', 'en_US');
INSERT INTO notify_channel_recipients (notify_channel_id, position, address) VALUES
  (2, 0, 'dev@example.invalid'), (2, 1, 'ops@example.invalid'), (3, 0, '+15555550100');
INSERT INTO notify_channel_projects (notify_channel_id, project_id) VALUES (1, 1);
INSERT INTO notify_subscriptions (project_id, notify_channel_id, rule) VALUES (1, 1, 'failures'), (2, 2, 'all');
INSERT INTO notify_outbox (id, run_id, notify_channel_id, event, created_at) VALUES (1, 2, 1, '{}', 1700000060);
INSERT INTO notify_outbox (id, run_id, notify_channel_id, event, created_at) VALUES (2, 2, 3, '{}', 1700000060);
INSERT INTO notify_outbox_deliveries (notify_outbox_id, recipient_hash)
  VALUES (2, '0000000000000000000000000000000000000000000000000000000000000000');

INSERT INTO jenkins_connections (id, name, base_url, username, token_sealed, allow_plain_http,
                                 plain_http_acknowledged_at, plain_http_acknowledged_by_user_id, created_by_user_id, created_at, updated_at)
  VALUES (1, 'Legacy', 'http://jenkins.example.invalid', 'svc', x'00', 1, 1700000000, 1, 1, 1700000000, 1700000000);
INSERT INTO jenkins_scans (id, jenkins_connection_id, state, started_by_user_id, started_at, finished_at)
  VALUES (1, 1, 'done', 1, 1700000000, 1700000020);
INSERT INTO jenkins_scan_notes (id, jenkins_scan_id, note) VALUES (1, 1, 'one folder was skipped');
INSERT INTO jenkins_jobs (id, jenkins_connection_id, path, kind, classification, status, project_id, imported_at, seen_at, updated_at)
  VALUES (1, 1, 'team/build', 'freestyle', 'ready', 'imported', 1, 1700000030, 1700000020, 1700000030);
INSERT INTO jenkins_job_findings (id, jenkins_job_id, position, code, severity) VALUES (1, 1, 0, 'plugin_unknown', 'warn');
INSERT INTO jenkins_job_facts (jenkins_job_id, position, fact_label, fact_value) VALUES (1, 0, 'Triggers', 'poll scm');
INSERT INTO jenkins_job_labels (jenkins_job_id, label, runner_label) VALUES (1, 'docker', 'docker');
INSERT INTO jenkins_job_plugins (jenkins_job_id, plugin) VALUES (1, 'git');
INSERT INTO jenkins_plugins (jenkins_connection_id, short_name, version) VALUES (1, 'git', '5.0');
INSERT INTO jenkins_nodes (id, jenkins_connection_id, name, executors) VALUES (1, 1, 'agent-1', 2);
INSERT INTO jenkins_node_labels (jenkins_node_id, label) VALUES (1, 'docker');

UPDATE log_shipping_destinations SET enabled = 1, url = 'https://logs.example.invalid:9200' WHERE id = 1;
INSERT INTO log_shipping_step_offsets (log_shipping_destination_id, run_id, step_index, shipped_offset, is_done) VALUES (1, 2, 0, 120, 1);
INSERT INTO log_shipping_streams (log_shipping_destination_id, stream, last_shipped_id) VALUES (1, 'audit_events', 1), (1, 'run_events', 1);

-- The logs name their subjects with no foreign key: user 99 and project 98 do not exist, on purpose.
INSERT INTO audit_entries (id, created_at, action, category, actor_kind, actor_id, actor_name, actor_role, actor_is_admin,
                           via, target_kind, target_id, target_name, project_id, project_name)
  VALUES (1, 1700000000, 'user.disabled', 'users', 'user', 1, 'admin', 'admin', 1, 'session', 'user', 99, 'gone', 98, 'gone');
INSERT INTO audit_changes (id, audit_entry_id, position, field, value_type, before_value, after_value)
  VALUES (1, 1, 0, 'disabled', 'bool', 'false', 'true');
UPDATE audit_chain SET head_id = 1 WHERE id = 1;
INSERT INTO events (id, created_at, last_occurred_at, action, category, actor_kind, target_kind, target_id, target_name,
                    project_id, project_name)
  VALUES (1, 1700000000, 1700000000, 'run.created', 'runs', 'system', 'run', 1, '#1', 98, 'gone');
INSERT INTO event_states (state_key, state_value, changed_at) VALUES ('runner:1', 'online', 1700000000);

INSERT INTO ai_settings (id, enabled, base_url, model, updated_at)
  VALUES (1, 1, 'https://llm.example.invalid/v1', 'model', 0);
INSERT INTO findings (id, project_id, fingerprint, tool, rule_name, severity, path, title,
                      first_seen_at, last_seen_at)
  VALUES (1, 1, 'ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff', 'gitleaks', 'rule', 'high', 'a.py', 'title', 1, 1);
INSERT INTO run_findings (run_id, finding_id, line, occurrences, is_new)
  SELECT MIN(id), 1, 1, 1, 1 FROM runs WHERE project_id = 1;
