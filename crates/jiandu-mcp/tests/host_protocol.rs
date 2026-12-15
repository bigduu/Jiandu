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
    for i in [1, 3, 4, 5, 8] {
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
