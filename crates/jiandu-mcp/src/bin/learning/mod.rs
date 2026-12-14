//! Explicit local operator interface. The MCP model never receives these actions.
use super::{MemoryStore, invalid_input, io, required_path};
use jiandu_memory::{
    ProjectId, SectionId,
    memory_store::{Feedback, MemoryScope},
};

pub(super) async fn run(args: Vec<String>) -> io::Result<()> {
    let mut args = args.into_iter();
    let action = args
        .next()
        .ok_or_else(|| invalid_input("missing learning operation"))?;
    let (mut root, mut project, mut section, mut scope, mut id, mut event) =
        (None, None, None, None, None, None);
    while let Some(flag) = args.next() {
        let slot = match flag.as_str() {
            "--data-dir" => &mut root,
            "--scope" => &mut scope,
            "--project-id" => &mut project,
            "--section-id" => &mut section,
            "--id" => &mut id,
            "--event" => &mut event,
            _ => return Err(invalid_input(format!("unknown flag {flag}"))),
        };
        if slot.is_some() {
            return Err(invalid_input(format!("duplicate {flag}")));
        }
        *slot = Some(
            args.next()
                .ok_or_else(|| invalid_input(format!("missing {flag} value")))?,
        );
    }
    let store = MemoryStore::new(required_path(root, "--data-dir")?);
    let project = project
        .map(ProjectId::parse)
        .transpose()
        .map_err(io::Error::other)?;
    let section = section
        .map(SectionId::parse)
        .transpose()
        .map_err(io::Error::other)?;
    let (store, scope) = match (scope.as_deref(), project, section) {
        (Some("global"), None, None) => (store, MemoryScope::Global),
        (Some("project"), Some(project), None) => {
            (store.for_project(&project), MemoryScope::Project)
        }
        (Some("section"), Some(project), Some(section)) => {
            (store.for_section(&project, &section), MemoryScope::Section)
        }
        _ => {
            return Err(invalid_input(
                "specify --scope and exactly its required identities",
            ));
        }
    };
    let result = match (action.as_str(), id, event) {
        ("pending", None, None) => serde_json::to_value(store.pending_reflections(scope).await?)?,
        ("maintain", None, None) => serde_json::to_value(store.maintain_learning(scope).await?)?,
        ("forget", Some(id), None) => {
            serde_json::json!({"removed":store.forget_lesson(scope, &id).await?})
        }
        (signal, Some(id), Some(event)) => {
            let outcome: Feedback = serde_json::from_value(signal.into())
                .map_err(|_| invalid_input("unknown feedback"))?;
            serde_json::to_value(store.record_feedback(scope, &id, &event, outcome).await?)?
        }
        _ => {
            return Err(invalid_input(
                "use pending, maintain, forget --id, or confirmed|verified|failed|corrected --id --event",
            ));
        }
    };
    println!("{}", serde_json::to_string_pretty(&result)?);
    Ok(())
}
