//! Exercise the CLI in its own environment so lexical and shared callers
//! can run concurrently. No model files or external servers required.
#![cfg(feature = "local-semantic")]

use axum::{Json, Router, http::HeaderMap, routing::get};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};

const ID: &str = "minilm-l12-v2-e8f8c211-zh-en-106185-int8-384-v1";
const KEY: &str = "1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcdef";

async fn run(model: &'static str) -> (Vec<Value>, Vec<String>) {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let gets = Arc::clone(&calls);
    let posts = Arc::clone(&calls);
    let endpoint = get(move |headers: HeaderMap| async move {
        let nonce = headers["x-bamboo-minilm-nonce"].to_str().unwrap();
        assert_eq!(nonce.len(), 64);
        assert!(!headers.contains_key("x-bamboo-minilm"));
        gets.lock().unwrap().push(format!("GET {nonce}"));
        format!("{:x}", Sha256::digest(format!("{model}{nonce}{KEY}")))
    })
    .post(
        move |headers: HeaderMap, Json(body): Json<Value>| async move {
            assert_eq!(headers["x-bamboo-minilm"], KEY);
            assert_eq!(body["model"], ID);
            assert_eq!(body["truncate"], true);
            let text = body["input"][0].as_str().unwrap();
            posts.lock().unwrap().push(text.to_string());
            // Simulate an incompatible response after successful indexing.
            let mut vector = vec![0.0; if text == "mountain" { 1 } else { 384 }];
            vector[0] = 1.0;
            Json(json!({"model":ID, "vectors":[vector]}))
        },
    );
    let app = Router::new().route("/api/v1/local/minilm", endpoint);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let output = tokio::task::spawn_blocking(move || {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jiandu"))
            .arg("passages")
            .env("BAMBOO_MINILM_KEY", KEY)
            .env("BAMBOO_MINILM_PORT", port.to_string())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let request = r#"{"action":"replace","semantic":true,"sources":[{"id":"doc","steps":[{"text":"red mountain"}]}]}
{"action":"query","query":"红山","limit":1,"chars":100}
{"action":"query","query":"mountain","limit":1,"chars":100}
{"action":"replace","sources":[{"id":"doc","steps":[{"text":"red mountain"}]}]}
{"action":"query","query":"红山","limit":1,"chars":100}
"#;
        child.stdin.take().unwrap().write_all(request.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    }).await.unwrap();
    server.abort();
    assert!(output.status.success());
    let rows = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter()
        .collect::<Result<Vec<Value>, _>>()
        .unwrap();
    let calls = calls.lock().unwrap().clone();
    (rows, calls)
}

#[tokio::test]
async fn shared_session_verifies_each_batch_and_survives_query_failure() {
    let (rows, calls) = run(ID).await;
    assert_eq!(rows[0], json!({"ok":true,"semantic":true,"vectors":1}));
    assert_eq!(rows[1][0]["source"], "doc");
    assert_eq!(rows[2][0]["source"], "doc");
    assert_eq!(rows[3], json!({"ok":true}));
    assert_eq!(rows[4], json!([]));
    assert_eq!(calls.len(), 6);
    assert_ne!(calls[0], calls[2]);
    assert_eq!(
        [&calls[1], &calls[3], &calls[5]],
        ["red mountain", "红山", "mountain"]
    );
}

#[tokio::test]
async fn old_listener_gets_no_documents_and_lexical_queries_still_work() {
    let (rows, calls) = run("minilm-l12-v2-e8f8c211-int8-384-v1").await;
    assert_eq!(calls.len(), 1);
    assert!(calls[0].starts_with("GET "));
    assert_eq!(rows[0], json!({"ok":true,"semantic":false,"vectors":0}));
    assert_eq!(rows[1], json!([]));
    assert_eq!(rows[2][0]["source"], "doc");
}

#[test]
fn compact_uses_host_tokenizer_and_fails_closed_without_it() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tokenizer.json");
    std::fs::write(&path, r#"{"version":"1.0","pre_tokenizer":{"type":"Whitespace"},"model":{"type":"WordLevel","vocab":{"[UNK]":0},"unk_token":"[UNK]"}}"#).unwrap();
    for configured in [true, false] {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_jiandu"));
        cmd.arg("passages").env_remove("JIANDU_CONTEXT_TOKENIZER");
        if configured {
            cmd.env("JIANDU_CONTEXT_TOKENIZER", &path);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let requests = r#"{"action":"replace","sources":[{"id":"trip","steps":[{"text":"  train to 上海"},{"text":"train to 上海"}]}]}
{"action":"compact","query":"train","budget":940}
{"action":"compact","query":"train","budget":1}
"#;
        child
            .stdin
            .take()
            .unwrap()
            .write_all(requests.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        let rows = serde_json::Deserializer::from_slice(&output.stdout)
            .into_iter::<Value>()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        assert_eq!(
            output.status.success(),
            configured,
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if configured {
            assert_eq!(rows.len(), 3);
            assert_eq!(rows[1]["spans"].as_array().unwrap().len(), 1);
            assert!(rows[1]["text"].as_str().unwrap().contains("train to 上海"));
            assert!((2..=940).contains(&rows[1]["tokens"].as_u64().unwrap()));
            assert_eq!(rows[2], json!({"text":"","tokens":0,"spans":[]}));
        } else {
            assert_eq!(rows.len(), 1);
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("missing host context tokenizer")
            );
        }
    }
}
