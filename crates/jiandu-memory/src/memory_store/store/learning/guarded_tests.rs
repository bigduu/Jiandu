use super::*;
use DurableMemoryStatus::{Active, Contradicted, Stale};
use Feedback::{Confirmed, Corrected, Failed, Verified};
use MemoryScope::{Global, Project, Section, Session};
use serde_json::json;

fn claim() -> Experience {
    Experience {
        kind: LearningKind::Procedure,
        title: "Answer whitespace".into(),
        content: "Accept whitespace at the start of an answer".into(),
        triggers: vec!["answer".into()],
    }
}

impl Reflection {
    fn token(&self) -> &str {
        self.generation.as_deref().unwrap()
    }
}

fn examples(subject: &str) -> LessonExamples {
    serde_json::from_value(json!({
        "positive": [[subject, "answer"], ["答案", "填充"]],
        "negative": [["label"], ["标签"]]
    }))
    .unwrap()
}

#[tokio::test]
async fn examples_require_exact_scope_generation_and_explicit_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let base = MemoryStore::new(dir.path());
    let project = ProjectId::parse("app").unwrap();
    let section = SectionId::parse("team").unwrap();
    let store = base.for_section(&project, &section);
    let row = store.reflect_guarded(Section, "s", claim()).await.unwrap();
    let id = &row.id;
    for event in ["one", "two"] {
        store
            .record_feedback_guarded(Section, id, row.token(), event, Verified)
            .await
            .unwrap();
    }
    assert_eq!(
        store.read_lesson(Section, id).await.unwrap().status,
        Some(Active)
    );
    assert!(
        store
            .set_lesson_examples(Section, id, row.token(), examples("pad"))
            .await
            .is_err()
    );
    store
        .record_feedback_guarded(Section, id, row.token(), "user", Confirmed)
        .await
        .unwrap();
    for (other, scope, token) in [
        (store.clone(), Section, "wrong"),
        (store.clone(), Project, row.token()),
        (store.clone(), Global, row.token()),
        (store.clone(), Session, row.token()),
        (base.for_project(&project), Section, row.token()),
        (
            base.for_section(&project, &SectionId::parse("other").unwrap()),
            Section,
            row.token(),
        ),
        (
            base.for_section(&ProjectId::parse("other").unwrap(), &section),
            Section,
            row.token(),
        ),
    ] {
        assert!(
            other
                .set_lesson_examples(scope, id, token, examples("pad"))
                .await
                .is_err()
        );
        assert!(
            other
                .preview_lesson(scope, id, token, "pad answer")
                .await
                .is_err()
        );
    }
    let other = MemoryStore::new(dir.path()).for_section(&project, &section);
    let (pad, trim) = tokio::join!(
        store.set_lesson_examples(Section, id, row.token(), examples("pad")),
        other.set_lesson_examples(Section, id, row.token(), examples("trim"))
    );
    assert_ne!(pad.is_ok(), trim.is_ok());
    let winner = if pad.is_ok() { "pad" } else { "trim" };
    let query = format!("ANSWER, {winner}!");
    assert_eq!(
        store
            .preview_lesson(Section, id, row.token(), &query)
            .await
            .unwrap(),
        LessonApplicability::Applicable
    );
    let path = store.examples_path(Section, Some("app"), id);
    assert!(path.exists());
    assert!(!fs::read_to_string(&path).await.unwrap().contains(&query));
    store
        .maintain_at(Section, Utc::now() + Duration::days(2000))
        .await
        .unwrap();
    assert!(
        store
            .preview_lesson(Section, id, row.token(), &query)
            .await
            .is_err()
    );
    let retired = store.read_lesson(Section, id).await.unwrap();
    assert!(
        store
            .forget_lesson_guarded(Section, id, retired.token())
            .await
            .unwrap()
    );
    assert!(!path.exists());
}

#[test]
fn malformed_or_oversized_examples_never_authorize_a_partial_match() {
    for invalid in [
        json!([]),
        json!([[]]),
        json!([[""]]),
        json!([[" "]]),
        json!([[" pad"]]),
        json!([["a\nb"]]),
        json!([["界".repeat(97)]]),
        json!([vec!["pad"; 9]]),
        json!(vec![vec!["pad"]; 13]),
    ] {
        for side in ["positive", "negative"] {
            let mut input = json!({"positive":[["answer"]], "negative":[["label"]]});
            input[side] = invalid.clone();
            assert!(serde_json::from_value::<LessonExamples>(input).is_err());
        }
    }
}

#[tokio::test]
async fn correction_wins_against_confirmation_in_either_order_and_in_parallel() {
    for order in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let a = MemoryStore::new(dir.path());
        let b = MemoryStore::new(dir.path());
        let row = a.reflect_guarded(Global, "a", claim()).await.unwrap();
        let confirm = a.record_feedback_guarded(Global, &row.id, row.token(), "vote", Confirmed);
        let withdraw =
            b.record_feedback_guarded(Global, &row.id, row.token(), "withdraw", Corrected);
        let (confirmed, withdrawn) = match order {
            0 => (confirm.await, withdraw.await),
            1 => {
                let revoked = withdraw.await;
                (confirm.await, revoked)
            }
            _ => tokio::join!(confirm, withdraw),
        };
        if order == 0 {
            assert_eq!(confirmed.unwrap().status, Some(Active));
        } else if order == 1 {
            assert!(confirmed.is_err());
        }
        let revoked = withdrawn.unwrap();
        assert_eq!(revoked.status, Some(Contradicted));
        assert_ne!(revoked.token(), row.token());
        let current = a.read_lesson(Global, &row.id).await.unwrap();
        assert_eq!(current.status, Some(Contradicted));
        assert!(a.recall_lessons(Global, "answer").await.unwrap().is_empty());
        for outcome in [Confirmed, Verified, Corrected, Failed] {
            assert!(
                a.record_feedback_guarded(Global, &row.id, row.token(), "late", outcome)
                    .await
                    .is_err()
            );
        }
        assert!(a.archive_memory(&row.id, None, Active, None).await.is_err());
        assert!(
            a.record_feedback(Global, &row.id, "legacy", Confirmed)
                .await
                .is_err()
        );
        let new = b
            .record_feedback_guarded(Global, &row.id, current.token(), "review", Confirmed)
            .await
            .unwrap();
        assert_eq!(new.status, Some(Active));
        assert_ne!(new.token(), current.token());
        let replay = b
            .record_feedback_guarded(Global, &row.id, current.token(), "review", Confirmed)
            .await
            .unwrap();
        assert_eq!(replay.successes, new.successes);
        assert_eq!(replay.token(), current.token());
        assert!(
            a.record_feedback_guarded(Global, &row.id, row.token(), "withdraw", Corrected)
                .await
                .is_err()
        );
    }
}

#[tokio::test]
async fn suspension_expiry_and_erasure_retire_the_previous_generation() {
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::new(dir.path());
    let original = store
        .reflect_guarded(Global, "first", claim())
        .await
        .unwrap();
    let later = Utc::now() + Duration::days(8);
    assert_eq!(store.maintain_at(Global, later).await.unwrap().expired, 1);
    let new = store
        .reflect_guarded(Global, "next", claim())
        .await
        .unwrap();
    let id = &new.id;
    assert_eq!(id, &original.id);
    assert_ne!(original.token(), new.token());
    assert!(
        store
            .record_feedback_guarded(Global, id, original.token(), "late", Confirmed)
            .await
            .is_err()
    );
    store
        .record_feedback_guarded(Global, id, new.token(), "user", Confirmed)
        .await
        .unwrap();
    let paused = store
        .record_feedback_guarded(Global, id, new.token(), "failure", Failed)
        .await
        .unwrap();
    assert_eq!(paused.status, Some(Stale));
    assert_ne!(paused.token(), new.token());
    assert!(
        store
            .record_feedback_guarded(Global, id, new.token(), "late", Confirmed)
            .await
            .is_err()
    );
    let resumed = store
        .record_feedback_guarded(Global, id, paused.token(), "review", Confirmed)
        .await
        .unwrap();
    assert_ne!(paused.token(), resumed.token());
    let later = Utc::now() + Duration::days(400);
    let report = store.maintain_at(Global, later).await.unwrap();
    assert_eq!(report.archived + report.stale, 1);
    assert!(
        store
            .record_feedback_guarded(Global, id, resumed.token(), "late", Confirmed)
            .await
            .is_err()
    );
    let last = store.read_lesson(Global, id).await.unwrap();
    assert!(store.forget_lesson(Global, id).await.is_err());
    assert!(
        store
            .forget_lesson_guarded(Global, id, last.token())
            .await
            .unwrap()
    );
    assert_eq!(
        store.read_lesson(Global, id).await.unwrap_err().kind(),
        io::ErrorKind::NotFound
    );
    let recreated = store
        .reflect_guarded(Global, "next", claim())
        .await
        .unwrap();
    assert_eq!(&recreated.id, id);
    assert_ne!(last.token(), recreated.token());
    assert!(
        store
            .forget_lesson_guarded(Global, id, last.token())
            .await
            .is_err()
    );
    assert_eq!(recreated.successes, 0);
    assert!(
        store
            .record_feedback_guarded(Global, id, last.token(), "late", Confirmed)
            .await
            .is_err()
    );
    assert!(
        store
            .record_feedback_guarded(Global, id, new.token(), "user", Confirmed)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn aliases_retain_withdrawal_and_replacement_starts_without_evidence() {
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::new(dir.path());
    let original = store
        .reflect_guarded(Global, "origin", claim())
        .await
        .unwrap();
    let id = &original.id;
    store
        .record_feedback_guarded(Global, id, original.token(), "user", Confirmed)
        .await
        .unwrap();
    let revised = store
        .update_lesson_aliases(Global, id, original.token(), vec!["padded".into()])
        .await
        .unwrap();
    assert_eq!(revised.token(), original.token());
    assert!(
        store
            .recall_lessons(Global, "answer")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.recall_lessons(Global, "padded").await.unwrap().len(),
        1
    );
    let revoked = store
        .record_feedback_guarded(Global, id, original.token(), "withdraw", Corrected)
        .await
        .unwrap();
    let mut alternative = claim();
    alternative.triggers.push("extra".into());
    alternative.title = "Renamed advice".into();
    assert!(
        store
            .reflect_guarded(Global, "other", alternative.clone())
            .await
            .is_err()
    );
    assert!(
        store
            .reflect(Global, "legacy", alternative.clone())
            .await
            .is_err()
    );
    assert!(
        store
            .update_lesson_aliases(Global, id, original.token(), alternative.triggers.clone())
            .await
            .is_err()
    );
    let renamed = store
        .update_lesson_aliases(Global, id, revoked.token(), alternative.triggers.clone())
        .await
        .unwrap();
    assert_eq!(renamed.status, Some(Contradicted));
    assert!(
        store
            .recall_lessons(Global, "extra")
            .await
            .unwrap()
            .is_empty()
    );
    alternative.content = "Reject whitespace in usernames".into();
    let replacement = store
        .reflect_guarded(Global, "other", alternative)
        .await
        .unwrap();
    assert_ne!(replacement.id, *id);
    assert_ne!(replacement.token(), renamed.token());
    assert_eq!(
        (
            replacement.successes,
            replacement.failures,
            replacement.status
        ),
        (0, 0, None)
    );
    assert!(
        store
            .record_feedback_guarded(Global, &replacement.id, renamed.token(), "late", Confirmed)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn pre_upgrade_alias_id_survives_migration_and_cannot_be_forked() {
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::new(dir.path());
    let initial = store.reflect(Global, "session", claim()).await.unwrap();
    let (mut pending, _) = store.pending(Global, Utc::now()).await.unwrap();
    let item = pending.remove(&initial.id).unwrap();
    let legacy_id = |exp: &Experience| {
        let identity =
            serde_json::to_string(&(Global, None::<String>, None::<SectionId>, exp)).unwrap();
        format!("lesson_{}", digest(&identity))
    };
    let id = legacy_id(&item.experience);
    pending.insert(id.clone(), item.clone());
    let mut duplicate = item;
    duplicate.experience.title = "Old duplicate".into();
    let other_id = legacy_id(&duplicate.experience);
    pending.insert(other_id.clone(), duplicate);
    let path = store.candidates_path(Global).unwrap();
    store.write_json_file(path.clone(), &pending).await.unwrap();
    assert!(store.read_lesson(Global, &id).await.is_err());
    assert!(store.reflect_guarded(Global, "new", claim()).await.is_err());
    assert!(store.forget_lesson(Global, &other_id).await.unwrap());
    let protected = store.read_lesson(Global, &id).await.unwrap();
    let updated = store
        .update_lesson_aliases(Global, &id, protected.token(), vec!["padded".into()])
        .await
        .unwrap();
    assert_eq!(updated.id, id);
    let active = store
        .record_feedback_guarded(Global, &id, updated.token(), "review", Confirmed)
        .await
        .unwrap();
    let migrated = store
        .reflect_guarded(Global, "other", claim())
        .await
        .unwrap();
    assert_eq!(migrated.id, id);
    assert_eq!(migrated.token(), active.token());
    assert_eq!(
        store
            .recall_lessons_guarded(Global, "padded")
            .await
            .unwrap()
            .len(),
        1
    );
}
