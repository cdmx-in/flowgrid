# Actions and events

Generated from `src/server/audit/registry.rs` by the test `the_table_of_actions_is_the_registry`: do not edit by hand. Run the tests with `UPDATE_GOLDEN=1` to write it again. The sentences are shown with Priya as the actor, the user raj, the project api-server and the runner build-01.

## Audit log

| Id | Title | Category | Tone | Icon | Sentence |
|---|---|---|---|---|---|
| `auth.setup_completed` | auth | success | shield_check | The first admin raj was created during setup |
| `auth.login` | auth | success | log_in | Priya signed in |
| `auth.login_failed` | auth | warning | shield_alert | Sign-in failed for raj from 10.0.0.5 (3rd attempt in 10 minutes) |
| `auth.lockout` | auth | danger | lock | Sign-in for raj is locked for 10 minutes after repeated failures from 10.0.0.5 |
| `auth.logout` | auth | neutral | log_out | Priya signed out |
| `auth.password_changed` | auth | info | key | Priya changed their password |
| `auth.password_change_failed` | auth | warning | key | Priya gave a wrong current password when changing their password |
| `user.created` | users | success | user_plus | Priya created the user raj |
| `user.disabled` | users | warning | user_off | Priya disabled the user raj |
| `user.enabled` | users | success | user | Priya enabled the user raj |
| `user.admin_granted` | users | warning | shield | Priya made raj an admin |
| `user.admin_revoked` | users | warning | shield | Priya took the admin role from raj |
| `user.password_reset` | users | warning | key | Priya reset the password of raj |
| `member.added` | users | success | user_plus | Priya gave raj access to api-server as maintainer |
| `member.role_changed` | users | info | users | Priya changed the access of raj to api-server to maintainer |
| `member.removed` | users | warning | user_off | Priya removed raj from api-server |
| `project.created` | projects | success | folder_plus | Priya created the project api-server |
| `project.updated` | projects | info | settings | Priya changed the name and runner labels of api-server |
| `finding.excepted` | projects | warning | ban | Priya made an exception for a security finding of api-server |
| `finding.exception_removed` | projects | info | settings | Priya removed a security exception of api-server |
| `finding.rated` | projects | info | activity | Priya said whether the AI was right about a finding of api-server |
| `project.pipeline_changed` | projects | info | file_code | Priya changed the pipeline of api-server |
| `project.github_connected` | projects | success | github | Priya connected the repository api-server |
| `run.triggered` | runs | info | play | Priya started run #42 of api-server |
| `run.cancel_requested` | runs | warning | ban | Priya cancelled run #42 of api-server |
| `secret.created` | security | success | key | Priya added the secret NPM_TOKEN to api-server |
| `secret.replaced` | security | warning | key | Priya replaced the secret NPM_TOKEN of api-server |
| `secret.deleted` | security | warning | trash | Priya deleted the secret NPM_TOKEN of api-server |
| `registry.created` | security | success | key | Priya added the registry login GitHub |
| `registry.replaced` | security | warning | key | Priya replaced the registry login GitHub |
| `registry.deleted` | security | warning | trash | Priya deleted the registry login GitHub |
| `registry.granted` | security | warning | key | Priya let api-server pull with the registry login GitHub |
| `registry.revoked` | security | info | key | Priya stopped api-server pulling with the registry login GitHub |
| `artifact.deleted` | runs | warning | trash | Priya removed kept files of run #42 of api-server |
| `runner.registered` | runners | success | server | Runner build-01 registered |
| `runner.token_created` | runners | info | key | Priya created a dedicated runner registration token |
| `runner.paused` | runners | warning | pause | Priya paused runner build-01 |
| `runner.resumed` | runners | success | play | Priya resumed runner build-01 |
| `runner.revoked` | runners | danger | ban | Priya revoked runner build-01 |
| `runner.scope_changed` | runners | info | settings | Priya changed which projects runner build-01 serves |
| `github.connect_started` | integrations | info | github | Priya started connecting GitHub |
| `github.app_connected` | integrations | success | github | Priya connected the GitHub app flowgrid-ci |
| `settings.log_retention_changed` | settings | info | settings | Priya changed the log retention settings |
| `settings.signin_changed` | settings | warning | key | Priya changed how people sign in |
| `access.denied` | security | warning | shield_alert | Priya tried to change api-server without permission |
| `access.denials_suppressed` | security | warning | shield_alert | Priya was refused again and again: the rest of this hour is counted in the event log |
| `audit.exported` | security | info | download | Priya exported the audit log as csv |
| `audit.chain_broken` | security | danger | shield_alert | The audit log chain is broken at entry 17 |
| `audit.pruned` | security | info | scissors | 1200 audit entries up to entry 1200 were pruned |
| `token.created` | auth | info | key | Priya made an API token for something |
| `token.revoked` | auth | warning | ban | Priya revoked an API token of something |
| `token.revoked_all` | auth | warning | ban | Priya revoked the API tokens of raj |
| `token.expired_used` | security | warning | shield_alert | An expired API token of raj was used |
| `token.no_expiry_allowed` | settings | warning | settings | Priya allowed API tokens that never expire |
| `token.no_expiry_disallowed` | settings | info | settings | Priya stopped allowing API tokens that never expire |
| `session.revoked` | auth | info | log_out | Priya signed out a session of something |
| `session.others_revoked` | auth | info | log_out | Priya signed out their other sessions |
| `session.all_revoked` | auth | info | log_out | Priya signed out every session of raj |
| `auth.sso_login` | auth | info | log_in | Priya signed in with single sign-on |
| `auth.sso_login_failed` | auth | warning | shield_alert | A single sign-on attempt was refused |
| `user.sso_created` | users | info | user_plus | raj was created at the first sign-in with single sign-on |
| `user.sso_linked` | users | info | plug | raj was linked to a single sign-on provider |
| `user.sso_unlinked` | users | warning | ban | Priya unlinked a single sign-on provider from raj |
| `sso.provider_created` | integrations | info | plug | Priya added a single sign-on provider |
| `sso.provider_updated` | integrations | info | settings | Priya changed a single sign-on provider |
| `sso.provider_deleted` | integrations | warning | trash | Priya deleted a single sign-on provider |
| `user.email_changed` | users | info | user | Priya set the email of raj |
| `user.name_changed` | users | info | user | Priya set the name of raj |
| `notification.channel_added` | integrations | info | plug | Priya added the notification channel |
| `notification.channel_changed` | integrations | info | settings | Priya changed the notification channel |
| `notification.channel_deleted` | integrations | warning | trash | Priya deleted the notification channel |
| `notification.channel_tested` | integrations | info | rocket | Priya sent a test notification to |
| `notification.project_subscribed` | projects | info | settings | Priya changed which notifications api-server sends |
| `notification.project_unsubscribed` | projects | info | ban | Priya stopped a notification channel for api-server |
| `bitbucket.connected` | integrations | info | plug | Priya connected a Bitbucket workspace |
| `bitbucket.clone_token_set` | integrations | info | key | Priya set the token that runners clone Bitbucket repositories with |
| `bitbucket.clone_fallback_accepted` | integrations | warning | shield_alert | Priya let runners clone Bitbucket repositories with the access token |
| `bitbucket.clone_fallback_withdrawn` | integrations | info | ban | Priya stopped giving runners the Bitbucket access token |
| `project.connected` | projects | warning | plug | Priya connected api-server to a repository |
| `project.disconnected` | projects | warning | plug | Priya disconnected api-server from its repository |
| `ai.settings_changed` | integrations | warning | settings | Priya changed the AI assistant's settings |
| `ai.tested` | integrations | info | activity | Priya tested the connection to the AI assistant |
| `ai.asked` | integrations | info | activity | Priya asked the AI assistant about run #42 of api-server |
| `ai.judged` | integrations | info | activity | Priya asked the AI assistant about a finding of run #42 of api-server |
| `jenkins.connection_added` | integrations | info | plug | Priya added a Jenkins connection |
| `jenkins.connection_changed` | integrations | info | settings | Priya changed a Jenkins connection |
| `jenkins.connection_removed` | integrations | warning | trash | Priya removed a Jenkins connection |
| `jenkins.connection_tested` | integrations | info | activity | Priya tested a Jenkins connection |
| `jenkins.scan_started` | integrations | info | play | Priya started a scan of a Jenkins server |
| `jenkins.scan_cancelled` | integrations | warning | ban | Priya cancelled a scan of a Jenkins server |
| `jenkins.imported` | integrations | info | download | Priya imported Jenkins jobs |
| `jenkins.draft_changed` | integrations | info | file_code | Priya edited the draft pipeline of a Jenkins job |
| `log_shipping.settings_changed` | settings | info | settings | Priya changed the log shipping settings |
| `log_shipping.switched` | settings | info | pause | Priya switched log shipping |
| `log_shipping.reset` | settings | warning | refresh | Priya reset log shipping: everything is shipped again |
| `log_shipping.tested` | settings | info | activity | Priya tested the OpenSearch connection |
| `log_shipping.template_installed` | settings | info | settings | Priya prepared the OpenSearch index template |
| `log_shipping.retention_set` | settings | warning | clock | Priya set the OpenSearch retention policy |
| `log_shipping.index_created` | settings | info | hash | Priya created the first OpenSearch index |
| `log_shipping.test_event_sent` | settings | info | rocket | Priya sent a test event to OpenSearch |
| `log_shipping.test_event_removed` | settings | info | trash | Priya removed the test event from OpenSearch |

## Event log

| Id | Title | Category | Tone | Icon | Sentence |
|---|---|---|---|---|---|
| `run.created` | runs | info | rocket | Run #42 of api-server was created (push to branch main) |
| `run.started` | runs | info | play | Runner build-01 started run #42 of api-server |
| `run.secrets_sent` | security | info | key | Runner build-01 was given NPM_TOKEN for run #42 of api-server |
| `run.succeeded` | runs | success | check_circle | Run #42 of api-server succeeded after 3 min 12 s |
| `run.failed` | runs | danger | x_circle | Run #42 of api-server failed after 3 min 12 s |
| `run.timed_out` | runs | warning | clock | Run #42 of api-server timed out after 3 min 12 s |
| `run.cancelled` | runs | neutral | ban | Run #42 of api-server was cancelled after 3 min 12 s |
| `run.lost` | runs | danger | alert_triangle | Run #42 of api-server was lost after 3 min 12 s |
| `run.skipped` | runs | neutral | skip | Run #42 of api-server was skipped: pull request from a fork: not run |
| `runner.registered` | runners | success | server | Runner build-01 registered |
| `runner.online` | runners | success | wifi | Runner build-01 came online |
| `runner.offline` | runners | warning | wifi_off | Runner build-01 went offline |
| `runner.paused` | runners | warning | pause | Runner build-01 was paused by Priya |
| `runner.resumed` | runners | success | play | Runner build-01 was resumed by Priya |
| `runner.revoked` | runners | danger | ban | Runner build-01 was revoked by Priya |
| `poll.failed` | projects | warning | alert_triangle | Polling of api-server started failing: GitHub answered 502 |
| `poll.recovered` | projects | success | check_circle | Polling of api-server recovered |
| `forge.rate_limited` | integrations | warning | clock | The GitHub rate limit was reached: polling is paused for 10 min |
| `forge.rate_limit_ended` | integrations | success | check_circle | The GitHub rate limit ended: polling resumed |
| `webhook.rejected` | security | danger | shield_alert | 3 webhook deliveries from 10.0.0.5 were rejected: bad signature |
| `integration.failed` | integrations | danger | plug | GitHub is failing: connection refused |
| `integration.recovered` | integrations | success | plug | GitHub recovered |
| `auth.signed_in` | auth | success | log_in | Priya signed in |
| `auth.signed_out` | auth | neutral | log_out | Priya signed out |
| `auth.locked_out` | auth | danger | lock | Sign-in for raj is locked after repeated failures from 10.0.0.5 |
| `auth.unknown_user_attempts` | auth | warning | shield_alert | 3 sign-in attempts with unknown emails from 10.0.0.5 |
| `auth.sessions_ended` | auth | info | log_out | 3 sessions of raj were ended: password reset |
| `access.denied` | security | warning | shield_alert | Priya tried to open api-server without access |
| `system.started` | system | info | activity | Flowgrid started (0.1.0) |
| `system.setup_completed` | system | success | shield_check | raj was set up as the first admin |
| `system.events_pruned` | system | neutral | scissors | 3 old events were removed |
| `system.artifacts_expired` | system | neutral | scissors | 3 old sets of kept files were removed |
| `audit.verified` | security | success | shield_check | The audit log was verified up to entry 1200 |
| `audit.chain_broken` | security | danger | shield_alert | The audit log chain is broken at entry 1200 |

