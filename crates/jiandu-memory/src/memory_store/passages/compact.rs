//! Query-time extractive context. No generated notes or model requests.
use super::{PassageIndex, tokenize};
use serde::Serialize;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    io,
};

#[derive(Debug, Serialize)]
pub struct ContextSpan {
    pub source: String,
    pub step: usize,
    pub start: usize,
    pub end: usize,
}
#[derive(Debug, Serialize)]
pub struct CompactContext {
    pub text: String,
    pub tokens: usize,
    pub spans: Vec<ContextSpan>,
}
struct Block<'a> {
    source: usize,
    step: usize,
    start: usize,
    title: &'a str,
    body: &'a str,
    terms: BTreeSet<usize>,
    score: f64,
}

// Prefer complete neighboring lines. Never modify the quoted bytes.
fn blocks(mut text: &str) -> impl Iterator<Item = &str> {
    std::iter::from_fn(move || {
        text = text.trim_start();
        if text.is_empty() {
            return None;
        }
        let cap = text.char_indices().nth(280).map_or(text.len(), |(i, _)| i);
        let end = if cap == text.len() {
            cap
        } else {
            let window = &text[..cap];
            window
                .match_indices('\n')
                .find(|(p, _)| *p >= 140)
                .map(|p| p.0)
                .or_else(|| window.rfind(char::is_whitespace).filter(|&p| p >= 90))
                .unwrap_or(cap)
        };
        let (piece, rest) = text.split_at(end);
        text = rest;
        Some(piece.trim_end())
    })
}

impl PassageIndex {
    /// The counter belongs to the host and must include its framing overhead.
    /// The caller supplies an index built from one already authorized snapshot.
    pub fn compact(
        &self,
        query: &str,
        budget: usize,
        mut count: impl FnMut(&str) -> io::Result<usize>,
    ) -> io::Result<CompactContext> {
        if query.chars().count() > 4096 || !(1..=1000).contains(&budget) {
            return Err(io::Error::other("invalid compact context request"));
        }
        let mut out = CompactContext {
            text: String::new(),
            tokens: 0,
            spans: vec![],
        };
        let terms = tokenize(query);
        if terms.is_empty() {
            return Ok(out);
        }
        let lookup: HashMap<_, _> = terms
            .iter()
            .enumerate()
            .map(|(i, t)| (t.as_str(), i))
            .collect();
        let pairs: HashSet<_> = terms.windows(2).collect();
        let mut pool = Vec::new();
        let mut freq = vec![0usize; terms.len()];
        // Search only a bounded set of original chunks. Expand adjacent steps
        // for transitions even if the outcome shares no words with the question.
        let ranked = self.rank(query, super::MAX_HITS, super::Ranking::Compact);
        let mut keys = HashSet::new();
        let mut candidates = Vec::new();
        for (rank, &i) in ranked.iter().enumerate() {
            keys.insert(i);
            candidates.push((i, 1.0 / (1.0 + rank as f64 * 0.17)));
        }
        for (rank, &i) in ranked.iter().take(10).enumerate() {
            for k in [i + 1, i.saturating_sub(1)] {
                if self
                    .chunks
                    .get(k)
                    .is_some_and(|c| c.source == self.chunks[i].source)
                    && keys.insert(k)
                {
                    candidates.push((k, 0.42 / (1.0 + rank as f64 * 0.17)));
                }
            }
        }
        for (i, prior) in candidates {
            let chunk = &self.chunks[i];
            let title_terms: BTreeSet<_> = tokenize(&chunk.title)
                .iter()
                .filter_map(|w| lookup.get(w.as_str()).copied())
                .collect();
            for body in blocks(&chunk.body) {
                let words = tokenize(body);
                if words.is_empty() {
                    continue;
                }
                let matches: BTreeSet<_> = words
                    .iter()
                    .filter_map(|w| lookup.get(w.as_str()).copied())
                    .collect();
                let adjacent = words
                    .windows(2)
                    .filter(|w| pairs.contains(w))
                    .collect::<HashSet<_>>()
                    .len();
                for &t in &matches {
                    freq[t] += 1
                }
                let score = 2.0 * prior
                    + 0.75 * title_terms.len().min(5) as f64
                    + 1.8 * adjacent.min(5) as f64;
                pool.push(Block {
                    source: chunk.source,
                    step: chunk.step,
                    start: chunk.start + (body.as_ptr() as usize - chunk.body.as_ptr() as usize),
                    title: &chunk.title,
                    body,
                    terms: matches,
                    score,
                });
            }
        }
        let weights: Vec<_> = freq
            .into_iter()
            .map(|f| ((pool.len() + 1) as f64 / (f + 1) as f64).ln().min(4.0))
            .collect();
        for b in &mut pool {
            b.score += b.terms.iter().map(|&i| weights[i]).sum::<f64>();
        }
        let mut used = HashSet::new();
        let mut covered = HashSet::new();
        let mut seen = HashMap::new();
        let mut step_counts = HashMap::new();
        let mut selected = Vec::new();
        for _ in 0..72 {
            if pool.is_empty() || out.tokens >= budget {
                break;
            }
            let value = |b: &Block<'_>| {
                let gain = b
                    .terms
                    .iter()
                    .filter(|i| !covered.contains(*i))
                    .map(|&i| weights[i])
                    .sum::<f64>();
                let n = *seen.get(&b.source).unwrap_or(&0usize);
                let repeated = *step_counts.get(&(b.source, b.step)).unwrap_or(&0usize);
                (b.score + gain * 0.4) / (1.0 + 0.09 * n as f64 + 0.13 * repeated as f64)
            };
            let best = pool
                .iter()
                .enumerate()
                .max_by(|(a, l), (b, r)| value(l).total_cmp(&value(r)).then_with(|| b.cmp(a)))
                .unwrap()
                .0;
            let item = pool.remove(best);
            // Only exact text under the same title is interchangeable.
            // Keep numeric values, case, punctuation and different owners intact.
            if !used.insert((item.title, item.body)) {
                continue;
            }
            let mut trial: Vec<_> = selected.iter().chain([&item]).collect();
            trial.sort_by_key(|b| (b.source, b.step, b.start));
            let mut text = String::new();
            let mut prev = None;
            let mut id = 0;
            for b in trial {
                if prev.is_none_or(|(src, _)| src != b.source) {
                    id += 1
                }
                if prev != Some((b.source, b.step)) {
                    if !text.is_empty() {
                        text.push('\n')
                    }
                    text.push_str(&format!("[Record {id}, step {}] {}\n", b.step, b.title));
                } else {
                    text.push_str("\n…\n")
                }
                text.push_str(b.body);
                prev = Some((b.source, b.step));
            }
            let tokens = count(&text)?;
            if tokens == 0 {
                return Err(io::Error::other("invalid token count"));
            }
            if tokens > budget {
                continue;
            }
            out.text = text;
            out.tokens = tokens;
            covered.extend(item.terms.iter().copied());
            *seen.entry(item.source).or_default() += 1;
            *step_counts.entry((item.source, item.step)).or_default() += 1;
            selected.push(item);
            if budget - tokens < 24 {
                break;
            }
        }
        selected.sort_by_key(|b| (b.source, b.step, b.start));
        out.spans = selected
            .into_iter()
            .map(|b| ContextSpan {
                source: self.ids[b.source].clone(),
                step: b.step,
                start: b.start,
                end: b.start + b.body.len(),
            })
            .collect();
        Ok(out)
    }
}

#[cfg(feature = "local-semantic")]
pub struct ContextCounter(tokenizers::Tokenizer);

#[cfg(feature = "local-semantic")]
impl ContextCounter {
    pub fn load(path: &std::path::Path) -> io::Result<Self> {
        let mut counter = tokenizers::Tokenizer::from_file(path).map_err(io::Error::other)?;
        counter.with_truncation(None).map_err(io::Error::other)?;
        counter.with_padding(None);
        Ok(Self(counter))
    }
    pub fn count(&self, text: &str) -> io::Result<usize> {
        self.0
            .encode(text, false)
            .map(|e| e.len())
            .map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{PassageSource, PassageStep};
    use super::*;
    fn record(id: &str, rows: &[(&str, &str)]) -> PassageSource {
        PassageSource {
            id: id.into(),
            steps: rows
                .iter()
                .map(|(t, b)| PassageStep {
                    title: t.to_string(),
                    text: b.to_string(),
                })
                .collect(),
        }
    }
    fn meter(s: &str) -> io::Result<usize> {
        Ok(s.chars().count())
    }
    #[test]
    fn duplicate_observations_collapse_but_different_values_and_titles_survive() {
        let records = [
            record(
                "private-key",
                &[
                    ("A", "project seats 14"),
                    ("A", "project seats 14"),
                    ("A", "project seats 15"),
                ],
            ),
            record("not-for-model", &[("B", "project seats 14")]),
        ];
        let index = PassageIndex::new(&records).unwrap();
        let r = index.compact("project seats", 500, meter).unwrap();
        assert_eq!(r.text.matches("project seats 14").count(), 2);
        assert_eq!(r.text.matches("project seats 15").count(), 1);
        assert_eq!(r.spans.len(), 3);
        assert!(!r.text.contains("private-key") && !r.text.contains("not-for-model"));
        assert_eq!(
            r.text,
            index.compact("project seats", 500, meter).unwrap().text
        );
    }
    #[test]
    fn reopens_distant_matches_with_original_utf8_ranges() {
        let body = format!(
            "  秋天 山顶天气 成都 12°C\n{}\n春天 山顶天气 成都 18°C  ",
            "天气很稳定。🌈".repeat(240)
        );
        let records = [record("r", &[("山顶天气", &body)])];
        let index = PassageIndex::new(&records).unwrap();
        let r = index
            .compact("成都 山顶天气 秋天 春天", 950, meter)
            .unwrap();
        assert!(r.text.contains("12°C") && r.text.contains("18°C"));
        assert_eq!(r.tokens, r.text.chars().count());
        assert!(r.tokens <= 950);
        for span in r.spans {
            assert!(r.text.contains(&body[span.start..span.end]));
        }
    }
    #[test]
    fn does_not_pad_weak_or_tiny_results() {
        let index = PassageIndex::new(&[record("r", &[("tickets", "cedar assigned 47")])]).unwrap();
        for q in ["", "unfindable"] {
            assert!(index.compact(q, 500, meter).unwrap().spans.is_empty())
        }
        let small = index.compact("cedar", 12, meter).unwrap();
        assert!(small.text.is_empty() && small.tokens == 0);
        assert!(index.compact("cedar", 1000, meter).unwrap().tokens < 500);
    }
    #[test]
    fn respects_host_counter_errors_limits_and_envelope() {
        let index = PassageIndex::new(&[record("r", &[("scores", "orchid approved")])]).unwrap();
        assert!(index.compact("orchid", 1001, meter).is_err());
        assert!(index.compact("orchid", 0, meter).is_err());
        assert!(index.compact(&"a".repeat(4097), 500, meter).is_err());
        assert!(
            index
                .compact("orchid", 500, |_| Err(io::Error::other("counter offline")))
                .is_err()
        );
        assert!(index.compact("orchid", 500, |_| Ok(0)).is_err());
        let expected = "[Record 1, step 0] scores\norchid approved";
        let framing = 500 - expected.len();
        let counter = |t: &str| Ok(framing + t.len());
        assert!(
            index
                .compact("orchid", 499, counter)
                .unwrap()
                .text
                .is_empty()
        );
        let r = index.compact("orchid", 500, counter).unwrap();
        assert_eq!(r.text, expected);
        assert_eq!(r.tokens, 500);
    }
}
