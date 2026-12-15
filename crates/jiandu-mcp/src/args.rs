use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The exact action names accepted by Bamboo's unified `memory` tool.
pub const MEMORY_ACTIONS: [&str; 23] = [
    "session_read",
    "session_append",
    "session_replace",
    "session_clear",
    "session_list_topics",
    "query",
    "get",
    "dream_read",
    "dream_publish",
    "find_duplicates",
    "write",
    "merge",
    "split",
    "consolidate",
    "purge",
    "inspect",
    "rebuild",
    "scan_blobs",
    "scan_duplicates",
    "history",
    "restore_revision",
    "reflect",
    "lessons",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MemoryToolClass {
    ReadOnlyParallel,
    MutatingSerial,
}

/// Deserialization contract for the unified `memory` tool.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum MemoryArgs {
    SessionRead {
        #[serde(default)]
        topic: Option<String>,
        #[serde(default)]
        options: Option<MemoryActionOptions>,
    },
    SessionAppend {
        #[serde(default)]
        topic: Option<String>,
        content: String,
    },
    SessionReplace {
        #[serde(default)]
        topic: Option<String>,
        content: String,
    },
    SessionClear {
        #[serde(default)]
        topic: Option<String>,
    },
    SessionListTopics {},
    /// Propose a short-lived lesson. Only host evidence can promote it.
    Reflect {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[schemars(regex(pattern = "^(fact|preference|constraint|procedure|decision|lesson)$"))]
        kind: String,
        #[schemars(length(min = 1, max = 160))]
        title: String,
        #[schemars(length(min = 1, max = 1000))]
        content: String,
        #[schemars(length(min = 1, max = 12))]
        triggers: Vec<String>,
    },
    /// Read currently applicable, verified lessons. Never counts as feedback.
    Lessons {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[schemars(length(min = 1, max = 512))]
        query: String,
    },
    /// Recall durable memory. A non-empty short keyword/entity query uses the
    /// derived lexical index and returns compact ranked hits; omit or leave it
    /// empty only for explicit management/filter listing.
    Query {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[serde(default)]
        #[schemars(
            length(max = 512),
            description = "Short discriminative keywords, aliases, identifiers, or entities. Non-empty values use index-backed BM25/CJK recall; omitted/blank values preserve management listing semantics."
        )]
        query: Option<String>,
        /// Optional translations or alternate terms supplied by the caller for this
        /// search only. Requires a nonblank query. Terms are searched together
        /// with the original query (512 characters total including separators).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        #[schemars(length(max = 8))]
        aliases: Vec<String>,
        #[serde(default)]
        filters: Option<QueryFilters>,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[serde(default)]
        options: Option<MemoryActionOptions>,
    },
    /// Fetch the selected memory after `query` returned its id. This is the
    /// explicit full-body path and includes bounded retrieval keywords/entities/
    /// tags plus body and retrieval-metadata truncation signals.
    Get {
        #[schemars(length(min = 1, max = 128), regex(pattern = "^[A-Za-z0-9_-]+$"))]
        id: String,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[serde(default)]
        options: Option<MemoryActionOptions>,
    },
    /// List prior versions in the exact durable scope, or read one selected version.
    History {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[schemars(length(min = 1, max = 128), regex(pattern = "^[A-Za-z0-9_-]+$"))]
        id: String,
        #[serde(default)]
        #[schemars(length(max = 64), regex(pattern = "^[A-Za-z0-9_-]+$"))]
        project_key: Option<String>,
        #[serde(default)]
        #[schemars(regex(pattern = "^[0-9]{20}-[a-f0-9]{64}$"))]
        revision_id: Option<String>,
        #[serde(default)]
        #[schemars(regex(pattern = "^[0-9]{20}-[a-f0-9]{64}$"))]
        before: Option<String>,
    },
    /// Restore selected content as a new version. Use `current_revision` from
    /// history to guard against overwriting a concurrent edit.
    RestoreRevision {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[schemars(length(min = 1, max = 128), regex(pattern = "^[A-Za-z0-9_-]+$"))]
        id: String,
        #[serde(default)]
        #[schemars(length(max = 64), regex(pattern = "^[A-Za-z0-9_-]+$"))]
        project_key: Option<String>,
        #[schemars(regex(pattern = "^[0-9]{20}-[a-f0-9]{64}$"))]
        revision_id: String,
        #[schemars(regex(pattern = "^[a-f0-9]{64}$"))]
        expected_current_revision: String,
    },
    /// Read lower-trust host-generated orientation for Global or an authorized
    /// Project or Section. A missing snapshot is a normal cold state; use
    /// query/get and live tools for factual decisions.
    DreamRead {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
    },
    /// Publish bounded Markdown synthesized by the host's own model. Jiandu
    /// rejects the result if canonical memory changed after synthesis began.
    DreamPublish {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[schemars(
            length(min = 64, max = 64),
            regex(pattern = "^[0-9a-f]{64}$"),
            description = "current_generation returned by dream_read before the host began synthesis."
        )]
        source_generation: String,
        #[schemars(
            length(min = 1, max = 12000),
            description = "Compact non-empty Markdown generated by the host; Jiandu makes no model call."
        )]
        content: String,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
    },
    /// Write one confirmed, durable, non-secret atomic fact. Query first, then
    /// provide concise model-selected retrieval hints; Jiandu deterministically
    /// normalizes, bounds, deduplicates, and expands omitted metadata.
    Write {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[serde(rename = "type")]
        #[schemars(with = "MemoryTypeSchema")]
        r#type: String,
        #[schemars(description = "Concise searchable title for exactly one durable fact.")]
        title: String,
        #[schemars(
            description = "Complete atomic fact body; this is returned only by get, not compact query hits."
        )]
        content: String,
        #[serde(default)]
        #[schemars(
            length(max = 32),
            inner(length(min = 1, max = 64)),
            description = "Optional CJK-safe categorical labels; at most 32, normalized and deduplicated."
        )]
        tags: Vec<String>,
        #[serde(default)]
        #[schemars(
            length(max = 32),
            inner(length(min = 1, max = 96)),
            description = "Up to 32 discriminative model-provided keywords or aliases, prioritized before deterministic fallback expansion."
        )]
        keywords: Vec<String>,
        #[serde(default)]
        #[schemars(
            length(max = 16),
            inner(length(min = 1, max = 96)),
            description = "Up to 16 named identifiers or entities, including CJK and mixed-language values."
        )]
        entities: Vec<String>,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[serde(default)]
        #[schemars(with = "Option<GranularitySchema>")]
        granularity: Option<String>,
        #[serde(default)]
        options: Option<WriteOptions>,
    },
    Merge {
        #[schemars(length(min = 1, max = 128), regex(pattern = "^[A-Za-z0-9_-]+$"))]
        id: String,
        content: String,
        #[serde(default)]
        #[schemars(length(max = 32), inner(length(min = 1, max = 64)))]
        tags: Vec<String>,
        #[serde(default)]
        #[schemars(length(max = 32), inner(length(min = 1, max = 96)))]
        keywords: Vec<String>,
        #[serde(default)]
        #[schemars(length(max = 16), inner(length(min = 1, max = 96)))]
        entities: Vec<String>,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[serde(default)]
        #[schemars(inner(length(min = 1, max = 128), regex(pattern = "^[A-Za-z0-9_-]+$")))]
        source_memory_ids: Vec<String>,
        #[serde(default)]
        #[schemars(with = "Option<MergeModeSchema>")]
        mode: Option<String>,
        #[serde(default)]
        reason: Option<String>,
    },
    Split {
        #[schemars(length(min = 1, max = 128), regex(pattern = "^[A-Za-z0-9_-]+$"))]
        id: String,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[schemars(length(min = 1))]
        pieces: Vec<SplitPiece>,
    },
    FindDuplicates {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        title: String,
        #[serde(default)]
        content: Option<String>,
        #[serde(rename = "type", default)]
        #[schemars(with = "Option<MemoryTypeSchema>")]
        r#type: Option<String>,
        #[serde(default)]
        #[schemars(length(max = 32), inner(length(min = 1, max = 64)))]
        tags: Vec<String>,
        #[serde(default)]
        #[schemars(length(max = 32), inner(length(min = 1, max = 96)))]
        keywords: Vec<String>,
        #[serde(default)]
        #[schemars(length(max = 16), inner(length(min = 1, max = 96)))]
        entities: Vec<String>,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[serde(default)]
        options: Option<MemoryActionOptions>,
    },
    ScanBlobs {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[serde(default)]
        min_sections: Option<usize>,
        #[serde(default)]
        options: Option<MemoryActionOptions>,
    },
    ScanDuplicates {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[serde(default)]
        min_score: Option<f64>,
        #[serde(default)]
        options: Option<MemoryActionOptions>,
    },
    Consolidate {
        #[schemars(
            length(min = 2),
            inner(length(min = 1, max = 128), regex(pattern = "^[A-Za-z0-9_-]+$"))
        )]
        ids: Vec<String>,
        title: String,
        content: String,
        #[serde(rename = "type", default)]
        #[schemars(with = "Option<MemoryTypeSchema>")]
        r#type: Option<String>,
        #[serde(default)]
        #[schemars(length(max = 32), inner(length(min = 1, max = 64)))]
        tags: Vec<String>,
        #[serde(default)]
        #[schemars(length(max = 32), inner(length(min = 1, max = 96)))]
        keywords: Vec<String>,
        #[serde(default)]
        #[schemars(length(max = 16), inner(length(min = 1, max = 96)))]
        entities: Vec<String>,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
    },
    Purge {
        #[serde(default)]
        #[schemars(length(min = 1, max = 128), regex(pattern = "^[A-Za-z0-9_-]+$"))]
        id: Option<String>,
        #[serde(default)]
        #[schemars(with = "Option<DurableScopeSchema>")]
        scope: Option<String>,
        #[serde(default)]
        reason: Option<String>,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
        #[serde(default)]
        filters: Option<QueryFilters>,
        #[serde(default)]
        #[schemars(with = "Option<StatusSchema>")]
        mode: Option<String>,
    },
    Inspect {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
    },
    Rebuild {
        #[schemars(with = "DurableScopeSchema")]
        scope: String,
        #[serde(default)]
        #[schemars(
            length(max = 64),
            regex(pattern = "^[A-Za-z0-9_-]+$"),
            description = "Must match the current host-authorized Project id for this call; it cannot grant Project access."
        )]
        project_key: Option<String>,
    },
}

impl MemoryArgs {
    #[must_use]
    pub const fn action_name(&self) -> &'static str {
        match self {
            Self::SessionRead { .. } => "session_read",
            Self::SessionAppend { .. } => "session_append",
            Self::SessionReplace { .. } => "session_replace",
            Self::SessionClear { .. } => "session_clear",
            Self::SessionListTopics {} => "session_list_topics",
            Self::Reflect { .. } => "reflect",
            Self::Lessons { .. } => "lessons",
            Self::Query { .. } => "query",
            Self::Get { .. } => "get",
            Self::DreamRead { .. } => "dream_read",
            Self::DreamPublish { .. } => "dream_publish",
            Self::Write { .. } => "write",
            Self::Merge { .. } => "merge",
            Self::Split { .. } => "split",
            Self::FindDuplicates { .. } => "find_duplicates",
            Self::ScanBlobs { .. } => "scan_blobs",
            Self::ScanDuplicates { .. } => "scan_duplicates",
            Self::Consolidate { .. } => "consolidate",
            Self::Purge { .. } => "purge",
            Self::Inspect { .. } => "inspect",
            Self::Rebuild { .. } => "rebuild",
            Self::History { .. } => "history",
            Self::RestoreRevision { .. } => "restore_revision",
        }
    }

    #[must_use]
    pub const fn class(&self) -> MemoryToolClass {
        match self {
            Self::SessionRead { .. }
            | Self::SessionListTopics {}
            | Self::Lessons { .. }
            | Self::Query { .. }
            | Self::Get { .. }
            | Self::History { .. }
            | Self::DreamRead { .. }
            | Self::FindDuplicates { .. }
            | Self::ScanBlobs { .. }
            | Self::ScanDuplicates { .. }
            | Self::Inspect { .. } => MemoryToolClass::ReadOnlyParallel,
            _ => MemoryToolClass::MutatingSerial,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct MemoryActionOptions {
    #[serde(default)]
    #[schemars(
        range(min = 1, max = 20),
        description = "Maximum returned items. Query defaults to compact top 3 and never exceeds 20."
    )]
    pub limit: Option<usize>,
    #[serde(default)]
    #[schemars(
        range(min = 1, max = 6000),
        description = "Character budget for returned text fields."
    )]
    pub max_chars: Option<usize>,
    #[serde(default)]
    #[schemars(description = "Opaque cursor returned by a preceding query page.")]
    pub cursor: Option<String>,
    #[serde(default)]
    #[schemars(
        description = "When true, query hydrates only the returned K records to include relation ids; false keeps recall index-only."
    )]
    pub include_related: Option<bool>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct QueryFilters {
    #[serde(default)]
    #[schemars(with = "Vec<MemoryTypeSchema>")]
    pub r#type: Vec<String>,
    #[serde(default)]
    #[schemars(with = "Vec<StatusSchema>")]
    pub status: Vec<String>,
    #[serde(default)]
    #[schemars(with = "Vec<GranularitySchema>")]
    pub granularity: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct WriteOptions {
    #[serde(default)]
    pub allow_merge_if_similar: Option<bool>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq, Eq)]
pub struct SplitPiece {
    pub title: String,
    #[serde(rename = "type", default)]
    #[schemars(with = "Option<MemoryTypeSchema>")]
    pub r#type: Option<String>,
    pub content: String,
    #[serde(default)]
    #[schemars(length(max = 32), inner(length(min = 1, max = 64)))]
    pub tags: Vec<String>,
    #[serde(default)]
    #[schemars(length(max = 32), inner(length(min = 1, max = 96)))]
    pub keywords: Vec<String>,
    #[serde(default)]
    #[schemars(length(max = 16), inner(length(min = 1, max = 96)))]
    pub entities: Vec<String>,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
#[schemars(inline, rename_all = "snake_case")]
enum DurableScopeSchema {
    Project,
    Global,
    Section,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
#[schemars(inline, rename_all = "snake_case")]
enum MemoryTypeSchema {
    User,
    Feedback,
    Project,
    Reference,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
#[schemars(inline, rename_all = "snake_case")]
enum GranularitySchema {
    Day,
    Week,
    Month,
    Quarter,
    Year,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
#[schemars(inline, rename_all = "snake_case")]
enum StatusSchema {
    Active,
    Stale,
    Superseded,
    Contradicted,
    Archived,
}

#[allow(dead_code)]
#[derive(JsonSchema)]
#[schemars(inline, rename_all = "snake_case")]
enum MergeModeSchema {
    Merge,
    SemanticMerge,
    Contradict,
}

#[cfg(test)]
mod provenance_tests {
    use super::MemoryArgs;
    use serde_json::json;

    #[test]
    fn model_arguments_cannot_forge_confirmation_or_sources() {
        let base = json!({"action":"write", "scope":"global", "type":"reference",
            "title":"Synthetic fact", "content":"Synthetic content"});
        for (key, value) in [
            ("confidence", json!("confirmed")),
            ("confirmed", json!(true)),
            ("sources", json!([{"kind":"session", "id":"foreign"}])),
            ("session_id", json!("foreign")),
            ("message_range", json!(["foreign"])),
        ] {
            let mut forged = base.clone();
            forged[key] = value;
            assert!(serde_json::from_value::<MemoryArgs>(forged).is_err());
        }
        let mut forged = base.clone();
        forged["options"] = json!({"allow_merge_if_similar":true, "confirmed":true});
        assert!(serde_json::from_value::<MemoryArgs>(forged).is_err());
        assert!(serde_json::from_value::<MemoryArgs>(base).is_ok());
    }
}
