// Modified by MOSS-dev-code, 2026-12;
use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub(crate) const MODEL_FILE: &str = "3dspeaker_speech_campplus_sv_zh_en_16k-common_advanced.onnx";
const MIN_DIMENSION: usize = 64;
const MAX_DIMENSION: usize = 4096;
const MAX_SAMPLES: usize = 8;
const CONSISTENCY_THRESHOLD: f32 = 0.30;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub(crate) struct VoiceProfile {
    pub(crate) model: String,
    pub(crate) embeddings: Vec<Vec<f32>>,
}

impl VoiceProfile {
    pub(crate) fn new(model: &str, embeddings: Vec<Vec<f32>>) -> Result<Self, String> {
        if embeddings.is_empty() || embeddings.len() > MAX_SAMPLES {
            return Err("The voiceprint must contain 1 to 8 samples".into());
        }
        let mut normalized = Vec::with_capacity(embeddings.len());
        let mut dimension = None;
        for mut embedding in embeddings {
            if embedding.len() < MIN_DIMENSION || embedding.len() > MAX_DIMENSION {
                return Err("The speaker embedding has an unsupported dimension".into());
            }
            if dimension.is_some_and(|dimension| dimension != embedding.len()) {
                return Err("The voiceprint samples have different dimensions".into());
            }
            dimension = Some(embedding.len());
            if normalize(&mut embedding).is_none() {
                return Err("The voiceprint sample has no usable signal".into());
            }
            normalized.push(embedding);
        }
        Ok(Self {
            model: model.to_owned(),
            embeddings: normalized,
        })
    }

    pub(crate) fn load(path: &Path) -> Result<Option<Self>, String> {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.to_string()),
        };
        let value: Self = serde_json::from_str(&text).map_err(|error| error.to_string())?;
        if value.model != MODEL_FILE {
            return Err("The voiceprint belongs to a different speaker model".into());
        }
        Self::new(&value.model, value.embeddings).map(Some)
    }

    pub(crate) fn save(&self, path: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|error| error.to_string())?;
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        let mut temporary =
            tempfile::NamedTempFile::new_in(parent).map_err(|error| error.to_string())?;
        temporary
            .write_all(text.as_bytes())
            .map_err(|error| error.to_string())?;
        temporary
            .as_file()
            .sync_all()
            .map_err(|error| error.to_string())?;
        temporary
            .persist(path)
            .map(|_| ())
            .map_err(|error| error.error.to_string())
    }

    pub(crate) fn similarity(&self, candidate: &[f32]) -> Option<f32> {
        let mut candidate = candidate.to_vec();
        normalize(&mut candidate)?;
        if self
            .embeddings
            .iter()
            .any(|value| value.len() != candidate.len())
        {
            return None;
        }
        let centroid = centroid(&self.embeddings)?;
        let centroid_score = cosine(&candidate, &centroid)?;
        let mut scores: Vec<f32> = self
            .embeddings
            .iter()
            .filter_map(|value| cosine(&candidate, value))
            .collect();
        scores.sort_by(|left, right| right.total_cmp(left));
        let top = scores.iter().take(2).sum::<f32>() / scores.len().clamp(1, 2) as f32;
        Some((centroid_score * 0.5 + top * 0.5).clamp(-1.0, 1.0))
    }

    pub(crate) fn consistent(existing: &[Vec<f32>], candidate: &[f32]) -> bool {
        if existing.is_empty() {
            return true;
        }
        let Some(centroid) = centroid(existing) else {
            return false;
        };
        let mut candidate = candidate.to_vec();
        normalize(&mut candidate).is_some_and(|()| {
            cosine(&candidate, &centroid).is_some_and(|score| score >= CONSISTENCY_THRESHOLD)
        })
    }

    /// Slowly folds a confident, genuinely new voice variation into the local profile.
    /// The threshold margin and near-duplicate check keep marginal passes from accumulating.
    pub(crate) fn adapt(&self, candidate: &[f32], threshold: f32) -> Option<Self> {
        let mut candidate = candidate.to_vec();
        normalize(&mut candidate)?;
        if self
            .embeddings
            .iter()
            .any(|value| value.len() != candidate.len())
        {
            return None;
        }
        let score = self.similarity(&candidate)?;
        if score < (threshold + 0.08).min(0.85) {
            return None;
        }
        let best = self
            .embeddings
            .iter()
            .filter_map(|value| cosine(&candidate, value))
            .fold(f32::MIN, f32::max);
        if best >= 0.94 {
            return None;
        }
        let mut embeddings = self.embeddings.clone();
        if embeddings.len() >= MAX_SAMPLES {
            embeddings.remove(0);
        }
        embeddings.push(candidate);
        Self::new(&self.model, embeddings).ok()
    }
}

pub(crate) fn normalize(vector: &mut [f32]) -> Option<()> {
    if vector.is_empty() || vector.iter().any(|value| !value.is_finite()) {
        return None;
    }
    let norm = vector
        .iter()
        .map(|value| f64::from(*value) * f64::from(*value))
        .sum::<f64>()
        .sqrt();
    if !norm.is_finite() || norm <= 1e-6 {
        return None;
    }
    for value in vector {
        *value = (*value as f64 / norm) as f32;
    }
    Some(())
}

pub(crate) fn cosine(left: &[f32], right: &[f32]) -> Option<f32> {
    if left.len() != right.len() || left.is_empty() {
        return None;
    }
    let dot: f64 = left
        .iter()
        .zip(right)
        .map(|(left, right)| f64::from(*left) * f64::from(*right))
        .sum();
    let left_norm: f64 = left
        .iter()
        .map(|value| f64::from(*value) * f64::from(*value))
        .sum::<f64>()
        .sqrt();
    let right_norm: f64 = right
        .iter()
        .map(|value| f64::from(*value) * f64::from(*value))
        .sum::<f64>()
        .sqrt();
    if left_norm <= 1e-9 || right_norm <= 1e-9 {
        return None;
    }
    Some((dot / (left_norm * right_norm)) as f32)
}

fn centroid(embeddings: &[Vec<f32>]) -> Option<Vec<f32>> {
    let dimension = embeddings.first()?.len();
    if embeddings.is_empty()
        || embeddings
            .iter()
            .any(|embedding| embedding.len() != dimension)
    {
        return None;
    }
    let mut sum = vec![0.0_f32; dimension];
    for embedding in embeddings {
        for (total, value) in sum.iter_mut().zip(embedding) {
            *total += *value;
        }
    }
    normalize(&mut sum)?;
    Some(sum)
}
