//! Trusted host reads can upgrade a legacy record in place. No migration runs
//! for read-only clients, and an upgraded record rejects unbound writes.
use super::*;

impl MemoryStore {
    // Pre-generation IDs included aliases. Resolve those physical IDs without
    // copying their evidence into a second lesson or renaming the user's files.
    pub(super) async fn claim_id(
        &self,
        scope: MemoryScope,
        experience: &Experience,
        pending: &Candidates,
    ) -> io::Result<String> {
        let key = self.learning_key(scope)?;
        let section = self.section_id_for(scope);
        let stable = lesson_id(scope, key, section, experience)?;
        if pending.contains_key(&stable)
            || self
                .get_memory_at_locator(scope, key, &stable)
                .await?
                .is_some()
        {
            return Ok(stable);
        }
        let mut legacy = HashSet::new();
        for (id, candidate) in pending {
            if lesson_id(scope, key, section, &candidate.experience)? == stable {
                legacy.insert(id.clone());
            }
        }
        for root in self.resolver.scope_read_roots(scope, key) {
            let path = root.join(crate::memory_store::TOPICS_DIR);
            let mut entries = match fs::read_dir(path).await {
                Ok(dir) => dir,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            while let Some(entry) = entries.next_entry().await? {
                let name = entry.file_name();
                let Some(id) = name
                    .to_str()
                    .and_then(|n| n.strip_suffix(".md"))
                    .filter(|id| id.starts_with("lesson_"))
                else {
                    continue;
                };
                let Some(doc) = self.get_memory_at_locator(scope, key, id).await? else {
                    continue;
                };
                if doc.body == experience.content
                    && doc
                        .frontmatter
                        .learning
                        .as_ref()
                        .is_some_and(|e| e.kind == experience.kind)
                {
                    legacy.insert(id.to_owned());
                }
            }
        }
        if legacy.len() > 1 {
            return Err(invalid("multiple legacy aliases require review"));
        }
        Ok(legacy.into_iter().next().unwrap_or(stable))
    }

    pub async fn read_lesson(&self, scope: MemoryScope, id: &str) -> io::Result<Reflection> {
        self.review_lesson(scope, id, None).await
    }

    pub async fn update_lesson_aliases(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: &str,
        triggers: Vec<String>,
    ) -> io::Result<Reflection> {
        self.review_lesson(scope, id, Some((generation, triggers)))
            .await
    }

    async fn review_lesson(
        &self,
        scope: MemoryScope,
        id: &str,
        aliases: Option<(&str, Vec<String>)>,
    ) -> io::Result<Reflection> {
        let key = self.learning_key(scope)?;
        let id = validate_memory_id(id)?;
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        let now = Utc::now();
        let mut doc = self.get_memory_at_locator(scope, key, id).await?;
        let mut pending = Candidates::new();
        let mut candidate = if let Some(topic) = &doc {
            Candidate::from_topic(topic)?
        } else {
            (pending, _) = self.pending(scope, now).await?;
            pending.remove(id).ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, "unknown or expired experience")
            })?
        };
        let section = self.section_id_for(scope);
        let evidence = &mut candidate.evidence;
        if !evidence.matches_id(scope, key, section, &candidate.experience, id)? {
            return Err(invalid("reflection identity mismatch"));
        }
        if !evidence.is_guarded() && lesson_id(scope, key, section, &candidate.experience)? != id {
            let (legacy, _) = self.pending(scope, now).await?;
            if self.claim_id(scope, &candidate.experience, &legacy).await? != id {
                return Err(invalid("multiple legacy aliases require review"));
            }
        }
        let mut changed = if let Some((token, triggers)) = aliases {
            let guard = evidence
                .guard
                .as_mut()
                .filter(|g| g.generation == token)
                .ok_or_else(|| invalid("missing or stale lesson generation"))?;
            let original = &candidate.experience;
            let updated = Self::normalize_experience(Experience {
                triggers,
                ..original.clone()
            })?;
            if updated.triggers == original.triggers {
                return Ok(candidate.snapshot(id, doc.map(|d| d.frontmatter.status)));
            }
            if lesson_id(scope, key, section, original)? != id {
                guard
                    .original_triggers
                    .get_or_insert_with(|| original.triggers.clone());
            }
            evidence.triggers.clone_from(&updated.triggers);
            candidate.experience = updated;
            true
        } else {
            evidence.protect()?
        };
        let mut status = doc.as_ref().map(|d| d.frontmatter.status);
        if let Some(topic) = &mut doc {
            let meta = &mut topic.frontmatter;
            let decay = evidence.decayed_status(meta.status, now);
            if let Some(status) = decay {
                meta.status = status;
                if let Some(guard) = &mut evidence.guard {
                    guard.advance(None)?;
                }
                changed = true;
            }
            status = Some(meta.status);
            if changed {
                meta.learning = Some(evidence.clone());
                meta.retrieval.keywords =
                    retrieval_keywords(&meta.title, &topic.body, &meta.tags, &evidence.triggers);
                meta.updated_at = now_rfc3339();
                meta.updated_by = CreatedBy {
                    kind: "learning_review".into(),
                    actor: Some("host".into()),
                    id: None,
                };
                self.persist_document(topic).await?;
                self.refresh_scope_artifacts(scope, key).await?;
            }
        } else if changed {
            pending.insert(id.to_owned(), candidate.clone());
            self.write_json_file(self.candidates_path(scope)?, &pending)
                .await?;
        }
        Ok(candidate.snapshot(id, status))
    }

    /// Existing protected hits stay read-only. For a legacy hit, upgrade it
    /// under the scope lock, then re-run ranking and all recall gates.
    pub async fn recall_lessons_guarded(
        &self,
        scope: MemoryScope,
        query: &str,
    ) -> io::Result<Vec<Lesson>> {
        let mut hits = self.recall_lessons(scope, query).await?;
        let mut migrated = false;
        for hit in hits.iter().filter(|hit| hit.generation.is_none()) {
            self.read_lesson(scope, &hit.id).await?;
            migrated = true;
        }
        if migrated {
            hits = self.recall_lessons(scope, query).await?;
            hits.retain(|hit| hit.generation.is_some());
        }
        Ok(hits)
    }
}

impl LearningEvidence {
    pub(super) fn decayed_status(
        &self,
        current: DurableMemoryStatus,
        now: DateTime<Utc>,
    ) -> Option<DurableMemoryStatus> {
        use DurableMemoryStatus::{Active, Archived, Stale};
        if !matches!(current, Active | Stale) {
            return None;
        }
        let strength = self.strength(now);
        if strength <= MIN_STRENGTH * MIN_STRENGTH {
            Some(Archived)
        } else if strength <= MIN_STRENGTH && current == Active {
            Some(Stale)
        } else {
            None
        }
    }
}
