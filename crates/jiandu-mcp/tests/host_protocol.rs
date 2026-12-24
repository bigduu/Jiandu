use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(input: &[u8]) -> std::process::Output {
    let root = tempfile::tempdir().unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_jiandu"))
        .args(["host-v1", "--data-dir"])
        .arg(root.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn host_pipe_keeps_root_and_project_authority_out_of_arguments() {
    let frames = [
        json!({"method":"write_session_topic","args":["abc","default","hello\n简牍"]}),
        json!({"method":"delete_session_topic","args":["abc","default"],"root":"/tmp"}),
        json!({"method":"read_session_topic","args":["abc","default"]}),
        json!({"method":"read_session_state","args":["abc"],"section":"orphan"}),
        json!({"method":"read_session_state","args":["abc"],"project":"../escape"}),
        json!({"method":"query_project_sources_read_only","args":["hello"]}),
        json!({"method":"rebuild_scope","project":"alpha","args":["project","alpha"]}),
        json!({"method":"query_project_sources_read_only","project":"alpha","args":["hello"]}),
        json!({"method":"tools/call","args":[]}),
        json!(["alpha", null, "learning_capabilities", []]),
    ];
    let input = frames.iter().map(|v| format!("{v}\n")).collect::<String>();
    let output = run(input.as_bytes());
    assert!(output.status.success());
    let replies: Vec<Value> = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(replies.len(), frames.len());
    assert!(replies[0]["ok"].is_string());
    assert_eq!(replies[2]["ok"], "hello\n简牍");
    for i in [1, 3, 4, 5, 8, 9] {
        assert_eq!(replies[i]["kind"], "InvalidInput");
    }
    assert_eq!(replies[7]["ok"]["items"], json!([]), "{replies:?}");
}

#[test]
fn truncated_frame_never_executes() {
    let output = run(br#"{"method":"write_session_topic","args":["abc","default","hello"]}"#);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

struct Host {
    child: std::process::Child,
    replies: std::io::BufReader<std::process::ChildStdout>,
}

impl Host {
    fn start(root: &std::path::Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jiandu"))
            .args(["host-v1", "--data-dir"])
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let replies = std::io::BufReader::new(child.stdout.take().unwrap());
        Self { child, replies }
    }

    fn call(&mut self, method: &str, args: Value) -> Value {
        let request = json!({"project":"app","method":method,"args":args});
        self.raw(&request.to_string())
    }

    fn raw(&mut self, request: &str) -> Value {
        use std::io::BufRead;
        writeln!(self.child.stdin.as_mut().unwrap(), "{request}").unwrap();
        let mut reply = String::new();
        self.replies.read_line(&mut reply).unwrap();
        serde_json::from_str(&reply).unwrap()
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.child.stdin.take();
        self.child.wait().unwrap();
    }
}

fn confirmed_lesson(host: &mut Host) -> Value {
    let proposal = host.call("reflect_guarded", json!(["project", "s1", {
        "kind":"lesson","title":"Import","content":"Check for missing columns","triggers":["import"]
    }]));
    let id = &proposal["ok"]["id"];
    let generation = &proposal["ok"]["generation"];
    let confirm = json!(["project", id, generation, "publish", "confirmed"]);
    let active = host.call("record_feedback_guarded", confirm);
    assert_eq!(active["ok"]["status"], "active");
    active["ok"].clone()
}

#[test]
fn validation_counts_independent_checks_and_failure_survives_restart() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::start(root.path());
    assert_eq!(
        host.call("learning_capabilities", json!([]))["ok"]["lesson_validation"],
        1
    );
    let active = confirmed_lesson(&mut host);
    let id = &active["id"];
    let generation = &active["generation"];
    let read = json!(["project", id, generation]);
    let check = |n: u32, kind: &str, passed: bool| {
        json!(["project", id, generation, {
            "case_id":format!("{n:064x}"), "kind":kind, "passed":passed
        }])
    };
    let pass = check(1, "positive", true);
    assert_eq!(
        host.call("lesson_validation", read.clone())["kind"],
        "InvalidInput"
    );
    assert_eq!(
        host.call("record_lesson_check", pass.clone())["kind"],
        "InvalidInput"
    );
    let examples = json!(["project", id, generation, {
        "positive":[["import"]], "negative":[["font"]]
    }]);
    assert_eq!(
        host.call("set_lesson_examples", examples.clone())["ok"],
        true
    );
    let grade = |tier: &str, p: usize, n: usize, r: usize| {
        json!({"ok":{
            "tier":tier, "positive":p, "negative":n, "regression":r
        }})
    };
    assert_eq!(
        host.call("lesson_validation", read.clone()),
        grade("candidate", 0, 0, 0)
    );
    for (input, expected) in [
        (pass.clone(), grade("candidate", 1, 0, 0)),
        (pass.clone(), grade("candidate", 1, 0, 0)),
        (check(1, "negative", true), grade("candidate", 1, 0, 0)),
        (check(2, "negative", true), grade("candidate", 1, 1, 0)),
        (check(3, "regression", true), grade("verified", 1, 1, 1)),
        (check(4, "negative", true), grade("verified", 1, 2, 1)),
        (check(5, "positive", true), grade("skill_ready", 2, 2, 1)),
    ] {
        assert_eq!(host.call("record_lesson_check", input), expected);
    }
    drop(host);
    let mut host = Host::start(root.path());
    assert_eq!(
        host.call("set_lesson_examples", examples.clone())["ok"],
        true
    );
    assert_eq!(
        host.call("lesson_validation", read.clone()),
        grade("skill_ready", 2, 2, 1)
    );
    assert_eq!(
        host.call("record_lesson_check", check(1, "positive", false)),
        grade("blocked", 1, 2, 1)
    );
    let blocked = grade("blocked", 1, 1, 1);
    for _ in 0..2 {
        assert_eq!(
            host.call("record_lesson_check", check(2, "negative", false)),
            blocked
        );
    }
    drop(host);
    let mut host = Host::start(root.path());
    assert_eq!(
        host.call("read_lesson", json!(["project", id]))["ok"],
        active
    );
    let alias = host.call(
        "update_lesson_aliases",
        json!(["project", id, generation, ["csv"]]),
    );
    assert_eq!(&alias["ok"]["generation"], generation);
    assert_eq!(host.call("set_lesson_examples", examples)["ok"], true);
    assert_eq!(host.call("record_lesson_check", pass), blocked);
    assert_eq!(host.call("lesson_validation", read), blocked);
}

#[test]
fn malformed_checks_never_count_or_block() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::start(root.path());
    let active = confirmed_lesson(&mut host);
    let id = &active["id"];
    let token = &active["generation"];
    let examples = json!(["project", id, token, {
        "positive":[["import"]], "negative":[["font"]]
    }]);
    assert_eq!(host.call("set_lesson_examples", examples)["ok"], true);
    let hash = "f".repeat(64);
    for check in [
        json!([hash, "positive", true]),
        json!({"case_id":hash, "kind":"positive"}),
        json!({"case_id":hash, "kind":"positive", "passed":1}),
        json!({"case_id":hash, "kind":"positive", "passed":false, "output":"secret"}),
        json!({"case_id":hash, "kind":"unknown", "passed":true}),
        json!({"case_id":hash, "kind":{"positive":null}, "passed":true}),
        json!({"case_id":"a".repeat(63), "kind":"positive", "passed":true}),
        json!({"case_id":"a".repeat(65), "kind":"positive", "passed":true}),
        json!({"case_id":"A".repeat(64), "kind":"positive", "passed":true}),
        json!({"case_id":"g".repeat(64), "kind":"positive", "passed":true}),
    ] {
        let args = json!(["project", id, token, check]);
        assert_eq!(
            host.call("record_lesson_check", args)["kind"],
            "InvalidInput"
        );
    }
    let request = format!(
        r#"{{"method":"record_lesson_check","project":"app","args":["project",{id},{token},{{"case_id":"{hash}","kind":"positive","passed":false,"passed":true}}]}}"#
    );
    assert_eq!(host.raw(&request)["kind"], "InvalidInput");
    let result = host.call("lesson_validation", json!(["project", id, token]));
    assert_eq!(
        result["ok"],
        json!({"tier":"candidate","positive":0,"negative":0,"regression":0})
    );
}

#[test]
fn lesson_examples_are_private_and_bound_to_the_confirmed_decision() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::start(root.path());
    let capabilities = host.call("learning_capabilities", json!([]));
    assert_eq!(capabilities["ok"]["lesson_applicability"], 1);
    let proposal = host.call(
        "reflect_guarded",
        json!(["project", "s1", {
            "kind":"lesson", "title":"Data import", "content":"Check for absent columns",
            "triggers":["import"]
        }]),
    );
    let id = &proposal["ok"]["id"];
    let generation = &proposal["ok"]["generation"];
    let examples = json!(["project", id, generation, {
        "positive":[["import","missing"], ["导入","缺少"]], "negative":[["font"],["字号"]]
    }]);
    let preview = |query: &str| json!(["project", id, generation, query]);
    assert_eq!(
        host.call("set_lesson_examples", examples.clone())["kind"],
        "InvalidInput"
    );
    let active = host.call(
        "record_feedback_guarded",
        json!(["project", id, generation, "publish", "confirmed"]),
    );
    assert_eq!(active["ok"]["status"], "active");
    let query = "import missing fields";
    assert_eq!(host.call("preview_lesson", preview(query))["ok"], "unknown");
    for side in ["positive", "negative"] {
        let request = format!(
            r#"{{"method":"set_lesson_examples","project":"app","args":["project",{id},{generation},{{"{side}":[],"positive":[["import"]],"negative":[["font"]]}}]}}"#
        );
        assert_eq!(host.raw(&request)["kind"], "InvalidInput");
    }
    for malformed in [
        json!([[["import"]], [["font"]]]),
        json!({"positive":[["import"]]}),
        json!({"positive":[["import"]], "negative":[["font"]], "other":[]}),
    ] {
        assert_eq!(
            host.call(
                "set_lesson_examples",
                json!(["project", id, generation, malformed])
            )["kind"],
            "InvalidInput"
        );
    }
    let before = host.call("get_memory", json!([id, "app"]));
    assert_eq!(&before["ok"]["frontmatter"]["id"], id);
    let recalled = host.call("recall_lessons_guarded", json!(["project", query]));
    assert_eq!(&recalled["ok"][0]["generation"], generation);
    assert_eq!(
        host.call("set_lesson_examples", examples.clone())["ok"],
        true
    );
    drop(host);

    let mut fresh = Host::start(root.path());
    assert_eq!(
        fresh.call("set_lesson_examples", examples.clone())["ok"],
        true
    );
    let mut conflicting = examples.clone();
    conflicting[3]["negative"] = json!([["size"]]);
    assert_eq!(
        fresh.call("set_lesson_examples", conflicting)["kind"],
        "InvalidInput"
    );
    for (text, result) in [
        (query, "applicable"),
        ("导入文件缺少字段", "applicable"),
        ("请IMPORT缺少 missing", "applicable"),
        ("FONT import missing fields", "excluded"),
        ("font", "excluded"),
        ("导入文件缺少字号", "excluded"),
        ("important missing fields", "unknown"),
        ("reimport missing fields", "unknown"),
        ("import missing_field", "unknown"),
        ("import fields", "unknown"),
        ("import 缺少", "unknown"),
    ] {
        assert_eq!(fresh.call("preview_lesson", preview(text))["ok"], result);
    }
    let boundary = format!("{query} {}", "界".repeat(511 - query.len()));
    assert_eq!(
        fresh.call("preview_lesson", preview(&boundary))["ok"],
        "applicable"
    );
    assert_eq!(
        fresh.call("preview_lesson", preview(&(boundary + " ")))["kind"],
        "InvalidInput"
    );
    assert_eq!(fresh.call("get_memory", json!([id, "app"])), before);
    assert_eq!(
        fresh.call("recall_lessons_guarded", json!(["project", query])),
        recalled
    );
    assert_eq!(fresh.call("read_lesson", json!(["project", id])), active);
    assert_eq!(
        fresh.call("recall_lessons", json!(["project", "font"]))["ok"],
        json!([])
    );
    let withdrawn = fresh.call(
        "record_feedback_guarded",
        json!(["project", id, generation, "withdraw", "corrected"]),
    );
    assert_eq!(withdrawn["ok"]["status"], "contradicted");
    assert_eq!(
        fresh.call("preview_lesson", preview(query))["kind"],
        "InvalidInput"
    );
    assert_eq!(
        fresh.call("set_lesson_examples", examples)["kind"],
        "InvalidInput"
    );
    let reopened = fresh.call(
        "record_feedback_guarded",
        json!([
            "project",
            id,
            withdrawn["ok"]["generation"],
            "review",
            "confirmed"
        ]),
    );
    let new_token = &reopened["ok"]["generation"];
    assert_ne!(new_token, generation);
    assert_eq!(
        fresh.call("preview_lesson", json!(["project", id, new_token, query]))["ok"],
        "unknown"
    );
    let replacement = json!({"positive":[["import", "a*b"]], "negative":[["font"]]});
    assert_eq!(
        fresh.call(
            "set_lesson_examples",
            json!(["project", id, new_token, replacement])
        )["ok"],
        true
    );
    for (text, result) in [
        ("import a*b", "applicable"),
        ("import axb", "unknown"),
        (query, "unknown"),
    ] {
        assert_eq!(
            fresh.call("preview_lesson", json!(["project", id, new_token, text]))["ok"],
            result
        );
    }
}

#[test]
fn withdrawal_survives_late_confirmation_across_pipes_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut first = Host::start(dir.path());
    let mut second = Host::start(dir.path());
    assert_eq!(
        first.call("learning_capabilities", json!([]))["ok"]["feedback_generation"],
        1
    );
    let proposal = json!(["project", "origin", {
        "kind":"preference","title":"Whitespace","content":"Allow padded answers",
        "triggers":["answer"]
    }]);
    let legacy = first.call("reflect", proposal.clone());
    let id = &legacy["ok"]["id"];
    assert_eq!(
        first.call(
            "record_feedback",
            json!(["project", id, "publish", "confirmed"])
        )["ok"]["status"],
        "active"
    );
    let recall = json!(["project", "answer"]);
    let shown = second.call("recall_lessons_guarded", recall.clone());
    let generation = &shown["ok"][0]["generation"];
    assert!(generation.is_string(), "{shown}");
    let decision = json!(["project", id, generation, "withdraw", "corrected"]);
    assert_eq!(
        second.call("record_feedback_guarded", decision.clone())["ok"]["status"],
        "contradicted"
    );
    drop(second);
    assert_eq!(
        first.call(
            "record_feedback",
            json!(["project", id, "older", "confirmed"])
        )["kind"],
        "InvalidInput"
    );
    drop(first);

    let mut fresh = Host::start(dir.path());
    let retry = fresh.call("record_feedback_guarded", decision);
    assert_eq!(retry["ok"]["failures"], 1);
    assert_eq!(&retry["ok"]["generation"], generation);
    assert_eq!(
        fresh.call(
            "record_feedback_guarded",
            json!(["project", id, generation, "late", "confirmed"])
        )["kind"],
        "InvalidInput"
    );
    assert_eq!(
        fresh.call("reflect_guarded", proposal)["kind"],
        "InvalidInput"
    );
    assert_eq!(
        fresh.call("recall_lessons", recall.clone())["ok"],
        json!([])
    );
    let reviewed = fresh.call("read_lesson", json!(["project", id]));
    assert_eq!(reviewed["ok"]["status"], "contradicted");
    let current = &reviewed["ok"]["generation"];
    assert_ne!(current, generation);
    let reopened = fresh.call(
        "record_feedback_guarded",
        json!(["project", id, current, "new", "confirmed"]),
    );
    assert_eq!(reopened["ok"]["status"], "active");
    assert_ne!(reopened["ok"]["generation"], *current);
    assert_eq!(&fresh.call("recall_lessons", recall)["ok"][0]["id"], id);
}

mod rollout;
