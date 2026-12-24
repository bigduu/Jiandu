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

fn check(n: usize, kind: &str, passed: bool) -> LessonCheck {
    serde_json::from_value(json!({
        "case_id": format!("{n:064x}"), "kind":kind, "passed":passed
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
            .lesson_validation(Section, id, row.token())
            .await
            .is_err()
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
    let other = MemoryStore::new(dir.path()).for_section(&project, &section);
    let (pad, trim) = tokio::join!(
        store.set_lesson_examples(Section, id, row.token(), examples("pad")),
        other.set_lesson_examples(Section, id, row.token(), examples("trim"))
    );
    assert_ne!(pad.is_ok(), trim.is_ok());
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
        assert!(other.lesson_validation(scope, id, token).await.is_err());
        assert!(
            other
                .record_lesson_check(scope, id, token, check(1, "positive", true))
                .await
                .is_err()
        );
    }
    store
        .record_lesson_check(Section, id, row.token(), check(1, "positive", true))
        .await
        .unwrap();
    assert_eq!(
        other
            .lesson_validation(Section, id, row.token())
            .await
            .unwrap()
            .positive,
        1
    );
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
            .lesson_validation(Section, id, row.token())
            .await
            .is_err()
    );
    assert!(
        store
            .lesson_validation(Section, id, retired.token())
            .await
            .is_err()
    );
    assert!(
        store
            .forget_lesson_guarded(Section, id, retired.token())
            .await
            .unwrap()
    );
    assert!(!path.exists());
    assert!(
        other
            .record_lesson_check(Section, id, row.token(), check(2, "negative", true))
            .await
            .is_err()
    );
    assert!(!path.exists());
}

async fn confirmed_project(dir: &std::path::Path) -> (MemoryStore, Reflection) {
    let store = MemoryStore::new(dir).for_project(&ProjectId::parse("app").unwrap());
    let row = store
        .reflect_guarded(Project, "origin", claim())
        .await
        .unwrap();
    store
        .record_feedback_guarded(Project, &row.id, row.token(), "user", Confirmed)
        .await
        .unwrap();
    store
        .set_lesson_examples(Project, &row.id, row.token(), examples("pad"))
        .await
        .unwrap();
    (store, row)
}

#[tokio::test]
async fn concurrent_checks_cannot_restore_a_withdrawn_or_blocked_generation() {
    let dir = tempfile::tempdir().unwrap();
    let (a, row) = confirmed_project(dir.path()).await;
    let b = MemoryStore::new(dir.path()).for_project(&ProjectId::parse("app").unwrap());
    let id = &row.id;
    let token = row.token();
    let (p, n) = tokio::join!(
        a.record_lesson_check(Project, id, token, check(1, "positive", true)),
        b.record_lesson_check(Project, id, token, check(2, "negative", true))
    );
    p.unwrap();
    n.unwrap();
    let grade = a
        .record_lesson_check(Project, id, token, check(3, "regression", true))
        .await
        .unwrap();
    assert_eq!(grade.tier, LessonTier::Verified);
    let (pass, fail) = tokio::join!(
        a.record_lesson_check(Project, id, token, check(4, "positive", true)),
        b.record_lesson_check(Project, id, token, check(4, "positive", false))
    );
    pass.unwrap();
    assert_eq!(fail.unwrap().tier, LessonTier::Blocked);
    assert_eq!(
        a.lesson_validation(Project, id, token).await.unwrap().tier,
        LessonTier::Blocked
    );
    let (withdrawal, late) = tokio::join!(
        a.record_feedback_guarded(Project, id, token, "correct", Corrected),
        b.record_lesson_check(Project, id, token, check(5, "negative", true))
    );
    if let Ok(grade) = late {
        assert_eq!(grade.tier, LessonTier::Blocked);
    }
    let withdrawn = withdrawal.unwrap();
    assert!(a.lesson_validation(Project, id, token).await.is_err());
    let fresh = b
        .record_feedback_guarded(Project, id, withdrawn.token(), "review", Confirmed)
        .await
        .unwrap();
    assert!(
        a.lesson_validation(Project, id, fresh.token())
            .await
            .is_err()
    );
    a.set_lesson_examples(Project, id, fresh.token(), examples("trim"))
        .await
        .unwrap();
    assert!(
        b.record_lesson_check(Project, id, token, check(9, "negative", false))
            .await
            .is_err()
    );
    assert_eq!(
        a.lesson_validation(Project, id, fresh.token())
            .await
            .unwrap(),
        LessonValidation {
            tier: LessonTier::Candidate,
            positive: 0,
            negative: 0,
            regression: 0
        }
    );
}

#[tokio::test]
async fn legacy_examples_start_ungraded_and_invalid_history_fails_closed() {
    let dir = tempfile::tempdir().unwrap();
    let (store, row) = confirmed_project(dir.path()).await;
    let path = store.examples_path(Project, Some("app"), &row.id);
    let mut state = json!({"generation":row.token(), "examples":examples("pad")});
    fs::write(&path, state.to_string()).await.unwrap();
    let read = || store.lesson_validation(Project, &row.id, row.token());
    assert_eq!(read().await.unwrap().tier, LessonTier::Candidate);
    let tuple = json!([row.token(), state["examples"]]);
    fs::write(&path, tuple.to_string()).await.unwrap();
    assert_eq!(read().await.unwrap_err().kind(), io::ErrorKind::InvalidData);
    for side in ["positive", "negative"] {
        let duplicate = state.to_string().replace(
            &format!(r#""{side}":"#),
            &format!(r#""{side}":[],"{side}":"#),
        );
        fs::write(&path, duplicate).await.unwrap();
        assert_eq!(read().await.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
    let case = json!({"case_id":"a".repeat(64), "kind":"positive"});
    for invalid in [
        json!([[case], false]),
        json!({"passes":[[case["case_id"], "positive"]], "blocked":false}),
        json!({"passes":[case, case], "blocked":false}),
        json!({"passes":[], "blocked":false, "tier":"skill_ready"}),
        json!({"passes":[]}),
        json!({"passes":[{"case_id":"bad","kind":"positive"}], "blocked":false}),
    ] {
        state["validation"] = invalid;
        fs::write(&path, state.to_string()).await.unwrap();
        assert_eq!(read().await.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
    fs::write(&path, vec![b' '; 256 * 1024 + 1]).await.unwrap();
    assert_eq!(read().await.unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[tokio::test]
async fn full_validation_history_accepts_a_new_failure_without_evicting_passes() {
    let dir = tempfile::tempdir().unwrap();
    let (store, row) = confirmed_project(dir.path()).await;
    let record = |n, passed| {
        store.record_lesson_check(Project, &row.id, row.token(), check(n, "positive", passed))
    };
    for n in 0..256 {
        record(n, true).await.unwrap();
    }
    assert_eq!(record(0, true).await.unwrap().positive, 256);
    assert_eq!(
        record(256, true).await.unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
    let grade = record(256, false).await.unwrap();
    assert_eq!(grade.tier, LessonTier::Blocked);
    assert_eq!(grade.positive, 256);
    assert_eq!(record(256, true).await.unwrap(), grade);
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

async fn section_skill(store: &MemoryStore, content: &str) -> (Reflection, SkillRef) {
    let experience = Experience {
        content: content.to_owned(),
        ..claim()
    };
    let row = store
        .reflect_guarded(Section, "origin", experience)
        .await
        .unwrap();
    store
        .record_feedback_guarded(Section, &row.id, row.token(), "publish", Confirmed)
        .await
        .unwrap();
    store
        .set_lesson_examples(Section, &row.id, row.token(), examples("pad"))
        .await
        .unwrap();
    for (n, kind) in ["positive", "positive", "negative", "negative", "regression"]
        .into_iter()
        .enumerate()
    {
        store
            .record_lesson_check(Section, &row.id, row.token(), check(n, kind, true))
            .await
            .unwrap();
    }
    let skill = serde_json::from_value(json!({"id":row.id,"generation":row.token()})).unwrap();
    (row, skill)
}

#[tokio::test]
async fn rollout_erasure_retires_only_the_affected_lanes_and_never_reuses_a_generation() {
    let dir = tempfile::tempdir().unwrap();
    let base = MemoryStore::new(dir.path());
    let project = ProjectId::parse("app").unwrap();
    let section = SectionId::parse("team").unwrap();
    let store = base.for_section(&project, &section);
    let (original, stable) = section_skill(&store, "Preserve whitespace").await;
    let (new, trial) = section_skill(&store, "Preserve leading spaces").await;
    let assigned = store
        .set_skill_rollout(
            Section,
            "team-1",
            None,
            Some(stable.clone()),
            Some(trial.clone()),
            1,
        )
        .await
        .unwrap();
    let separate = store
        .set_skill_rollout(Section, "team-2", None, Some(stable.clone()), None, 0)
        .await
        .unwrap();
    let another = store
        .set_skill_rollout(Section, "team-3", None, Some(trial.clone()), None, 0)
        .await
        .unwrap();
    for (other, scope) in [
        (store.clone(), Project),
        (
            base.for_section(&project, &SectionId::parse("other").unwrap()),
            Section,
        ),
        (
            base.for_section(&ProjectId::parse("other").unwrap(), &section),
            Section,
        ),
    ] {
        assert_eq!(
            other.skill_rollout(scope, "team-1").await.unwrap(),
            SkillRollout::default()
        );
        assert!(
            other
                .set_skill_rollout(scope, "team-1", None, Some(stable.clone()), None, 0)
                .await
                .is_err()
        );
    }
    let path = store
        .resolver
        .state_dir(Section, Some("app"))
        .join("skill-rollouts.json");
    let contents = fs::read_to_string(&path).await.unwrap();
    for row in [&original, &new] {
        assert!(contents.contains(&row.id));
        assert!(!contents.contains(&row.experience.content));
    }
    assert!(
        store
            .forget_lesson_guarded(Section, &new.id, new.token())
            .await
            .unwrap()
    );
    assert!(!fs::read_to_string(&path).await.unwrap().contains(&new.id));
    let restarted = MemoryStore::new(dir.path()).for_section(&project, &section);
    let (replacement, _) = section_skill(&restarted, &new.experience.content).await;
    assert_eq!(replacement.id, new.id);
    assert_ne!(replacement.token(), new.token());
    for (lane, previous) in [("team-1", assigned), ("team-3", another)] {
        let current = restarted.skill_rollout(Section, lane).await.unwrap();
        assert!(current.revision.is_some());
        assert_ne!(current.revision, previous.revision);
        assert_eq!(
            current,
            SkillRollout {
                revision: current.revision.clone(),
                ..Default::default()
            }
        );
        assert!(
            restarted
                .set_skill_rollout(
                    Section,
                    lane,
                    current.revision.as_deref(),
                    Some(trial.clone()),
                    None,
                    0
                )
                .await
                .is_err()
        );
    }
    assert_eq!(
        restarted.skill_rollout(Section, "team-2").await.unwrap(),
        separate
    );
}

#[tokio::test]
async fn corrupt_or_missing_trial_data_never_routes_to_stable() {
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::new(dir.path()).for_section(
        &ProjectId::parse("app").unwrap(),
        &SectionId::parse("team").unwrap(),
    );
    let (_, stable) = section_skill(&store, "Preserve whitespace").await;
    let (new, trial) = section_skill(&store, "Preserve leading spaces").await;
    let staged = store
        .set_skill_rollout(Section, "team", None, Some(stable), Some(trial), 30)
        .await
        .unwrap();
    let path = store.examples_path(Section, Some("app"), &new.id);
    fs::write(&path, "{").await.unwrap();
    assert_eq!(
        store
            .skill_rollout(Section, "team")
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidData
    );
    fs::remove_file(path).await.unwrap();
    assert_eq!(
        store.skill_rollout(Section, "team").await.unwrap(),
        SkillRollout {
            revision: staged.revision,
            ..Default::default()
        }
    );

    let path = store
        .resolver
        .state_dir(Section, Some("app"))
        .join("skill-rollouts.json");
    let data: serde_json::Value = serde_json::from_slice(&fs::read(&path).await.unwrap()).unwrap();
    let mut partial = data.clone();
    partial[0][1].as_object_mut().unwrap().remove("trial");
    partial[0][1]["percent"] = json!(0);
    for bad in [
        partial,
        json!([data[0], data[0]]),
        json!([["team",{"revision":"abc","percent":0}]]),
    ] {
        fs::write(&path, bad.to_string()).await.unwrap();
        assert_eq!(
            store
                .skill_rollout(Section, "team")
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(
            store
                .set_skill_rollout(Section, "team", None, None, None, 0)
                .await
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        assert_eq!(fs::read_to_string(&path).await.unwrap(), bad.to_string());
    }
}

#[tokio::test]
async fn rollout_capacity_preserves_tombstones_and_existing_lane_updates() {
    let dir = tempfile::tempdir().unwrap();
    let store = MemoryStore::new(dir.path()).for_section(
        &ProjectId::parse("app").unwrap(),
        &SectionId::parse("team").unwrap(),
    );
    let (_, skill) = section_skill(&store, "Preserve whitespace").await;
    let first = store
        .set_skill_rollout(Section, "team", None, Some(skill), None, 0)
        .await
        .unwrap();
    for i in 1..128 {
        store
            .set_skill_rollout(Section, &format!("team{i:060}"), None, None, None, 0)
            .await
            .unwrap();
    }
    assert_eq!(
        store
            .set_skill_rollout(Section, "extra", None, None, None, 0)
            .await
            .unwrap_err()
            .kind(),
        io::ErrorKind::InvalidInput
    );
    let off = store
        .set_skill_rollout(Section, "team", first.revision.as_deref(), None, None, 0)
        .await
        .unwrap();
    assert_ne!(off.revision, first.revision);
    assert_eq!(store.skill_rollout(Section, "team").await.unwrap(), off);
}
