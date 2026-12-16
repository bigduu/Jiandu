//! Bounded, source-aware evidence for callers that already own the selected
//! histories. One index represents one authorization snapshot. Rebuild it after
//! any change to access, revocation or source contents. No implicit disk reads.

mod compact;
pub use compact::*;
#[cfg(feature = "local-semantic")]
mod semantic;
use std::{collections::HashSet, io};

use serde::{Deserialize, Serialize};

use super::lexical_bm25::{Bm25Corpus, is_cjk, tokenize};

const CHUNK: usize = 640;
const TITLE: usize = 120;
const MAX_HITS: usize = 20;
const MAX_CHARS: usize = 2048;

/// Keep each independent conversation or trace in a separate source.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassageSource {
    pub id: String,
    pub steps: Vec<PassageStep>,
}

/// A page, message or other ordered observation. Titles are searchable.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PassageStep {
    #[serde(default)]
    pub title: String,
    pub text: String,
}

/// Step numbers are zero-based. The inclusive range describes the returned
/// window, while anchor_step identifies the passage responsible for the match.
#[derive(Debug, Clone, Serialize)]
pub struct PassageHit {
    pub source: String,
    pub anchor_step: usize,
    pub first_step: usize,
    pub last_step: usize,
    pub text: String,
}

#[derive(Debug)]
struct Chunk {
    start: usize,
    source: usize,
    step: usize,
    title: String,
    body: String,
    overlaps_previous: bool,
}

impl Chunk {
    fn render(&self) -> String {
        if self.title.is_empty() {
            self.body.clone()
        } else {
            format!("{}\n{}", self.title, self.body)
        }
    }
}

/// Split on lines when possible. For long unbroken text prefer whitespace
/// near the boundary, with a Unicode scalar fallback for CJK and long IDs.
/// Retain one character across hard CJK boundaries so the next chunk
/// contains the bigram spanning that boundary. Never cross whitespace.
fn split(mut input: &str) -> impl Iterator<Item = (&str, bool)> {
    let mut overlap = false;
    std::iter::from_fn(move || {
        input = input.trim_start();
        if input.is_empty() {
            return None;
        }
        let end = input
            .char_indices()
            .nth(CHUNK)
            .map_or(input.len(), |(end, _)| {
                let prefix = &input[..end];
                let floor = prefix.char_indices().nth(CHUNK / 2).unwrap().0;
                prefix
                    .rfind('\n')
                    .filter(|i| *i >= floor)
                    .or_else(|| prefix.rfind(char::is_whitespace).filter(|i| *i >= floor))
                    .unwrap_or(end)
            });
        let (piece, rest) = input.split_at(end);
        let overlaps_previous = overlap;
        overlap = rest.chars().next().is_some_and(is_cjk)
            && piece.chars().next_back().is_some_and(is_cjk);
        input = if overlap {
            &input[piece.floor_char_boundary(end - 1)..]
        } else {
            rest
        };
        Some((piece.trim_end(), overlaps_previous))
    })
}

#[derive(Clone, Copy)]
enum Ranking {
    Excerpts { distinct_sources: bool },
    Compact,
}

/// A caller-owned snapshot with an optional semantic ranking layer.
#[derive(Debug)]
pub struct PassageIndex {
    ids: Vec<String>,
    chunks: Vec<Chunk>,
    corpus: Bm25Corpus,
    #[cfg(feature = "local-semantic")]
    semantic: Option<semantic::StepIndex>,
}

impl PassageIndex {
    /// Source identifiers are opaque provenance, never searchable text.
    pub fn new(sources: &[PassageSource]) -> io::Result<Self> {
        let mut seen = HashSet::new();
        let mut chunks = Vec::new();
        let mut ids = Vec::new();
        for (source, item) in sources.iter().enumerate() {
            if item.id.trim().is_empty() || item.id.len() > 512 || !seen.insert(&item.id) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "expected unique nonblank source IDs of at most 512 bytes",
                ));
            }
            ids.push(item.id.clone());
            for (step, block) in item.steps.iter().enumerate() {
                let title: String = block.title.trim().chars().take(TITLE).collect();
                for (body, overlaps_previous) in split(&block.text) {
                    chunks.push(Chunk {
                        start: body.as_ptr() as usize - block.text.as_ptr() as usize,
                        source,
                        step,
                        title: title.clone(),
                        body: body.to_owned(),
                        overlaps_previous,
                    });
                }
            }
        }
        let corpus =
            Bm25Corpus::passages(chunks.iter().map(|c| (c.title.as_str(), c.body.as_str())));
        Ok(Self {
            ids,
            chunks,
            corpus,
            #[cfg(feature = "local-semantic")]
            semantic: None,
        })
    }

    /// Opt in for this snapshot only. On failure the lexical index remains usable.
    #[cfg(feature = "local-semantic")]
    pub fn enable_semantic(
        &mut self,
        encoder: std::sync::Arc<super::semantic::MiniLm>,
    ) -> anyhow::Result<usize> {
        self.semantic = None;
        let index = semantic::StepIndex::build(encoder, &self.chunks)?;
        let count = index.len();
        self.semantic = Some(index);
        Ok(count)
    }

    /// After enabling semantics, retain full lexical weight even when the
    /// best lexical chunk covers few terms of a verbose query. Re-enabling
    /// semantic indexing resets the policy to adaptive coverage.
    #[cfg(feature = "local-semantic")]
    pub fn set_fixed_lexical_weight(&mut self, fixed: bool) {
        if let Some(index) = &mut self.semantic {
            index.fixed_lexical_weight = fixed;
        }
    }

    /// Return at most 20 excerpts of up to 2048 characters each. Repeated
    /// sources incur a soft penalty, or are excluded with distinct_sources.
    /// The bounded rerank pool can return fewer results than requested.
    #[must_use]
    pub fn query(
        &self,
        query: &str,
        limit: usize,
        chars: usize,
        distinct_sources: bool,
    ) -> Vec<PassageHit> {
        let limit = limit.min(MAX_HITS);
        let chars = chars.min(MAX_CHARS);
        if limit == 0 || chars == 0 {
            return Vec::new();
        }
        self.rank(query, limit, Ranking::Excerpts { distinct_sources })
            .into_iter()
            .map(|i| self.window(i, chars))
            .collect()
    }

    fn rank(&self, query: &str, limit: usize, ranking: Ranking) -> Vec<usize> {
        let terms = tokenize(query);
        let pairs: HashSet<_> = terms.windows(2).collect();
        let mut ranked = self
            .corpus
            .rank_page(&terms, &[true], 0, (limit * 16).max(96))
            .hits;
        // Adjacent query terms are a stronger signal than isolated matches.
        if !pairs.is_empty() {
            for hit in &mut ranked {
                let words = tokenize(&self.chunks[hit.document].body);
                let matched: HashSet<_> = words.windows(2).filter(|p| pairs.contains(*p)).collect();
                hit.score *= 1.0 + 0.15 * matched.len().min(4) as f64;
            }
        }
        #[cfg(feature = "local-semantic")]
        if let Some(index) = &self.semantic
            && let Err(error) = index.fuse(query, &terms, &self.chunks, &mut ranked, ranking)
        {
            tracing::warn!(%error, "local semantic query failed, using lexical ranking");
        }
        let mut selected = Vec::new();
        while !ranked.is_empty() && selected.len() < limit {
            let best = ranked
                .iter()
                .enumerate()
                .max_by(|(a, l), (b, r)| l.score.total_cmp(&r.score).then_with(|| b.cmp(a)))
                .unwrap()
                .0;
            let index = ranked.remove(best).document;
            let anchor = &self.chunks[index];
            selected.push(index);
            ranked.retain_mut(|hit| {
                let candidate = &self.chunks[hit.document];
                if candidate.source == anchor.source {
                    if matches!(
                        ranking,
                        Ranking::Excerpts {
                            distinct_sources: true
                        }
                    ) {
                        return false;
                    }
                    hit.score *= if hit.document.abs_diff(index) == 1 {
                        0.45
                    } else {
                        0.80
                    };
                }
                candidate.body != anchor.body || candidate.title != anchor.title
            });
        }
        selected
    }

    fn window(&self, i: usize, chars: usize) -> PassageHit {
        let anchor = &self.chunks[i];
        let mut hit = PassageHit {
            source: self.ids[anchor.source].clone(),
            anchor_step: anchor.step,
            first_step: anchor.step,
            last_step: anchor.step,
            text: anchor.render().chars().take(chars).collect(),
        };
        let remaining = chars - hit.text.chars().count();
        if remaining < 2 {
            return hit;
        }
        let neighbors = |j: usize| self.chunks.get(j).filter(|c| c.source == anchor.source);
        let prev = i.checked_sub(1).and_then(neighbors);
        let next = neighbors(i + 1);
        let left = if next.is_some() {
            remaining / 2
        } else {
            remaining
        };
        if let Some(c) = prev.filter(|_| left > 1) {
            let mut rendered = c.render();
            if anchor.overlaps_previous {
                rendered.pop();
            }
            let start = rendered.chars().count().saturating_sub(left - 1);
            hit.text = format!(
                "{}\n{}",
                rendered.chars().skip(start).collect::<String>(),
                hit.text
            );
            hit.first_step = c.step;
        }
        let right = chars - hit.text.chars().count();
        if let Some(c) = next.filter(|_| right > 1) {
            hit.text.push('\n');
            if c.overlaps_previous {
                hit.text.extend(c.body.chars().skip(1).take(right - 1));
            } else {
                hit.text.extend(c.render().chars().take(right - 1));
            }
            hit.last_step = c.step;
        }
        hit
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source(id: &str, steps: &[&str]) -> PassageSource {
        PassageSource {
            id: id.to_owned(),
            steps: steps
                .iter()
                .map(|s| PassageStep {
                    title: String::new(),
                    text: s.to_string(),
                })
                .collect(),
        }
    }

    #[test]
    fn provenance_is_not_query_text_and_neighbors_never_cross_sources() {
        let index = PassageIndex::new(&[
            source("privateidentifier", &["red apple", "blue sky"]),
            source("another", &["different topic"]),
        ])
        .unwrap();
        assert!(index.query("privateidentifier", 1, 1000, false).is_empty());
        let hit = &index.query("sky", 1, 1000, false)[0];
        assert_eq!(hit.text, "red apple\nblue sky");
        assert_eq!((hit.first_step, hit.anchor_step, hit.last_step), (0, 1, 1));
        assert_eq!(
            index.query("different", 1, 1000, false)[0].text,
            "different topic"
        );
    }

    #[test]
    fn hard_cjk_boundaries_preserve_bigrams_without_repeating_context() {
        let prefix = "甲".repeat(CHUNK - 1);
        let text = format!("{prefix}改签{}", "乙".repeat(10));
        let index = PassageIndex::new(&[source("flight", &[&text])]).unwrap();
        let hits = index.query("改签", 1, 100, false);
        assert!(hits[0].text.contains("改签"));
        for anchor in [0, 1] {
            assert_eq!(index.window(anchor, 1000).text.replace('\n', ""), text);
        }
        for separator in [" ", "\n"] {
            let separated = format!("{prefix}改{separator}签乙");
            let index = PassageIndex::new(&[source("flight", &[&separated])]).unwrap();
            assert!(index.query("改签", 1, 100, false).is_empty());
        }
    }

    #[test]
    fn cjk_window_has_both_neighbors_and_bounded_unicode() {
        let index = PassageIndex::new(&[source("doc", &["前文", "航班改签", "后续通知"])]).unwrap();
        let hit = &index.query("改签", 1, 10, false)[0];
        assert_eq!(hit.text, "前文\n航班改签\n后续");
        assert_eq!((hit.first_step, hit.anchor_step, hit.last_step), (0, 1, 2));
        let long = format!("{} 松林{}", "茶".repeat(900), "🍀".repeat(800));
        let parts = split(&long).collect::<Vec<_>>();
        assert!(parts.iter().all(|(v, _)| v.chars().count() <= CHUNK));
        let index = PassageIndex::new(&[source("long", &[&long])]).unwrap();
        let hit = &index.query("松林", 1, 1000, false)[0];
        assert!(hit.text.contains("松林"));
        assert!(hit.text.chars().count() <= 1000);
    }

    #[test]
    fn phrase_rerank_distinct_sources_and_duplicate_suppression() {
        let index = PassageIndex::new(&[
            source(
                "d1",
                &[
                    "maple fresh syrup",
                    "maple syrup fresh",
                    "maple syrup amber",
                ],
            ),
            source("d2", &["maple syrup fresh"]),
            source("d3", &["maple syrup bottle"]),
        ])
        .unwrap();
        let hits = index.query("maple syrup", 10, 1000, true);
        assert_eq!(hits[0].anchor_step, 1);
        assert_eq!(
            hits.iter().map(|h| h.source.as_str()).collect::<Vec<_>>(),
            ["d1", "d3"]
        );
        let relaxed = index.query("maple syrup", 10, 1000, false);
        assert_eq!(relaxed.len(), 4);
        assert_eq!(relaxed[1].source, "d3");
    }

    #[test]
    fn invalid_sources_and_degenerate_budgets() {
        assert!(PassageIndex::new(&[source("", &[])]).is_err());
        assert!(PassageIndex::new(&[source("x", &[]), source("x", &[])]).is_err());
        assert!(
            PassageIndex::new(&[])
                .unwrap()
                .query("term", 1, 1, false)
                .is_empty()
        );
        let index = PassageIndex::new(&[source("x", &["some term"])]).unwrap();
        for (q, k, n) in [
            ("term", 0, 100),
            ("term", 1, 0),
            ("  ", 1, 100),
            ("unrelated", 1, 100),
        ] {
            assert!(index.query(q, k, n, false).is_empty());
        }
    }
}
