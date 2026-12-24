use super::*;

/// One step whose script is `script`, in a block.
fn step(script: &str) -> String {
    let body: String = script.lines().map(|l| format!("      {l}\n")).collect();
    format!("steps:\n  - name: a\n    image: alpine:3\n    run: |\n{body}")
}

/// Code and line of each warning of a script. Its first line is line 5 of the file.
fn found(script: &str) -> Vec<(&'static str, u64)> {
    let checked = check(&step(script), 3600);
    assert_eq!(checked.problem, None, "{script}");
    checked
        .warnings
        .iter()
        .map(|w| (w.code, w.line.unwrap_or(0)))
        .collect()
}

/// The variables a script is warned about.
fn unset(script: &str) -> Vec<String> {
    check(&step(script), 3600)
        .warnings
        .iter()
        .filter(|w| w.code == "unset_variable")
        .map(|w| w.message.split(' ').next().unwrap_or("").to_owned())
        .collect()
}

#[test]
fn a_variable_nothing_sets_is_named_with_its_line() {
    assert_eq!(found("echo start\necho $TARGET"), [("unset_variable", 6)]);
    for (script, names) in [
        ("echo ${TARGET}/x", vec!["TARGET"]),
        ("echo \"$A and ${B}\" $A", vec!["A", "B"]),
        (
            "echo ${#LIST} ${NAME%.*} ${PATHS//a/b}",
            vec!["LIST", "NAME", "PATHS"],
        ),
        ("echo \"$(cat \"$FILE\")\"", vec!["FILE"]),
        ("echo `cat $FILE`", vec!["FILE"]),
        ("cat <<EOF\nhost=$HOST\nEOF", vec!["HOST"]),
        ("cat <<-EOF > x\n\tv=$V\n\tEOF\necho $W", vec!["V", "W"]),
        ("echo $((COUNT + 1)) $(( $N * 2 ))", vec!["N"]),
        ("if [ \"$DEPLOY\" = true ]; then ./go; fi", vec!["DEPLOY"]),
        // Passing a value on does not make one.
        (
            "docker build --build-arg VERSION=$VERSION .",
            vec!["VERSION"],
        ),
        ("export REGION=\"${REGION}\"\necho $REGION", vec!["REGION"]),
        ("echo \"TAG=$TAG\" >> build.env", vec!["TAG"]),
        ("echo -n \"$KEY\" | base64", vec!["KEY"]),
        ("echo $FLOWGRID_BUILD", vec!["FLOWGRID_BUILD"]),
        ("echo it\\'s $X", vec!["X"]),
    ] {
        assert_eq!(unset(script), names, "{script}");
    }
}

#[test]
fn what_the_script_or_the_runner_sets_is_not_reported() {
    for script in [
        "A=1\necho $A",
        "A=1 B+=2; echo $A$B",
        "export A=1 B\necho $A $B",
        "local A; readonly B=2; declare -i C=3; echo $A $B $C",
        "for f in *.txt; do echo \"$f\"; done",
        "while IFS= read -r line; do echo \"$line\"; done < x",
        "read -r -p 'go? ' answer\necho $answer $REPLY",
        "while getopts ab: opt; do echo $opt $OPTARG; done",
        "printf -v out '%s' x\necho $out",
        "mapfile -t rows < f\necho ${rows}",
        "case $(uname) in Linux) os=linux;; *) os=other;; esac\necho $os",
        "echo ${A:-x} ${B-y} ${C:+z} ${D:?set it}",
        ": \"${A:=x}\"\necho $A",
        "echo ${A:-x}\necho $A",
        "if [ -n \"$A\" ]; then echo $A; fi",
        "test -z \"${A}\" && exit 0\necho $A",
        "[ \"$A\" ] && echo $A",
        "[[ -n $A && -z $B ]] || true",
        "echo '$A' 'x ${B}' $'$C\\'$D'",
        "echo \"$(sed 's/$A/b/' f)\"",
        "awk '{ print $NF }' f",
        "# $A and ${B}\ntrue # $C",
        "echo \\$A \"\\${B}\" $$C",
        "cat <<'EOF'\n$A ${B}\nEOF\ntrue",
        "cat <<\"E F\" > x\n$A\nE F",
        "cat <<\\EOF\n$A\nEOF",
        "ssh h \"echo \\$A\"",
        "echo $((i = 1)) $i",
        "echo $1 $@ $# $? $! $0 $-",
        "echo $CI $FLOWGRID_RUN_NUMBER $FLOWGRID_RUN_URL $FLOWGRID_COMMIT",
        "echo $FLOWGRID_BRANCH $FLOWGRID_TAG $FLOWGRID_PR_NUMBER",
        "echo $HOME $PATH $PWD $HOSTNAME $USER $SHELL",
        "echo $JAVA_HOME $M2_HOME $NODE_VERSION $CARGO_TERM_COLOR $GOPATH",
        // Anything may come from a sourced file or from `eval`.
        ". ./env.sh\necho $A $BUILD_NUMBER",
        "set -a; source .ci/vars; echo $A",
        "eval \"$(ssh-agent -s)\"\necho $SSH_AGENT_PID",
        "if true; then . ./e; fi\necho $A",
        // Built up from empty, and set by a list the script does not show.
        "for f in *; do list=$(echo $list $f); n=$(($n+1)); done\necho $list $n",
        "for f in *; do list=\"$list $f\"; done",
        "export $(cat vars | xargs)\necho $A",
        "export \"$pair\"\necho $A",
        "[[ $1 =~ ^v$ ]] && echo \"$(grep -E \"(x|y)$\" f) done\" '$A'",
        "x=$(echo a$) && echo $x '$A'",
        "arr=(a b); arr+=(c); declare -A m; m[k]=1; echo ${arr[@]} ${m[k]}",
        "IFS=, read -ra parts <<< \"a,b\"\necho ${parts[0]}",
        "echo $DOCKER_HOST $PYTHON_VERSION",
        // An apostrophe in a quoted default is not an opening quote.
        "echo \"${A:-it's}\" '$B'",
        // Not closed, so nothing is certain.
        "echo \"$A",
        "cat <<EOF\n$A",
    ] {
        assert_eq!(unset(script), Vec::<String>::new(), "{script}");
    }
    // `.` as an argument sources nothing.
    assert_eq!(unset("find . -name x\ndocker build . \necho $A"), ["A"]);
    // Each step is a new shell.
    let two =
        "steps:\n  - {name: a, image: x, run: export A=1}\n  - {name: b, image: x, run: echo $A}\n";
    let warnings = check(two, 3600).warnings;
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].step, Some(1));
}

#[test]
fn jenkins_leftovers() {
    assert_eq!(
        found("echo $BUILD_NUMBER\ncd ${WORKSPACE}\necho $JOB_NAME"),
        [
            ("jenkins_variable", 5),
            ("jenkins_variable", 6),
            ("jenkins_variable", 7)
        ]
    );
    let first = &check(&step("echo $BUILD_NUMBER"), 3600).warnings[0];
    assert!(first.message.contains("FLOWGRID_RUN_NUMBER"), "{first:?}");
    for script in [
        "BUILD_NUMBER=$FLOWGRID_RUN_NUMBER\necho $BUILD_NUMBER",
        "echo ${BRANCH_NAME:-$FLOWGRID_BRANCH}",
        "echo '$BUILD_NUMBER'",
        "MY_BUILD_NUMBER=1\necho $MY_BUILD_NUMBER",
    ] {
        assert_eq!(found(script), [], "{script}");
    }
    // Former job parameters, as Groovy wrote them.
    assert_eq!(
        found("echo ${params.TARGET}\necho \"$env.STAGE\""),
        [("former_parameter", 5), ("former_parameter", 6)]
    );
    assert_eq!(found("env=prod\ncp $env.conf x"), []);
    assert_eq!(found("echo '${params.TARGET}'"), []);
}

#[test]
fn the_importers_placeholders() {
    let file = format!(
        "steps:\n  - name: a\n    image: {PLACEHOLDER_IMAGE}\n    run: |\n      true\n      P='{}'\n",
        scan::REDACTED
    );
    let warnings = check(&file, 3600).warnings;
    let found: Vec<_> = warnings.iter().map(|w| (w.code, w.field, w.line)).collect();
    assert_eq!(
        found,
        [
            ("placeholder_image", Some("image"), Some(3)),
            ("redacted_secret", Some("run"), Some(6))
        ]
    );
    // And a draft the importer makes is what these are about.
    let draft = crate::jenkins::draft::render(
        "job",
        1,
        None,
        &[crate::jenkins::draft::Step {
            name: "a".into(),
            image: None,
            run: "make".into(),
            timeout_secs: None,
        }],
    )
    .unwrap();
    let checked = check(&draft.yaml, 3600);
    assert_eq!(checked.warnings[0].code, "placeholder_image");
}

#[test]
fn host_paths_sudo_and_empty_commands() {
    assert_eq!(
        found("ls /var/jenkins_home/x\ncat '/var/lib/jenkins/y'"),
        [("host_path", 5), ("host_path", 6)]
    );
    assert_eq!(
        found(
            "# /var/jenkins_home\ncurl https://h/home/jenkins\nls ./home/jenkins /home/jenkinsfoo"
        ),
        []
    );
    assert_eq!(found("sudo make install"), [("sudo", 5)]);
    assert_eq!(found("true\nif true; then FOO=1 sudo x; fi"), [("sudo", 6)]);
    assert_eq!(found("make && sudo make install"), [("sudo", 5)]);
    for script in [
        "apt-get install -y sudo",
        "command -v sudo || true",
        "echo 'sudo rm' \"sudo\" # sudo",
        "pseudo sudoers",
        "cat <<EOF\nsudo x\nEOF",
    ] {
        assert_eq!(found(script), [], "{script}");
    }
    assert_eq!(found("# nothing yet\n\n# more"), [("empty_command", 4)]);
    assert_eq!(found(":"), []);
}

#[test]
fn names_missing_empty_or_twice() {
    let twice =
        "steps:\n  - name: a\n    image: x\n    run: y\n  - name: 'a '\n    image: x\n    run: y\n";
    let checked = check(twice, 3600);
    assert_eq!(checked.problem, None);
    let w = &checked.warnings[0];
    assert_eq!(
        (w.code, w.step, w.field, w.line),
        ("duplicate_name", Some(1), Some("name"), Some(5))
    );

    let good = "  - name: a\n    image: x\n    run: y\n";
    for (second, line, field) in [
        ("  - image: x\n    run: y\n", 5, "name"),
        ("  - name: b\n    run: y\n", 5, "image"),
        ("  - name: b\n    image: x\n", 5, "run"),
        ("  - name: ''\n    image: x\n    run: y\n", 5, "name"),
        ("  - name: b\n    image: -v\n    run: y\n", 6, "image"),
        ("  - name: b\n    image:\n    run: y\n", 6, "image"),
        ("  - name: b\n    image: x\n    run: ''\n", 7, "run"),
        (
            "  - name: b\n    image: x\n    run: y\n    timeout: 9\n",
            8,
            "timeout",
        ),
        (
            "  - name: b\n    image: x\n    run: y\n    timeout: 2h\n",
            8,
            "timeout",
        ),
        ("  - name: b\n    image: x\n    run: [y]\n", 7, "run"),
    ] {
        let checked = check(&format!("steps:\n{good}{second}"), 3600);
        let p = checked.problem.expect(second);
        assert_eq!(
            (p.line, p.step, p.field),
            (line, Some(1), Some(field)),
            "{second}: {}",
            p.message
        );
        // The steps are there all the same.
        assert_eq!(checked.steps.len(), 2, "{second}");
    }
    let unknown = check(&format!("steps:\n{good}    privileged: true\n"), 3600);
    let p = unknown.problem.expect("refused");
    assert_eq!((p.line, p.step, p.field), (5, Some(0), None));
    // Not about a step.
    let p = check("steps: []\n", 3600).problem.expect("refused");
    assert_eq!((p.step, p.field), (None, None));
    // Text the first pass refuses gives no steps.
    for file in ["steps: [", "steps:\n  - &a {name: a}\n", "\t", ""] {
        assert!(check(file, 3600).steps.is_empty(), "{file}");
    }
}

/// Each step's lines, as `first..=last`.
fn ranges(file: &str) -> Vec<(u64, u64)> {
    check(file, 3600)
        .steps
        .iter()
        .map(|s| (s.line, s.end_line))
        .collect()
}

#[test]
fn line_ranges_are_the_list_items() {
    let file = "\
# head
steps:
  # about a
  - name: a
    # inside a
    image: x
    run: |
      one

      # part of the script
      two
    timeout: 5m
      # still a's

  # about b
  - name: b
    image: x
    run: |
      three


  -
    # c
    name: c
    image: x
    run: \"four
      five\"
  - {name: d, image: x, run: six}
  -   # e
    name: e
    image: x
    run: >
      seven
      eight
cache: [target]
";
    assert_eq!(check(file, 3600).problem, None);
    assert_eq!(
        ranges(file),
        [(4, 13), (16, 19), (22, 27), (28, 28), (29, 34)]
    );
    assert_eq!(ranges(&file.replace('\n', "\r\n")), ranges(file));
    let checked = check(file, 3600);
    assert_eq!(checked.steps[0].run, "one\n\n# part of the script\ntwo\n");
    assert_eq!(checked.steps[0].timeout_secs, Some(300));
    assert_eq!(checked.steps[2].run, "four five");

    // The dash at the margin, and no newline at the end.
    let margin = "steps:\n- name: a\n  image: x\n  run: y\n- name: b\n  image: x\n  run: z";
    assert_eq!(ranges(margin), [(2, 4), (5, 7)]);
    // With `|+` the blank lines belong to the script.
    let kept = "steps:\n  - name: a\n    image: x\n    run: |+\n      y\n\n\n  - name: b\n    image: x\n    run: z\n";
    assert_eq!(ranges(kept), [(2, 7), (8, 10)]);
    // A list in brackets: the items are where they are, and may share a line.
    let flow = "steps: [\n  {name: a, image: x, run: y},\n  {name: b,\n   image: x, run: z}]\n";
    assert_eq!(ranges(flow), [(2, 2), (3, 4)]);
    // A comment between two fields at the margin does not cut the step.
    let comment = "steps:\n  - name: a\n# why\n    image: x\n    run: y\n";
    assert_eq!(ranges(comment), [(2, 5)]);
    // An omitted last value does not reach into the next step.
    let omitted =
        "steps:\n  - name: a\n    image: x\n    run:\n\n  - name: b\n    image: x\n    run: y\n";
    assert_eq!(ranges(omitted), [(2, 4), (6, 8)]);
}

#[test]
fn a_script_that_is_not_a_block_has_the_line_of_run() {
    let file = "steps:\n  - name: a\n    image: x\n    run: >\n      echo\n      $A\n";
    assert_eq!(check(file, 3600).warnings[0].line, Some(4));
}

#[test]
fn messages_carry_names_only_and_the_list_is_capped() {
    let secret = "hunter2-very-secret";
    let script = format!("curl -u u:{secret} \"$HOST\" /var/jenkins_home/{secret}\nsudo {secret}"); // gitleaks:allow (made-up value)
    let warnings = check(&step(&script), 3600).warnings;
    assert_eq!(warnings.len(), 3);
    assert!(warnings.iter().all(|w| !w.message.contains(secret)));

    let long = "V".repeat(500);
    let warnings = check(&step(&format!("echo ${long}")), 3600).warnings;
    assert!(warnings[0].message.len() < 300);

    let many: String = (0..500).map(|i| format!("echo $v{i}\n")).collect();
    assert_eq!(check(&step(&many), 3600).warnings.len(), MAX_WARNINGS);
}

#[test]
fn hostile_text_ends_quietly() {
    // Deep nesting, things never closed, and pieces of both in every order.
    for script in [
        "$(",
        "${a:-",
        "\"$(",
        "$((",
        "`",
        "<<a\n",
        "<<-",
        "$'\\",
        "((",
        "case x in ",
    ] {
        read_script(&script.repeat(5000));
    }
    let pieces = [
        "$", "(", ")", "{", "}", "'", "\"", "`", "\\", "\n", " ", "<", "<<", "-", "#", "a", "=",
        "?", ":", ";", "|", "&", "[", "]", "EOF", "case ", "esac", "é", "\t", "\r", "$((", "${#",
        "params.", "-v ", "-z ",
    ];
    let mut seed = 1u64;
    for _ in 0..20_000 {
        let mut script = String::new();
        for _ in 0..24 {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            script.push_str(pieces[(seed >> 33) as usize % pieces.len()]);
        }
        read_script(&script);
        check(&script, 3600);
        check(&step(&script.replace('\r', "")), 3600);
        check(&format!("steps:\n{script}"), 3600);
        check(&format!("steps:\n  - name: a\n    run: {script}"), 3600);
    }
    check(&"- ".repeat(30_000), 3600);
    check(&format!("steps:\n{}", "  - {}\n".repeat(8000)), 3600);
}

fn conditional(when: &str) -> String {
    format!("steps:\n  - name: a\n    image: alpine:3\n    run: true\n    when: {when}\n")
}

#[test]
fn conditions_are_outlined_also_when_the_parser_refuses_them() {
    let read = |when: &str| {
        let step = check(&conditional(when), 3600).steps.remove(0);
        (step.when, step.when_odd)
    };
    let (when, odd) = read("{branch: main, paths: [a, b/**]}");
    assert_eq!(
        (when.branch, when.paths, odd),
        (vec!["main".into()], vec!["a".into(), "b/**".into()], false)
    );
    // The block form too.
    let (when, odd) = read("\n      tag:\n        - v*\n      trigger: tag");
    assert_eq!(
        (when.tag, when.trigger, odd),
        (vec!["v*".into()], vec!["tag".into()], false)
    );
    for more_than_held in [
        "main",
        "{only: main}",
        "{branch: }",
        "{paths: [a, [b]]}",
        "{tag: {a: b}}",
    ] {
        assert!(read(more_than_held).1, "{more_than_held}");
    }
    let refused = check(&conditional("{branch: main, trigger: tag}"), 3600);
    let problem = refused.problem.unwrap();
    assert_eq!(
        (problem.step, problem.field, problem.line),
        (Some(0), Some("when"), 5)
    );
}

#[test]
fn a_condition_that_does_nothing_where_it_is_written_is_told() {
    let codes = |checked: Checked| -> Vec<&'static str> {
        assert_eq!(checked.problem, None);
        checked.warnings.iter().map(|w| w.code).collect()
    };
    for (when, file, by_hand) in [
        ("{branch: main}", None, Some("when_no_effect_by_hand")),
        ("{paths: src/**}", None, Some("when_no_effect_by_hand")),
        (
            "{tag: v*, paths: src/**}",
            Some("paths_never_checked"),
            Some("when_never_by_hand"),
        ),
        (
            "{trigger: manual, paths: a}",
            Some("when_only_by_hand"),
            Some("when_no_effect_by_hand"),
        ),
        ("{trigger: push}", None, Some("when_never_by_hand")),
        ("{trigger: manual}", Some("when_only_by_hand"), None),
        ("{trigger: [manual, push]}", None, None),
        (
            "{branch: main, tag: v*, paths: a}",
            None,
            Some("when_no_effect_by_hand"),
        ),
    ] {
        let source = conditional(when);
        assert_eq!(codes(check(&source, 3600)), Vec::from_iter(file), "{when}");
        assert_eq!(
            codes(check_url(&source, 3600)),
            Vec::from_iter(by_hand),
            "{when}"
        );
    }
}
