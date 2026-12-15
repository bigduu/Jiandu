// Build only the lexical fixture. Ranking and access logging run in the unmodified MCP binary.
use chrono::{DateTime, Duration, Utc};
use jiandu_memory::{ProjectId, memory_store::*};
use std::{
    fs,
    io::{self, BufWriter, Write},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args().nth(1).unwrap();
    let project = "bench";
    let path = MemoryPathResolver::from_data_dir(dir)
        .for_project(&ProjectId::parse(project.to_owned())?)
        .indexes_dir(MemoryScope::Project, Some(project));
    fs::create_dir_all(&path)?;
    let base: DateTime<Utc> = "2020-01-01T00:00:00Z".parse()?;
    let pairs: Vec<(String, String)> = serde_json::from_reader(io::stdin().lock())?;
    let mut items = Vec::with_capacity(pairs.len());
    for (i, (title, body)) in pairs.iter().enumerate() {
        let body = body.trim();
        assert!(!body.is_empty());
        let time = (base + Duration::seconds(i as i64)).to_rfc3339();
        items.push(LexicalIndexItem {
            id: format!("m{i}"),
            title: title.clone(),
            scope: MemoryScope::Project,
            project_key: Some(project.into()),
            section_id: None,
            r#type: DurableMemoryType::Reference,
            status: DurableMemoryStatus::Active,
            tags: vec![],
            keywords: lexical_index_keywords(&retrieval_keywords(title, body, &[], &[]), body),
            entities: retrieval_entities(title, body, &[]),
            updated_at: time.clone(),
            created_at: time,
            summary: derive_summary(body, 240),
            granularity: None,
        });
    }
    let index = LexicalIndex {
        generated_at: base.to_rfc3339(),
        items,
    };
    let mut out = BufWriter::new(fs::File::create_new(path.join(LEXICAL_INDEX_FILE))?);
    serde_json::to_writer(&mut out, &index)?;
    out.flush()?;
    Ok(())
}
