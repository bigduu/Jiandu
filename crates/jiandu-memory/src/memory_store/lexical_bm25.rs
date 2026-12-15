//! Retrieval-quality layer for durable-memory recall ("档0" of the memory
//! redesign): BM25(F) scoring + CJK-aware tokenization over the per-scope
//! `lexical.json` index.
//!
//! Two problems this replaces:
//! 1. **Chinese recall was broken.** The prior query/keyword tokenizer keyed on
//!    `is_ascii_alphanumeric`, so every non-ASCII (Chinese) character was a
//!    separator — a Chinese query produced ZERO tokens and recalled nothing,
//!    even though the library is bilingual (中文 + English).
//! 2. **Naive scoring.** The prior score was a flat field-weighted token-overlap
//!    SUM with no inverse-document-frequency and no length normalization, so a
//!    common word counted as much as a rare one and long docs were over-favored.
//!
//! This is lexical-only by design: documents already carry caller-provided and
//! deterministically-expanded keywords/entities, so BM25 over those fields plus
//! CJK tokenization provides deterministic recall without a second model call.
//!
//! The term postings are derived in memory from `lexical.json`.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use unicode_normalization::UnicodeNormalization;

use super::{
    DurableMemoryStatus, DurableMemoryType, LexicalIndexItem, TemporalGranularity, parse_rfc3339,
};

// BM25 parameters (Robertson/Zaragoza defaults).
const K1: f64 = 1.2;
const B: f64 = 0.75;

// Field boosts fold the prior importance ordering (title > keywords > tags >
// entities > summary) into the term-frequency weight, preserving intent while
// gaining IDF + length normalization.
const W_TITLE: f64 = 3.0;
const W_KEYWORD: f64 = 2.5;
const W_TAG: f64 = 2.0;
const W_ENTITY: f64 = 1.5;
const W_SUMMARY: f64 = 1.0;

/// Stale docs still recall but rank below equally-relevant Active ones.
const STALE_MULTIPLIER: f64 = 0.5;

/// Minimum latin token length (drops single-char noise; keeps 2-char terms like
/// `id`, `ci`, `ws`).
const MIN_LATIN_LEN: usize = 2;

/// Tokenize text CJK-aware: each maximal run of latin/digit chars → one
/// lowercased token (>= [`MIN_LATIN_LEN`] chars); each maximal run of CJK chars →
/// overlapping character bigrams (a single-char run → that unigram). Everything
/// else is a separator. Chinese becomes searchable without whitespace while
/// English behavior is preserved. Doc fields and the query are tokenized the same
/// way so their tokens align.
pub(super) fn tokenize(text: &str) -> Vec<String> {
    if text.is_ascii() {
        return ascii_terms(text).map(str::to_ascii_lowercase).collect();
    }

    let mut tokens = Vec::new();
    let mut latin = String::new();
    let mut cjk: Vec<char> = Vec::new();

    // Match the NFKC normalization used when canonical retrieval metadata is
    // written, so compatibility-equivalent CJK/mixed-width queries stay
    // symmetric with their indexed terms.
    for ch in text.nfkc() {
        // CJK must be checked BEFORE is_alphanumeric (Unicode considers CJK
        // ideographs alphanumeric, which would wrongly fold them into a latin run).
        if is_cjk(ch) {
            flush_latin(&mut latin, &mut tokens);
            cjk.push(ch);
        } else if ch.is_alphanumeric() {
            flush_cjk(&mut cjk, &mut tokens);
            latin.extend(ch.to_lowercase());
        } else {
            flush_latin(&mut latin, &mut tokens);
            flush_cjk(&mut cjk, &mut tokens);
        }
    }
    flush_latin(&mut latin, &mut tokens);
    flush_cjk(&mut cjk, &mut tokens);
    tokens
}

fn flush_latin(latin: &mut String, tokens: &mut Vec<String>) {
    if latin.chars().count() >= MIN_LATIN_LEN {
        tokens.push(std::mem::take(latin));
    } else {
        latin.clear();
    }
}

fn flush_cjk(cjk: &mut Vec<char>, tokens: &mut Vec<String>) {
    match cjk.len() {
        0 => {}
        1 => tokens.push(cjk[0].to_string()),
        _ => {
            for pair in cjk.windows(2) {
                tokens.push(pair.iter().collect());
            }
        }
    }
    cjk.clear();
}

pub(super) fn is_cjk(ch: char) -> bool {
    matches!(ch as u32,
        0x4E00..=0x9FFF   // CJK Unified Ideographs
        | 0x3400..=0x4DBF // Ext A
        | 0xF900..=0xFAFF // Compatibility Ideographs
        | 0x3040..=0x30FF // Hiragana + Katakana
        | 0xAC00..=0xD7AF // Hangul syllables
    )
}

/// Alternatives are explicit. Terms from different alternatives must never
/// be combined to satisfy one trigger.
pub(super) fn matches_trigger(triggers: &[String], terms: &HashSet<String>) -> bool {
    triggers.iter().any(|trigger| {
        let words = tokenize(trigger);
        !words.is_empty() && words.iter().all(|word| terms.contains(word))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct Facets {
    kind: DurableMemoryType,
    status: DurableMemoryStatus,
    granularity: Option<TemporalGranularity>,
}

#[derive(Debug)]
struct Group {
    facets: Facets,
    documents: Vec<usize>,
    prepared: OnceLock<PreparedGroup>,
}

#[derive(Debug, Default)]
struct PreparedGroup {
    lengths: Vec<f64>,
    total_length: f64,
    postings: HashMap<String, Vec<Posting>>,
}

impl PreparedGroup {
    fn push(&mut self, bag: HashMap<String, f64>) {
        let row = self.lengths.len();
        let length = bag.values().sum::<f64>();
        self.lengths.push(length);
        self.total_length += length;
        for (term, frequency) in bag {
            self.postings
                .entry(term)
                .or_default()
                .push(Posting { row, frequency });
        }
    }
}

#[derive(Debug)]
struct ScoringDocument {
    group: usize,
    tie_rank: usize,
}

#[derive(Debug)]
struct Posting {
    row: usize,
    frequency: f64,
}

struct PostingList<'a> {
    documents: &'a [usize],
    lengths: &'a [f64],
    postings: &'a [Posting],
}

struct ScoringTerm<'a> {
    lists: Vec<PostingList<'a>>,
    frequency: usize,
    idf: f64,
}

impl ScoringTerm<'_> {
    fn scores(&self, average_length: f64) -> impl Iterator<Item = (usize, f64)> + '_ {
        self.lists.iter().flat_map(move |list| {
            list.postings.iter().map(move |posting| {
                let tf = posting.frequency;
                let length = list.lengths[posting.row];
                let denominator = tf + K1 * (1.0 - B + B * (length / average_length));
                let score = self.idf * (tf * (K1 + 1.0)) / denominator.max(f64::EPSILON);
                (list.documents[posting.row], score)
            })
        })
    }
}

#[derive(Debug)]
pub(super) struct ScoredHit {
    pub document: usize,
    pub score: f64,
}

#[derive(Debug, Default)]
pub(super) struct ScoredPage {
    pub matched_count: usize,
    pub hits: Vec<ScoredHit>,
}

/// BM25(F) over one scope. Each facet group builds its postings once, when a
/// query first includes it. Ranking combines the eligible groups' statistics.
#[derive(Debug)]
pub(super) struct Bm25Corpus {
    docs: Vec<ScoringDocument>,
    groups: Vec<Group>,
}

impl Bm25Corpus {
    /// A single authorized snapshot, with insertion order for equal scores.
    pub(super) fn passages<'a>(rows: impl Iterator<Item = (&'a str, &'a str)>) -> Self {
        let mut batch = PreparedGroup::default();
        for (title, text) in rows {
            batch.push(field_weighted_bag(title, &[], &[], &[], text));
        }
        let n = batch.lengths.len();
        Self {
            docs: (0..n)
                .map(|tie_rank| ScoringDocument { group: 0, tie_rank })
                .collect(),
            groups: vec![Group {
                facets: Facets {
                    kind: DurableMemoryType::Reference,
                    status: DurableMemoryStatus::Active,
                    granularity: None,
                },
                documents: (0..n).collect(),
                prepared: OnceLock::from(batch),
            }],
        }
    }

    pub(super) fn new(items: &[LexicalIndexItem]) -> Self {
        let mut docs = Vec::with_capacity(items.len());
        let mut groups = Vec::<Group>::new();
        let mut group_ids = HashMap::new();
        let mut order = Vec::with_capacity(items.len());

        for (document, item) in items.iter().enumerate() {
            let facets = Facets {
                kind: item.r#type,
                status: item.status,
                granularity: item.granularity,
            };
            let group = *group_ids.entry(facets).or_insert_with(|| {
                groups.push(Group {
                    facets,
                    documents: Vec::new(),
                    prepared: OnceLock::new(),
                });
                groups.len() - 1
            });
            groups[group].documents.push(document);
            docs.push(ScoringDocument { group, tie_rank: 0 });
            order.push((
                TemporalGranularity::cache_stability_rank(item.granularity),
                Reverse(
                    parse_rfc3339(&item.updated_at)
                        .unwrap_or(chrono::DateTime::<chrono::Utc>::MIN_UTC),
                ),
                item.title.as_str(),
                document,
            ));
        }

        order.sort_unstable();
        for (rank, (_, _, _, document)) in order.into_iter().enumerate() {
            docs[document].tie_rank = rank;
        }
        Self { docs, groups }
    }

    pub(super) fn select_groups(
        &self,
        includes: impl Fn(DurableMemoryType, DurableMemoryStatus, Option<TemporalGranularity>) -> bool,
    ) -> Vec<bool> {
        self.groups
            .iter()
            .map(|group| {
                let Facets {
                    kind,
                    status,
                    granularity,
                } = group.facets;
                includes(kind, status, granularity)
            })
            .collect()
    }

    pub(super) fn is_prepared(&self, included_groups: &[bool]) -> bool {
        self.included_groups(included_groups)
            .all(|group| group.prepared.get().is_some())
    }

    pub(super) fn prepare(&self, items: &[LexicalIndexItem], included_groups: &[bool]) {
        for group in self.included_groups(included_groups) {
            group.prepared.get_or_init(|| {
                let mut prepared = PreparedGroup {
                    lengths: Vec::with_capacity(group.documents.len()),
                    ..PreparedGroup::default()
                };
                for &document in &group.documents {
                    let item = &items[document];
                    let bag = field_weighted_bag(
                        &item.title,
                        &item.keywords,
                        &item.tags,
                        &item.entities,
                        &item.summary,
                    );
                    prepared.push(bag);
                }
                prepared
            });
        }
    }

    fn included_groups<'a>(
        &'a self,
        included_groups: &'a [bool],
    ) -> impl Iterator<Item = &'a Group> {
        self.groups
            .iter()
            .zip(included_groups)
            .filter_map(|(group, included)| included.then_some(group))
    }

    pub(super) fn rank_page(
        &self,
        tokens: &[String],
        included_groups: &[bool],
        offset: usize,
        limit: usize,
    ) -> ScoredPage {
        self.rank_matching(tokens, included_groups, offset, limit, |_| true)
    }

    pub(super) fn rank_matching(
        &self,
        tokens: &[String],
        included_groups: &[bool],
        offset: usize,
        limit: usize,
        eligible: impl Fn(usize) -> bool,
    ) -> ScoredPage {
        if tokens.is_empty() {
            return ScoredPage::default();
        }
        let prepared = self
            .included_groups(included_groups)
            .map(|group| {
                (
                    group,
                    group.prepared.get().expect("eligible groups are prepared"),
                )
            })
            .collect::<Vec<_>>();
        let (count, total_length) =
            prepared
                .iter()
                .fold((0, 0.0), |(count, length), (group, data)| {
                    (count + group.documents.len(), length + data.total_length)
                });
        if count == 0 {
            return ScoredPage::default();
        }

        let average_length = (total_length / count as f64).max(f64::EPSILON);
        let mut seen = HashSet::new();
        let terms = tokens
            .iter()
            .filter(|term| seen.insert(term.as_str()))
            .filter_map(|term| {
                let lists = prepared
                    .iter()
                    .filter_map(|(group, data)| {
                        Some(PostingList {
                            documents: &group.documents,
                            lengths: &data.lengths,
                            postings: data.postings.get(term)?,
                        })
                    })
                    .collect::<Vec<_>>();
                let frequency: usize = lists.iter().map(|list| list.postings.len()).sum();
                (frequency > 0).then(|| {
                    let idf =
                        (((count - frequency) as f64 + 0.5) / (frequency as f64 + 0.5) + 1.0).ln();
                    ScoringTerm {
                        lists,
                        frequency,
                        idf,
                    }
                })
            })
            .collect::<Vec<_>>();

        let hit = |(document, mut score): (usize, f64)| {
            if self.groups[self.docs[document].group].facets.status == DurableMemoryStatus::Stale {
                score *= STALE_MULTIPLIER;
            }
            // Three decimal places keep near-equal scores tied for cache-stable recall.
            ScoredHit {
                document,
                score: (score * 1000.0).round() / 1000.0,
            }
        };

        let mut hits = match terms.as_slice() {
            [] => return ScoredPage::default(),
            [term] => term.scores(average_length).map(hit).collect::<Vec<_>>(),
            _ if terms.iter().map(|term| term.frequency).sum::<usize>() > self.docs.len() / 4 => {
                let mut scores = vec![0.0; self.docs.len()];
                for term in terms {
                    for (document, score) in term.scores(average_length) {
                        scores[document] += score;
                    }
                }
                scores
                    .into_iter()
                    .enumerate()
                    .filter(|(_, score)| *score > 0.0)
                    .map(hit)
                    .collect()
            }
            _ => {
                let mut scores = HashMap::<usize, f64>::new();
                for term in terms {
                    for (document, score) in term.scores(average_length) {
                        *scores.entry(document).or_default() += score;
                    }
                }
                scores.into_iter().map(hit).collect()
            }
        };

        // Partial trigger matches must not consume the bounded candidate
        // budget before a less common, fully applicable rule is considered.
        hits.retain(|hit| eligible(hit.document));
        let matched_count = hits.len();
        if offset >= matched_count || limit == 0 {
            return ScoredPage {
                matched_count,
                hits: Vec::new(),
            };
        }
        let compare = |left: &ScoredHit, right: &ScoredHit| {
            right.score.total_cmp(&left.score).then_with(|| {
                self.docs[left.document]
                    .tie_rank
                    .cmp(&self.docs[right.document].tie_rank)
            })
        };
        let end = offset.saturating_add(limit);
        if end < matched_count {
            hits.select_nth_unstable_by(end, compare);
            hits.truncate(end);
        }
        if offset > 0 {
            hits.select_nth_unstable_by(offset, compare);
            hits.drain(..offset);
        }
        hits.sort_unstable_by(compare);
        hits.shrink_to_fit();
        ScoredPage {
            matched_count,
            hits,
        }
    }
}

fn ascii_terms(text: &str) -> impl Iterator<Item = &str> {
    text.split(|ch: char| !ch.is_ascii_alphanumeric())
        .filter(|word| word.len() >= MIN_LATIN_LEN)
}

fn add_field(tf: &mut HashMap<String, f64>, text: &str, weight: f64) {
    // Most index hints are already lowercase ASCII. Avoid a temporary Vec
    // per hint and avoid cloning repeated terms from the same document.
    if text.is_ascii() {
        for word in ascii_terms(text) {
            if let Some(value) = tf.get_mut(word) {
                *value += weight;
            } else {
                *tf.entry(word.to_ascii_lowercase()).or_insert(0.0) += weight;
            }
        }
        return;
    }
    for tok in tokenize(text) {
        *tf.entry(tok).or_insert(0.0) += weight;
    }
}

// ---------------------------------------------------------------------------
// Write-time similarity (L2): IDF-weighted cosine for dup detection.
//
// The prior write-path merge gate scored candidates by a RAW count of shared
// keywords/entities (`keyword_overlap + entity_overlap*2 + title_prefix >= 4`),
// which treats a common word the same as a rare one — so two memories that merely
// share boilerplate terms could be force-merged (corrupting, lossy), while two
// stating the same fact in different words could be missed. This replaces that
// with an IDF-weighted cosine over the SAME field-weighted token bags recall uses,
// so rare/specific shared terms drive the score and common ones are discounted.
// Bounded [0, 1], symmetric, and computed only from lexical term bags.
// ---------------------------------------------------------------------------

/// A field-weighted term-frequency bag for one memory, using the same
/// tokenization + field boosts (`title > keywords > tags > entities > summary`)
/// as [`Bm25Corpus`], so write-time similarity and recall agree on what a memory's
/// terms are. `summary` here is the full body/content at write time (both sides of
/// a comparison are built the same way, so the bags stay symmetric).
pub(super) fn field_weighted_bag(
    title: &str,
    keywords: &[String],
    tags: &[String],
    entities: &[String],
    summary: &str,
) -> HashMap<String, f64> {
    let mut tf: HashMap<String, f64> = HashMap::new();
    add_field(&mut tf, title, W_TITLE);
    for kw in keywords {
        add_field(&mut tf, kw, W_KEYWORD);
    }
    for tag in tags {
        add_field(&mut tf, tag, W_TAG);
    }
    for ent in entities {
        add_field(&mut tf, ent, W_ENTITY);
    }
    add_field(&mut tf, summary, W_SUMMARY);
    tf
}

/// Document-frequency statistics over a set of bags, for IDF weighting.
pub(super) struct SimilarityCorpus {
    df: HashMap<String, usize>,
    n: usize,
}

impl SimilarityCorpus {
    /// Build DF over every compared bag (candidates AND the incoming memory), so
    /// every term has `df >= 1` and the smoothed idf below is always finite.
    pub(super) fn build(bags: &[&HashMap<String, f64>]) -> Self {
        let mut df: HashMap<String, usize> = HashMap::new();
        for bag in bags {
            for term in bag.keys() {
                *df.entry(term.clone()).or_insert(0) += 1;
            }
        }
        SimilarityCorpus { df, n: bags.len() }
    }

    /// Smoothed inverse document frequency `ln(1 + n/df)`: strictly positive
    /// (>= ln 2, since `df <= n`), monotonically higher for rarer terms, and — when
    /// the compared set is tiny (every df == n) — flat, so similarity gracefully
    /// degrades to a plain weighted-TF cosine instead of collapsing to zero.
    fn idf(&self, term: &str) -> f64 {
        let df = (*self.df.get(term).unwrap_or(&1)).max(1) as f64;
        (1.0 + self.n as f64 / df).ln()
    }

    /// IDF-weighted cosine similarity between two field bags, in [0, 1].
    pub(super) fn cosine(&self, a: &HashMap<String, f64>, b: &HashMap<String, f64>) -> f64 {
        let mut dot = 0.0f64;
        let mut norm_a = 0.0f64;
        let mut norm_b = 0.0f64;
        for (term, &wa) in a {
            let idf = self.idf(term);
            let va = wa * idf;
            norm_a += va * va;
            if let Some(&wb) = b.get(term) {
                dot += va * (wb * idf);
            }
        }
        for (term, &wb) in b {
            let vb = wb * self.idf(term);
            norm_b += vb * vb;
        }
        let denom = norm_a.sqrt() * norm_b.sqrt();
        if denom <= f64::EPSILON {
            0.0
        } else {
            (dot / denom).clamp(0.0, 1.0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        DurableMemoryStatus, DurableMemoryType, LexicalIndexItem, MemoryScope, TemporalGranularity,
    };
    use super::{Bm25Corpus, tokenize};

    fn passive_groups(corpus: &Bm25Corpus) -> Vec<bool> {
        corpus.select_groups(|_, status, _| {
            matches!(
                status,
                DurableMemoryStatus::Active | DurableMemoryStatus::Stale
            )
        })
    }

    fn passive_corpus(items: &[LexicalIndexItem]) -> Bm25Corpus {
        let corpus = Bm25Corpus::new(items);
        corpus.prepare(items, &passive_groups(&corpus));
        corpus
    }

    fn score(corpus: &Bm25Corpus, index: usize, tokens: &[String]) -> Option<f64> {
        corpus
            .rank_page(tokens, &passive_groups(corpus), 0, usize::MAX)
            .hits
            .into_iter()
            .find(|hit| hit.document == index)
            .map(|hit| hit.score)
    }

    fn item(
        id: &str,
        status: DurableMemoryStatus,
        title: &str,
        keywords: &[&str],
    ) -> LexicalIndexItem {
        LexicalIndexItem {
            id: id.to_string(),
            title: title.to_string(),
            scope: MemoryScope::Global,
            project_key: None,
            section_id: None,
            r#type: DurableMemoryType::Reference,
            status,
            tags: Vec::new(),
            keywords: keywords.iter().map(|s| s.to_string()).collect(),
            entities: Vec::new(),
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            created_at: "2026-01-01T00:00:00Z".to_string(),
            summary: String::new(),
            granularity: None,
        }
    }

    #[test]
    fn selective_first_query_prepares_only_eligible_groups_and_preserves_ranking() {
        let mut month = item("month", DurableMemoryStatus::Active, "Release cadence", &[]);
        month.granularity = Some(TemporalGranularity::Month);
        let mut archived = month.clone();
        archived.id = "archived".to_owned();
        archived.status = DurableMemoryStatus::Archived;
        let mut day = item("day", DurableMemoryStatus::Active, "Release cadence", &[]);
        day.granularity = Some(TemporalGranularity::Day);
        let items = [month, archived, day];
        let corpus = Bm25Corpus::new(&items);
        let eligible = corpus.select_groups(|_, status, granularity| {
            status == DurableMemoryStatus::Active && granularity == Some(TemporalGranularity::Month)
        });
        let all = corpus.select_groups(|_, _, _| true);
        assert!(!corpus.is_prepared(&eligible));
        corpus.prepare(&items, &eligible);
        assert!(corpus.is_prepared(&eligible));
        assert!(!corpus.is_prepared(&all));
        assert_eq!(
            corpus
                .groups
                .iter()
                .filter(|group| group.prepared.get().is_some())
                .count(),
            1
        );

        let tokens = tokenize("release cadence");
        let first = corpus.rank_page(&tokens, &eligible, 0, 3);
        assert_eq!(first.matched_count, 1);
        assert_eq!(first.hits[0].document, 0);

        corpus.prepare(&items, &all);
        assert_eq!(corpus.rank_page(&tokens, &all, 0, 3).matched_count, 3);
        let after = corpus.rank_page(&tokens, &eligible, 0, 3);
        assert_eq!(after.matched_count, 1);
        assert_eq!(after.hits[0].document, first.hits[0].document);
        assert_eq!(after.hits[0].score, first.hits[0].score);
    }

    #[test]
    fn similarity_discounts_common_terms_via_idf() {
        use super::{SimilarityCorpus, field_weighted_bag};
        let bag = |title: &str, body: &str| field_weighted_bag(title, &[], &[], &[], body);
        // A near-identical restatement (only the tail word differs).
        let d = bag(
            "blue green deploy soak",
            "production deploy blue green ten minute soak window",
        );
        let e = bag(
            "blue green deploy soak window",
            "production deploy blue green ten minute soak cutover",
        );
        // Two unrelated docs that share ONLY the term `deploy`, which is common
        // across this corpus (all four docs use it) so IDF discounts it.
        let f = bag(
            "kafka consumer lag alerts",
            "kafka consumer lag alerts fire when we deploy",
        );
        let g = bag(
            "postgres autovacuum tuning",
            "postgres autovacuum thresholds tuned per deploy",
        );
        let corpus = SimilarityCorpus::build(&[&d, &e, &f, &g]);
        let near = corpus.cosine(&d, &e);
        let common_only = corpus.cosine(&f, &g);
        assert!(near > 0.6, "near-identical should score high, got {near}");
        assert!(
            common_only < 0.2,
            "docs sharing only a common term should score low, got {common_only}"
        );
        assert!(near > common_only);
    }

    #[test]
    fn similarity_is_symmetric_bounded_and_self_is_one() {
        use super::{SimilarityCorpus, field_weighted_bag};
        let a = field_weighted_bag("alpha beta", &[], &[], &[], "alpha beta gamma");
        let b = field_weighted_bag("beta gamma", &[], &[], &[], "beta gamma delta");
        let corpus = SimilarityCorpus::build(&[&a, &b]);
        let ab = corpus.cosine(&a, &b);
        assert!((ab - corpus.cosine(&b, &a)).abs() < 1e-9, "symmetric");
        assert!((0.0..=1.0).contains(&ab), "bounded, got {ab}");
        assert!((corpus.cosine(&a, &a) - 1.0).abs() < 1e-9, "self == 1.0");
        // Empty bag → 0.0, no divide-by-zero.
        assert_eq!(corpus.cosine(&a, &std::collections::HashMap::new()), 0.0);
    }

    #[test]
    fn tokenize_splits_latin_words_lowercased() {
        assert_eq!(
            tokenize("Hello  World-Foo_bar"),
            vec!["hello", "world", "foo", "bar"]
        );
        // digits ride with latin; single-char latin dropped.
        assert_eq!(tokenize("gpt4 a x9"), vec!["gpt4", "x9"]);
        assert_eq!(
            tokenize("ＯＬＤ＿ＥＮＴＩＴＹ"),
            tokenize("OLD_ENTITY"),
            "query tokenization must mirror canonical NFKC metadata"
        );
    }

    #[test]
    fn tokenize_cjk_produces_char_bigrams() {
        // 多租户 → 多租, 租户 ; single-char run 的 → 的
        assert_eq!(tokenize("多租户"), vec!["多租", "租户"]);
        assert_eq!(tokenize("的"), vec!["的"]);
    }

    #[test]
    fn tokenize_mixes_cjk_and_latin() {
        // The prior tokenizer dropped ALL of this Chinese; now both are captured.
        assert_eq!(
            tokenize("bamboo 多租户 SDK"),
            vec!["bamboo", "多租", "租户", "sdk"]
        );
    }

    #[test]
    fn chinese_query_recalls_a_chinese_memory() {
        // The core fix: this returned nothing before (zero query tokens).
        let items = vec![
            item(
                "zh",
                DurableMemoryStatus::Active,
                "多租户隔离设计",
                &["多租户", "隔离"],
            ),
            item(
                "en",
                DurableMemoryStatus::Active,
                "unrelated english note",
                &["cache"],
            ),
        ];
        let corpus = passive_corpus(&items);
        let q = tokenize("多租户");
        assert!(!q.is_empty(), "chinese query must tokenize to non-empty");
        assert!(
            score(&corpus, 0, &q).is_some(),
            "chinese memory must be recalled"
        );
        assert!(
            score(&corpus, 1, &q).is_none(),
            "unrelated memory must not match"
        );
    }

    #[test]
    fn rarer_term_outscores_common_term_via_idf() {
        // "cache" appears in every doc (low IDF); "guardian" is rare (high IDF).
        let items = vec![
            item("a", DurableMemoryStatus::Active, "", &["cache", "guardian"]),
            item("b", DurableMemoryStatus::Active, "", &["cache"]),
            item("c", DurableMemoryStatus::Active, "", &["cache"]),
        ];
        let corpus = passive_corpus(&items);
        let rare = score(&corpus, 0, &tokenize("guardian")).unwrap();
        let common = score(&corpus, 1, &tokenize("cache")).unwrap();
        assert!(
            rare > common,
            "a rare-term match should outscore a common-term match (IDF)"
        );
    }

    #[test]
    fn title_match_outranks_keyword_only_match() {
        let items = vec![
            item("t", DurableMemoryStatus::Active, "guardian", &[]),
            item("k", DurableMemoryStatus::Active, "", &["guardian"]),
        ];
        let corpus = passive_corpus(&items);
        let title = score(&corpus, 0, &tokenize("guardian")).unwrap();
        let keyword = score(&corpus, 1, &tokenize("guardian")).unwrap();
        assert!(
            title > keyword,
            "title match ({title}) should outrank keyword-only ({keyword})"
        );
    }

    #[test]
    fn active_outranks_stale_for_equal_relevance() {
        let items = vec![
            item(
                "a",
                DurableMemoryStatus::Active,
                "guardian resume",
                &["guardian"],
            ),
            item(
                "s",
                DurableMemoryStatus::Stale,
                "guardian resume",
                &["guardian"],
            ),
        ];
        let corpus = passive_corpus(&items);
        let active = score(&corpus, 0, &tokenize("guardian")).unwrap();
        let stale = score(&corpus, 1, &tokenize("guardian")).unwrap();
        assert!(
            active > stale,
            "active ({active}) must outrank equally-relevant stale ({stale})"
        );
    }

    #[test]
    fn superseded_and_archived_never_score() {
        let items = vec![
            item(
                "x",
                DurableMemoryStatus::Superseded,
                "guardian",
                &["guardian"],
            ),
            item(
                "y",
                DurableMemoryStatus::Archived,
                "guardian",
                &["guardian"],
            ),
            item(
                "z",
                DurableMemoryStatus::Contradicted,
                "guardian",
                &["guardian"],
            ),
        ];
        let corpus = passive_corpus(&items);
        let q = tokenize("guardian");
        assert!(score(&corpus, 0, &q).is_none());
        assert!(score(&corpus, 1, &q).is_none());
        assert!(score(&corpus, 2, &q).is_none());
    }

    #[test]
    fn chinese_recall_works_from_title_and_summary_without_chinese_keywords() {
        // Production reality: the write-path extract_keywords/detect_entities are
        // ASCII-only, so a real lexical.json carries NO Chinese keywords/entities —
        // Chinese recall must ride on title + summary alone. Verify it still works.
        let mut zh = item("zh", DurableMemoryStatus::Active, "多租户隔离设计", &[]);
        zh.summary = "外层编排每租户一实例的方案".to_string();
        let other = item(
            "en",
            DurableMemoryStatus::Active,
            "cache architecture",
            &["cache"],
        );
        let corpus = passive_corpus(&[zh, other]);

        assert!(
            score(&corpus, 0, &tokenize("多租户")).is_some(),
            "title-only Chinese match"
        );
        assert!(
            score(&corpus, 0, &tokenize("每租户")).is_some(),
            "summary-only Chinese match"
        );
        assert!(score(&corpus, 1, &tokenize("多租户")).is_none());
    }
}
