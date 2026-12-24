//! Private, sequential host-v1 stdio channel for trusted plugin hosts.
//! No method here is registered as a model-facing MCP tool. The launching
//! process selects one root for the lifetime of the pipe.
use std::{
    collections::HashSet,
    io::{self, BufRead, Read, Write},
    path::PathBuf,
};

use jiandu_memory::{ProjectId, SectionId, memory_store::*};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_FRAME: u64 = 32 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<'a> {
    project: Option<ProjectId>,
    section: Option<SectionId>,
    method: String,
    // Decode directly into the method's tuple so duplicate check fields
    // cannot silently replace a failure with a pass.
    #[serde(borrow)]
    args: &'a serde_json::value::RawValue,
}

fn validation_scope(scope: &str) -> io::Result<MemoryScope> {
    match scope {
        "project" => Ok(MemoryScope::Project),
        "section" => Ok(MemoryScope::Section),
        _ => Err(invalid("expected a project or section scope")),
    }
}

fn invalid(message: impl ToString) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message.to_string())
}

// The allowlist doubles as the wire schema. Each method takes one positional
// JSON array. Decode the complete tuple before starting any mutation.
macro_rules! operations {
    ($($name:ident($($arg:ident: $ty:ty),+) => ($($expr:expr),+)),+ $(,)?) => {
        async fn invoke(store: &MemoryStore, method: &str, args: &str) -> io::Result<Value> {
            match method {
                $(stringify!($name) => {
                    let ($($arg,)+): ($($ty,)+) = serde_json::from_str(args).map_err(invalid)?;
                    Ok(serde_json::to_value(store.$name($($expr),+).await?)?)
                },)+
                _ => Err(invalid("unsupported host-v1 operation")),
            }
        }
    }
}

operations! {
    reflect_guarded(scope: MemoryScope, session: String, experience: Experience) => (scope, &session, experience),
    read_lesson(scope: MemoryScope, id: String) => (scope, &id),
    update_lesson_aliases(scope: MemoryScope, id: String, generation: String, triggers: Vec<String>) => (scope, &id, &generation, triggers),
    set_lesson_examples(scope: MemoryScope, id: String, generation: String, examples: LessonExamples) => (scope, &id, &generation, examples),
    preview_lesson(scope: MemoryScope, id: String, generation: String, query: String) => (scope, &id, &generation, &query),
    skill_rollout(scope: String, lane: String) => (validation_scope(&scope)?, &lane),
    set_skill_rollout(scope: String, lane: String, expected: Option<String>, stable: Option<SkillRef>, trial: Option<SkillRef>, percent: u8) => (validation_scope(&scope)?, &lane, expected.as_deref(), stable, trial, percent),
    lesson_validation(scope: String, id: String, generation: String) => (validation_scope(&scope)?, &id, &generation),
    record_lesson_check(scope: String, id: String, generation: String, check: LessonCheck) => (validation_scope(&scope)?, &id, &generation, check),
    recall_lessons_guarded(scope: MemoryScope, query: String) => (scope, &query),
    record_feedback_guarded(scope: MemoryScope, id: String, generation: String, event: String, outcome: Feedback) => (scope, &id, &generation, &event, outcome),
    reflect(scope: MemoryScope, session: String, experience: Experience) => (scope, &session, experience),
    recall_lessons(scope: MemoryScope, query: String) => (scope, &query),
    record_feedback(scope: MemoryScope, id: String, event: String, outcome: Feedback) => (scope, &id, &event, outcome),
    maintain_learning(scope: MemoryScope) => (scope),
    read_session_topic(session_id: String, topic: String) => (&session_id, &topic),
    write_session_topic(session_id: String, topic: String, content: String) => (&session_id, &topic, &content),
    delete_session_topic(session_id: String, topic: String) => (&session_id, &topic),
    list_session_topics(session_id: String) => (&session_id),
    read_session_topics_with_content(session_id: String) => (&session_id),
    read_session_state(session_id: String) => (&session_id),
    mark_session_extracted(session_id: String, extracted_at: String) => (&session_id, &extracted_at),
    read_memory_view(scope: MemoryScope, project_key: Option<String>) => (scope, project_key.as_deref()),
    query_scope(scope: MemoryScope, project_key: Option<String>, query: Option<String>, filter_types: Option<HashSet<DurableMemoryType>>, filter_statuses: Option<HashSet<DurableMemoryStatus>>, filter_granularity: Option<HashSet<TemporalGranularity>>, options: MemoryQueryOptions) => (scope, project_key.as_deref(), query.as_deref(), filter_types.as_ref(), filter_statuses.as_ref(), filter_granularity.as_ref(), &options),
    inspect_scope(scope: MemoryScope, project_key: Option<String>) => (scope, project_key.as_deref()),
    get_memory(id: String, preferred_project_key: Option<String>) => (&id, preferred_project_key.as_deref()),
    write_memory(scope: MemoryScope, project_key: Option<String>, r#type: DurableMemoryType, title: String, content: String, tags: Vec<String>, session_id: Option<String>, actor: String, allow_merge_if_similar: bool, granularity: Option<TemporalGranularity>) => (scope, project_key.as_deref(), r#type, &title, &content, &tags, session_id.as_deref(), &actor, allow_merge_if_similar, granularity),
    write_memory_with_retrieval(scope: MemoryScope, project_key: Option<String>, r#type: DurableMemoryType, title: String, content: String, tags: Vec<String>, retrieval: MemoryRetrievalInput, session_id: Option<String>, actor: String, allow_merge_if_similar: bool, granularity: Option<TemporalGranularity>) => (scope, project_key.as_deref(), r#type, &title, &content, &tags, &retrieval, session_id.as_deref(), &actor, allow_merge_if_similar, granularity),
    archive_memory(id: String, preferred_project_key: Option<String>, mode: DurableMemoryStatus, reason: Option<String>) => (&id, preferred_project_key.as_deref(), mode, reason.as_deref()),
    archive_section_memory(id: String, mode: DurableMemoryStatus, reason: Option<String>) => (&id, mode, reason.as_deref()),
    split_memory(id: String, preferred_project_key: Option<String>, pieces: Vec<MemorySplitPiece>, session_id: Option<String>, actor: String) => (&id, preferred_project_key.as_deref(), &pieces, session_id.as_deref(), &actor),
    split_memory_with_retrieval(id: String, preferred_project_key: Option<String>, pieces: Vec<MemorySplitPiece>, retrieval: Vec<MemoryRetrievalInput>, session_id: Option<String>, actor: String) => (&id, preferred_project_key.as_deref(), &pieces, &retrieval, session_id.as_deref(), &actor),
    find_duplicate_candidates(scope: MemoryScope, project_key: Option<String>, r#type: Option<DurableMemoryType>, title: String, content: String, tags: Vec<String>, limit: usize) => (scope, project_key.as_deref(), r#type, &title, &content, &tags, limit),
    find_duplicate_candidates_with_retrieval(scope: MemoryScope, project_key: Option<String>, r#type: Option<DurableMemoryType>, title: String, content: String, tags: Vec<String>, retrieval: MemoryRetrievalInput, limit: usize) => (scope, project_key.as_deref(), r#type, &title, &content, &tags, &retrieval, limit),
    scan_blob_candidates(scope: MemoryScope, project_key: Option<String>, min_appended_sections: usize, limit: usize) => (scope, project_key.as_deref(), min_appended_sections, limit),
    scan_duplicate_clusters(scope: MemoryScope, project_key: Option<String>, min_score: f64, max_members_per_cluster: usize, limit: usize) => (scope, project_key.as_deref(), min_score, max_members_per_cluster, limit),
    consolidate_memories(ids: Vec<String>, preferred_project_key: Option<String>, merged: MemorySplitPiece, session_id: Option<String>, actor: String) => (&ids, preferred_project_key.as_deref(), &merged, session_id.as_deref(), &actor),
    consolidate_memories_with_retrieval(ids: Vec<String>, preferred_project_key: Option<String>, merged: MemorySplitPiece, retrieval: MemoryRetrievalInput, session_id: Option<String>, actor: String) => (&ids, preferred_project_key.as_deref(), &merged, &retrieval, session_id.as_deref(), &actor),
    purge_memories(scope: MemoryScope, project_key: Option<String>, filter_types: Option<HashSet<DurableMemoryType>>, filter_statuses: Option<HashSet<DurableMemoryStatus>>, filter_granularity: Option<HashSet<TemporalGranularity>>, mode: DurableMemoryStatus, reason: Option<String>) => (scope, project_key.as_deref(), filter_types.as_ref(), filter_statuses.as_ref(), filter_granularity.as_ref(), mode, reason.as_deref()),
    mark_memory_contradicted(id: String, preferred_project_key: Option<String>, contradicted_by_ids: Vec<String>, reason: Option<String>, session_id: Option<String>, actor: String) => (&id, preferred_project_key.as_deref(), &contradicted_by_ids, reason.as_deref(), session_id.as_deref(), &actor),
    merge_memory(id: String, preferred_project_key: Option<String>, content: String, tags: Vec<String>, session_id: Option<String>, actor: String, source_memory_ids: Vec<String>) => (&id, preferred_project_key.as_deref(), &content, &tags, session_id.as_deref(), &actor, &source_memory_ids),
    merge_memory_with_retrieval(id: String, preferred_project_key: Option<String>, content: String, tags: Vec<String>, retrieval: MemoryRetrievalInput, session_id: Option<String>, actor: String, source_memory_ids: Vec<String>) => (&id, preferred_project_key.as_deref(), &content, &tags, &retrieval, session_id.as_deref(), &actor, &source_memory_ids),
    rebuild_scope(scope: MemoryScope, project_key: Option<String>) => (scope, project_key.as_deref()),
    current_scope_generation(scope: MemoryScope, project_key: Option<String>) => (scope, project_key.as_deref()),
    read_dream_snapshot(scope: MemoryScope, project_key: Option<String>) => (scope, project_key.as_deref()),
    publish_dream_snapshot(scope: MemoryScope, project_key: Option<String>, source_generation: String, content: String) => (scope, project_key.as_deref(), &source_generation, &content),
    list_memory_documents(scope: MemoryScope, project_key: Option<String>) => (scope, project_key.as_deref()),
    count_scope_memories(scope: MemoryScope, project_key: Option<String>) => (scope, project_key.as_deref()),
    enforce_scope_capacity(scope: MemoryScope, project_key: Option<String>, capacity: usize, max_archivals: usize) => (scope, project_key.as_deref(), capacity, max_archivals),
    expire_stale_granularity(scope: MemoryScope, project_key: Option<String>) => (scope, project_key.as_deref()),
    read_lexical_index(scope: MemoryScope, key: Option<String>) => (scope, key.as_deref()),
}

async fn dispatch(base: &MemoryStore, frame: &[u8]) -> io::Result<Value> {
    if !frame.trim_ascii_start().starts_with(b"{") {
        return Err(invalid("expected a host-v1 request object"));
    }
    let request: Request = serde_json::from_slice(frame).map_err(invalid)?;
    let store = match (&request.project, &request.section) {
        (Some(project), Some(section)) => base.for_section(project, section),
        (Some(project), None) => base.for_project(project),
        (None, None) => base.clone(),
        (None, Some(_)) => return Err(invalid("section requires project")),
    };
    let args = request.args.get();
    match request.method.as_str() {
        "learning_capabilities" => {
            let _: [Value; 0] = serde_json::from_str(args).map_err(invalid)?;
            Ok(json!({
                "feedback_generation": 1,
                "lesson_applicability": 1,
                "lesson_validation": 1,
                "skill_rollout": 1,
            }))
        }
        "query_project_sources_read_only" => {
            let (query,): (String,) = serde_json::from_str(args).map_err(invalid)?;
            let project = request.project.ok_or_else(|| invalid("missing project"))?;
            Ok(serde_json::to_value(
                base.for_project(&project)
                    .query_project_sources_read_only(&project, &query)
                    .await?,
            )?)
        }
        "read_project_source_read_only" => {
            let (id, version): (String, String) = serde_json::from_str(args).map_err(invalid)?;
            let project = request.project.ok_or_else(|| invalid("missing project"))?;
            let reference = ProjectMemoryRef::new(project.clone(), id, version)?;
            Ok(serde_json::to_value(
                base.for_project(&project)
                    .get_project_source_read_only(&reference)
                    .await?,
            )?)
        }
        "shortlist_scoped" => {
            let (key, query, mut options): (Option<String>, String, MemoryRecallOptions) =
                serde_json::from_str(args).map_err(invalid)?;
            let fallback = options.include_global_fallback;
            options.include_global_fallback = false;
            let mut hits =
                shortlist_relevant_memories(&store, key.as_deref(), &query, &options).await?;
            // Exclude legacy misplaced Project facts before ranking Global hits.
            if hits.is_empty()
                && fallback
                && !query.trim().is_empty()
                && let Some(mut index) = store.read_lexical_index(MemoryScope::Global, None).await?
            {
                index.items.retain(|item| {
                    item.scope == MemoryScope::Global
                        && item.project_key.is_none()
                        && item.section_id.is_none()
                        && item.r#type != DurableMemoryType::Project
                });
                hits = recall_candidates_from_lexical_index(
                    &index,
                    &query,
                    options.shortlist_limit.max(1),
                );
            }
            Ok(serde_json::to_value(hits)?)
        }
        _ => invoke(&store, &request.method, args).await,
    }
}

pub(super) async fn serve(root: PathBuf) -> io::Result<()> {
    let store = MemoryStore::new(root);
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut frame = Vec::new();
        if input
            .by_ref()
            .take(MAX_FRAME + 1)
            .read_until(b'\n', &mut frame)?
            == 0
        {
            return Ok(());
        }
        if frame.len() as u64 > MAX_FRAME || frame.last() != Some(&b'\n') {
            return Err(invalid("oversized or truncated host-v1 frame"));
        }
        let reply = match dispatch(&store, &frame).await {
            Ok(value) => json!({"ok": value}),
            Err(error) => {
                json!({"error": error.to_string(), "kind": format!("{:?}", error.kind())})
            }
        };
        let bytes = serde_json::to_vec(&reply)?;
        if bytes.len() as u64 >= MAX_FRAME {
            return Err(invalid("oversized host-v1 response"));
        }
        output.write_all(&bytes)?;
        output.write_all(b"\n")?;
        output.flush()?;
    }
}
