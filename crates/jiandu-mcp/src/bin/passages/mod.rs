//! Ephemeral host API. A bad request stops the stream, so a failed replacement
//! can never leave a previous caller's index available for a subsequent query.
use jiandu_memory::memory_store::passages::{PassageIndex, PassageSource};
use serde::Deserialize;
use std::io::{self, BufRead, Read, Write};

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Replace {
        sources: Vec<PassageSource>,
        #[serde(default)]
        semantic: bool,
        #[serde(default)]
        fixed_lexical_weight: bool,
    },
    #[cfg(feature = "local-semantic")]
    Compact { query: String, budget: usize },
    Query {
        query: String,
        limit: usize,
        chars: usize,
        #[serde(default)]
        distinct_sources: bool,
    },
}

const MAX_LINE: u64 = 64 * 1024 * 1024;

pub(super) fn run(mut input: impl BufRead, mut output: impl Write) -> io::Result<()> {
    #[cfg(feature = "local-semantic")]
    let mut encoder = None;
    #[cfg(feature = "local-semantic")]
    let mut counter = None;
    let mut index: Option<PassageIndex> = None;
    let mut line = String::new();
    loop {
        line.clear();
        let bytes = input.by_ref().take(MAX_LINE + 1).read_line(&mut line)?;
        if bytes == 0 {
            return Ok(());
        }
        if bytes as u64 > MAX_LINE {
            return Err(io::Error::other("request exceeds 64 MiB"));
        }
        match serde_json::from_str(&line)
            .map_err(|_| io::Error::other("invalid passages request"))?
        {
            Request::Replace {
                sources,
                semantic,
                fixed_lexical_weight,
            } => {
                if fixed_lexical_weight && !semantic {
                    return Err(io::Error::other("fixed_lexical_weight requires semantic"));
                }
                index = Some(PassageIndex::new(&sources)?);
                if semantic {
                    #[cfg(feature = "local-semantic")]
                    let count = {
                        use jiandu_memory::memory_store::semantic::MiniLm;
                        if encoder.is_none() {
                            encoder = MiniLm::shared().ok().map(std::sync::Arc::new);
                        }
                        encoder.as_ref().and_then(|model| {
                            let snapshot = index.as_mut()?;
                            let n = snapshot.enable_semantic(model.clone()).ok()?;
                            snapshot.set_fixed_lexical_weight(fixed_lexical_weight);
                            Some(n)
                        })
                    };
                    #[cfg(not(feature = "local-semantic"))]
                    let count: Option<usize> = None;
                    writeln!(
                        output,
                        "{}",
                        serde_json::json!({"ok": true,"semantic":count.is_some(),"vectors":count.unwrap_or_default()})
                    )?;
                } else {
                    writeln!(output, "{{\"ok\":true}}")?;
                }
            }
            #[cfg(feature = "local-semantic")]
            Request::Compact { query, budget } => {
                use jiandu_memory::memory_store::passages::ContextCounter;
                let current = index
                    .as_ref()
                    .ok_or_else(|| io::Error::other("replace required before compact"))?;
                if counter.is_none() {
                    let path = std::env::var_os("JIANDU_CONTEXT_TOKENIZER")
                        .ok_or_else(|| io::Error::other("missing host context tokenizer"))?;
                    counter = Some(ContextCounter::load(std::path::Path::new(&path))?);
                }
                let meter = counter.as_ref().unwrap();
                let context = current.compact(&query, budget, |text| meter.count(text))?;
                writeln!(output, "{}", serde_json::json!(context))?;
            }
            Request::Query {
                query,
                limit,
                chars,
                distinct_sources,
            } => {
                let current = index
                    .as_ref()
                    .ok_or_else(|| io::Error::other("replace required before query"))?;
                if query.chars().count() > 4096 {
                    return Err(io::Error::other("query exceeds 4096 characters"));
                }
                let hits = current.query(&query, limit, chars, distinct_sources);
                serde_json::to_writer(&mut output, &hits)?;
                writeln!(output)?;
            }
        }
        output.flush()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const LOAD: &str =
        r#"{"action":"replace","sources":[{"id":"session","steps":[{"text":"red mountain"}]}]}"#;
    const QUERY: &str = r#"{"action":"query","query":"mountain","limit":3,"chars":100}"#;

    #[cfg(not(feature = "local-semantic"))]
    #[test]
    fn uncompiled_semantic_support_reports_lexical_fallback() {
        let mut request: serde_json::Value = serde_json::from_str(LOAD).unwrap();
        request["semantic"] = true.into();
        let mut output = Vec::new();
        run(format!("{request}\n{QUERY}").as_bytes(), &mut output).unwrap();
        let text = String::from_utf8(output).unwrap();
        let mut lines = text.lines();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(lines.next().unwrap()).unwrap(),
            serde_json::json!({"ok":true,"semantic":false,"vectors":0})
        );
        assert!(lines.next().unwrap().contains("red mountain"));
    }

    #[cfg(feature = "local-semantic")]
    #[test]
    #[ignore = "uses shared multilingual MiniLM"]
    fn replacement_discards_embeddings_and_requires_opt_in_again() {
        let mut request: serde_json::Value = serde_json::from_str(LOAD).unwrap();
        request["semantic"] = true.into();
        let query = QUERY.replace("mountain", "红色的山");
        let mut output = Vec::new();
        run(
            format!("{request}\n{query}\n{LOAD}\n{query}").as_bytes(),
            &mut output,
        )
        .unwrap();
        let text = String::from_utf8(output).unwrap();
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(lines[0]).unwrap(),
            serde_json::json!({"ok":true,"semantic":true,"vectors":1})
        );
        assert!(lines[1].contains("red mountain"));
        assert_eq!(lines[2], r#"{"ok":true}"#);
        assert_eq!(lines[3], "[]");
    }

    #[test]
    fn replacement_clears_old_data() {
        let input = format!("{LOAD}\n{QUERY}\n{{\"action\":\"replace\",\"sources\":[]}}\n{QUERY}");
        let mut output = Vec::new();
        run(input.as_bytes(), &mut output).unwrap();
        let result = String::from_utf8(output).unwrap();
        let lines = result.lines().collect::<Vec<_>>();
        assert_eq!(lines.len(), 4);
        assert!(lines[1].contains("red mountain"));
        assert_eq!(lines[3], "[]");
    }

    #[test]
    fn weighting_requires_an_explicit_semantic_request() {
        let request = r#"{"action":"replace","sources":[],"fixed_lexical_weight":true}"#;
        assert!(run(request.as_bytes(), Vec::new()).is_err());
    }

    #[test]
    fn failures_stop_before_next_query() {
        assert!(run(QUERY.as_bytes(), Vec::new()).is_err());
        let input =
            format!("{LOAD}\n{{\"action\":\"replace\",\"sources\":[],\"extra\":1}}\n{QUERY}");
        let mut output = Vec::new();
        assert!(run(input.as_bytes(), &mut output).is_err());
        assert_eq!(output, b"{\"ok\":true}\n");
    }
}
