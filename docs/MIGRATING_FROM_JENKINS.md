# Migrating from Jenkins

**Status: built. Tested against a fake Jenkins, and once, read-only and from the command line,
against a real one.** The importer and its tests were written from Jenkins' documented JSON API
and from sample `config.xml` files. A fake can share its author's misreadings. The real run
(225 jobs) shows that the client and the reader work on a real server. **It was made with the
first version of the rules.** The rules were made stricter afterwards: they only raise
severities and add findings, nothing moved to a better class, and nothing needs a draft that did
not have one. **The real Jenkins was not scanned again**, so the number of jobs that were not
ready in that run still holds as a count of jobs that were not ready, and the per-code counts of
that run are not the current ones. Nothing in this repository's tests talks to a real Jenkins,
and the web wizard has not been used against one. What was and was not verified is in
[STATUS.md](STATUS.md#jenkins-importer-what-was-verified).

Flowgrid does not run Jenkinsfiles, and there is no drop-in path
([PLAN.md](PLAN.md#6-migrating-from-jenkins)). What exists is a reader: it connects to a Jenkins
with a read-only token, lists every job, says honestly what each one needs, writes a draft
`.flowgrid.yml` where a faithful one is possible, and, from the web page, creates Flowgrid
projects from the jobs you pick. It never runs Groovy, never starts a build, never changes
anything in Jenkins.

## Who it is for

An admin who moves a Jenkins estate over a repository at a time, and wants to know first how
much of it is plain shell. The answer is a report with four classes (below), the reasons for
each job, and drafts to edit.

## Two ways

| | Where | Creates projects | Needs |
|---|---|---|---|
| Web wizard | Admin > Integrations > Jenkins import (`/mgmt/integrations/jenkins`), admins only | Yes, after a preview | A running server |
| `flowgrid migrate jenkins` | Any host with the binary | No. It writes a report and drafts into a directory | Nothing but the binary and network access to Jenkins |

Both use the same reader, so they give the same classes and the same drafts.

## What you need on the Jenkins side

A user, and an API token of that user (the user's menu, Configure, API token). Use a user that
can only read. The importer sends the token as HTTP Basic credentials and only ever with `GET`.

| Flowgrid reads | Jenkins endpoint | Needed | If it is refused |
|---|---|---|---|
| Who the token is, the version | `whoAmI/api/json`, `me/api/json`, the `X-Jenkins` header | Any logged-in user | The scan stops |
| The job list | `api/json?tree=jobs[name,_class]`, once per folder | Read access to the jobs | The scan stops. A folder that cannot be read is skipped, and the scan then counts as partial: nothing is deleted after it |
| Each job's configuration | `job/<name>/config.xml` | Reading a job's configuration. In Jenkins' permission model that is Item/ExtendedRead or Configure (from its documentation, not tried here) | A job seen before keeps what an earlier scan stored. A job never seen is stored as `config_unreadable` |
| Plugins | `pluginManager/api/json` | Usually an administrator (documentation, not tried here) | Noted. Plugins are then taken from the job files only |
| Nodes and labels | `computer/api/json` | Overall/Read (documentation, not tried here) | Noted. Labels are then taken from the job files only |

The wizard's Test connection button shows the version and the user, and which of jobs, nodes
and plugins this user may read, each with a word and a shape. For jobs it asks for the job
list only, not for a `config.xml`. Every test is written to the audit log (host and port, and
whether plain http was used, never the token). Failures read as one of three sentences:
could not reach Jenkins (a refused connection, a timeout and a bad certificate read the same),
Jenkins refused the user name or token, and Jenkins did not answer as expected. An admin can
still tell reachable from unreachable, and nothing more.

Jenkins never gives out the value of a credential. Credentials are listed by what the jobs
say about them (`credentials_binding:*`), and you create each secret in Flowgrid by hand.

## The four classes

Every job gets findings. Each finding has a code, a severity and plain words. The worst finding
decides the class.

| Worst finding | Class | Draft | What it means |
|---|---|---|---|
| None, or only `info` | Ready | Yes | Nothing in the job runs differently. Look at it, run it |
| `warn` | Ready with notes | Yes | The draft covers the job, but something differs or must be chosen: read the note |
| `blocker` | Partial | Yes | The draft leaves out something the job needs: credentials, parameters, a schedule, a condition, a post step, a secret typed into a script |
| `fatal` | Manual | No | No faithful draft exists. Nothing is guessed |

**Ready means the job does not silently change.** The first version of the rules called jobs
ready that ran differently once imported. Now anything the reader does not know is a `warn` or a
`blocker`, never `info`, and a short explicit list of harmless things stays silent (for
example timestamps, colour, build discarders, `skipStagesAfterUnstable`, `quietPeriod`,
`durabilityHint`). Things that moved up as a result: a poll or push trigger (a project made by
URL is never polled, it builds by hand only), a schedule (always a blocker: a job that never
fires stops silently), a branch other than `main`, `master` or `HEAD`, a second checkout,
unknown job properties and options (`lock` is a blocker), unknown post-build publishers, a
timeout (the job can now run longer in total), a shell script that reads a Jenkins variable
such as `BUILD_NUMBER` (`jenkins_variable`), and an interpreter line (Jenkins ran `#!/bin/sh`
without `-e`, Flowgrid runs `sh -e`).

A job shows at most 200 findings, worst first, and a last `more_findings` line says how many
were left out. Facts are capped at 40.

Job types, as they are counted:

| Type | Draft |
|---|---|
| `freestyle` | Shell steps become steps |
| `declarative_pipeline` | A pipeline typed into the job, read as data: `sh` steps become steps |
| `scripted_pipeline` | Never. Groovy is a program (`groovy_scripted`) |
| `pipeline_scm` | A skeleton: the Jenkinsfile is in the repository, which the Jenkins API does not give out. The draft has the repository and one step that fails until you write the real ones (`jenkinsfile_in_repository`) |
| `multibranch` | The same skeleton, as one project, with a note on branch discovery (`multibranch_discovery`) |
| `matrix` | Never (`matrix_job`) |
| `other` | Never (`unsupported_job_type`) |
| folder | Not a job. Counted in the summary, flattened into the names of its jobs: `team-a/services/build` becomes the project name `team-a/services/build` |

## What converts, and what does not

Converts: shell steps; the docker agent's image; `environment` entries that are plain strings;
timeouts (a step's, the pipeline's, a freestyle build timeout of up to one hour), with a note;
node labels, as suggested runner labels; the defaults of string, text, boolean and choice
parameters, as environment variables; the git repository when its address is plain https; the
clone depth; `dir`, `withEnv`, `script { sh ... }`, `timestamps { }`, `ansiColor { }` and nested
stages.

Does not convert: Groovy that has to be run to be understood, shared libraries, Windows steps,
matrix jobs, builders and wrappers that come from plugins, the values of credentials, build
history and artifacts, build parameters as a form, schedules, upstream and downstream jobs,
stage conditions (`when`), `post` actions, `input` pauses, a second checkout. Parallel stages
become steps one after another. An inline declarative pipeline that never names a repository with
`git url:` has no source (`scm_missing`, a blocker): the project would have none.

Every case has a code:

| Code | Severity | Title | What to do |
|---|---|---|---|
| `config_unreadable` | fatal | Its configuration cannot be read | Open the job in Jenkins and write its pipeline by hand. |
| `disabled_job` | info | Disabled in Jenkins | Import it only if you want it back. Flowgrid has no disabled state yet: do not run it. |
| `matrix_job` | fatal | Matrix job | Make one project per combination, or one step per combination, by hand. Matrix builds are planned for later. |
| `unsupported_job_type` | fatal | Job type with no equivalent | Describe what it does as steps in .flowgrid.yml by hand. |
| `groovy_scripted` | fatal | Scripted pipeline (Groovy) | Rewrite it as steps in .flowgrid.yml. Shell commands move over unchanged. |
| `groovy_unreadable` | fatal | Pipeline script not readable | Rewrite it as steps in .flowgrid.yml. |
| `groovy_code` | fatal | Groovy code in the pipeline | Move the logic into a shell script in the repository and call it from a step. |
| `shared_library` | fatal | Shared library | Replace the library calls with a script in the repository or a container step. Flowgrid has no shared libraries. |
| `jenkinsfile_in_repository` | blocker | The pipeline is in the repository | Write the steps in .flowgrid.yml (declarative Jenkinsfiles that only call sh convert almost line by line), then replace the skeleton step. |
| `multibranch_discovery` | info | Multibranch project | Connect the repository under Admin > Integrations > GitHub so that pushes and pull requests build by polling. A project added by URL builds by hand only. |
| `unsupported_plugin` | warn | Plugin without an equivalent | Do the same in a step: a command in a container image that has the tool. |
| `unsupported_builder` | fatal | Build step that is not a shell command | Write the equivalent command in a step, for example mvn or gradle in a Maven or Gradle image. |
| `unsupported_wrapper` | blocker | Build wrapper without an equivalent | Do what it does inside the step, or use an image that has it. |
| `unsupported_step` | fatal | Pipeline step without an equivalent | Replace it with a command in a step, or remove it if it only reports. |
| `unsupported_directive` | blocker (fatal for `matrix`) | Pipeline directive without an equivalent | Do it in the steps, or leave it out if it only tunes Jenkins. |
| `unsupported_agent` | fatal | Agent type without an equivalent | Run the steps in an image on a runner with a matching label. |
| `unsupported_trigger` | warn | Trigger without an equivalent | Start it by hand or from the repository's pushes. |
| `windows_batch` | fatal | Windows batch or PowerShell step | Rewrite it as a shell script, or keep this job on Jenkins until Flowgrid has Windows runners (not planned for v0.1). |
| `credentials_binding` | blocker | Uses Jenkins credentials | Create the secrets in Flowgrid by hand, rotate them while you are at it, and list them in [`secrets:`](GETTING_STARTED.md#secrets) on the steps that need them. |
| `scm_credentials` | blocker | Repository needs credentials | [Connect the project](GETTING_STARTED.md#connect-a-project-added-by-url) to the repository so that Flowgrid gets a read token. |
| `scm_not_https` | blocker | Repository address is not https | The project is created without a source: [connect it to a repository](GETTING_STARTED.md#connect-a-project-added-by-url), or make it again with an https address. |
| `scm_unsupported` | blocker | Source control other than git | Move the code to a git repository, or keep this job on Jenkins. |
| `scm_missing` | blocker | No repository | The project is created without a source. [Connect it to a repository](GETTING_STARTED.md#connect-a-project-added-by-url) before the first run. |
| `scm_multiple` | blocker | More than one checkout | Clone the others in a step, or make one project per repository. |
| `scm_branch` | info for `main`, `master` and `HEAD`, else warn (also for several or patterned branches) | Branch selection | Check that the default branch is the one you want. Connect the repository under Admin > Integrations > GitHub for branch, tag and pull request builds. |
| `scm_extension` | warn | Git option not carried over | Do what the option does in a step, for example git submodule update. Submodules and LFS are planned for v0.2. |
| `scm_poll_builtin` | warn | Polling needs the GitHub connection | Connect the repository through the GitHub integration to get builds on push. |
| `github_webhook_trigger` | warn | Push trigger needs the GitHub connection | Connect the repository through the GitHub integration. Signed webhooks are planned for v0.2. |
| `cron_trigger_not_supported_yet` | blocker | Scheduled build | Start it from a cron job on a host with the Flowgrid API, or wait for schedules (v0.2). |
| `upstream_trigger` | blocker | Triggered by another job | Merge the work into one pipeline, or start this project from the other's last step through the API. |
| `downstream_trigger` | blocker | Starts other jobs | Merge the work into one pipeline, or call the API from the last step. |
| `parameters_not_supported_yet` | blocker | Build parameters | Wait for parameters (v0.2), or make one project per variant. |
| `post_actions` | blocker (warn for a declarative `post` whose steps only notify, report, archive or tidy) | Post-build actions | Put commands that must always run into the last step. Notifications come in v0.2. |
| `parallel_stages` | warn | Parallel stages | That is correct but slower. Parallel steps are planned for v0.3. |
| `input_step` | blocker | Waits for a person | Put the guarded work in a deploy job with an approving environment (Phase 4). |
| `when_condition` | blocker | Stage conditions | Do not import before checking: a deploy stage would run on every build. Conditions for branch, tag and event are planned. |
| `artifacts_not_supported_yet` | warn | Archived artifacts | Add `artifacts:` with those paths to the step that makes them. A directory is kept with everything in it. |
| `test_reports_not_supported` | warn | Test reports | Print the results in the log, or wait for test reports (later). |
| `notification_step` | warn | Notifications | Notifications are planned for v0.2. Meanwhile a step can call a webhook with curl. |
| `retry_not_supported_yet` | warn | Retry | Retry is planned for v0.2. |
| `dropped_step` | info (warn for `milestone`, `step` and `sleep`) | Step with no effect on the build | Nothing to do. Every Flowgrid run starts from a fresh workspace. |
| `checkout_step` | info (warn for a `checkout` other than `checkout scm`: its options are not read) | Checkout step | Nothing to do for the first checkout, unless it uses options that are not read here. |
| `options_unmapped` | warn (blocker for `lock`) | Job option not carried over | Check whether you need it. Build retention is a server-wide setting in Flowgrid. |
| `tools_block` | warn | Tool installers | Pick an image that has them. |
| `node_label` | info | Runs on nodes with a label | Register a Flowgrid runner with that label. The suggested runner label is in the finding. |
| `node_label_expression` | warn | Label expression | Pick the labels the project needs and put them in the project's runner labels. |
| `timeout_mapped` | warn | Timeout carried over | Check the numbers. |
| `timeout_exceeds_limit` | warn | Timeout longer than a step may run | Raise the server's --max-step-timeout and add timeout: to the step. |
| `jenkins_variable` | warn (blocker when a test, `if`, `case` or loop condition reads it) | Uses Jenkins variables | Use the Flowgrid names (FLOWGRID_RUN_NUMBER, FLOWGRID_COMMIT, FLOWGRID_BRANCH, FLOWGRID_TAG, FLOWGRID_RUN_URL) or set the variable in the step. |
| `more_findings` | info | And more | Nothing. The count is how many lower-severity findings are not listed. |
| `shebang_ignored` | warn | Interpreter line | Use an image whose /bin/sh is enough and make the script safe under -e, or start the work with the interpreter, for example bash script.sh. |
| `groovy_interpolation` | warn | Groovy placeholders in a script | Check each one: environment variables work the same way, Jenkins-only variables do not. |
| `environment_interpolated` | blocker | Environment value not carried over | Set it in the step, with a shell expression. |
| `env_name_invalid` | blocker | Environment name not carried over | Rename it in the step. |
| `possible_secret` | blocker | Possible secret in the script | Create a Flowgrid secret and rotate the credential: it was written in a script, so treat it as exposed. |
| `image_required` | warn | Choose an image | Pick an image with the tools the steps need, then run the first build. |
| `image_not_valid` | warn | Image name not usable | Pick an image and write it in the draft. |
| `docker_agent_args` | blocker | Docker options not carried over | Do without them, or ask for the specific feature. |
| `docker_agent_dockerfile` | blocker | Image built from a Dockerfile | Build and push the image once, then name it in the step. |
| `step_name_adjusted` | info | Step name shortened | Rename the step if you like. |
| `too_many_steps` | fatal | Too many steps | Split it into several projects. |
| `script_too_large` | fatal | Script too large | Put the script into the repository and call it from the step. |
| `no_steps` | fatal | Nothing to run | Describe the build by hand. |
| `draft_not_faithful` | fatal (only if our own check fails) | No faithful draft | Write the pipeline by hand. |

A code with an argument is written `code:argument`, for example `node_label:linux` or
`unsupported_plugin:ssh-agent`. `line` on a finding is a line of the draft, when there is one.

## Concepts, side by side

| Jenkins | Flowgrid | How it moves | What the importer does |
|---|---|---|---|
| Freestyle job, shell step | A step | Copy the script | A step per shell step, script byte for byte |
| Pipeline job, declarative | `.flowgrid.yml` | Rewrite, mostly `sh` into `run:` | The same, for the subset in the table above |
| Pipeline job, scripted (Groovy) | Nothing | Rewrite | Manual, with reasons. Labels of `node('...')` are listed |
| Jenkinsfile in the repository, multibranch | One project for the repository | Rewrite the file as `.flowgrid.yml` | A project with the repository and a failing skeleton step |
| Folders | Project name prefixes | None | Flattened into names |
| Matrix job | Several projects or steps | By hand | Manual |
| SCM polling | Built in, but only for connected projects | [Connect the project](GETTING_STARTED.md#connect-a-project-added-by-url) to its repository | `scm_poll_builtin`, a warning: a project made by URL, as the importer makes it, is never polled and builds by hand only |
| GitHub push webhook | A webhook and polling, for connected projects | [Connect the project](GETTING_STARTED.md#connect-a-project-added-by-url) to its repository | `github_webhook_trigger`, a warning, for the same reason |
| Cron trigger | Schedules (v0.2) | Wait, or start it from a cron job through the API | `cron_trigger_not_supported_yet`, always a blocker |
| Upstream or downstream jobs | Nothing yet | Merge the jobs into one pipeline | `upstream_trigger`, `downstream_trigger` |
| Build parameters | `params:` (v0.2) | Wait, or one project per variant | `parameters_not_supported_yet`, defaults exported as environment variables |
| Agent label | Runner label | Register a runner with the label | `node_label:*`, runner labels suggested and set on the project |
| `agent { docker }` | `image:` on the step | Copy the name | The image is carried over when it is a valid name. `args` are refused (`docker_agent_args`) |
| `withCredentials`, `credentials()` | `secrets:` on the step | Create the secrets by hand | `credentials_binding:*`, the values are never imported |
| `post { always, failure }`, freestyle publishers | `when: { status }` (v0.2) | Rewrite | `post_actions`, a blocker unless a `post` only notifies, reports, archives or tidies. Never carried over |
| `when` | Stage conditions (planned) | Rewrite | `when_condition`, a blocker: the draft runs the stage every time |
| `input` | Approval on an environment | Configure on the server | `input_step` |
| `archiveArtifacts`, `junit` | `artifacts:` on the step that makes the files; test results stay in the log | Add by hand | `artifacts_not_supported_yet`, `test_reports_not_supported` |
| `timeout` | `timeout:` on each step | Copy | Carried over, with a warning (`timeout_mapped`): Jenkins limited the whole job |
| `BUILD_NUMBER`, `GIT_COMMIT`, `BRANCH_NAME` and the other built-in variables | `FLOWGRID_RUN_NUMBER`, `FLOWGRID_COMMIT`, `FLOWGRID_BRANCH`, ... | Edit the scripts | Flagged with the closest Flowgrid name (`jenkins_variable`). Not rewritten |
| Build history | None | Keep Jenkins read-only | Not read |

The full feature comparison, from Jenkins' source, is
[JENKINS_REFERENCE.md](JENKINS_REFERENCE.md), and [section 17 there](JENKINS_REFERENCE.md#17-what-the-importer-covers)
says what the importer does with each feature.

## What a draft looks like, and the rules for it

```yaml
# Draft made by flowgrid migrate jenkins from the Jenkins job "freestyle_basic".
# Read it, choose what is marked, then run it. Nothing in it was run or guessed.
clone: { depth: 0 }
steps:
  - name: "Build"
    # Choose the image: it needs the tools this script uses.
    image: "replace-with-your-build-image"
    run: |
      make test
```

(The sample is `tests/jenkins_golden/freestyle_basic.xml`; its expected output is the `.golden`
file beside it.)

- **Scripts are carried over byte for byte.** That includes the indentation of a triple-quoted
  Groovy string. A freestyle script loses only the carriage return of each CRLF line ending, as Jenkins' own
  shell step does. Groovy escapes are applied (`\n`, `\'`, line continuations), because the script is what
  Jenkins would have handed to the shell.
- **One step per shell step.** The name is the stage name, then `Stage 2`, `Stage 3`. Nested
  stages are `Outer / Inner`. A freestyle job's steps are `Build`, or `Build 1`, `Build 2`.
  A name is cut to 64 bytes (`step_name_adjusted`). At most 32 steps (`too_many_steps`), at
  most 16 KiB for a script with its environment lines (`script_too_large`).
- **Image.** The docker agent's image when it is a valid image name. Otherwise the placeholder
  `replace-with-your-build-image`, with a comment: a run with it fails at the pull, loudly.
  A stage's own docker agent overrides the pipeline's for that stage.
- **Environment.** Plain-string `environment` entries, `withEnv` entries and parameter defaults
  become `export NAME='value'` lines at the top of each step that needs them, with single-quote
  shell quoting, under a comment line. A value built with Groovy is not carried over
  (`environment_interpolated`). `credentials('id')` is never exported
  (`credentials_binding:environment`). `dir('x')` becomes `cd -- 'x'` before the script.
- **Clone depth 0**, the full history, because that is what Jenkins does by default. A job with
  a shallow clone option keeps its depth. A job with no repository gets depth 1.
- **Shell.** Flowgrid runs every step as `/bin/sh -e -c`. Jenkins' shell step does the same
  unless the script starts with an interpreter line, which Jenkins honours without adding
  `-e`. So any interpreter line is flagged (`shebang_ignored`), `#!/bin/sh` and
  `#!/usr/bin/env sh` too. Only `#!/bin/sh -e`, `-xe` and `-ex` are silent.
- **Jenkins variables.** A script that reads `BUILD_NUMBER`, `BUILD_ID`, `BUILD_URL`,
  `JOB_NAME`, `WORKSPACE`, `GIT_COMMIT`, `GIT_BRANCH`, `BRANCH_NAME`, `CHANGE_ID`, `NODE_NAME`,
  `JENKINS_URL`, `EXECUTOR_NUMBER` and the others on the list in `scan.rs` would see them empty
  in Flowgrid. That is `jenkins_variable`, with the closest Flowgrid name where there is one.
  A variable the script or the environment lines set themselves is not counted. It is a
  blocker when a test, `if`, `case` or loop condition reads it.
- **Wrappers that only decorate the log** (`timestamps { }`, `ansiColor { }`) keep the steps
  inside them. A step that only prints, or that Jenkins does for you (`echo`, `cleanWs`,
  `stash`), is dropped and noted (`dropped_step`).
- **Groovy placeholders** (`"... ${env.X} ..."`) are kept as written and flagged
  (`groovy_interpolation`): the shell, not Groovy, sees them now.

How it is made safe: nothing from Jenkins is pasted into the YAML. Names, images and timeouts
are written as quoted strings, scripts as block scalars, or as quoted strings when a block
could not hold them. The header comment is ASCII on one line. Then the draft is read back by
the strict parser that a run uses, and every step's name, image, script and timeout is compared
with what went in. A draft that does not read back identical is not produced
(`draft_not_faithful`). The tests feed it scripts that look like YAML, tabs, carriage returns,
unicode line separators and 20,000-character lines.

## The secret scanner

Every draft is scanned, and so are scripts that did not become steps. It looks for private key
headers, AWS access key ids, GitHub, GitLab, Slack, Google and Stripe token formats, JSON web
tokens, a password inside a URL, `password=`, `token:` and similar assignments with a literal
value, `--password value`, `mysql -pVALUE`, `curl -u user:password`, an `Authorization: Bearer`
header with a literal token, and long random-looking strings (32 to 512 characters, letters
and digits, high entropy, not a hash length and not an image digest).

A hit becomes `possible_secret`, a **blocker** (the class is partial at least), with the kind
and a line of the draft, and a preview of at most four characters: two characters of a long
value and stars, or only stars. The value is never shown or stored in a finding.

**The text is taken out when the draft is made.** Every text the scanner finds is replaced by
`__REDACTED_SECRET__` in the draft (a private key from its header to its footer, one placeholder
for each of its lines, so the line numbers of the findings stay right), before the draft is
stored, shown or written. So the draft the wizard shows and edits, the database column behind it,
the reports and the files and the screen of the command hold none of it. What a finding quotes
(the options of a docker agent, for one) is cleaned the same way. If the draft would not read
back as the same steps after that, there is no draft (`draft_not_faithful`). The step needs the
real value before it can work.

**A draft you edit may not hold one either.** Saving a draft in which the scanner finds a secret
is refused with `400` and the code `possible_secret`; the message names the kind and the line of
each, never the text. Put a variable such as `$NAME` in its place.

**Importing such a job is refused unless you agree.** The preview shows the action
`needs_acknowledgement`. If you tick the agreement for that job, the request names it in
`acknowledge_secrets`, the action becomes `create` with the flag `secret_redacted`, and the
project is created with the placeholder. The reason: people who can view a project can read its
pipeline through the API, and they are not all admins. A draft that an earlier version stored,
with the text still in it, is cleaned again on its way out and waits for the agreement in the
same way. The import's audit entry says how many projects had secret text taken out. Then create
the secret in Flowgrid, rewrite the step to use it, and rotate the credential: it was written in
a script, so treat it as exposed. If taking the text out would leave a match behind, the job is
`invalid_draft` instead.

It does not find: secrets split over lines or built by concatenation, secrets in files the
script reads, values it does not recognise by shape, and anything in a script it could not
read. It is a safety net, not a scan.

## The web wizard

Open Admin > Integrations > Jenkins import. The page has six steps.

1. **Connect.** Name, address, user, API token, optional CA certificate. The address must be
   https. For http there is a box, "Allow plain http. My credentials are sent unencrypted";
   without it the connection is refused, and with it the acknowledgement is stored with the
   connection (who and when) and written to the audit log. The token can be stored on the
   server, sealed with the master key, or used for this session only (it then stays in the
   page's memory and you enter it again after a reload). Test connection shows the version,
   the user, and what the user may read. For an http address the button is "Save and test": a
   plain-http address is only tested for a saved connection that has the stored
   acknowledgement, and the same address and user. The token is never shown again. A saved
   connection's address cannot change: add another connection.
2. **Discover.** Starts a scan: it lists, fetches each `config.xml`, analyses. Progress shows
   the phase, jobs done, and requests used. One scan per connection at a time. **Cancel scan**
   stops it at its next request, and it ends as `failed`, "cancelled by an admin". Removing the
   connection stops a running scan too. A scan that runs longer than two hours is stopped
   ("the scan took too long and was stopped"), and a server restart marks a running scan
   failed. A failed scan says why in one of the three sentences above: a wrong token reads
   "Jenkins refused the user name or token".
3. **Analyse.** Counts by type, class and status, jobs with credentials, jobs with possible
   secrets, the plugins and node labels the jobs use, and a table of jobs with search, filters,
   sorting and paging. Each job shows its findings with their explanation and the Flowgrid
   alternative.
4. **Select and preview.** Tick the jobs to import. Opening a job shows its facts, its
   findings, and the draft in an editor that is checked live by the real parser. Saving an
   edit stores it with the job. An edit survives a re-scan as long as the job's configuration
   in Jenkins is unchanged. If the job changed, the new analysis replaces it.
5. **Import.** Preview says exactly what would be created, per job: `create`,
   `already_imported`, `name_taken`, `no_draft`, `invalid_draft`, `needs_acknowledgement`, and
   the flags `no_source`, `placeholder_image`, `possible_secret`, `secret_redacted`. Nothing is
   written by a preview. Apply sends the preview's plan hash (it covers the actions, names,
   addresses, labels, the pipeline text that would be stored and the flags); if anything changed
   in between, the server answers 409 and you preview again. Inside the apply transaction each
   job and name is checked once more, and a job or name that has been taken since gives the same
   409. The apply is one transaction and one audit entry with a count (including how many had
   secret text taken out), besides the audit entry each project has.
6. **Report.** What was created, what needs manual work, downloads (Markdown and CSV), and the
   next-steps checklist.

Import rules:

- The project name is the job's path, as it is, when it fits the rules for a project name (up
  to 64 bytes, one line). A longer path is cut and ends with eight characters of its hash.
- The source is the job's repository when it is a plain https address. Otherwise the project
  is created with an empty repository (`no_source`). **A project without a repository cannot
  run**: a run made for it, by hand or otherwise, fails at once with "this project has no
  repository address: add one under Edit project" and never reaches a runner. Add the address
  and run it again.
- Labels are the suggested runner labels, as the label rules normalise them. Steps and images
  are the draft's, with secret text taken out where you agreed to it.
- The same job twice changes nothing and says `already_imported`. A project with the same name,
  compared without regard to case, is `name_taken`, and so is a second job in the same batch
  that would get the same name, or a project of that name made since the preview.
- Projects are made by the same code as the New project wizard: the same checks, the same
  insert, the same audit entry per project.
- A job whose `config.xml` could not be fetched in a later scan (a timeout, a 5xx, a refusal)
  keeps what an earlier scan stored: its draft, your edits and its class. A scan that listed
  everything drops jobs Jenkins no longer has, except those a project came from. A scan that
  could not list a folder, or hit a cap, deletes nothing.
- A job's migration status (`not_started`, `draft_ready`, `imported`, `needs_manual_work`) is
  kept in the database. Removing a connection removes its jobs and findings and leaves the
  projects.

## The command line

```sh
read -rs JENKINS_API_TOKEN; export JENKINS_API_TOKEN   # type it: not echoed, not in the shell history.
                                                         # The token is never accepted as an argument
flowgrid migrate jenkins --url https://jenkins.example.internal --user ci-reader \
  --out ./jenkins-migration --format markdown
```

| Flag | Meaning |
|---|---|
| `--url` | The address of Jenkins. https, or http with `--allow-plain-http`. Falls back to the environment variable `JENKINS_URL` |
| `--user` | The user whose token is used. Falls back to `JENKINS_USER`, so that the name is not in the process list |
| `--token-env` | The name of the environment variable that holds the token. Default `JENKINS_API_TOKEN` |
| `--ca-file` | A PEM file with the CA that signed Jenkins' certificate |
| `--allow-plain-http` | Send the credentials unencrypted to an http address. It prints a warning |
| `--out` | The directory for the results. Required |
| `--format` | `text` (default), `json` or `markdown`: what is printed, and the name of `report.*` |
| `--pause-ms` | Milliseconds between two requests. Default 50, at most 5000 |

It is a dry run, always. It writes under `--out`, and nowhere else:

- `<job>/flowgrid.yml`, one directory per job that has a draft. The directory name is the job
  path with every character outside letters, digits, `-`, `_` and `.` replaced by `_` (a `/`
  by `__`), without leading dots, at most 80 characters, and made unique.
- `report.txt`, `report.json` or `report.md` (as `--format`) and `report.csv`.
- Files have mode 0600 and the directory 0700, because a draft can hold a script, and the
  scanner is a net. Secret text it finds is already replaced by `__REDACTED_SECRET__` in the
  drafts, the report and what the command prints. Each file is written as a new file and
  moved over the old name, so nothing is written through a symbolic link and an older file
  with wider permissions is replaced.

It prints the report on standard output and a summary line on standard error. Progress goes to
standard error too.

| Exit code | Meaning |
|---|---|
| 0 | Done. Every job is ready or ready with notes |
| 10 | Done. At least one job is partial or manual: it needs work by hand |
| 1 | It could not run: no token in the variable, Jenkins refused, unreachable, certificate not trusted |
| 2 | The command line is wrong (including an attempt to pass the token as an argument) |

An example with three jobs (made up to show the format, not measured). On the terminal:

```
$ flowgrid migrate jenkins --url https://jenkins.example.internal --user ci-reader --out ./out
3 jobs and 0 folders (Jenkins 2.452.3): 1 ready, 1 ready with notes, 0 partial, 1 manual.

Ready              Declarative pipeline     declarative_clean
Ready with notes   Freestyle                freestyle_basic  [image_required, scm_poll_builtin]
Manual             Freestyle                freestyle_windows_batch  [windows_batch:BatchFile]

dry run: 2 drafts and the report are in ./out. Nothing was created in Flowgrid.
$ echo $?
10
```

`./out` then holds `declarative_clean/flowgrid.yml`, `freestyle_basic/flowgrid.yml`,
`report.txt` and `report.csv`. Check a draft with `flowgrid lint out/freestyle_basic/flowgrid.yml`.

## After the import: next steps

1. Register runners with the labels the report lists.
2. Choose the image of every step that still has the placeholder, and give projects without a
   repository their source.
3. Create the secrets on each project's Secrets tab, entering each credential again, rotate
   them, and list them in `secrets:` on the steps that need them. Jenkins never shows their
   values.
4. Run the first build of each project.
5. Compare the result with the last Jenkins build of the same job.
6. Keep the Jenkins trigger on: an imported project builds only when someone presses Run now, never
   on a push. For builds on push, put the project's steps in the repository as `.flowgrid.yml`, since a
   connected project reads only that file, then under **Admin > Projects** tick the imported
   projects and [connect them to repositories](GETTING_STARTED.md#connect-a-project-added-by-url).
   Stop the Jenkins hook once a push has built there.
7. Disable the Jenkins job once Flowgrid does what it did. Keep Jenkins read-only for as long as its
   build history matters: history is not migrated.

## Limits

| Limit | Value | Where |
|---|---|---|
| Jobs listed in one scan | 5,000 | `client.rs` |
| Folder depth entered | 10 | `client.rs` |
| One answer from Jenkins | 5 MiB | `client.rs` |
| Requests in one scan | 12,000. A scan costs about one per job, one per folder and a handful more | `client.rs` |
| One request, whole | 30 s | `client.rs` |
| Pause between requests | 20 ms in the wizard, 50 ms by default in the command (`--pause-ms`, at most 5,000), one request at a time | `client.rs`, `cli.rs` |
| One `config.xml` | 2 MiB, 100,000 nodes, 64 levels deep | `xml.rs` |
| One pipeline script | 256 KiB, 100,000 tokens, 40 levels | `groovy.rs` |
| Plugins and nodes kept | 2,000 and 1,000 | `client.rs` |
| CA certificate | 1 to 8 certificates, 64 KiB | `client.rs`, `server/jenkins.rs` |
| Jobs in one import | 5,000 | `server/jenkins.rs` |
| One scan, whole | 2 hours, then it is stopped | `server/jenkins.rs` |
| Findings and facts of a job | 200 findings (worst first, then `more_findings`), 40 facts | `analyze.rs` |
| Request body | 256 KiB for saving or testing a connection and for an import (a pasted CA), 64 KiB for the others | `server/mod.rs` |
| Draft | 64 KiB, 32 steps, 16 KiB a script | `pipeline.rs` |

When a cap or the request budget stops a scan, or a folder could not be listed, the scan still
finishes, says so in its notes, and **jobs it did not read are not removed** from an earlier scan.
A scan that listed everything drops jobs Jenkins no longer has, except those a project came
from.

## What was verified

The reader, the drafts, the wizard's API and the command line are tested against a fake
Jenkins (`tests/fake_jenkins/`) and 65 sample configuration files (`tests/jenkins_golden/`),
all written from Jenkins' documentation. See
[STATUS.md](STATUS.md#jenkins-importer-what-was-verified) for the list, and for the one
read-only run against a real Jenkins. That run used the first, less strict version of the rules
and was not repeated, so its per-code counts are not the current ones. Not checked: other
Jenkins versions, the web wizard on a real Jenkins, and the permissions in the table above
beyond what that one user could read.
