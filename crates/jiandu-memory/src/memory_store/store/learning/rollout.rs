//! A lane stores only guarded procedure references. Its effective assignment
//! follows the current validation evidence under the same scope lock.
use super::*;
use examples::Object;

const MAX_LANES: usize = 128;
type Lanes = Vec<(String, SkillRollout)>;

fn valid_lane(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
}

fn hex(value: &str, len: usize) -> bool {
    value.len() == len
        && value
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SkillRef {
    id: String,
    generation: String,
}

impl<'de> Deserialize<'de> for SkillRef {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            id: String,
            generation: String,
        }
        let Fields { id, generation } = Object::read(d)?;
        if !id.strip_prefix("lesson_").is_some_and(|hash| hex(hash, 64)) || !hex(&generation, 32) {
            return Err(serde::de::Error::custom("invalid skill reference"));
        }
        Ok(Self { id, generation })
    }
}

#[derive(Clone, Default, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SkillRollout {
    pub revision: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub stable: Option<SkillRef>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub trial: Option<SkillRef>,
    pub percent: u8,
}

impl SkillRollout {
    fn valid(&self) -> bool {
        match (&self.stable, &self.trial, self.percent) {
            (_, None, 0) => true,
            (Some(stable), Some(trial), 1..=100) => stable.id != trial.id,
            _ => false,
        }
    }

    fn references(&self) -> impl Iterator<Item = &SkillRef> {
        self.stable.iter().chain(&self.trial)
    }

    fn disable(&mut self) {
        self.stable = None;
        self.trial = None;
        self.percent = 0;
    }
}

async fn read_lanes(path: PathBuf) -> io::Result<Lanes> {
    let rows = read_learning_state::<Vec<(String, Object<SkillRollout>)>>(path)
        .await?
        .unwrap_or_default();
    let mut seen = HashSet::new();
    if rows.len() > MAX_LANES
        || rows.iter().any(|(name, Object(row))| {
            !valid_lane(name)
                || !seen.insert(name)
                || !row.valid()
                || !row.revision.as_deref().is_some_and(|token| hex(token, 32))
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid skill rollout state",
        ));
    }
    Ok(rows
        .into_iter()
        .map(|(name, Object(row))| (name, row))
        .collect())
}

impl MemoryStore {
    fn rollout_path(&self, scope: MemoryScope, key: Option<&str>) -> PathBuf {
        self.resolver
            .state_dir(scope, key)
            .join("skill-rollouts.json")
    }

    async fn skill_tier(
        &self,
        scope: MemoryScope,
        key: Option<&str>,
        skill: &SkillRef,
    ) -> io::Result<Option<LessonTier>> {
        let SkillRef { id, generation } = skill;
        if self.active_kind(scope, key, id, generation).await? != Some(LearningKind::Procedure) {
            return Ok(None);
        }
        Ok(self
            .read_examples(scope, key, id, generation)
            .await?
            .map(|row| row.validation.grade().tier))
    }

    pub async fn skill_rollout(&self, scope: MemoryScope, lane: &str) -> io::Result<SkillRollout> {
        let key = self.examples_key(scope)?;
        if !valid_lane(lane) {
            return Err(invalid("invalid skill lane"));
        }
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        let lanes = read_lanes(self.rollout_path(scope, key)).await?;
        let Some((_, mut row)) = lanes.into_iter().find(|(name, _)| name == lane) else {
            return Ok(SkillRollout::default());
        };
        if let Some(stable) = &row.stable
            && self.skill_tier(scope, key, stable).await? != Some(LessonTier::SkillReady)
        {
            row.disable();
        }
        if let Some(trial) = &row.trial {
            match self.skill_tier(scope, key, trial).await? {
                Some(LessonTier::SkillReady) => {}
                Some(LessonTier::Blocked) => {
                    row.trial = None;
                    row.percent = 0;
                }
                _ => row.disable(),
            }
        }
        Ok(row)
    }

    pub async fn set_skill_rollout(
        &self,
        scope: MemoryScope,
        lane: &str,
        expected: Option<&str>,
        stable: Option<SkillRef>,
        trial: Option<SkillRef>,
        percent: u8,
    ) -> io::Result<SkillRollout> {
        let key = self.examples_key(scope)?;
        let mut next = SkillRollout {
            revision: None,
            stable,
            trial,
            percent,
        };
        if !valid_lane(lane) || !next.valid() {
            return Err(invalid("invalid skill rollout"));
        }
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        let path = self.rollout_path(scope, key);
        let mut lanes = read_lanes(path.clone()).await?;
        let pos = lanes.iter().position(|(name, _)| name == lane);
        let previous = pos.map(|i| &lanes[i].1);
        if previous.and_then(|row| row.revision.as_deref()) != expected {
            return Err(invalid("stale skill rollout revision"));
        }
        for skill in next.references() {
            if self.skill_tier(scope, key, skill).await? != Some(LessonTier::SkillReady) {
                return Err(invalid("expected a skill-ready procedure"));
            }
        }
        if let Some(i) = pos {
            next.revision.clone_from(&lanes[i].1.revision);
            if next == lanes[i].1 {
                return Ok(next);
            }
            lanes.swap_remove(i);
        } else if lanes.len() >= MAX_LANES {
            return Err(invalid("skill lane limit reached"));
        }
        next.revision = Some(fresh_token()?);
        lanes.push((lane.to_owned(), next.clone()));
        self.write_json_file(path, &lanes).await?;
        Ok(next)
    }

    pub(super) async fn clear_rollouts(
        &self,
        scope: MemoryScope,
        key: Option<&str>,
        id: &str,
    ) -> io::Result<()> {
        let path = self.rollout_path(scope, key);
        let mut lanes = read_lanes(path.clone()).await?;
        let mut changed = false;
        for (_, row) in &mut lanes {
            if row.references().any(|skill| skill.id == id) {
                row.disable();
                row.revision = Some(fresh_token()?);
                changed = true;
            }
        }
        if changed {
            self.write_json_file(path, &lanes).await?;
        }
        Ok(())
    }
}
