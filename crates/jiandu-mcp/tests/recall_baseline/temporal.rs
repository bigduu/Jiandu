use std::path::Path;

use jiandu_memory::memory_store::{
    DurableMemoryStatus, DurableMemoryType, LexicalIndex, LexicalIndexItem, MemoryScope,
    TemporalGranularity::{self, Day, Month, Quarter, Week, Year},
};
use serde::Serialize;
use serde_json::{Value, json};

use super::{Hit, StdioClient, query, seed_index};

const PROJECT: &str = "temporal-bench";

fn note(
    id: &str,
    title: &str,
    keyword: &str,
    granularity: Option<TemporalGranularity>,
    updated_at: &str,
) -> LexicalIndexItem {
    LexicalIndexItem {
        id: id.to_owned(),
        title: title.to_owned(),
        scope: MemoryScope::Project,
        project_key: Some(PROJECT.to_owned()),
        section_id: None,
        r#type: DurableMemoryType::Reference,
        status: DurableMemoryStatus::Active,
        tags: Vec::new(),
        keywords: vec![keyword.to_owned()],
        entities: Vec::new(),
        updated_at: updated_at.to_owned(),
        created_at: "2024-11-01T00:00:00Z".to_owned(),
        summary: "Decision recorded for this deployment.".to_owned(),
        granularity,
    }
}

fn temporal_corpus() -> LexicalIndex {
    let mut archived_week = note(
        "archived_week",
        "Policy S",
        "releasecadence",
        Some(Week),
        "2026-02-02T00:00:00Z",
    );
    archived_week.status = DurableMemoryStatus::Archived;
    let mut feedback_week = note(
        "feedback_week",
        "Policy F",
        "releasecadence",
        Some(Week),
        "2026-02-03T00:00:00Z",
    );
    feedback_week.r#type = DurableMemoryType::Feedback;
    LexicalIndex {
        generated_at: "2037-12-31T00:00:00Z".to_owned(),
        items: vec![
            note(
                "day",
                "Policy D",
                "releasecadence",
                Some(Day),
                "2037-12-31T23:00:00Z",
            ),
            note(
                "week",
                "Policy W",
                "releasecadence",
                Some(Week),
                "2026-02-01T00:00:00Z",
            ),
            note(
                "month",
                "Policy M",
                "releasecadence",
                Some(Month),
                "2026-01-01T00:00:00Z",
            ),
            note(
                "quarter",
                "Policy Q",
                "releasecadence",
                Some(Quarter),
                "2025-12-01T00:00:00Z",
            ),
            note(
                "year",
                "Policy Y",
                "releasecadence",
                Some(Year),
                "2025-11-01T00:00:00Z",
            ),
            note(
                "unspecified",
                "Policy U",
                "releasecadence",
                None,
                "2025-10-01T00:00:00Z",
            ),
            archived_week,
            feedback_week,
            note(
                "same_instant_z",
                "Memo Z",
                "freshnesstie",
                Some(Week),
                "2026-05-17T15:00:00Z",
            ),
            note(
                "older_a",
                "Memo A",
                "freshnesstie",
                Some(Week),
                "2026-05-17T16:00:00+02:00",
            ),
            note(
                "same_instant_t",
                "Memo T",
                "freshnesstie",
                Some(Week),
                "2026-05-17T17:00:00+02:00",
            ),
            note(
                "invalid_timestamp",
                "Memo I",
                "freshnesstie",
                Some(Week),
                "not-a-timestamp",
            ),
            note(
                "older_strong",
                "Rollbackwindow decision",
                "rollbackwindow",
                Some(Day),
                "2025-01-01T00:00:00Z",
            ),
            note(
                "newer_weak",
                "Deployment decision",
                "rollbackwindow",
                Some(Year),
                "2026-01-01T00:00:00Z",
            ),
            note(
                "date_exact",
                "Rotation scheduled 2025-11-18",
                "rotation",
                Some(Day),
                "2025-11-17T00:00:00Z",
            ),
            note(
                "date_other",
                "Rotation scheduled 2025-11-05",
                "rotation",
                Some(Day),
                "2025-11-19T00:00:00Z",
            ),
        ],
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub(super) struct TemporalResult {
    pub name: &'static str,
    query: &'static str,
    filters: Value,
    pub expected: &'static [&'static str],
    pub ranked: Vec<Hit>,
    pub page_sizes: Vec<usize>,
}

pub(super) fn evaluate_temporal(client: &mut StdioClient, data_dir: &Path) -> Vec<TemporalResult> {
    seed_index(data_dir, PROJECT, &temporal_corpus());
    let current_reference = json!({"status":["active"], "type":["reference"]});
    [
        (
            "granularity order on equal relevance",
            "releasecadence",
            current_reference,
            2,
            &["unspecified", "year", "quarter", "month", "week", "day"][..],
        ),
        (
            "granularity, status and type filters",
            "releasecadence",
            json!({"granularity":["day", "week"], "status":["active"], "type":["reference"]}),
            3,
            &["week", "day"],
        ),
        (
            "updated_at and title break same-granularity ties",
            "freshnesstie",
            json!({}),
            4,
            &[
                "same_instant_t",
                "same_instant_z",
                "older_a",
                "invalid_timestamp",
            ],
        ),
        (
            "lexical relevance precedes granularity and recency",
            "rollbackwindow",
            json!({}),
            3,
            &["older_strong", "newer_weak"],
        ),
        (
            "calendar date in title is searchable text",
            "rotation 2025-11-18",
            json!({}),
            3,
            &["date_exact", "date_other"],
        ),
        (
            "date recorded only in metadata does not match text",
            "2037-12-31",
            json!({}),
            3,
            &[],
        ),
    ]
    .into_iter()
    .map(|(name, text, filters, limit, expected)| {
        let mut ranked = Vec::new();
        let mut page_sizes = Vec::new();
        let mut cursor = None;
        loop {
            let page = query(
                client,
                PROJECT,
                json!({
                    "action":"query", "scope":"project", "query":text,
                    "filters": filters, "options":{"limit":limit,"cursor":cursor}
                }),
            );
            assert_eq!(page.matched_count, expected.len(), "{name}");
            assert_eq!(page.returned_count, page.items.len(), "{name}");
            let expected_size = limit.min(expected.len() - ranked.len());
            assert_eq!(page.returned_count, expected_size, "{name}");
            page_sizes.push(page.items.len());
            ranked.extend(page.items.into_iter().map(|item| Hit {
                id: item.id,
                score: item.relevance,
            }));
            assert_eq!(
                page.remaining_count,
                expected.len() - ranked.len(),
                "{name}"
            );
            assert_eq!(page.truncated, page.remaining_count > 0, "{name}");
            assert_eq!(page.next_cursor.is_some(), page.truncated, "{name}");
            if !page.truncated {
                break;
            }
            assert_ne!(cursor, page.next_cursor, "{name} cursor must advance");
            cursor = page.next_cursor;
        }
        let actual = ranked.iter().map(|hit| hit.id.as_str()).collect::<Vec<_>>();
        assert_eq!(actual, expected, "{name}");
        TemporalResult {
            name,
            query: text,
            filters,
            expected,
            ranked,
            page_sizes,
        }
    })
    .collect()
}

#[test]
fn stdio_temporal_recall_preserves_rank_and_pagination() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = StdioClient::start(directory.path(), &[]);
    let report = evaluate_temporal(&mut client, directory.path());
    eprintln!("{}", serde_json::to_string(&report).unwrap());
}
