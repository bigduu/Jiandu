use super::{Host, Value, json};

const READ: &str = "skill_rollout";
const SET: &str = "set_skill_rollout";

fn lane() -> Value {
    json!(["project", "import-v2"])
}

fn check(skill: &Value, n: usize, kind: &str, passed: bool) -> Value {
    json!(["project", skill["id"], skill["generation"], {
        "case_id":format!("{n:064x}"), "kind":kind, "passed":passed
    }])
}

fn ready(host: &mut Host, kind: &str, content: &str) -> Value {
    let row = host.call(
        "reflect_guarded",
        json!(["project", "session", {
            "kind":kind, "title":"Import", "content":content, "triggers":["import"]
        }]),
    );
    let id = &row["ok"]["id"];
    let active = host.call(
        "record_feedback_guarded",
        json!([
            "project",
            id,
            row["ok"]["generation"],
            "publish",
            "confirmed"
        ]),
    );
    assert_eq!(active["ok"]["status"], "active");
    let generation = &active["ok"]["generation"];
    let skill = json!({"id":id,"generation":generation});
    assert_eq!(
        host.call(
            "set_lesson_examples",
            json!(["project", id, generation, {
                "positive":[["import"]], "negative":[["font"]]
            }])
        )["ok"],
        true
    );
    let mut grade = Value::Null;
    for (n, kind) in ["positive", "negative", "regression", "negative", "positive"]
        .into_iter()
        .enumerate()
    {
        if n == 4 {
            assert_eq!(grade["tier"], "verified");
            assert_eq!(
                host.call(SET, json!(["project", "probe", null, skill, null, 0]))["kind"],
                "InvalidInput"
            );
        }
        grade = host.call("record_lesson_check", check(&skill, n, kind, true))["ok"].take();
    }
    assert_eq!(grade["tier"], "skill_ready");
    skill
}

fn empty(revision: &Value) -> Value {
    json!({"ok":{"revision":revision,"stable":null,"trial":null,"percent":0}})
}

#[test]
fn competing_hosts_cannot_overwrite_a_lane_or_revive_a_disabled_revision() {
    let root = tempfile::tempdir().unwrap();
    let mut a = Host::start(root.path());
    let mut b = Host::start(root.path());
    assert_eq!(
        a.call("learning_capabilities", json!([]))["ok"]["skill_rollout"],
        1
    );
    assert_eq!(b.call(READ, lane()), empty(&Value::Null));
    let stable = ready(&mut a, "procedure", "Check headers");
    let trial = ready(&mut a, "procedure", "Check headers and file size");
    let first = a.call(SET, json!(["project", "import-v2", null, stable, null, 0]));
    let revision = &first["ok"]["revision"];
    assert!(!revision.as_str().unwrap().is_empty());
    assert_eq!(b.call(READ, lane()), first);
    let update = |percent| json!(["project", "import-v2", revision, stable, trial, percent]);
    let barrier = std::sync::Barrier::new(2);
    let race = |host: &mut Host, percent| {
        let args = update(percent);
        barrier.wait();
        host.call(SET, args)
    };
    let (one, two) = std::thread::scope(|s| {
        let join = s.spawn(|| race(&mut a, 25));
        let other = race(&mut b, 100);
        (join.join().unwrap(), other)
    });
    let (winner, loser, percent) = if one.get("ok").is_some() {
        (one, two, 25)
    } else {
        (two, one, 100)
    };
    let next = &winner["ok"]["revision"];
    assert_ne!(next, revision);
    assert_eq!(
        winner,
        json!({"ok":{"revision":next,"stable":stable,"trial":trial,"percent":percent}})
    );
    assert_eq!(loser["kind"], "InvalidInput");
    assert_eq!(a.call(READ, lane()), winner);
    let retry = json!(["project", "import-v2", next, stable, trial, percent]);
    assert_eq!(b.call(SET, retry.clone()), winner);
    let off = a.call(SET, json!(["project", "import-v2", next, null, null, 0]));
    let tombstone = &off["ok"]["revision"];
    assert!(tombstone.is_string());
    assert_ne!(tombstone, next);
    let mut restarted = Host::start(root.path());
    assert_eq!(restarted.call(SET, retry)["kind"], "InvalidInput");
    assert_eq!(
        restarted.call(SET, json!(["project", "import-v2", null, stable, null, 0]))["kind"],
        "InvalidInput"
    );
    assert_eq!(restarted.call(READ, lane()), empty(tombstone));
}

#[test]
fn blocked_trial_rolls_back_but_withdrawal_or_stable_failure_disables_the_lane() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::start(root.path());
    let stable = ready(&mut host, "procedure", "Check headers");
    let trial = ready(&mut host, "procedure", "Check headers and file size");
    let update = |rev: &Value| json!(["project", "import-v2", rev, stable, trial, 100]);
    let staged = host.call(SET, update(&Value::Null));
    let revision = &staged["ok"]["revision"];
    assert!(revision.is_string());
    assert_eq!(host.call(READ, lane()), staged);
    assert_eq!(
        host.call("record_lesson_check", check(&trial, 2, "regression", false))["ok"]["tier"],
        "blocked"
    );
    drop(host);
    let mut host = Host::start(root.path());
    assert_eq!(
        host.call(READ, lane()),
        json!({"ok":{"revision":revision,"stable":stable,"trial":null,"percent":0}})
    );
    assert_eq!(host.call(SET, update(revision))["kind"], "InvalidInput");
    let withdraw = json!([
        "project",
        trial["id"],
        trial["generation"],
        "withdraw",
        "corrected"
    ]);
    assert_eq!(
        host.call("record_feedback_guarded", withdraw)["ok"]["status"],
        "contradicted"
    );
    assert_eq!(host.call(READ, lane()), empty(revision));
    let set = host.call(
        SET,
        json!(["project", "import-v2", revision, stable, null, 0]),
    );
    assert_eq!(set["ok"]["stable"], stable);
    assert_eq!(
        host.call(
            "record_lesson_check",
            check(&stable, 2, "regression", false)
        )["ok"]["tier"],
        "blocked"
    );
    assert_eq!(host.call(READ, lane()), empty(&set["ok"]["revision"]));
}

#[test]
fn malformed_rollouts_cannot_authorize_a_lane() {
    let root = tempfile::tempdir().unwrap();
    let mut host = Host::start(root.path());
    let skill = ready(&mut host, "procedure", "Check headers");
    let trial = ready(&mut host, "procedure", "Check headers and file size");
    let lesson = ready(&mut host, "lesson", "File size limit");
    let id = &skill["id"];
    let token = &skill["generation"];
    for args in [
        json!(["global", "x", null, null, null, 0]),
        json!([{"project":null},"x",null,null,null,0]),
        json!(["section", "x", null, null, null, 0]),
        json!(["project", "import-v2", null, skill, null]),
        json!(["project", "import-v2", null, skill, null, 0, 0]),
        json!(["project", "import-v2", null, lesson, null, 0]),
        json!(["project", "import-v2", null, null, skill, 10]),
        json!(["project", "import-v2", null, skill, skill, 100]),
        json!(["project", "import-v2", null, skill, trial, 0]),
        json!(["project", "import-v2", null, skill, trial, 101]),
        json!(["project", "import-v2", null, skill, trial, -1]),
        json!(["project", "import-v2", null, skill, trial, 0.5]),
        json!(["project", "import-v2", null, skill, null, 1]),
        json!(["project", "import-v2", null, skill, null, 0.0]),
        json!(["project", "import-v2", null, [id, token], null, 0]),
        json!(["project","import-v2",null,{"id":id,"generation":token,"extra":1},null,0]),
        json!(["project","import-v2",null,{"id":id,"generation":lesson["generation"]},null,0]),
        json!(["project","import-v2",null,{"id":format!(" {id}"),"generation":token},null,0]),
    ] {
        assert_eq!(
            host.call(SET, args.clone())["kind"],
            "InvalidInput",
            "{args}"
        );
    }
    let duplicate = format!(
        r#"{{"project":"app","method":"{SET}","args":["project","import-v2",null,{{"id":{id},"id":{id},"generation":{token}}},null,0]}}"#
    );
    assert_eq!(host.raw(&duplicate)["kind"], "InvalidInput");
    for name in ["", "UP", " a", "a ", "../x", "天气", &"a".repeat(65)] {
        assert_eq!(
            host.call(READ, json!(["project", name]))["kind"],
            "InvalidInput"
        );
        assert_eq!(
            host.call(SET, json!(["project", name, null, skill, null, 0]))["kind"],
            "InvalidInput"
        );
    }
    assert_eq!(host.call(READ, lane()), empty(&Value::Null));
}
