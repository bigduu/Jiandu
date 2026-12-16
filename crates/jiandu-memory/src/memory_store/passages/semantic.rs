//! One semantic representative per nonempty step. A lexical match later in
//! the step can move the anchor to the more precise chunk.
use super::Chunk;
use crate::memory_store::{
    lexical_bm25::{ScoredHit, tokenize},
    semantic::{DIM, MiniLm},
};
use std::{collections::HashSet, sync::Arc};

#[derive(Debug)]
pub(super) struct StepIndex {
    encoder: Arc<MiniLm>,
    starts: Vec<usize>,
    vectors: Vec<[f32; DIM]>,
    pub(super) fixed_lexical_weight: bool,
}

impl StepIndex {
    pub(super) fn len(&self) -> usize {
        self.starts.len()
    }
    pub(super) fn build(encoder: Arc<MiniLm>, chunks: &[Chunk]) -> anyhow::Result<Self> {
        let mut starts = Vec::new();
        let mut previous = None;
        for (i, chunk) in chunks.iter().enumerate() {
            let key = (chunk.source, chunk.step);
            if previous != Some(key) {
                starts.push(i);
                previous = Some(key);
            }
        }
        let mut vectors = Vec::with_capacity(starts.len());
        for group in starts.chunks(8) {
            let docs: Vec<_> = group.iter().map(|&i| chunks[i].render()).collect();
            vectors.extend(encoder.encode(&docs.iter().map(String::as_str).collect::<Vec<_>>())?);
        }
        Ok(Self {
            encoder,
            starts,
            vectors,
            fixed_lexical_weight: false,
        })
    }

    pub(super) fn fuse(
        &self,
        query: &str,
        terms: &[String],
        chunks: &[Chunk],
        hits: &mut Vec<ScoredHit>,
        ranking: super::Ranking,
    ) -> anyhow::Result<()> {
        if self.starts.is_empty() || query.trim().is_empty() {
            return Ok(());
        }
        let q = self.encoder.encode(&[query])?[0];
        let mut candidates: Vec<_> = self
            .vectors
            .iter()
            .enumerate()
            .filter_map(|(step, v)| {
                let cosine = v.iter().zip(&q).map(|(a, b)| a * b).sum::<f32>();
                (cosine >= 0.25).then_some((step, cosine))
            })
            .collect();
        if candidates.is_empty() {
            return Ok(());
        }
        candidates.sort_by(|a, b| b.1.total_cmp(&a.1));
        // Rank fusion avoids comparing raw BM25 scores with cosine values.
        // Keep lexical priority for identifiers and only promote one chunk
        // per step. Existing source diversity penalties apply afterwards.
        hits.sort_by(|a, b| b.score.total_cmp(&a.score));
        // A single incidental word in a long query is weak support for
        // the whole lexical ranking. Full weight at half the unique terms,
        // or for a literal mixed alphanumeric identifier.
        let lexical = hits
            .first()
            .filter(|_| !self.fixed_lexical_weight)
            .map_or(1.0, |h| {
                lexical_weight(
                    terms,
                    &chunks[h.document].render(),
                    matches!(ranking, super::Ranking::Compact),
                )
            });
        let mut anchors = vec![None; self.starts.len()];
        for (rank, h) in hits.iter_mut().enumerate() {
            let step = self.starts.partition_point(|&i| i <= h.document) - 1;
            anchors[step].get_or_insert(rank);
            h.score = lexical / (4 + rank) as f64;
        }
        for (rank, (step, _)) in candidates.into_iter().take(96).enumerate() {
            let score = 0.9 / (4 + rank) as f64;
            match anchors[step] {
                Some(i) => hits[i].score += score,
                None => hits.push(ScoredHit {
                    document: self.starts[step],
                    score,
                }),
            }
        }
        Ok(())
    }
}

fn lexical_weight(terms: &[String], text: &str, compact: bool) -> f64 {
    let unique: HashSet<_> = terms.iter().collect();
    if unique.is_empty() {
        return 1.0;
    }
    let words: HashSet<_> = tokenize(text).into_iter().collect();
    let matched: Vec<_> = unique
        .iter()
        .copied()
        .filter(|w| words.contains(*w))
        .collect();
    // Compact selection rewards further term coverage downstream. Preserve
    // two independent lexical matches even when a long query dilutes them.
    if (compact && matched.len() >= 2)
        || matched
            .iter()
            .any(|w| w.chars().any(char::is_alphabetic) && w.chars().any(char::is_numeric))
    {
        return 1.0;
    }
    (2.0 * matched.len() as f64 / unique.len() as f64).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_preserves_two_distinct_matches_for_long_queries() {
        let terms = tokenize("red ferry arrival schedule near harbor");
        assert!(lexical_weight(&terms, "red ferry", false) < 1.0);
        assert_eq!(lexical_weight(&terms, "red ferry", true), 1.0);
        assert!(lexical_weight(&terms, "red red", true) < 1.0);
    }

    #[test]
    fn coverage_uses_distinct_terms_and_preserves_ids() {
        let terms = tokenize("red red river delta ferry");
        assert_eq!(lexical_weight(&terms, "red red", false), 0.5);
        assert_eq!(lexical_weight(&terms, "red ferry", false), 1.0);
        assert_eq!(
            lexical_weight(&tokenize("when did issue zx123 close"), "zx123", false),
            1.0
        );
    }
}
