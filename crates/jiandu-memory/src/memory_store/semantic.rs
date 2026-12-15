//! Optional offline multilingual encoder. The shared directory contains
//! immutable weights only. No memory content is written to it.
mod bamboo;
use anyhow::{Context, Result, ensure};
use rten::{Model, ValueView};
use sha2::{Digest, Sha256};
use std::{io::Read, path::Path};
use tokenizers::Tokenizer;

pub const DIM: usize = 384;

const MODEL: (&str, usize, &str) = (
    "model.onnx",
    63_173_230,
    "432450db271d4c5074c231bd5d6dee1348b18fee69d0f09532277093204a6bec",
);
const TOKENIZER: (&str, usize, &str) = (
    "tokenizer.json",
    3_715_468,
    "062c7107ab948333c3b57b58a23aedc5bcfd66f1b78b2e9d6864e486df76a4f5",
);

// The original multilingual model has a different vocabulary. The two files
// must be verified as a pair, even when the caller provides its own directory.
const LEGACY_MODEL: (&str, usize, &str) = (
    "model.onnx",
    118_412_398,
    "783fea82d71a58179b830a4dbd2d58447e640609e98eedf9ffa12622d375a672",
);
const LEGACY_TOKENIZER: (&str, usize, &str) = (
    "tokenizer.json",
    9_081_518,
    "2c3387be76557bd40970cec13153b3bbf80407865484b209e655e5e4729076b8",
);

fn verified(dir: &Path, (name, size, digest): (&str, usize, &str)) -> Result<Vec<u8>> {
    let file = std::fs::File::open(dir.join(name))
        .with_context(|| format!("missing {name} in MiniLM pack"))?;
    ensure!(
        file.metadata()?.len() == size as u64,
        "wrong size for {name}"
    );
    let mut data = Vec::with_capacity(size);
    file.take(size as u64 + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() == size && format!("{:x}", Sha256::digest(&data)) == digest,
        "invalid checksum for {name}"
    );
    Ok(data)
}

/// One validated encoder can be shared across independent authorization scopes.
pub struct MiniLm(Backend);

enum Backend {
    Local(Box<Local>),
    Bamboo(bamboo::Client),
}

struct Local {
    tokenizer: Tokenizer,
    model: Model,
}

impl std::fmt::Debug for MiniLm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MiniLm")
    }
}

impl MiniLm {
    /// A configured Bamboo session owns the only encoder. Never load
    /// weights on client connection failures or invalid configuration.
    pub fn shared() -> Result<Self> {
        if let Some(raw) = std::env::var_os("BAMBOO_MINILM_PORT") {
            let port = raw
                .to_str()
                .context("invalid MiniLM port")?
                .parse::<u16>()?;
            return Ok(Self(Backend::Bamboo(bamboo::Client::connect(port)?)));
        }
        if std::env::var_os("BAMBOO_MINILM_KEY").is_some() {
            return Ok(Self(Backend::Bamboo(bamboo::Client::connect(9562)?)));
        }
        let home = std::env::home_dir().context("home directory unavailable")?;
        Self::standalone(&home.join(".bamboo/models"))
    }

    fn standalone(models: &Path) -> Result<Self> {
        let trimmed = models.join("minilm-zh-en-v1");
        if trimmed.try_exists()? {
            Self::load_pair(&trimmed, MODEL, TOKENIZER)
        } else {
            Self::load_pair(&models.join("minilm"), LEGACY_MODEL, LEGACY_TOKENIZER)
        }
    }

    /// Explicit standalone load. Accept only one of the two pinned pairs.
    pub fn load(dir: &Path) -> Result<Self> {
        if dir.join(MODEL.0).metadata()?.len() == LEGACY_MODEL.1 as u64 {
            Self::load_pair(dir, LEGACY_MODEL, LEGACY_TOKENIZER)
        } else {
            Self::load_pair(dir, MODEL, TOKENIZER)
        }
    }

    fn load_pair(
        dir: &Path,
        weights: (&str, usize, &str),
        vocab: (&str, usize, &str),
    ) -> Result<Self> {
        let mut tokenizer =
            Tokenizer::from_bytes(verified(dir, vocab)?).map_err(anyhow::Error::msg)?;
        tokenizer
            .with_truncation(Some(tokenizers::TruncationParams {
                max_length: 64,
                ..Default::default()
            }))
            .map_err(anyhow::Error::msg)?;
        let model = Model::load(verified(dir, weights)?)?;
        Ok(Self(Backend::Local(Box::new(Local { tokenizer, model }))))
    }

    /// Encode the prefix of each text, in order. Bound intermediate tensors
    /// independently of the number and length of documents in the snapshot.
    pub fn encode(&self, texts: &[&str]) -> Result<Vec<[f32; DIM]>> {
        let mut out = Vec::with_capacity(texts.len());
        for batch in texts.chunks(8) {
            let inputs: Vec<_> = batch
                .iter()
                .map(|s| &s[..s.floor_char_boundary(s.len().min(4096))])
                .collect();
            let vectors = match &self.0 {
                Backend::Local(local) => local.batch(inputs)?,
                Backend::Bamboo(client) => client.encode(&inputs)?,
            };
            out.extend(vectors);
        }
        Ok(out)
    }
}

impl Local {
    fn batch(&self, texts: Vec<&str>) -> Result<Vec<[f32; DIM]>> {
        let model = &self.model;
        let rows = self
            .tokenizer
            .encode_batch_fast(texts, true)
            .map_err(anyhow::Error::msg)?;
        let shape = [rows.len(), rows[0].len()];
        ensure!(
            shape[1] <= 64 && rows.iter().all(|r| r.len() == shape[1]),
            "unexpected padding or sequence length"
        );
        let ids: Vec<_> = rows
            .iter()
            .flat_map(|r| r.get_ids())
            .map(|&i| i as i32)
            .collect();
        let mask: Vec<_> = rows
            .iter()
            .flat_map(|r| r.get_attention_mask())
            .map(|&i| i as i32)
            .collect();
        let types = vec![0i32; ids.len()];
        let inputs = vec![
            (
                model.node_id("input_ids")?,
                ValueView::from_shape(shape, &ids)?.into(),
            ),
            (
                model.node_id("attention_mask")?,
                ValueView::from_shape(shape, &mask)?.into(),
            ),
            (
                model.node_id("token_type_ids")?,
                ValueView::from_shape(shape, &types)?.into(),
            ),
        ];
        let [out] = model.run_n(inputs, [model.node_id("last_hidden_state")?], None)?;
        let ([n, len, d], data) = out.into_shape_vec::<f32, 3>()?;
        ensure!([n, len] == shape && d == DIM, "invalid embedding shape");
        // L2 normalization cancels the mean's divisor.
        let mut vectors = vec![[0f32; DIM]; n];
        for (i, token) in data.chunks_exact(d).enumerate() {
            if mask[i] != 0 {
                for (x, a) in vectors[i / len].iter_mut().zip(token) {
                    *x += a;
                }
            }
        }
        for v in &mut vectors {
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            ensure!(norm.is_finite() && norm > 0., "invalid embedding");
            for x in v {
                *x /= norm;
            }
        }
        Ok(vectors)
    }
}

use super::{
    DurableMemoryStatus, MemoryScope, MemoryStore,
    passages::{PassageIndex, PassageSource, PassageStep},
};
use std::{io, sync::Arc};

impl MemoryStore {
    /// Read-only snapshot of active titles and summaries in one authorized
    /// scope. The host must discard it after changes to access or content.
    /// This does not modify storage or populate access logs. When using
    /// Bamboo, authorize the host to process titles and summaries first.
    pub async fn semantic_snapshot(
        &self,
        scope: MemoryScope,
        project_key: Option<&str>,
        encoder: Arc<MiniLm>,
    ) -> io::Result<PassageIndex> {
        let index = self
            .prepared_lexical_index(scope, project_key)
            .await?
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "missing lexical index, rebuild the scope first",
                )
            })?;
        tokio::task::spawn_blocking(move || {
            let sources: Vec<_> = index
                .index
                .items
                .iter()
                .filter(|item| item.status == DurableMemoryStatus::Active)
                .map(|item| PassageSource {
                    id: item.id.clone(),
                    steps: vec![PassageStep {
                        title: item.title.clone(),
                        text: if item.summary.trim().is_empty() {
                            item.title.clone()
                        } else {
                            item.summary.clone()
                        },
                    }],
                })
                .collect();
            let mut snapshot = PassageIndex::new(&sources)?;
            snapshot
                .enable_semantic(encoder)
                .map_err(io::Error::other)?;
            Ok(snapshot)
        })
        .await
        .map_err(io::Error::other)?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_store::DurableMemoryType;

    #[test]
    fn local_pack_requires_both_size_and_digest() {
        let dir = tempfile::tempdir().unwrap();
        assert!(MiniLm::load(dir.path()).is_err());
        std::fs::write(dir.path().join("fixture"), b"abcd").unwrap();
        assert!(verified(dir.path(), ("fixture", 4, "bad")).is_err());
        assert!(verified(dir.path(), ("fixture", 5, "bad")).is_err());
    }

    #[test]
    fn standalone_prefers_trimmed_and_never_mixes_packs() {
        let dir = tempfile::tempdir().unwrap();
        let models = dir.path();
        let old = models.join("minilm");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join(TOKENIZER.0), b"wrong size").unwrap();
        let error = MiniLm::standalone(models).unwrap_err();
        assert!(error.to_string().contains("wrong size"));
        let trimmed = models.join("minilm-zh-en-v1");
        std::fs::create_dir(&trimmed).unwrap();
        let error = MiniLm::standalone(models).unwrap_err();
        assert!(error.to_string().contains("missing tokenizer.json"));
        assert_eq!(MODEL.1 + TOKENIZER.1, 66_888_698);
    }

    #[tokio::test]
    #[ignore = "uses shared multilingual MiniLM"]
    async fn active_snapshot_respects_scope_and_archiving() {
        let encoder = Arc::new(MiniLm::shared().unwrap());
        let dir = tempfile::tempdir().unwrap();
        let store = MemoryStore::new(dir.path());
        let scope = MemoryScope::Project;
        let mut ids = Vec::new();
        for (project, title) in [("one", "Train"), ("two", "Confidential")] {
            let doc = store
                .write_memory(
                    scope,
                    Some(project),
                    DurableMemoryType::Project,
                    title,
                    "The train leaves the railway station at noon.",
                    &[],
                    None,
                    "test",
                    false,
                    None,
                )
                .await
                .unwrap();
            ids.push(doc.frontmatter.id);
        }
        assert!(
            store
                .semantic_snapshot(scope, None, encoder.clone())
                .await
                .is_err()
        );
        let snapshot = store
            .semantic_snapshot(scope, Some("one"), encoder.clone())
            .await
            .unwrap();
        let hits = snapshot.query("火车什么时候离开车站？", 3, 200, true);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].source, ids[0]);
        assert!(hits[0].text.contains("noon"));
        assert!(snapshot.query(" ", 3, 100, true).is_empty());
        drop(snapshot);
        store
            .archive_memory(&ids[0], Some("one"), DurableMemoryStatus::Archived, None)
            .await
            .unwrap()
            .unwrap();
        let updated = store
            .semantic_snapshot(scope, Some("one"), encoder)
            .await
            .unwrap();
        assert!(updated.query("train", 3, 200, true).is_empty());
    }
}
