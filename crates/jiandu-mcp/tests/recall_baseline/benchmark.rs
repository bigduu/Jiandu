//! Run with `cargo test --release --locked -p jiandu-mcp --test call_context
//! benchmark_stdio_recall -- --ignored --nocapture`.
//!
//! Set `JIANDU_BENCH_BASELINE` to a previously built release binary for an A/B
//! run. `JIANDU_BENCH_SIZES` sets comma-separated scope sizes, `JIANDU_BENCH_SAMPLES`
//! sets warm samples per workload, and `JIANDU_BENCH_JSON` saves the full report.
//!
//! A cold sample is the first query after starting and initializing a server.
//! The operating system's file cache is left in its normal state. Warm samples
//! reuse one server after warmup and include the stdio round trip. Repeated and
//! changing high-match queries are measured separately.

use std::{
    env, fs,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use jiandu_memory::memory_store::{
    DurableMemoryStatus::{self, Active, Archived, Stale},
    DurableMemoryType::{self, Project, Reference},
    LexicalIndex, LexicalIndexItem, MemoryQueryItem, MemoryQueryResult, MemoryScope,
    TemporalGranularity::{self, Day, Month, Quarter, Week, Year},
};
use serde::Serialize;
use serde_json::{Value, json};

use super::temporal::{TemporalResult, evaluate_temporal};
use super::{CodingRecall, Hit, StdioClient, evaluate_coding_recall, query, seed_index};

const PROJECT: &str = "recall-performance";
const COLD_SAMPLES: usize = 3;
const WARMUP_SAMPLES: usize = 5;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum Workload {
    SparseEnglish,
    SparseChinese,
    DenseRepeated,
    DenseVaried,
    TemporalFilter,
    Miss,
}

impl Workload {
    const ALL: [Self; 6] = [
        Self::SparseEnglish,
        Self::SparseChinese,
        Self::DenseRepeated,
        Self::DenseVaried,
        Self::TemporalFilter,
        Self::Miss,
    ];

    fn request(self, sample: usize, size: usize) -> (Value, Option<String>) {
        let index = sample % size;
        let even_index = (sample % size.div_ceil(2)) * 2;
        let (term, first) = match self {
            Self::SparseEnglish => (format!("signpost{index:07}"), Some(index)),
            Self::SparseChinese => (chinese_term(index), Some(index)),
            Self::DenseRepeated => ("deliverypolicy".to_owned(), None),
            Self::DenseVaried => (
                format!("deliverypolicy signpost{even_index:07}"),
                Some(even_index),
            ),
            Self::TemporalFilter => ("calendarwindow".to_owned(), None),
            Self::Miss => (format!("absent{sample:07}"), None),
        };
        let mut request = json!({"action":"query", "scope":"project", "query":term});
        if matches!(self, Self::TemporalFilter) {
            request["filters"] = json!({"granularity":["month"],"status":["active"]});
        }
        (request, first.map(|index| format!("bench-{index:07}")))
    }

    fn expected_matches(self, index: &LexicalIndex) -> usize {
        match self {
            Self::SparseEnglish | Self::SparseChinese => 1,
            Self::DenseRepeated | Self::DenseVaried => index.items.len().div_ceil(2),
            Self::TemporalFilter => index
                .items
                .iter()
                .filter(|item| item.granularity == Some(Month) && item.status == Active)
                .count(),
            Self::Miss => 0,
        }
    }
}

fn chinese_term(index: usize) -> String {
    // Encode the id as a single unique bigram from the CJK unified block.
    let first = char::from_u32(0x4e00 + (index / 4096) as u32).unwrap();
    let second = char::from_u32(0x6000 + (index % 4096) as u32).unwrap();
    format!("{first}{second}")
}

fn benchmark_index(size: usize) -> LexicalIndex {
    let generated_at = "2026-11-30T00:00:00Z".to_owned();
    let items = (0..size).map(|index| {
        let mut keywords = vec![format!("signpost{index:07}"), chinese_term(index)];
        if index.is_multiple_of(2) {
            keywords.push("deliverypolicy".to_owned());
        }
        if index.is_multiple_of(6) {
            keywords.push("calendarwindow".to_owned());
        }
        let status: DurableMemoryStatus = if index.is_multiple_of(19) {
            Archived
        } else if index.is_multiple_of(11) {
            Stale
        } else {
            Active
        };
        let kind: DurableMemoryType = if index.is_multiple_of(5) { Project } else { Reference };
        let granularity: Option<TemporalGranularity> = [Some(Month), Some(Day), Some(Week), Some(Quarter), Some(Year), None][index % 6];
        LexicalIndexItem {
            id: format!("bench-{index:07}"),
            title: format!("Deployment evidence {index:07}"),
            scope: MemoryScope::Project,
            project_key: Some(PROJECT.to_owned()),
            section_id: None,
            r#type: kind,
            status,
            tags: vec!["release-engineering".to_owned(), "memory".to_owned()],
            keywords,
            entities: vec!["Jiandu".to_owned()],
            updated_at: format!("2026-11-{:02}T00:00:00Z", index % 28 + 1),
            created_at: "2025-12-01T00:00:00Z".to_owned(),
            summary: format!("Confirmed routing, retry, and package integrity during deployment phase {}. Use the corresponding receipt for verification. 记录交付验证。", index % 20),
            granularity,
        }
    }).collect();
    LexicalIndex {
        generated_at,
        items,
    }
}

fn measure_query(
    client: &mut StdioClient,
    workload: Workload,
    expected_count: usize,
    sample: usize,
    size: usize,
) -> (Duration, Vec<MemoryQueryItem>) {
    let (request, expected_first) = workload.request(sample, size);
    let started = Instant::now();
    let response = query(client, PROJECT, request);
    let elapsed = started.elapsed();
    let MemoryQueryResult {
        items,
        returned_count,
        matched_count,
        remaining_count,
        truncated,
        next_cursor,
    } = response;
    assert_eq!(matched_count, expected_count);
    assert_eq!(returned_count, 3.min(expected_count));
    assert_eq!(items.len(), returned_count);
    assert_eq!(remaining_count, matched_count - returned_count);
    assert_eq!(truncated, remaining_count > 0);
    assert_eq!(next_cursor.is_some(), truncated);
    if let Some(id) = expected_first {
        assert_eq!(items[0].id, id);
    }
    if matches!(workload, Workload::TemporalFilter) {
        assert!(
            items
                .iter()
                .all(|item| item.status == Active && item.granularity == Some(Month))
        );
    }
    (elapsed, items)
}

#[derive(Serialize)]
struct Timing {
    scope_items: usize,
    workload: Workload,
    matched_count: usize,
    cold_p50_us: f64,
    warm_p50_us: f64,
    warm_p95_us: f64,
    example_query: String,
    example_ranked: Vec<Hit>,
}

#[derive(Serialize)]
struct Report {
    binary: PathBuf,
    coding_recall: CodingRecall,
    temporal_order: Vec<TemporalResult>,
    latency: Vec<Timing>,
}

fn percentile_us(sorted: &[Duration], percentile: usize) -> f64 {
    sorted[(sorted.len() * percentile).div_ceil(100) - 1].as_secs_f64() * 1_000_000.0
}

fn measure(binary: &Path, scope: &LexicalIndex, samples: usize, label: &str) -> Vec<Timing> {
    let directory = tempfile::tempdir().unwrap();
    seed_index(directory.path(), PROJECT, scope);
    let size = scope.items.len();
    Workload::ALL
        .into_iter()
        .map(|workload| {
            let count = workload.expected_matches(scope);
            let mut cold = Vec::with_capacity(COLD_SAMPLES);
            for sample in 0..COLD_SAMPLES {
                let mut client = StdioClient::start_with_binary(binary, directory.path(), &[]);
                cold.push(measure_query(&mut client, workload, count, sample, size).0);
            }
            let mut client = StdioClient::start_with_binary(binary, directory.path(), &[]);
            for sample in 0..WARMUP_SAMPLES {
                measure_query(&mut client, workload, count, sample, size);
            }
            let mut warm = Vec::with_capacity(samples);
            let mut example_ranked = Vec::new();
            for sample in WARMUP_SAMPLES..WARMUP_SAMPLES + samples {
                let (elapsed, items) = measure_query(&mut client, workload, count, sample, size);
                warm.push(elapsed);
                if sample == WARMUP_SAMPLES {
                    example_ranked = items
                        .into_iter()
                        .map(|item| Hit {
                            id: item.id,
                            score: item.relevance,
                        })
                        .collect();
                }
            }
            cold.sort_unstable();
            warm.sort_unstable();
            let (example, _) = workload.request(WARMUP_SAMPLES, size);
            let timing = Timing {
                scope_items: size,
                workload,
                matched_count: count,
                cold_p50_us: percentile_us(&cold, 50),
                warm_p50_us: percentile_us(&warm, 50),
                warm_p95_us: percentile_us(&warm, 95),
                example_query: example["query"].as_str().unwrap().to_owned(),
                example_ranked,
            };
            eprintln!("{label} {}", serde_json::to_string(&timing).unwrap());
            timing
        })
        .collect()
}

fn quality(binary: &Path) -> Report {
    let directory = tempfile::tempdir().unwrap();
    let mut client = StdioClient::start_with_binary(binary, directory.path(), &[]);
    Report {
        binary: binary.to_owned(),
        coding_recall: evaluate_coding_recall(&mut client),
        temporal_order: evaluate_temporal(&mut client, directory.path()),
        latency: Vec::new(),
    }
}

#[test]
#[ignore = "manual release benchmark for the memory MCP entry point"]
fn benchmark_stdio_recall() {
    let sizes = env::var("JIANDU_BENCH_SIZES").unwrap_or_else(|_| "1000,10000,50000".to_owned());
    let sizes = sizes
        .split(',')
        .map(|size| size.trim().parse::<usize>().unwrap())
        .collect::<Vec<_>>();
    let samples =
        env::var("JIANDU_BENCH_SAMPLES").map_or(40, |value| value.parse::<usize>().unwrap());
    assert!(samples > 0, "at least one warm sample is required");
    // Different-query workloads must not wrap and repeat terms during warm sampling.
    assert!(
        sizes
            .iter()
            .all(|size| size.div_ceil(2) >= WARMUP_SAMPLES + samples),
        "each size must allow non-repeating queries through all warmup and warm samples"
    );

    let binary = Path::new(env!("CARGO_BIN_EXE_jiandu"));
    let mut candidate = quality(binary);
    let mut baseline = env::var_os("JIANDU_BENCH_BASELINE")
        .filter(|value| !value.is_empty())
        .map(|value| quality(Path::new(&value)));
    eprintln!(
        "coding {}",
        serde_json::to_string(&candidate.coding_recall).unwrap()
    );
    eprintln!(
        "temporal {}",
        serde_json::to_string(&candidate.temporal_order).unwrap()
    );
    let mut speedup = Vec::new();
    for size in sizes {
        let scope = benchmark_index(size);
        if let Some(baseline) = &mut baseline {
            baseline
                .latency
                .extend(measure(&baseline.binary, &scope, samples, "baseline"));
        }
        candidate
            .latency
            .extend(measure(binary, &scope, samples, "candidate"));
    }
    if let Some(base) = &baseline {
        for (before, after) in base.latency.iter().zip(&candidate.latency) {
            speedup.push(json!({
                "scope_items": after.scope_items,
                "workload": after.workload,
                "cold_p50_x": before.cold_p50_us / after.cold_p50_us,
                "warm_p50_x": before.warm_p50_us / after.warm_p50_us,
                "warm_p95_x": before.warm_p95_us / after.warm_p95_us,
                "example_ranking_equal": before.example_ranked == after.example_ranked,
            }));
        }
    }
    let report = json!({
        "version": 1,
        "os": env::consts::OS,
        "arch": env::consts::ARCH,
        "debug_assertions": cfg!(debug_assertions),
        "cold_samples_per_workload": COLD_SAMPLES,
        "warmup_samples_per_workload": WARMUP_SAMPLES,
        "warm_samples_per_workload": samples,
        "candidate": candidate,
        "baseline": baseline,
        "speedup": speedup,
    });
    if let Some(path) = env::var_os("JIANDU_BENCH_JSON") {
        fs::write(path, serde_json::to_vec_pretty(&report).unwrap()).unwrap();
    }
    if let Some(base) = baseline {
        for (before, after) in base.latency.iter().zip(&candidate.latency) {
            assert_eq!(
                before.example_ranked, after.example_ranked,
                "ranking changed for {} in {} items",
                after.example_query, after.scope_items
            );
        }
        assert_eq!(
            candidate.coding_recall, base.coding_recall,
            "coding recall changed"
        );
        assert_eq!(
            candidate.temporal_order, base.temporal_order,
            "temporal ordering changed"
        );
    }
}

/// One real confirmed lesson among 100k unrelated indexed records. Time the
/// whole stdio path and assert both trigger precision and identity on every call.
#[tokio::test]
#[ignore = "large synthetic index"]
async fn benchmark_learning_recall() {
    use jiandu_memory::{
        ProjectId,
        memory_store::{Experience, Feedback, LearningKind, MemoryStore},
    };
    let dir = tempfile::tempdir().unwrap();
    let scope = MemoryScope::Project;
    let store = MemoryStore::new(dir.path()).for_project(&ProjectId::parse(PROJECT).unwrap());
    let candidate = store
        .reflect(
            scope,
            "test",
            Experience {
                kind: LearningKind::Procedure,
                title: "发布核验".into(),
                content: "Inspect downloaded package".into(),
                triggers: vec!["发布".into(), "npm release".into()],
            },
        )
        .await
        .unwrap();
    store
        .record_feedback(scope, &candidate.id, "review", Feedback::Confirmed)
        .await
        .unwrap();
    let mut index = store
        .read_lexical_index(scope, Some(PROJECT))
        .await
        .unwrap()
        .unwrap();
    index.items.extend(benchmark_index(100_000).items);
    seed_index(dir.path(), PROJECT, &index);
    drop(index);
    let mut client = StdioClient::start(dir.path(), &[]);
    let mut samples = Vec::new();
    let mut cold = Duration::ZERO;
    for i in 0..=100 {
        let term = ["发布", "npm release", "npm", "unrelated"][i % 4];
        let start = Instant::now();
        let result = super::success(client.call(
            json!({"action":"lessons","scope":"project","query":term}),
            super::project_context(PROJECT),
        ));
        let elapsed = start.elapsed();
        if i == 0 {
            cold = elapsed;
        } else {
            samples.push(elapsed);
        }
        if i % 4 < 2 {
            assert_eq!(result["data"][0]["id"], candidate.id);
        } else {
            assert_eq!(result["data"], json!([]));
        }
    }
    samples.sort();
    println!(
        "learning: 100001 items, cold {cold:?}, warm p50 {:?}, p95 {:?}, 101/101 matched expectations",
        samples[49], samples[94]
    );
}
