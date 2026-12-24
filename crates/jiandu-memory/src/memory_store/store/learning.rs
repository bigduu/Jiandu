//! Session notes remain working memory. Reflections live outside the indexes
//! until a host supplies evidence. Once promoted, the Markdown topic is the
//! only authority. Neither access logs nor model confidence are evidence.
mod examples;
mod guarded;
mod rollout;
mod validation;
pub use examples::{LessonApplicability, LessonExamples};
pub use rollout::{SkillRef, SkillRollout};
pub use validation::{LessonCheck, LessonTier, LessonValidation};
#[cfg(test)]
mod guarded_tests;
use super::*;
use chrono::{DateTime, Duration, Utc};

pub(super) const TRIGGER_FILE: &str = "triggers.json";
const CANDIDATE_LIMIT: usize = 128;
const EVIDENCE_LIMIT: usize = 256;
const MIN_STRENGTH: f64 = 0.25;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LearningKind {
    Fact,
    Preference,
    Constraint,
    Procedure,
    Decision,
    Lesson,
}

impl LearningKind {
    fn horizon(self) -> Option<u32> {
        match self {
            Self::Fact => Some(14),
            Self::Decision => Some(90),
            Self::Procedure | Self::Lesson => Some(180),
            Self::Preference | Self::Constraint => None,
        }
    }

    fn topic_type(self) -> DurableMemoryType {
        match self {
            Self::Preference => DurableMemoryType::User,
            Self::Lesson | Self::Constraint => DurableMemoryType::Feedback,
            _ => DurableMemoryType::Reference,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Experience {
    pub kind: LearningKind,
    pub title: String,
    /// One actionable observation, never a transcript.
    pub content: String,
    pub triggers: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Feedback {
    Confirmed,
    Verified,
    Failed,
    Corrected,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LearningEvidence {
    pub kind: LearningKind,
    pub triggers: Vec<String>,
    pub first_seen: DateTime<Utc>,
    pub last_verified: Option<DateTime<Utc>>,
    pub half_life_days: Option<u32>,
    pub successes: u32,
    pub failures: u32,
    pub confirmed: bool,
    // Hash host identifiers to avoid copying session/event names into prompts.
    observations: Vec<String>,
    outcomes: BTreeMap<String, Feedback>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    guard: Option<DecisionGuard>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct DecisionGuard {
    generation: String,
    // Fingerprint of the last generation-changing request. A lost reply may
    // acknowledge that exact event, but must never disclose the new token.
    retry: Option<String>,
    // Only old topic IDs included the trigger list.
    original_triggers: Option<Vec<String>>,
}

fn fresh_token() -> io::Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| io::Error::other("lesson generation unavailable"))?;
    Ok(format!("{:032x}", u128::from_le_bytes(bytes)))
}

impl DecisionGuard {
    fn new() -> io::Result<Self> {
        Ok(Self {
            generation: fresh_token()?,
            retry: None,
            original_triggers: None,
        })
    }

    fn fingerprint(generation: &str, event: &str, outcome: Feedback) -> String {
        digest(&format!("{generation}\0{event}\0{outcome:?}"))
    }

    fn advance(&mut self, receipt: Option<(&str, Feedback)>) -> io::Result<()> {
        self.retry =
            receipt.map(|(event, outcome)| Self::fingerprint(&self.generation, event, outcome));
        self.generation = fresh_token()?;
        Ok(())
    }
}

impl LearningEvidence {
    pub(super) fn is_guarded(&self) -> bool {
        self.guard.is_some()
    }

    fn generation(&self) -> Option<String> {
        self.guard.as_ref().map(|guard| guard.generation.clone())
    }

    fn protect(&mut self) -> io::Result<bool> {
        if self.is_guarded() {
            return Ok(false);
        }
        self.guard = Some(DecisionGuard::new()?);
        Ok(true)
    }

    fn authorize(
        &self,
        generation: Option<&str>,
        event: &str,
        outcome: Feedback,
    ) -> io::Result<()> {
        match (&self.guard, generation) {
            (None, None) => Ok(()),
            (Some(guard), Some(token)) if guard.generation == token => Ok(()),
            (Some(guard), Some(token))
                if guard.retry.as_deref()
                    == Some(&DecisionGuard::fingerprint(token, event, outcome))
                    && self.outcomes.get(&digest(event)) == Some(&outcome) =>
            {
                Ok(())
            }
            _ => Err(invalid("missing or stale lesson generation")),
        }
    }

    pub fn strength(&self, now: DateTime<Utc>) -> f64 {
        let Some(last) = self.last_verified else {
            return 0.0;
        };
        let Some(days) = self.half_life_days else {
            return 1.0;
        };
        let age = (now - last).num_seconds().max(0) as f64;
        2f64.powf(-age / (86400.0 * days.max(1) as f64))
    }

    fn record(&mut self, event: &str, feedback: Feedback, now: DateTime<Utc>) -> io::Result<bool> {
        let receipt = digest(event);
        if let Some(previous) = self.outcomes.get(&receipt) {
            if *previous != feedback {
                return Err(invalid("event already has a different outcome"));
            }
            return Ok(false);
        }
        // Reserve room to suspend a full lesson and then withdraw it. Never
        // evict an old receipt: a replay must not restore a suspended lesson.
        let limit = match feedback {
            Feedback::Verified | Feedback::Confirmed => EVIDENCE_LIMIT,
            Feedback::Failed => EVIDENCE_LIMIT + 1,
            Feedback::Corrected => EVIDENCE_LIMIT + 2,
        };
        if self.outcomes.len() >= limit {
            return Err(invalid("evidence limit reached; review this lesson"));
        }
        self.outcomes.insert(receipt, feedback);
        match feedback {
            Feedback::Verified | Feedback::Confirmed => {
                self.confirmed |= feedback == Feedback::Confirmed;
                if self.successes > 0 && self.promotable() {
                    self.half_life_days = self.half_life_days.map(|d| d.saturating_mul(2).min(720));
                }
                self.last_verified = Some(now);
                self.successes += 1;
            }
            Feedback::Failed | Feedback::Corrected => {
                self.failures += 1;
                self.confirmed = false;
                self.half_life_days = self.half_life_days.map(|d| (d / 2).max(1));
            }
        }
        Ok(true)
    }

    fn promotable(&self) -> bool {
        self.confirmed || (self.half_life_days.is_some() && self.successes >= self.failures + 2)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Candidate {
    experience: Experience,
    evidence: LearningEvidence,
}

type Candidates = BTreeMap<String, Candidate>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reflection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<String>,
    pub id: String,
    pub experience: Experience,
    /// None means short-term only, outside all durable views.
    pub status: Option<DurableMemoryStatus>,
    pub observations: usize,
    pub successes: u32,
    pub failures: u32,
    pub expires_at: Option<DateTime<Utc>>,
}

impl Candidate {
    fn snapshot(&self, id: &str, status: Option<DurableMemoryStatus>) -> Reflection {
        Reflection {
            generation: self.evidence.generation(),
            id: id.to_owned(),
            experience: self.experience.clone(),
            status,
            observations: self.evidence.observations.len(),
            successes: self.evidence.successes,
            failures: self.evidence.failures,
            expires_at: status
                .is_none()
                .then(|| self.evidence.first_seen + Duration::days(7)),
        }
    }

    fn from_topic(doc: &DurableMemoryDocument) -> io::Result<Self> {
        let meta = &doc.frontmatter;
        let evidence = meta
            .learning
            .clone()
            .ok_or_else(|| invalid("not a learned topic"))?;
        let experience = Experience {
            kind: evidence.kind,
            title: meta.title.clone(),
            content: doc.body.clone(),
            triggers: evidence.triggers.clone(),
        };
        // Editing a claim via legacy merge/restore must never transfer trust.
        if !evidence.matches_id(
            meta.scope,
            meta.project_key.as_deref(),
            meta.section_id.as_ref(),
            &experience,
            &meta.id,
        )? {
            return Err(invalid(
                "lesson content changed; reflect on the new claim separately",
            ));
        }
        Ok(Self {
            experience,
            evidence,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Lesson {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<String>,
    pub id: String,
    pub scope: MemoryScope,
    pub title: String,
    pub content: String,
    pub score: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RetentionReport {
    pub expired: usize,
    pub stale: usize,
    pub archived: usize,
}

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

// Fits all 192 escaped example terms plus a full validation history,
// or a full scope's rollout assignments.
async fn read_learning_state<T: serde::de::DeserializeOwned>(
    path: PathBuf,
) -> io::Result<Option<T>> {
    use tokio::io::AsyncReadExt;
    const LIMIT: u64 = 256 * 1024;
    let file = match fs::File::open(path).await {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    file.take(LIMIT + 1).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 > LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "oversized learning state",
        ));
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid learning state"))
}

fn digest(value: &str) -> String {
    format!("{:x}", Sha256::digest(value.as_bytes()))
}
fn lesson_id(
    scope: MemoryScope,
    project: Option<&str>,
    section: Option<&SectionId>,
    exp: &Experience,
) -> io::Result<String> {
    let identity = serde_json::to_string(&(scope, project, section, exp.kind, &exp.content))?;
    Ok(format!("lesson_{}", digest(&identity)))
}

impl LearningEvidence {
    fn matches_id(
        &self,
        scope: MemoryScope,
        project: Option<&str>,
        section: Option<&SectionId>,
        exp: &Experience,
        id: &str,
    ) -> io::Result<bool> {
        if lesson_id(scope, project, section, exp)? == id {
            return Ok(true);
        }
        let mut original = exp.clone();
        if let Some(triggers) = self
            .guard
            .as_ref()
            .and_then(|g| g.original_triggers.as_ref())
        {
            original.triggers.clone_from(triggers);
        }
        let identity = serde_json::to_string(&(scope, project, section, original))?;
        Ok(format!("lesson_{}", digest(&identity)) == id)
    }
}

impl MemoryStore {
    fn learning_key(&self, scope: MemoryScope) -> io::Result<Option<&str>> {
        if scope == MemoryScope::Session {
            return Err(invalid("use session notes for working memory"));
        }
        self.require_project_key(scope, self.resolver.project_id().map(ProjectId::as_str))
    }

    fn candidates_path(&self, scope: MemoryScope) -> io::Result<PathBuf> {
        Ok(self
            .resolver
            .state_dir(scope, self.learning_key(scope)?)
            .join("candidates.json"))
    }

    async fn pending(
        &self,
        scope: MemoryScope,
        now: DateTime<Utc>,
    ) -> io::Result<(Candidates, usize)> {
        let mut items: Candidates = self
            .read_optional_json_file(self.candidates_path(scope)?)
            .await?
            .unwrap_or_default();
        let before = items.len();
        items.retain(|_, c| now < c.evidence.first_seen + Duration::days(7));
        let expired = before - items.len();
        Ok((items, expired))
    }

    /// Record a proposal, with one observation per distinct host session.
    pub async fn reflect(
        &self,
        scope: MemoryScope,
        session_id: &str,
        experience: Experience,
    ) -> io::Result<Reflection> {
        self.observe(scope, session_id, experience, false).await
    }

    pub async fn reflect_guarded(
        &self,
        scope: MemoryScope,
        session_id: &str,
        experience: Experience,
    ) -> io::Result<Reflection> {
        self.observe(scope, session_id, experience, true).await
    }

    fn normalize_experience(mut experience: Experience) -> io::Result<Experience> {
        experience.title = validate_memory_title(&experience.title)?.to_owned();
        experience.content = experience.content.trim().to_owned();
        if experience.content.is_empty()
            || experience.content.chars().count() > 1000
            || experience.triggers.len() > 12
            || experience.triggers.iter().any(|t| t.chars().count() > 96)
        {
            return Err(invalid(
                "provide 1-1000 content characters and 1-12 short triggers",
            ));
        }
        experience.triggers = super::super::normalize_retrieval_terms(
            experience.triggers.iter().map(String::as_str),
            12,
        );
        experience.triggers.sort();
        if experience.triggers.is_empty()
            || experience
                .triggers
                .iter()
                .any(|t| lexical_bm25::tokenize(t).is_empty())
        {
            return Err(invalid("searchable triggers required"));
        }
        Ok(experience)
    }

    async fn observe(
        &self,
        scope: MemoryScope,
        session_id: &str,
        experience: Experience,
        guarded: bool,
    ) -> io::Result<Reflection> {
        let key = self.learning_key(scope)?;
        let session = digest(validate_session_id(session_id)?);
        let experience = Self::normalize_experience(experience)?;
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        let now = Utc::now();
        let (mut pending, _) = self.pending(scope, now).await?;
        let id = self.claim_id(scope, &experience, &pending).await?;
        if let Some(mut doc) = self.get_memory_at_locator(scope, key, &id).await? {
            let status = doc.frontmatter.status;
            let mut candidate = Candidate::from_topic(&doc)?;
            if guarded {
                if status != DurableMemoryStatus::Active
                    || candidate.evidence.strength(now) <= MIN_STRENGTH
                {
                    return Err(invalid("review the current lesson before reconsidering it"));
                }
                if candidate.evidence.protect()? {
                    doc.frontmatter.learning = Some(candidate.evidence.clone());
                    self.persist_document(&doc).await?;
                }
            } else if candidate.evidence.is_guarded() {
                return Err(invalid("use guarded reflection"));
            }
            return Ok(candidate.snapshot(&id, Some(status)));
        }
        if pending.len() >= CANDIDATE_LIMIT && !pending.contains_key(&id) {
            return Err(invalid("review pending experiences before adding more"));
        }
        let kind = experience.kind;
        let triggers = experience.triggers.clone();
        let item = pending.entry(id.clone()).or_insert_with(|| Candidate {
            experience,
            evidence: LearningEvidence {
                kind,
                first_seen: now,
                last_verified: None,
                half_life_days: kind.horizon(),
                triggers,
                successes: 0,
                failures: 0,
                confirmed: false,
                observations: vec![],
                outcomes: BTreeMap::new(),
                guard: None,
            },
        });

        if guarded {
            if item.evidence.failures > 0 {
                return Err(invalid("review the current lesson before reconsidering it"));
            }
            item.evidence.protect()?;
        } else if item.evidence.is_guarded() {
            return Err(invalid("use guarded reflection"));
        }
        if item.evidence.observations.len() < EVIDENCE_LIMIT
            && !item.evidence.observations.contains(&session)
        {
            item.evidence.observations.push(session);
        }
        let result = item.snapshot(&id, None);
        self.write_json_file(self.candidates_path(scope)?, &pending)
            .await?;
        Ok(result)
    }

    pub async fn pending_reflections(&self, scope: MemoryScope) -> io::Result<Vec<Reflection>> {
        let (items, _) = self.pending(scope, Utc::now()).await?;
        let mut visible = Vec::new();
        for (id, item) in items {
            if self
                .get_memory_at_locator(scope, self.learning_key(scope)?, &id)
                .await?
                .is_none()
            {
                visible.push(item.snapshot(&id, None));
            }
        }
        Ok(visible)
    }

    /// Trusted host API. The event must identify an independent verification
    /// or an explicit user decision. Never accept a result from tool arguments.
    pub async fn record_feedback(
        &self,
        scope: MemoryScope,
        id: &str,
        event: &str,
        outcome: Feedback,
    ) -> io::Result<Reflection> {
        self.apply_feedback(scope, id, None, event, outcome).await
    }

    pub async fn record_feedback_guarded(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: &str,
        event: &str,
        outcome: Feedback,
    ) -> io::Result<Reflection> {
        self.apply_feedback(scope, id, Some(generation), event, outcome)
            .await
    }

    async fn apply_feedback(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: Option<&str>,
        event: &str,
        outcome: Feedback,
    ) -> io::Result<Reflection> {
        let key = self.learning_key(scope)?;
        let event = validate_memory_id(event)?;
        let id = validate_memory_id(id)?;
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        let now = Utc::now();
        let (mut pending, _) = self.pending(scope, now).await?;
        let mut doc = self.get_memory_at_locator(scope, key, id).await?;
        let mut candidate = match &doc {
            Some(doc) => Candidate::from_topic(doc)?,
            None => pending.remove(id).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "unknown or expired experience")
            })?,
        };
        let exp = &candidate.experience;
        if !candidate
            .evidence
            .matches_id(scope, key, self.section_id_for(scope), exp, id)?
        {
            return Err(invalid("reflection identity mismatch"));
        }
        candidate.evidence.authorize(generation, event, outcome)?;
        let previous = doc.as_ref().map(|doc| doc.frontmatter.status);
        if generation.is_some()
            && previous
                .is_some_and(|status| candidate.evidence.decayed_status(status, now).is_some())
            && matches!(outcome, Feedback::Confirmed | Feedback::Verified)
        {
            return Err(invalid("expired lesson requires review"));
        }
        if !candidate.evidence.record(event, outcome, now)? {
            if doc.is_some() {
                // A crash can leave a committed topic with stale derived artifacts.
                self.refresh_scope_artifacts(scope, key).await?;
            }
            let mut reply = candidate.snapshot(id, previous);
            reply.generation = generation.map(str::to_owned);
            return Ok(reply);
        }
        if let Some(guard) = &mut candidate.evidence.guard
            && (matches!(outcome, Feedback::Failed | Feedback::Corrected)
                || previous.is_some_and(|status| status != DurableMemoryStatus::Active))
        {
            guard.advance(Some((event, outcome)))?;
        }
        if doc.is_none()
            && !candidate.evidence.promotable()
            && !(generation.is_some() && outcome == Feedback::Corrected)
        {
            let result = candidate.snapshot(
                id,
                (outcome == Feedback::Corrected).then_some(DurableMemoryStatus::Contradicted),
            );
            if outcome != Feedback::Corrected {
                pending.insert(id.to_owned(), candidate);
            }
            self.write_json_file(self.candidates_path(scope)?, &pending)
                .await?;
            return Ok(result);
        }
        let actor = CreatedBy {
            kind: "learning".into(),
            id: Some(digest(event)),
            actor: Some("host".into()),
        };
        let time = now.to_rfc3339();
        let mut topic = match doc.take() {
            Some(doc) => doc,
            None => DurableMemoryDocument {
                path: self.resolver.topic_path(scope, key, id)?,
                body: exp.content.clone(),
                frontmatter: DurableMemoryFrontmatter {
                    id: id.to_owned(),
                    title: exp.title.clone(),
                    scope,
                    r#type: exp.kind.topic_type(),
                    project_key: key.map(str::to_owned),
                    section_id: self.section_id_for(scope).cloned(),
                    status: DurableMemoryStatus::Active,
                    granularity: None,
                    confidence: None,
                    freshness: None,
                    learning: None,
                    created_at: time.clone(),
                    updated_at: time.clone(),
                    created_by: actor.clone(),
                    updated_by: actor.clone(),
                    sources: vec![],
                    relations: DurableMemoryRelations::default(),
                    tags: vec![],
                    retrieval: DurableMemoryRetrieval {
                        keywords: retrieval_keywords(&exp.title, &exp.content, &[], &exp.triggers),
                        entities: retrieval_entities(&exp.title, &exp.content, &[]),
                        last_accessed_at: None,
                    },
                },
            },
        };
        let meta = &mut topic.frontmatter;
        if matches!(
            meta.status,
            DurableMemoryStatus::Contradicted
                | DurableMemoryStatus::Archived
                | DurableMemoryStatus::Superseded
        ) && outcome != Feedback::Confirmed
        {
            return Err(invalid("inactive lesson requires explicit reconfirmation"));
        }
        meta.status = match outcome {
            Feedback::Corrected => DurableMemoryStatus::Contradicted,
            Feedback::Failed => DurableMemoryStatus::Stale,
            Feedback::Verified if !candidate.evidence.promotable() => DurableMemoryStatus::Stale,
            _ => DurableMemoryStatus::Active,
        };
        meta.learning = Some(candidate.evidence.clone());
        meta.updated_by = actor;
        meta.updated_at = time;
        let result = candidate.snapshot(id, Some(meta.status));
        self.persist_document(&topic).await?;
        pending.remove(id);
        self.write_json_file(self.candidates_path(scope)?, &pending)
            .await?;
        self.refresh_scope_artifacts(scope, key).await?;
        Ok(result)
    }

    /// Bounded read-only recall. BM25 provides candidates, then an explicit
    /// trigger, current canonical content and retention gate each application.
    pub async fn recall_lessons(&self, scope: MemoryScope, query: &str) -> io::Result<Vec<Lesson>> {
        let key = self.learning_key(scope)?;
        let query = query.trim();
        if query.chars().count() > MAX_MEMORY_QUERY_CHARS {
            return Err(invalid("query too long"));
        }
        let terms: HashSet<_> = lexical_bm25::tokenize(query).into_iter().collect();
        if terms.is_empty() {
            return Ok(vec![]);
        }
        let Some(index) = self.prepared_terms(scope, key, TRIGGER_FILE).await? else {
            return Ok(vec![]);
        };
        let page = index.rank_triggers(query, &terms).await?;
        let now = Utc::now();
        let mut lessons = vec![];
        for hit in &page.hits {
            let id = &index.index.items[hit.document].id;
            let Some(doc) = self.get_memory_at_locator(scope, key, id).await? else {
                continue;
            };
            if doc.frontmatter.status != DurableMemoryStatus::Active {
                continue;
            }
            let Ok(candidate) = Candidate::from_topic(&doc) else {
                continue;
            };
            let evidence = candidate.evidence;
            let strength = evidence.strength(now);
            if !evidence.promotable()
                || strength <= MIN_STRENGTH
                || !lexical_bm25::matches_trigger(&evidence.triggers, &terms)
            {
                continue;
            }
            let reliability = (evidence.successes + 1) as f64
                / (evidence.successes + evidence.failures + 1) as f64;
            lessons.push(Lesson {
                generation: evidence.generation(),
                id: id.clone(),
                scope,
                title: doc.frontmatter.title,
                content: doc.body,
                score: hit.score * strength * reliability,
            });
        }
        lessons.sort_by(|a, b| b.score.total_cmp(&a.score).then_with(|| a.id.cmp(&b.id)));
        lessons.truncate(DEFAULT_QUERY_LIMIT);
        Ok(lessons)
    }

    /// Explicit host erasure of one learned topic and its local derived copies.
    /// Does not erase original conversations, external copies or unrelated topics.
    pub async fn forget_lesson(&self, scope: MemoryScope, id: &str) -> io::Result<bool> {
        self.erase_lesson(scope, id, None).await
    }

    pub async fn forget_lesson_guarded(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: &str,
    ) -> io::Result<bool> {
        self.erase_lesson(scope, id, Some(generation)).await
    }

    async fn erase_lesson(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: Option<&str>,
    ) -> io::Result<bool> {
        let key = self.learning_key(scope)?;
        let id = validate_memory_id(id)?;
        if !id.starts_with("lesson_") {
            return Err(invalid("expected a lesson id"));
        }
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        let path = self.candidates_path(scope)?;
        let mut items: Candidates = self
            .read_optional_json_file(path.clone())
            .await?
            .unwrap_or_default();
        let topic = self.get_memory_at_locator(scope, key, id).await?;
        let evidence = match &topic {
            Some(doc) => doc
                .frontmatter
                .learning
                .as_ref()
                .ok_or_else(|| invalid("not a learned topic"))?,
            None => match items.get(id) {
                Some(item) => &item.evidence,
                None => return Ok(false),
            },
        };
        if evidence.generation().as_deref() != generation {
            return Err(invalid("missing or stale lesson generation"));
        }
        let removed = items.remove(id).is_some();
        if removed {
            self.write_json_file(path, &items).await?;
        }
        let Some(topic) = topic else {
            return Ok(removed);
        };
        if matches!(scope, MemoryScope::Project | MemoryScope::Section) {
            self.clear_rollouts(scope, key, id).await?;
            let examples = self.examples_path(scope, key, id);
            if fs::try_exists(&examples).await? {
                fs::remove_file(examples).await?;
            }
        }
        let revisions = self
            .resolver
            .scope_root(scope, key)
            .join("revisions")
            .join(id);
        if fs::try_exists(&revisions).await? {
            fs::remove_dir_all(revisions).await?;
        }
        let dream = self.resolver.dream_path(scope, key);
        if fs::try_exists(&dream).await? {
            fs::remove_file(dream).await?;
        }
        fs::remove_file(topic.path).await?;
        self.refresh_scope_artifacts(scope, key).await?;
        Ok(true)
    }

    async fn decay_lesson(
        &self,
        doc: &mut DurableMemoryDocument,
        status: DurableMemoryStatus,
    ) -> io::Result<()> {
        if let Some(guard) = doc
            .frontmatter
            .learning
            .as_mut()
            .and_then(|e| e.guard.as_mut())
        {
            guard.advance(None)?;
        }
        doc.frontmatter.status = status;
        doc.frontmatter.updated_at = now_rfc3339();
        doc.frontmatter.updated_by = CreatedBy {
            kind: "learning_decay".into(),
            actor: Some("host".into()),
            id: None,
        };
        self.persist_document(doc).await
    }

    pub async fn maintain_learning(&self, scope: MemoryScope) -> io::Result<RetentionReport> {
        self.maintain_at(scope, Utc::now()).await
    }

    async fn maintain_at(
        &self,
        scope: MemoryScope,
        now: DateTime<Utc>,
    ) -> io::Result<RetentionReport> {
        let key = self.learning_key(scope)?;
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        let (pending, expired) = self.pending(scope, now).await?;
        if expired > 0 {
            self.write_json_file(self.candidates_path(scope)?, &pending)
                .await?;
        }
        let mut report = RetentionReport {
            expired,
            ..Default::default()
        };
        for mut doc in self.list_memory_documents(scope, key).await? {
            let Some(evidence) = &doc.frontmatter.learning else {
                continue;
            };
            let Some(status) = evidence.decayed_status(doc.frontmatter.status, now) else {
                continue;
            };
            if status == DurableMemoryStatus::Archived {
                report.archived += 1;
            } else {
                report.stale += 1;
            }
            self.decay_lesson(&mut doc, status).await?;
        }
        if report.stale + report.archived > 0 {
            self.refresh_scope_artifacts(scope, key).await?;
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use DurableMemoryStatus::{Active, Archived, Contradicted, Stale};
    use Feedback::{Confirmed, Corrected, Failed, Verified};
    use MemoryScope::{Global, Project, Section};

    fn exp(kind: LearningKind) -> Experience {
        Experience {
            kind,
            title: "发布核验".into(),
            content: "Check the downloaded package".into(),
            triggers: vec!["发布".into(), "npm release".into()],
        }
    }

    async fn full_preference(store: &MemoryStore) -> String {
        let id = store
            .reflect(Global, "seed", exp(LearningKind::Preference))
            .await
            .unwrap()
            .id;
        // Seed the pending ledger without 255 filesystem transactions.
        let now = Utc::now();
        let (mut pending, _) = store.pending(Global, now).await.unwrap();
        let evidence = &mut pending.get_mut(&id).unwrap().evidence;
        for i in 0..255 {
            assert!(evidence.record(&format!("v{i}"), Verified, now).unwrap());
        }
        assert_eq!(evidence.outcomes.len(), 255);
        store
            .write_json_file(store.candidates_path(Global).unwrap(), &pending)
            .await
            .unwrap();
        let active = store
            .record_feedback(Global, &id, "user", Confirmed)
            .await
            .unwrap();
        assert_eq!((active.status, active.successes), (Some(Active), 256));
        assert_eq!(store.recall_lessons(Global, "发布").await.unwrap().len(), 1);
        id
    }

    #[tokio::test]
    async fn full_ledger_suspends_then_withdraws_without_replaying_old_confirmations() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(dir.path());
        let id = &full_preference(&store).await;
        let other = MemoryStore::new(dir.path());
        let (failure, confirmation) = tokio::join!(
            store.record_feedback(Global, id, "failure", Failed),
            other.record_feedback(Global, id, "extra", Confirmed)
        );
        assert_eq!(failure.unwrap().status, Some(Stale));
        assert_eq!(
            confirmation.unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        for (event, outcome, status, failures) in [
            ("failure", Failed, Stale, 1),
            ("withdraw", Corrected, Contradicted, 2),
        ] {
            let receipt = store
                .record_feedback(Global, id, event, outcome)
                .await
                .unwrap();
            assert_eq!((receipt.status, receipt.failures), (Some(status), failures));
            let fresh = MemoryStore::new(dir.path());
            let before = fresh.get_memory(id, None).await.unwrap().unwrap();
            let evidence = before.frontmatter.learning.as_ref().unwrap();
            assert_eq!(evidence.outcomes.len(), 256 + failures as usize);
            assert!(!evidence.confirmed);
            for (retry, signal) in [
                (event, outcome),
                ("user", Confirmed),
                ("v0", Verified),
                ("failure", Failed),
            ] {
                let result = fresh
                    .record_feedback(Global, id, retry, signal)
                    .await
                    .unwrap();
                assert_eq!((result.status, result.failures), (Some(status), failures));
            }
            for (conflict, signal) in [(event, Confirmed), ("v0", Failed)] {
                let err = fresh
                    .record_feedback(Global, id, conflict, signal)
                    .await
                    .unwrap_err();
                assert!(err.to_string().contains("different outcome"));
            }
            for signal in [Failed, Verified, Confirmed, Corrected] {
                if signal == Corrected && status == Stale {
                    continue; // Withdrawal is still available in the next iteration.
                }
                assert!(
                    fresh
                        .record_feedback(Global, id, "extra", signal)
                        .await
                        .is_err()
                );
            }
            assert_eq!(fresh.get_memory(id, None).await.unwrap().unwrap(), before);
            assert!(
                fresh
                    .recall_lessons(Global, "发布")
                    .await
                    .unwrap()
                    .is_empty()
            );
        }
    }

    #[tokio::test]
    async fn full_ledger_allows_direct_withdrawal() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(dir.path());
        let id = &full_preference(&store).await;
        for _ in 0..2 {
            let result = store
                .record_feedback(Global, id, "withdraw", Corrected)
                .await
                .unwrap();
            assert_eq!((result.status, result.failures), (Some(Contradicted), 1));
        }
        assert!(
            store
                .recall_lessons(Global, "发布")
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn partial_matches_cannot_crowd_out_complete_bilingual_alternatives() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(dir.path());
        let mut target = exp(LearningKind::Procedure);
        target.triggers = vec!["run tests".into(), "执行回归".into()];
        let claim = store.reflect(Global, "seed", target).await.unwrap();
        store
            .record_feedback(Global, &claim.id, "review", Confirmed)
            .await
            .unwrap();
        for i in 0..=MAX_QUERY_LIMIT {
            let mut distractor = exp(LearningKind::Procedure);
            distractor.title = format!("unrelated {i}");
            distractor.content = format!("Review nightly job {i}");
            distractor.triggers = vec![format!("run tests nightly release pipeline job{i}")];
            let candidate = store.reflect(Global, "seed", distractor).await.unwrap();
            store
                .record_feedback(Global, &candidate.id, "review", Confirmed)
                .await
                .unwrap();
        }
        let query = "run tests nightly release pipeline";
        for text in [query, "请执行回归", query] {
            let hits = store.recall_lessons(Global, text).await.unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, claim.id);
        }
        assert!(
            store
                .recall_lessons(Global, "run 回归")
                .await
                .unwrap()
                .is_empty()
        );
        store
            .record_feedback(Global, &claim.id, "withdraw", Corrected)
            .await
            .unwrap();
        assert!(
            store
                .recall_lessons(Global, query)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn evidence_is_independent_and_one_hundred_reads_cannot_teach() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(dir.path());
        let first = store
            .reflect(Global, "s1", exp(LearningKind::Procedure))
            .await
            .unwrap();
        let id = &first.id;
        assert_eq!(
            store
                .reflect(Global, "s1", exp(LearningKind::Procedure))
                .await
                .unwrap()
                .observations,
            1
        );
        assert_eq!(
            store
                .reflect(Global, "s2", exp(LearningKind::Procedure))
                .await
                .unwrap()
                .observations,
            2
        );
        assert_eq!(store.count_scope_memories(Global, None).await.unwrap(), 0);
        for _ in 0..2 {
            let result = store
                .record_feedback(Global, id, "one", Verified)
                .await
                .unwrap();
            assert_eq!((result.status, result.successes), (None, 1));
        }
        assert!(
            store
                .record_feedback(Global, id, "one", Confirmed)
                .await
                .is_err()
        );
        assert!(
            store
                .recall_lessons(Global, "发布")
                .await
                .unwrap()
                .is_empty()
        );
        let active = store
            .record_feedback(Global, id, "two", Verified)
            .await
            .unwrap();
        assert_eq!(active.status, Some(Active));
        assert!(store.pending_reflections(Global).await.unwrap().is_empty());
        let fresh = MemoryStore::new(dir.path());
        let before = fresh
            .get_memory_at_locator(Global, None, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            before.frontmatter.learning.as_ref().unwrap().half_life_days,
            Some(180)
        );
        assert!(
            fresh
                .recall_lessons(Global, "npm")
                .await
                .unwrap()
                .is_empty()
        );
        for _ in 0..100 {
            assert_eq!(
                fresh.recall_lessons(Global, "今天发布了吗").await.unwrap()[0].id,
                *id
            );
        }
        assert_eq!(
            fresh
                .get_memory_at_locator(Global, None, id)
                .await
                .unwrap()
                .unwrap(),
            before
        );
        fresh
            .record_feedback(Global, id, "three", Verified)
            .await
            .unwrap();
        let after = fresh
            .get_memory_at_locator(Global, None, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            after.frontmatter.learning.unwrap().half_life_days,
            Some(360)
        );
        assert_eq!(
            fresh
                .record_feedback(Global, id, "bad", Failed)
                .await
                .unwrap()
                .status,
            Some(Stale)
        );
        assert!(
            store
                .recall_lessons(Global, "npm release")
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            fresh
                .record_feedback(Global, id, "fix", Confirmed)
                .await
                .unwrap()
                .status,
            Some(Active)
        );
        assert_eq!(
            fresh
                .record_feedback(Global, id, "wrong", Corrected)
                .await
                .unwrap()
                .status,
            Some(Contradicted)
        );
        assert!(
            fresh
                .record_feedback(Global, id, "auto", Verified)
                .await
                .is_err()
        );
        assert!(
            fresh
                .recall_lessons(Global, "npm release")
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn one_year_replay_expires_candidates_preserves_preferences_and_revives_facts() {
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(dir.path());
        let fact = store
            .reflect(Global, "a", exp(LearningKind::Fact))
            .await
            .unwrap()
            .id;
        let rule = store
            .reflect(Global, "b", exp(LearningKind::Preference))
            .await
            .unwrap()
            .id;
        let temp = store
            .reflect(Global, "c", exp(LearningKind::Lesson))
            .await
            .unwrap()
            .id;
        for event in ["run1", "run2", "run3"] {
            assert_eq!(
                store
                    .record_feedback(Global, &rule, event, Verified)
                    .await
                    .unwrap()
                    .status,
                None
            );
        }
        for id in [&fact, &rule] {
            store
                .record_feedback(Global, id, "confirmed", Confirmed)
                .await
                .unwrap();
        }
        let now = Utc::now();
        let at = |days| now + Duration::days(days);
        assert_eq!(store.maintain_at(Global, at(7)).await.unwrap().expired, 1);
        assert!(
            store
                .record_feedback(Global, &temp, "late", Confirmed)
                .await
                .is_err()
        );
        assert_eq!(store.maintain_at(Global, at(28)).await.unwrap().stale, 1);
        assert_eq!(
            store.maintain_at(Global, at(365)).await.unwrap().archived,
            1
        );
        let hits = store.recall_lessons(Global, "发布").await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, rule);
        assert_eq!(
            store
                .get_memory_at_locator(Global, None, &fact)
                .await
                .unwrap()
                .unwrap()
                .frontmatter
                .status,
            Archived
        );
        store
            .record_feedback(Global, &fact, "reactivate", Confirmed)
            .await
            .unwrap();
        assert_eq!(store.recall_lessons(Global, "发布").await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn concurrent_promotion_is_scoped_and_erasure_removes_derived_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let base = MemoryStore::new(dir.path());
        let project = ProjectId::parse("first").unwrap();
        let store = base.for_section(&project, &SectionId::parse("team").unwrap());
        let other = base.for_section(&project, &SectionId::parse("other").unwrap());
        assert!(
            base.reflect(Project, "session", exp(LearningKind::Fact))
                .await
                .is_err()
        );
        assert!(base.pending_reflections(Section).await.is_err());
        let id = store
            .reflect(Section, "session", exp(LearningKind::Decision))
            .await
            .unwrap()
            .id;
        assert!(
            other
                .record_feedback(Section, &id, "one", Confirmed)
                .await
                .is_err()
        );
        assert!(
            store
                .record_feedback(Project, &id, "one", Confirmed)
                .await
                .is_err()
        );
        let (a, b) = tokio::join!(
            store.record_feedback(Section, &id, "one", Verified),
            store.record_feedback(Section, &id, "two", Verified)
        );
        a.unwrap();
        b.unwrap();
        assert_eq!(
            store
                .count_scope_memories(Section, Some("first"))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            store.recall_lessons(Section, "发布").await.unwrap().len(),
            1
        );
        assert!(
            other
                .recall_lessons(Section, "发布")
                .await
                .unwrap()
                .is_empty()
        );
        store
            .record_feedback(Section, &id, "third", Verified)
            .await
            .unwrap();
        let generation = store
            .current_scope_generation(Section, Some("first"))
            .await
            .unwrap();
        store
            .publish_dream_snapshot(
                Section,
                Some("first"),
                &generation,
                "Check the downloaded package",
            )
            .await
            .unwrap();
        assert!(store.forget_lesson(Section, &id).await.unwrap());
        assert!(
            store
                .get_memory_at_locator(Section, Some("first"), &id)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            store
                .read_dream_snapshot(Section, Some("first"))
                .await
                .unwrap()
                .snapshot
                .is_none()
        );
        assert!(
            !store
                .resolver
                .scope_root(Section, Some("first"))
                .join("revisions")
                .join(&id)
                .exists()
        );
        assert!(
            store
                .recall_lessons(Section, "发布")
                .await
                .unwrap()
                .is_empty()
        );
    }
}
