use jiandu_memory::{
    ProjectId,
    memory_store::{LexicalIndex, MemoryPathResolver, MemoryQueryResult, MemoryScope},
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::{fs, io::Write, path::Path};

use super::{StdioClient, success};
use serde_json::{Value, json};

mod benchmark;
mod temporal;

#[derive(Deserialize)]
struct Corpus {
    version: u32,
    facts: Vec<Fact>,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Fact {
    name: String,
    project: String,
    title: String,
    body: String,
    keywords: Vec<String>,
    #[serde(default)]
    supersedes: Option<String>,
}

#[derive(Deserialize)]
struct Case {
    name: String,
    project: String,
    query: String,
    expected: Vec<String>,
    #[serde(default)]
    allowed_weak_hits: Vec<String>,
}

fn project_context(project: &str) -> Option<Value> {
    Some(json!({"project_id":project}))
}

fn seed_index(data_dir: &Path, project: &str, index: &LexicalIndex) {
    let project_id = ProjectId::parse(project.to_owned()).unwrap();
    let directory = MemoryPathResolver::from_data_dir(data_dir)
        .for_project(&project_id)
        .indexes_dir(MemoryScope::Project, Some(project));
    // Synthetic index fixtures avoid measuring writes or depending on the wall clock.
    fs::create_dir_all(&directory).unwrap();
    let file =
        fs::File::create(directory.join(jiandu_memory::memory_store::LEXICAL_INDEX_FILE)).unwrap();
    let mut writer = std::io::BufWriter::new(file);
    serde_json::to_writer_pretty(&mut writer, index).unwrap();
    writer.flush().unwrap();
}

fn query(client: &mut StdioClient, project: &str, arguments: Value) -> MemoryQueryResult {
    let response = success(client.call(arguments, project_context(project)));
    serde_json::from_value(response["data"].clone()).unwrap()
}

#[derive(Debug, PartialEq, Serialize)]
struct Hit {
    id: String,
    score: f64,
}

#[derive(Debug, PartialEq, Serialize)]
struct CodingCaseResult {
    name: String,
    expected: Vec<String>,
    allowed_weak_hits: Vec<String>,
    ranked: Vec<Hit>,
}

#[derive(Debug, PartialEq, Serialize)]
struct CodingRecall {
    corpus_version: u32,
    recall_at_1: f64,
    recall_at_3: f64,
    mrr_at_3: f64,
    expected_count: usize,
    recalled_at_3: usize,
    negative_cases: usize,
    negatives_with_candidates: usize,
    unexpected_hits: usize,
    cases: Vec<CodingCaseResult>,
}

#[test]
fn stdio_recall_baseline_for_coding_facts() {
    let directory = tempfile::tempdir().unwrap();
    let mut client = StdioClient::start(directory.path(), &[]);
    let report = evaluate_coding_recall(&mut client);
    eprintln!("{}", serde_json::to_string(&report).unwrap());
    assert!(report.expected_count > 0 && report.negative_cases > 0);
    assert_eq!(report.recalled_at_3, report.expected_count);
    assert_eq!(report.unexpected_hits, 0);
}

fn evaluate_coding_recall(client: &mut StdioClient) -> CodingRecall {
    let corpus: Corpus = serde_json::from_str(include_str!("coding-v1.json")).unwrap();
    let mut ids = BTreeMap::new();
    for fact in &corpus.facts {
        let written = success(client.call(
            json!({
                "action":"write", "scope":"project", "type":"reference",
                "title":fact.title, "content":fact.body, "keywords":fact.keywords,
                "options":{"allow_merge_if_similar":false}
            }),
            project_context(&fact.project),
        ));
        let id = written["memory"]["id"].as_str().unwrap().to_owned();
        if let Some(source) = &fact.supersedes {
            success(client.call(
                json!({
                    "action":"merge", "id":id, "content":fact.body,
                    "source_memory_ids":[ids.get(source).unwrap()], "keywords":fact.keywords
                }),
                project_context(&fact.project),
            ));
        }
        assert!(ids.insert(&fact.name, id).is_none(), "duplicate fact name");
    }

    let names: BTreeMap<_, _> = ids.iter().map(|(name, id)| (id, name)).collect();
    let mut report = CodingRecall {
        corpus_version: corpus.version,
        recall_at_1: 0.0,
        recall_at_3: 0.0,
        mrr_at_3: 0.0,
        expected_count: 0,
        recalled_at_3: 0,
        negative_cases: 0,
        negatives_with_candidates: 0,
        unexpected_hits: 0,
        cases: Vec::new(),
    };
    let mut first_hits = 0;
    let mut positive_cases = 0;
    let mut reciprocal_ranks = 0.0;
    for case in &corpus.cases {
        // MCP also serves management queries that intentionally include older states.
        // Evaluate the current-fact policy with the existing status filter.
        let result = query(
            client,
            &case.project,
            json!({
                "action":"query", "scope":"project", "query":case.query,
                "filters":{"status":["active"]}
            }),
        );
        assert!(
            result.items.len() <= 3,
            "{} exceeded the compact default",
            case.name
        );
        let ranked = result
            .items
            .into_iter()
            .map(|hit| Hit {
                id: names.get(&hit.id).map_or(hit.id, |name| (**name).clone()),
                score: hit.relevance,
            })
            .collect::<Vec<_>>();
        report.expected_count += case.expected.len();
        report.recalled_at_3 += case
            .expected
            .iter()
            .filter(|id| ranked.iter().any(|hit| &hit.id == *id))
            .count();
        report.unexpected_hits += ranked
            .iter()
            .filter(|hit| {
                !case.expected.contains(&hit.id) && !case.allowed_weak_hits.contains(&hit.id)
            })
            .count();
        if case.expected.is_empty() {
            report.negative_cases += 1;
            report.negatives_with_candidates += usize::from(!ranked.is_empty());
        } else {
            positive_cases += 1;
            if let Some(rank) = ranked
                .iter()
                .position(|hit| case.expected.contains(&hit.id))
            {
                first_hits += usize::from(rank == 0);
                reciprocal_ranks += 1.0 / (rank + 1) as f64;
            }
        }
        report.cases.push(CodingCaseResult {
            name: case.name.clone(),
            expected: case.expected.clone(),
            allowed_weak_hits: case.allowed_weak_hits.clone(),
            ranked,
        });
    }
    report.recall_at_1 = first_hits as f64 / report.expected_count as f64;
    report.recall_at_3 = report.recalled_at_3 as f64 / report.expected_count as f64;
    report.mrr_at_3 = reciprocal_ranks / f64::from(positive_cases);
    report
}
