//! Private host checks are independent of lesson feedback, promotion and recall.
use super::*;
use examples::Object;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", try_from = "String")]
enum CheckKind {
    Positive,
    Negative,
    Regression,
}

impl TryFrom<String> for CheckKind {
    type Error = &'static str;

    fn try_from(kind: String) -> Result<Self, Self::Error> {
        match kind.as_str() {
            "positive" => Ok(Self::Positive),
            "negative" => Ok(Self::Negative),
            "regression" => Ok(Self::Regression),
            _ => Err("invalid lesson check kind"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    #[serde(deserialize_with = "case_id")]
    case_id: String,
    kind: CheckKind,
}

fn case_id<'de, D: serde::Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    let id = String::deserialize(d)?;
    if id.len() != 64 || !id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(serde::de::Error::custom(
            "expected a lowercase SHA-256 case ID",
        ));
    }
    Ok(id)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LessonCheck {
    #[serde(flatten)]
    case: Case,
    passed: bool,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ValidationEvidence {
    #[serde(deserialize_with = "distinct_passes")]
    passes: Vec<Case>,
    blocked: bool,
}

fn distinct_passes<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Case>, D::Error> {
    let passes: Vec<_> = Vec::<Object<Case>>::deserialize(d)?
        .into_iter()
        .map(|Object(case)| case)
        .collect();
    let mut seen = HashSet::new();
    if passes.len() > EVIDENCE_LIMIT || passes.iter().any(|case| !seen.insert(&case.case_id)) {
        return Err(serde::de::Error::custom("invalid lesson check history"));
    }
    Ok(passes)
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LessonTier {
    Candidate,
    Verified,
    SkillReady,
    Blocked,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct LessonValidation {
    pub tier: LessonTier,
    pub positive: usize,
    pub negative: usize,
    pub regression: usize,
}

impl ValidationEvidence {
    fn record(&mut self, check: LessonCheck) -> io::Result<bool> {
        // A failed replay must still revoke readiness at the pass limit.
        if !check.passed {
            let before = self.passes.len();
            self.passes
                .retain(|case| case.case_id != check.case.case_id);
            let changed = !self.blocked || before != self.passes.len();
            self.blocked = true;
            return Ok(changed);
        }
        if self.blocked
            || self
                .passes
                .iter()
                .any(|case| case.case_id == check.case.case_id)
        {
            return Ok(false);
        }
        if self.passes.len() >= EVIDENCE_LIMIT {
            return Err(invalid("lesson check limit reached"));
        }
        self.passes.push(check.case);
        Ok(true)
    }

    pub(super) fn grade(&self) -> LessonValidation {
        let (mut positive, mut negative, mut regression) = (0, 0, 0);
        for case in &self.passes {
            match case.kind {
                CheckKind::Positive => positive += 1,
                CheckKind::Negative => negative += 1,
                CheckKind::Regression => regression += 1,
            }
        }
        let tier = match (positive, negative, regression) {
            _ if self.blocked => LessonTier::Blocked,
            (2.., 2.., 1..) => LessonTier::SkillReady,
            (1.., 1.., 1..) => LessonTier::Verified,
            _ => LessonTier::Candidate,
        };
        LessonValidation {
            tier,
            positive,
            negative,
            regression,
        }
    }
}

impl MemoryStore {
    pub async fn lesson_validation(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: &str,
    ) -> io::Result<LessonValidation> {
        self.validate_lesson(scope, id, generation, None).await
    }

    pub async fn record_lesson_check(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: &str,
        check: LessonCheck,
    ) -> io::Result<LessonValidation> {
        self.validate_lesson(scope, id, generation, Some(check))
            .await
    }

    async fn validate_lesson(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: &str,
        check: Option<LessonCheck>,
    ) -> io::Result<LessonValidation> {
        let key = self.examples_key(scope)?;
        let id = validate_memory_id(id)?;
        // Serialize reads with withdrawal, forget and competing host processes.
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        let mut row = self
            .current_examples(scope, key, id, generation)
            .await?
            .ok_or_else(|| invalid("lesson requires assigned examples"))?;
        if let Some(check) = check
            && row.validation.record(check)?
        {
            self.write_json_file(self.examples_path(scope, key, id), &row)
                .await?;
        }
        Ok(row.validation.grade())
    }
}
