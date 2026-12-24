use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use jiandu_mcp::MEMORY_CONTEXT_META_KEY;
use serde_json::{Value, json};

#[path = "recall_baseline/mod.rs"]
mod recall_baseline;

/// Exercise the actual stdio executable, including rmcp's wire metadata path.
/// A bounded reader makes handshake/dispatch failures fail instead of hanging.
struct StdioClient {
    child: Child,
    input: ChildStdin,
    responses: Receiver<Value>,
    reader: Option<JoinHandle<()>>,
    pending: HashMap<u64, Value>,
    next_id: u64,
}

impl StdioClient {
    fn start(data_dir: &Path, defaults: &[&str]) -> Self {
        Self::start_with_binary(Path::new(env!("CARGO_BIN_EXE_jiandu")), data_dir, defaults)
    }

    fn start_with_binary(binary: &Path, data_dir: &Path, defaults: &[&str]) -> Self {
        let mut child = Command::new(binary)
            .arg("--data-dir")
            .arg(data_dir)
            .args(defaults)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("start stdio binary");
        let input = child.stdin.take().expect("stdin");
        let output = child.stdout.take().expect("stdout");
        let (sender, responses) = mpsc::channel();
        let reader = thread::spawn(move || {
            for line in BufReader::new(output).lines() {
                let line = line.expect("read stdio response");
                let value = serde_json::from_str(&line).expect("stdout contains only MCP JSON");
                if sender.send(value).is_err() {
                    break;
                }
            }
        });
        let mut client = Self {
            child,
            input,
            responses,
            reader: Some(reader),
            pending: HashMap::new(),
            next_id: 1,
        };
        let id = client.submit(
            "initialize",
            json!({
                "protocolVersion":"2025-11-25",
                "capabilities":{},
                "clientInfo":{"name":"jiandu-context-test","version":"1"}
            }),
        );
        let initialized = client.receive(id);
        assert_eq!(initialized["serverInfo"]["name"], "jiandu");
        client.send(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        client
    }

    fn send(&mut self, packet: Value) {
        writeln!(self.input, "{packet}").expect("send request");
        self.input.flush().expect("flush request");
    }

    fn submit(&mut self, method: &str, params: Value) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}));
        id
    }

    fn receive(&mut self, id: u64) -> Value {
        let deadline = Instant::now() + Duration::from_secs(10);
        let response = loop {
            if let Some(response) = self.pending.remove(&id) {
                break response;
            }
            let response = self
                .responses
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("stdio server responds before deadline");
            if let Some(response_id) = response["id"].as_u64() {
                self.pending.insert(response_id, response);
            }
        };
        assert!(
            response.get("error").is_none(),
            "protocol error: {response}"
        );
        response["result"].clone()
    }

    fn submit_memory(&mut self, arguments: Value, metadata: Option<Value>) -> u64 {
        let mut params = json!({"name":"memory","arguments":arguments});
        if let Some(metadata) = metadata {
            params["_meta"] = metadata;
        }
        self.submit("tools/call", params)
    }

    fn call(&mut self, arguments: Value, context: Option<Value>) -> Value {
        let id = self.submit_memory(arguments, context.map(host_metadata));
        self.receive(id)
    }
}

impl Drop for StdioClient {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

fn host_metadata(context: Value) -> Value {
    json!({MEMORY_CONTEXT_META_KEY:context})
}

fn success(result: Value) -> Value {
    assert_eq!(result["isError"], false, "tool failed: {result}");
    result["structuredContent"].clone()
}

fn error(result: Value, expected: &str) {
    assert_eq!(result["isError"], true, "tool should fail: {result}");
    assert!(
        result["content"][0]["text"]
            .as_str()
            .expect("error text")
            .contains(expected),
        "expected {expected}: {result}"
    );
}

fn write(scope: &str, title: &str, needle: &str) -> Value {
    json!({
        "action":"write","scope":scope,"type":"reference",
        "title":title,"content":needle,"keywords":[needle],
        "options":{"allow_merge_if_similar":false}
    })
}

#[test]
fn caller_aliases_are_scoped_to_one_query() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = StdioClient::start(directory.path(), &[]);
    let project = Some(json!({"project_id":"alpha"}));
    let other = Some(json!({"project_id":"beta"}));
    let saved = success(client.call(
        write("project", "Observatory", "moonstone"),
        project.clone(),
    ));
    let plain = json!({"action":"query","scope":"project","query":"月光石"});
    let mut search = plain.clone();
    search["aliases"] = json!(["moonstone"]);
    let empty = |response| assert_eq!(success(response)["data"]["matched_count"], 0);
    empty(client.call(plain.clone(), project.clone()));
    let hit = success(client.call(search.clone(), project.clone()));
    assert_eq!(hit["data"]["items"][0]["id"], saved["memory"]["id"]);
    success(client.call(json!({"action":"rebuild","scope":"project"}), other.clone()));
    empty(client.call(search.clone(), other));
    search["aliases"] = json!(["quartz"]);
    empty(client.call(search.clone(), project.clone()));
    search["aliases"] = json!([]);
    empty(client.call(search.clone(), project.clone()));
    search["aliases"] = json!(["月光石"]);
    search["query"] = json!("moonstone");
    let original = success(client.call(search, project.clone()));
    assert_eq!(original["data"]["items"][0]["id"], saved["memory"]["id"]);
    empty(client.call(plain.clone(), project.clone()));
    drop(client);
    let mut restarted = StdioClient::start(directory.path(), &[]);
    empty(restarted.call(plain, project));
}

#[test]
fn aliases_require_a_search_and_share_its_character_budget() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = StdioClient::start(directory.path(), &[]);
    let mut request = json!({"action":"query","scope":"global","aliases":["x"]});
    error(client.call(request.clone(), None), "nonblank query");
    request["query"] = json!("  ");
    error(client.call(request.clone(), None), "nonblank query");
    request["query"] = json!("星");
    request["aliases"] = json!([" "]);
    error(
        client.call(request.clone(), None),
        "aliases must be nonblank",
    );
    request["aliases"] = json!(vec!["x"; 9]);
    error(client.call(request.clone(), None), "at most 8");
    success(client.call(json!({"action":"rebuild","scope":"global"}), None));
    request["aliases"] = json!(["月".repeat(510)]);
    success(client.call(request.clone(), None));
    request["aliases"] = json!(["月".repeat(511)]);
    error(client.call(request, None), "exceeds 512");
}

#[test]
fn warmed_lexical_query_observes_another_process_replacing_the_index() {
    let directory = tempfile::tempdir().unwrap();
    let mut writer = StdioClient::start(directory.path(), &[]);
    let mut reader = StdioClient::start(directory.path(), &[]);
    let project = Some(json!({"project_id":"shared-project"}));
    let needle = "releasecadence";
    let request = json!({"action":"query", "scope":"project", "query":needle});
    let first = success(writer.call(write("project", "First release", needle), project.clone()));
    for _ in 0..2 {
        let warm = success(reader.call(request.clone(), project.clone()));
        assert_eq!(warm["data"]["matched_count"], 1);
        assert_eq!(warm["data"]["items"][0]["id"], first["memory"]["id"]);
    }

    let second = success(writer.call(write("project", "Second release", needle), project.clone()));
    let after = success(reader.call(request, project));
    assert_eq!(after["data"]["matched_count"], 2);
    let hits = after["data"]["items"].as_array().unwrap();
    assert!(hits.iter().any(|hit| hit["id"] == first["memory"]["id"]));
    assert!(hits.iter().any(|hit| hit["id"] == second["memory"]["id"]));
}

#[test]
fn revision_restore_checks_scope_and_current_revision_and_refreshes_recall() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = StdioClient::start(directory.path(), &[]);
    let allowed = json!({"project_id":"alpha","section_id":"section:one","session_id":"operator"});
    let other = json!({"project_id":"alpha","section_id":"section:two"});
    let written = success(client.call(
        write("section", "Schedule decision", "OldReleaseFriday"),
        Some(allowed.clone()),
    ));
    let id = &written["memory"]["id"];
    let history = json!({"action":"history","scope":"section","id":id});
    let cold = success(client.call(history.clone(), Some(allowed.clone())));
    assert_eq!(cold["history"]["revisions"], json!([]));
    success(client.call(
        json!({"action":"merge","id":id,"content":"NewReleaseThursday"}),
        Some(allowed.clone()),
    ));
    let first_edit = success(client.call(history.clone(), Some(allowed.clone())));
    let first_revision = &first_edit["history"]["revisions"][0]["revision_id"];
    let selected_version =
        json!({"action":"history","scope":"section","id":id,"revision_id":first_revision});
    let before = success(client.call(selected_version.clone(), Some(allowed.clone())));
    assert_eq!(before["memory"]["body"], "OldReleaseFriday");
    assert_eq!(
        before["memory"]["frontmatter"]["sources"][0]["id"],
        "operator"
    );
    error(
        client.call(selected_version, Some(other.clone())),
        "memory not found",
    );
    let missing_context = client.call(history.clone(), None);
    assert_eq!(
        missing_context["structuredContent"]["code"],
        "section_context_unavailable"
    );
    error(
        client.call(
            json!({"action":"history","scope":"section","id":id,"revision_id":"../x"}),
            Some(allowed.clone()),
        ),
        "invalid memory revision ID",
    );
    let mut restore = json!({"action":"restore_revision","scope":"section","id":id,
        "revision_id":first_revision,"expected_current_revision":first_edit["history"]["current_revision"]});
    error(
        client.call(restore.clone(), Some(other)),
        "memory not found",
    );
    success(client.call(
        json!({"action":"merge","id":id,"content":"LaterEditSaturday"}),
        Some(allowed.clone()),
    ));
    error(
        client.call(restore.clone(), Some(allowed.clone())),
        "current memory revision changed",
    );
    let latest = success(client.call(history.clone(), Some(allowed.clone())));
    restore["expected_current_revision"] = latest["history"]["current_revision"].clone();
    let restored = success(client.call(restore, Some(allowed.clone())));
    assert_eq!(restored["memory"]["body"], "OldReleaseFriday");
    assert_eq!(
        restored["memory"]["frontmatter"]["updated_by"]["id"],
        *first_revision
    );
    assert_eq!(
        restored["memory"]["frontmatter"]["sources"][0]["id"],
        "operator"
    );
    let final_history = success(client.call(history, Some(allowed.clone())));
    assert_eq!(
        final_history["history"]["revisions"]
            .as_array()
            .unwrap()
            .len(),
        3
    );
    let recall = success(client.call(
        json!({"action":"query","scope":"section","query":"NewReleaseThursday"}),
        Some(allowed),
    ));
    assert_eq!(recall["data"]["returned_count"], 0);
}

#[test]
fn stdio_starts_with_only_data_dir_and_global_memory_needs_no_identities() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mut client = StdioClient::start(directory.path(), &[]);
    let written = success(client.call(write("global", "Global fact", "globalneedlevx"), None));
    let id = &written["memory"]["id"];
    let recalled = success(client.call(
        json!({"action":"query","scope":"global","query":"globalneedlevx"}),
        None,
    ));
    assert_eq!(recalled["data"]["items"][0]["id"], *id);
    let fetched = success(client.call(json!({"action":"get","id":id}), None));
    assert_eq!(fetched["memory"]["body"], "globalneedlevx");
    assert!(fetched["memory"]["frontmatter"]["created_by"]["id"].is_null());
    assert!(fetched["memory"]["frontmatter"].get("sources").is_none());

    for arguments in [
        json!({"action":"session_read"}),
        json!({"action":"session_append","content":"must fail"}),
        json!({"action":"session_replace","content":"must fail"}),
        json!({"action":"session_clear"}),
        json!({"action":"session_list_topics"}),
    ] {
        error(client.call(arguments, None), "require a session_id");
    }
    error(
        client.call(json!({"action":"query","scope":"project"}), None),
        "project scope requires a project_id",
    );
    let unaffected = success(client.call(json!({"action":"inspect","scope":"global"}), None));
    assert_eq!(unaffected["data"]["total_memories"], 1);
}

#[test]
fn one_stdio_connection_switches_projects_without_a_session_or_retained_authority() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mut client = StdioClient::start(directory.path(), &[]);
    let a = json!({"project_id":"project-a"});
    let b = json!({"project_id":"project-b"});
    let written_a =
        success(client.call(write("project", "A fact", "onlyavxneedle"), Some(a.clone())));
    let written_b =
        success(client.call(write("project", "B fact", "onlybvxneedle"), Some(b.clone())));
    assert_eq!(written_a["memory"]["project_key"], "project-a");
    assert_eq!(written_b["memory"]["project_key"], "project-b");
    let id_a = &written_a["memory"]["id"];
    let get_a = success(client.call(json!({"action":"get","id":id_a}), Some(a.clone())));
    assert!(get_a["memory"]["frontmatter"]["created_by"]["id"].is_null());
    assert!(get_a["memory"]["frontmatter"].get("sources").is_none());

    for (context, count) in [(a.clone(), 1), (b.clone(), 0)] {
        let recalled = success(client.call(
            json!({"action":"query","scope":"project","query":"onlyavxneedle"}),
            Some(context),
        ));
        assert_eq!(recalled["data"]["matched_count"], count);
    }
    error(
        client.call(json!({"action":"get","id":id_a}), Some(b)),
        "memory not found",
    );
    error(
        client.call(
            json!({"action":"inspect","scope":"project","project_key":"project-b"}),
            Some(a),
        ),
        "cannot override",
    );
    error(
        client.call(json!({"action":"query","scope":"project"}), None),
        "project scope requires a project_id",
    );
    error(
        client.call(
            json!({"action":"get","id":id_a,"project_key":"project-a"}),
            None,
        ),
        "cannot grant Project access",
    );
    let global = success(client.call(json!({"action":"inspect","scope":"global"}), None));
    assert_eq!(global["data"]["total_memories"], 0);
}

#[test]
fn concurrent_stdio_calls_keep_their_project_session_and_provenance_contexts() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mut client = StdioClient::start(directory.path(), &[]);
    let a = json!({"project_id":"project-a","session_id":"session-a"});
    let b = json!({"project_id":"project-b","session_id":"session-b"});
    let first = client.submit_memory(
        write("project", "A fact", "avxconcurrent"),
        Some(host_metadata(a.clone())),
    );
    let second = client.submit_memory(
        write("project", "B fact", "bvxconcurrent"),
        Some(host_metadata(b.clone())),
    );
    for (id, context, project, session) in [
        (first, a, "project-a", "session-a"),
        (second, b, "project-b", "session-b"),
    ] {
        let written = success(client.receive(id));
        assert_eq!(written["memory"]["project_key"], project);
        let fetched = success(client.call(
            json!({"action":"get","id":written["memory"]["id"]}),
            Some(context),
        ));
        assert_eq!(
            fetched["memory"]["frontmatter"]["created_by"]["id"],
            session
        );
        assert_eq!(
            fetched["memory"]["frontmatter"]["sources"][0]["id"],
            session
        );
    }

    let first = client.submit_memory(
        json!({"action":"session_append","content":"note A"}),
        Some(host_metadata(json!({"session_id":"session-a"}))),
    );
    let second = client.submit_memory(
        json!({"action":"session_append","content":"note B"}),
        Some(host_metadata(json!({"session_id":"session-b"}))),
    );
    assert_eq!(success(client.receive(first))["session_id"], "session-a");
    assert_eq!(success(client.receive(second))["session_id"], "session-b");
    for (session, note) in [("session-a", "note A"), ("session-b", "note B")] {
        let read = success(client.call(
            json!({"action":"session_read"}),
            Some(json!({"session_id":session})),
        ));
        assert_eq!(read["content"], note);
    }
    error(
        client.call(json!({"action":"session_read"}), None),
        "require a session_id",
    );
}

#[test]
fn per_call_context_replaces_all_startup_defaults_and_never_falls_back_when_invalid() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mut client = StdioClient::start(
        directory.path(),
        &[
            "--session-id",
            "startup-session",
            "--project-id",
            "startup-project",
        ],
    );
    let default_note = success(client.call(
        json!({"action":"session_append","content":"default note"}),
        None,
    ));
    assert_eq!(default_note["session_id"], "startup-session");
    let default_project =
        success(client.call(write("project", "Default fact", "defaultneedle"), None));
    assert_eq!(default_project["memory"]["project_key"], "startup-project");

    let project_only = json!({"project_id":"call-project"});
    let written = success(client.call(
        write("project", "Per-call fact", "callneedle"),
        Some(project_only.clone()),
    ));
    let fetched = success(client.call(
        json!({"action":"get","id":written["memory"]["id"]}),
        Some(project_only.clone()),
    ));
    assert!(fetched["memory"]["frontmatter"]["created_by"]["id"].is_null());
    assert!(fetched["memory"]["frontmatter"].get("sources").is_none());
    error(
        client.call(json!({"action":"session_read"}), Some(project_only)),
        "require a session_id",
    );
    error(
        client.call(
            json!({"action":"inspect","scope":"project"}),
            Some(json!({"session_id":"call-session"})),
        ),
        "project scope requires a project_id",
    );
    for empty in [json!({}), json!({"session_id":null,"project_id":null})] {
        error(
            client.call(json!({"action":"session_read"}), Some(empty.clone())),
            "require a session_id",
        );
        error(
            client.call(
                json!({"action":"inspect","scope":"project"}),
                Some(empty.clone()),
            ),
            "project scope requires a project_id",
        );
        success(client.call(json!({"action":"inspect","scope":"global"}), Some(empty)));
    }

    for malformed in [
        json!(null),
        json!("startup-project"),
        json!([]),
        json!([null, null]),
        json!([null, "array-project"]),
        json!(["array-session", null]),
        json!(["array-session", "array-project"]),
        json!({"project_id":"../escape"}),
        json!({"project_id":""}),
        json!({"session_id":".."}),
        json!({"session_id":""}),
        json!({"session_id":5}),
        json!({"project_id":true}),
        json!({"projectId":"typo"}),
    ] {
        let result = client.call(
            write("global", "Must not commit", "invalidneedle"),
            Some(malformed),
        );
        assert_eq!(
            result["isError"], true,
            "malformed context must not fall back: {result}"
        );
    }
    let global = success(client.call(json!({"action":"inspect","scope":"global"}), None));
    assert_eq!(global["data"]["total_memories"], 0);
    let original = success(client.call(json!({"action":"session_read"}), None));
    assert_eq!(original["session_id"], "startup-session");
    assert_eq!(original["content"], "default note");
    let original_project = success(client.call(
        json!({"action":"query","scope":"project","query":"defaultneedle"}),
        None,
    ));
    assert_eq!(original_project["data"]["matched_count"], 1);
    assert_eq!(
        original_project["data"]["items"][0]["id"],
        default_project["memory"]["id"]
    );
}

#[test]
fn model_arguments_cannot_supply_host_identity_and_unrelated_metadata_is_ignored() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mut client = StdioClient::start(directory.path(), &[]);
    for arguments in [
        json!({"action":"session_append","content":"forged","session_id":"forged"}),
        json!({"action":"session_list_topics","session_id":"forged"}),
        json!({"action":"inspect","scope":"project","project_id":"forged"}),
        json!({"action":"inspect","scope":"project","_meta":host_metadata(json!({"project_id":"forged"}))}),
    ] {
        error(client.call(arguments, None), "unknown field");
    }
    error(
        client.call(
            json!({"action":"inspect","scope":"project","project_key":"forged"}),
            None,
        ),
        "cannot grant Project access",
    );
    let id = client.submit_memory(
        json!({"action":"inspect","scope":"global"}),
        Some(json!({"progressToken":"read", "com.example/trace":"opaque"})),
    );
    success(client.receive(id));
}

#[test]
fn section_context_switches_without_moving_or_sharing_memory() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mut client = StdioClient::start(directory.path(), &[]);
    let project = json!({"project_id":"project-a","session_id":"root"});
    let a = json!({"project_id":"project-a","section_id":"section:alpha","session_id":"root"});
    let b = json!({"project_id":"project-a","section_id":"section:beta","session_id":"root"});
    let other_project = json!({"project_id":"Project-A","section_id":"section:alpha"});
    let query = json!({"action":"query","scope":"section","query":"sharedneedle"});
    let empty = success(client.call(query.clone(), Some(a.clone())));
    assert_eq!(empty["data"]["items"], json!([]));
    assert!(!directory.path().join("memory").exists());

    let broad = success(client.call(
        write("project", "Project fact", "sharedneedle"),
        Some(project.clone()),
    ));
    let a_write = client.submit_memory(
        write("section", "Section fact", "sharedneedle"),
        Some(host_metadata(a.clone())),
    );
    let b_write = client.submit_memory(
        write("section", "Section fact", "sharedneedle"),
        Some(host_metadata(b.clone())),
    );
    let a_write = success(client.receive(a_write));
    let b_write = success(client.receive(b_write));
    let other_write = success(client.call(
        write("section", "Section fact", "sharedneedle"),
        Some(other_project.clone()),
    ));
    let a_id = &a_write["memory"]["id"];
    assert_eq!(a_write["memory"]["section_id"], "section:alpha");
    assert_ne!(*a_id, b_write["memory"]["id"]);
    assert_ne!(*a_id, other_write["memory"]["id"]);

    for (context, written) in [
        (a.clone(), &a_write),
        (b.clone(), &b_write),
        (other_project.clone(), &other_write),
    ] {
        let recalled = success(client.call(query.clone(), Some(context.clone())));
        assert_eq!(recalled["data"]["returned_count"], 1);
        let hit = &recalled["data"]["items"][0];
        assert_eq!(hit["id"], written["memory"]["id"]);
        assert_eq!(hit["scope"], "section");
        assert_eq!(hit["project_key"], context["project_id"]);
        assert_eq!(hit["section_id"], context["section_id"]);
    }
    let recalled = success(client.call(
        json!({"action":"query","scope":"project","query":"sharedneedle"}),
        Some(a.clone()),
    ));
    assert_eq!(recalled["data"]["returned_count"], 1);
    assert_eq!(recalled["data"]["items"][0]["id"], broad["memory"]["id"]);

    for context in [Some(b), Some(other_project), Some(project), None] {
        error(
            client.call(json!({"action":"get","id":a_id}), context),
            "memory not found",
        );
    }
    drop(client);
    let mut restarted = StdioClient::start(directory.path(), &[]);
    let fetched = success(restarted.call(json!({"action":"get","id":a_id}), Some(a)));
    assert_eq!(
        fetched["memory"]["frontmatter"]["section_id"],
        "section:alpha"
    );
    assert_eq!(fetched["memory"]["body"], "sharedneedle");
}

#[test]
fn model_tools_cannot_grade_or_roll_out_lessons() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = StdioClient::start(directory.path(), &["--project-id", "app"]);
    let tools = client.submit("tools/list", json!({}));
    let advertised = client.receive(tools).to_string();
    for action in [
        "record_lesson_check",
        "lesson_validation",
        "skill_rollout",
        "set_skill_rollout",
    ] {
        assert!(!advertised.contains(action));
        let response = client.call(json!({"action":action, "scope":"project"}), None);
        assert_eq!(response["isError"], true, "{response}");
    }
}

#[test]
fn section_hint_is_nonblocking_for_existing_stdio_clients() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mut client = StdioClient::start(
        directory.path(),
        &["--project-id", "project-a", "--session-id", "root"],
    );
    let tools = client.submit("tools/list", json!({}));
    let tools = client.receive(tools);
    assert!(
        tools["tools"][0]["description"]
            .as_str()
            .unwrap()
            .contains("Section memory is optional")
    );

    let unavailable = client.call(write("section", "Fact", "sectiononly"), None);
    assert_eq!(
        unavailable["structuredContent"]["code"],
        "section_context_unavailable"
    );
    error(unavailable, "Keep Section-only context in Session notes");
    assert!(!directory.path().join("memory").exists());
    error(
        client.call(
            json!({"action":"inspect","scope":"section","section_id":"section:forged"}),
            None,
        ),
        "unknown field",
    );
    error(
        client.call(
            json!({"action":"inspect","scope":"section"}),
            Some(json!({"section_id":"section:alpha"})),
        ),
        "requires a project_id in the same context",
    );
    error(
        client.call(
            json!({"action":"inspect","scope":"section"}),
            Some(json!({"project_id":"project-a","section_id":"../escape"})),
        ),
        "section_id must contain",
    );

    success(client.call(write("global", "Global fact", "globalneedle"), None));
    let project = success(client.call(write("project", "Project fact", "projectneedle"), None));
    assert!(project["memory"].get("section_id").is_none());
    let recalled = success(client.call(
        json!({"action":"query","scope":"project","query":"projectneedle"}),
        None,
    ));
    assert_eq!(recalled["warnings"], json!([]));
    assert_eq!(recalled["data"]["items"][0]["id"], project["memory"]["id"]);
    success(client.call(
        json!({"action":"session_append","content":"still works"}),
        None,
    ));
    let notes = success(client.call(json!({"action":"session_read"}), None));
    assert_eq!(notes["content"], "still works");
}

#[test]
fn section_mutations_and_dream_generation_stay_in_the_authorized_scope() {
    let directory = tempfile::tempdir().expect("tempdir");
    let mut client = StdioClient::start(directory.path(), &[]);
    let a = json!({"project_id":"project-a","section_id":"section:alpha"});
    let b = json!({"project_id":"project-a","section_id":"section:beta"});
    let cold = success(client.call(
        json!({"action":"dream_read","scope":"section"}),
        Some(a.clone()),
    ));
    let publish = json!({
        "action":"dream_publish","scope":"section",
        "source_generation":cold["current_generation"],"content":"Orientation for A."
    });
    error(
        client.call(publish.clone(), Some(b.clone())),
        "stale Dream source_generation",
    );
    success(client.call(publish, Some(a.clone())));

    let global = success(client.call(write("global", "Global fact", "globalneedle"), None));
    let section = success(client.call(
        write("section", "Section fact", "sectionneedle"),
        Some(a.clone()),
    ));
    let section_id = &section["memory"]["id"];
    error(
        client.call(
            json!({"action":"purge","scope":"project","id":section_id}),
            Some(a.clone()),
        ),
        "memory not found",
    );
    error(
        client.call(
            json!({"action":"purge","scope":"section","id":global["memory"]["id"]}),
            Some(a.clone()),
        ),
        "memory not found",
    );
    let merge = json!({"action":"merge","id":section_id,"content":"Confirmed update"});
    error(client.call(merge.clone(), Some(b)), "memory not found");
    success(client.call(merge, Some(a.clone())));
    success(client.call(
        json!({"action":"purge","scope":"section","id":section_id}),
        Some(a.clone()),
    ));
    let fetched = success(client.call(json!({"action":"get","id":section_id}), Some(a)));
    assert_eq!(fetched["memory"]["frontmatter"]["status"], "archived");
    assert!(
        fetched["memory"]["body"]
            .as_str()
            .unwrap()
            .contains("Confirmed update")
    );
    let fetched = success(client.call(json!({"action":"get","id":global["memory"]["id"]}), None));
    assert_eq!(fetched["memory"]["frontmatter"]["status"], "active");
}

#[test]
fn reflection_is_untrusted_until_operator_review_and_correction_invalidates_warm_recall() {
    let dir = tempfile::tempdir().unwrap();
    let mut client = StdioClient::start(dir.path(), &[]);
    let ctx = Some(json!({"project_id":"app","session_id":"work"}));
    let mut proposal = json!({"action":"reflect","scope":"project","kind":"procedure",
        "title":"Release","content":"Check package bytes","triggers":["release"]});
    assert_eq!(client.call(proposal.clone(), None)["isError"], true);
    proposal["verified"] = json!(true);
    assert_eq!(client.call(proposal.clone(), ctx.clone())["isError"], true);
    proposal.as_object_mut().unwrap().remove("verified");
    let result = success(client.call(proposal, ctx.clone()));
    let id = result["data"]["id"].as_str().unwrap();
    let lookup = json!({"action":"lessons","scope":"project","query":"release"});
    let operator = |action: &str, args: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_jiandu"))
            .args(["learning", action, "--data-dir"])
            .arg(dir.path())
            .args(["--scope", "project", "--project-id", "app"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(operator("pending", &[])[0]["id"], id);
    assert_eq!(
        success(client.call(lookup.clone(), ctx.clone()))["data"],
        json!([])
    );
    operator("confirmed", &["--id", id, "--event", "review"]);
    assert_eq!(
        success(client.call(lookup.clone(), ctx.clone()))["data"][0]["id"],
        id
    );
    let detail = success(client.call(json!({"action":"get","id":id}), ctx.clone()));
    let evidence = &detail["memory"]["frontmatter"]["learning"];
    assert_eq!(evidence["successes"], 1);
    assert!(evidence.get("outcomes").is_none() && evidence.get("observations").is_none());
    let reviewed = operator("read", &["--id", id]);
    let token = reviewed["generation"].as_str().unwrap();
    let shown = success(client.call(lookup.clone(), ctx.clone()));
    assert_eq!(shown["data"][0]["id"], id);
    assert!(shown["data"][0].get("generation").is_none());
    let detail = success(client.call(json!({"action":"get","id":id}), ctx.clone()));
    assert!(
        detail["memory"]["frontmatter"]["learning"]
            .get("guard")
            .is_none()
    );
    let withdrawn = operator(
        "corrected",
        &["--id", id, "--event", "correction", "--generation", token],
    );
    assert_eq!(success(client.call(lookup, ctx))["data"], json!([]));
    let token = withdrawn["generation"].as_str().unwrap();
    assert_eq!(
        operator("forget", &["--id", id, "--generation", token])["removed"],
        true
    );
    assert_eq!(operator("pending", &[]), json!([]));
}
