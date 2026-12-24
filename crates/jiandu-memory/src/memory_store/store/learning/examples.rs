use super::*;
use crate::memory_store::MAX_RETRIEVAL_TERM_CHARS;
use serde::de::{MapAccess, Visitor, value::MapAccessDeserializer};
use tokio::io::AsyncReadExt;
use validation::ValidationEvidence;

type Examples = Vec<Vec<String>>;

// Derived structs also accept positional arrays. Require a map and pass its
// entries directly to Serde so duplicate fields remain visible.
pub(super) struct Object<T>(pub T);

impl<T> Object<T> {
    fn read<'de, D: serde::Deserializer<'de>>(d: D) -> Result<T, D::Error>
    where
        T: Deserialize<'de>,
    {
        Self::deserialize(d).map(|object| object.0)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct MapOnly<T>(std::marker::PhantomData<T>);

        impl<'de, T: Deserialize<'de>> Visitor<'de> for MapOnly<T> {
            type Value = Object<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a lesson data object")
            }

            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(MapAccessDeserializer::new(map)).map(Object)
            }
        }
        d.deserialize_map(MapOnly(std::marker::PhantomData))
    }
}

#[derive(Serialize, PartialEq, Eq)]
pub struct LessonExamples {
    positive: Examples,
    negative: Examples,
}

impl<'de> Deserialize<'de> for LessonExamples {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            positive: Examples,
            negative: Examples,
        }
        let Fields { positive, negative } = Object::read(d)?;
        Self::new(positive, negative).map_err(serde::de::Error::custom)
    }
}

impl TryFrom<BTreeMap<String, Examples>> for LessonExamples {
    type Error = &'static str;

    fn try_from(mut input: BTreeMap<String, Examples>) -> Result<Self, Self::Error> {
        if input.len() != 2 {
            return Err("expected exactly positive and negative lesson examples");
        }
        let positive = input
            .remove("positive")
            .ok_or("missing positive examples")?;
        let negative = input
            .remove("negative")
            .ok_or("missing negative examples")?;
        Self::new(positive, negative)
    }
}

impl LessonExamples {
    fn new(positive: Examples, negative: Examples) -> Result<Self, &'static str> {
        let valid_term = |term: &String| {
            !term.is_empty()
                && term.trim() == term
                && term.chars().count() <= MAX_RETRIEVAL_TERM_CHARS
                && !term.chars().any(char::is_control)
        };
        for examples in [&positive, &negative] {
            if !(1..=12).contains(&examples.len())
                || examples
                    .iter()
                    .any(|terms| !(1..=8).contains(&terms.len()) || !terms.iter().all(valid_term))
            {
                return Err(
                    "expected 1-12 examples of 1-8 unpadded terms up to 96 characters each",
                );
            }
        }
        Ok(Self { positive, negative })
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredExamples {
    generation: String,
    examples: LessonExamples,
    #[serde(default, deserialize_with = "Object::read")]
    pub(super) validation: ValidationEvidence,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LessonApplicability {
    Applicable,
    Excluded,
    Unknown,
}

fn contains_term(query: &[u8], term: &[u8]) -> bool {
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    query.windows(term.len()).enumerate().any(|(i, candidate)| {
        candidate.eq_ignore_ascii_case(term)
            && (i == 0 || !word(term[0]) || !word(query[i - 1]))
            && (i + term.len() == query.len()
                || !word(term[term.len() - 1])
                || !word(query[i + term.len()]))
    })
}

impl LessonExamples {
    fn classify(&self, query: &str) -> LessonApplicability {
        let matches = |terms: &Vec<String>| {
            terms
                .iter()
                .all(|term| contains_term(query.as_bytes(), term.as_bytes()))
        };
        if self.negative.iter().any(matches) {
            LessonApplicability::Excluded
        } else if self.positive.iter().any(matches) {
            LessonApplicability::Applicable
        } else {
            LessonApplicability::Unknown
        }
    }
}

impl MemoryStore {
    pub(super) fn examples_path(&self, scope: MemoryScope, key: Option<&str>, id: &str) -> PathBuf {
        self.resolver
            .state_dir(scope, key)
            .join("lesson-examples")
            .join(format!("{id}.json"))
    }

    pub(super) async fn current_examples(
        &self,
        scope: MemoryScope,
        key: Option<&str>,
        id: &str,
        generation: &str,
    ) -> io::Result<Option<StoredExamples>> {
        let stored = match fs::File::open(self.examples_path(scope, key, id)).await {
            Ok(file) => {
                // Allow all 192 escaped terms plus a full validation history.
                const LIMIT: u64 = 256 * 1024;
                let mut bytes = Vec::new();
                file.take(LIMIT + 1).read_to_end(&mut bytes).await?;
                if bytes.len() as u64 > LIMIT {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "oversized lesson examples",
                    ));
                }
                Some(
                    serde_json::from_slice::<Object<StoredExamples>>(&bytes)
                        .map_err(|_| {
                            io::Error::new(io::ErrorKind::InvalidData, "invalid lesson examples")
                        })?
                        .0,
                )
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        let doc = self
            .get_memory_at_locator(scope, key, id)
            .await?
            .ok_or_else(|| invalid("expected a confirmed lesson"))?;
        let evidence = Candidate::from_topic(&doc)?.evidence;
        if doc.frontmatter.status != DurableMemoryStatus::Active
            || !evidence.confirmed
            || evidence.generation().as_deref() != Some(generation)
            || evidence.strength(Utc::now()) <= MIN_STRENGTH
        {
            return Err(invalid("inactive, unconfirmed or stale lesson"));
        }
        Ok(stored.filter(|row| row.generation == generation))
    }

    pub async fn set_lesson_examples(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: &str,
        examples: LessonExamples,
    ) -> io::Result<bool> {
        let key = self.examples_key(scope)?;
        let id = validate_memory_id(id)?;
        let _guard = self.acquire_scope_write_guard(scope, key).await?;
        if let Some(current) = self.current_examples(scope, key, id, generation).await? {
            if current.examples != examples {
                return Err(invalid("lesson examples already assigned"));
            }
        } else {
            self.write_json_file(
                self.examples_path(scope, key, id),
                &StoredExamples {
                    generation: generation.to_owned(),
                    examples,
                    validation: ValidationEvidence::default(),
                },
            )
            .await?;
        }
        Ok(true)
    }

    pub async fn preview_lesson(
        &self,
        scope: MemoryScope,
        id: &str,
        generation: &str,
        query: &str,
    ) -> io::Result<LessonApplicability> {
        let key = self.examples_key(scope)?;
        let id = validate_memory_id(id)?;
        if query.chars().count() > MAX_MEMORY_QUERY_CHARS {
            return Err(invalid("query too long"));
        }
        Ok(self
            .current_examples(scope, key, id, generation)
            .await?
            .map_or(LessonApplicability::Unknown, |row| {
                row.examples.classify(query)
            }))
    }

    pub(super) fn examples_key(&self, scope: MemoryScope) -> io::Result<Option<&str>> {
        if !matches!(scope, MemoryScope::Project | MemoryScope::Section) {
            return Err(invalid("lesson examples require project or section scope"));
        }
        self.learning_key(scope)
    }
}
