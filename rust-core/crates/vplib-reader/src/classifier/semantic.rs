//! On-device ONNX semantic classifier backed by a quantized BGE-small-zh model.
//!
//! One book is embedded with a single forward pass (`[CLS]` pooling + L2
//! normalization), then compared with the 21 static prototype vectors using
//! dot products (cosine similarity for L2-normalized vectors).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

use ort::environment::Environment;
use ort::session::{builder::GraphOptimizationLevel, Session};
use ort::value::Tensor;
use tokenizers::{Tokenizer, TruncationParams};

use super::prototype_embeddings::{
    PROTOTYPE_CATEGORY_IDS, PROTOTYPE_COUNT, PROTOTYPE_DIM, PROTOTYPE_EMBEDDINGS,
};

pub const MODEL_FILE_NAME: &str = "model_quantized.onnx";
pub const TOKENIZER_FILE_NAME: &str = "tokenizer.json";
pub const MAX_SEQUENCE_LENGTH: usize = 256;
pub const MAX_INPUT_CHARS: usize = 1024;

/// Number of currently loaded `SemanticClassifier` instances in this process.
///
/// Used by batch-import tests to prove that the model is released as soon as
/// a batch finishes (T52 zero-resident-memory guarantee).
static ACTIVE_SEMANTIC_CLASSIFIERS: AtomicUsize = AtomicUsize::new(0);

/// One ONNX Runtime environment is allowed per process; keep it for the
/// lifetime of the process while individual sessions are created/dropped.
static ORT_ENVIRONMENT: OnceLock<Environment> = OnceLock::new();

fn ort_environment() -> Result<&'static Environment, SemanticError> {
    if let Some(environment) = ORT_ENVIRONMENT.get() {
        return Ok(environment);
    }
    let environment = ort::init()
        .build()
        .map_err(|error| SemanticError::Ort(error.to_string()))?;
    let _ = ORT_ENVIRONMENT.set(environment);
    ORT_ENVIRONMENT
        .get()
        .ok_or_else(|| SemanticError::Ort("failed to initialize ONNX Runtime environment".to_owned()))
}

/// Returns the number of live `SemanticClassifier` instances.
pub fn active_semantic_classifiers() -> usize {
    ACTIVE_SEMANTIC_CLASSIFIERS.load(Ordering::SeqCst)
}

/// Errors raised while loading or running the semantic classifier.
#[derive(Debug, thiserror::Error)]
pub enum SemanticError {
    #[error("semantic classifier I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("semantic classifier tokenizer error: {0}")]
    Tokenizer(String),
    #[error("semantic classifier ONNX error: {0}")]
    Ort(String),
    #[error("semantic classifier received no usable text")]
    EmptyInput,
    #[error("semantic classifier returned an unexpected output: {0}")]
    InvalidOutput(String),
}

/// Quantized ONNX text embedder plus the 21 fixed category prototypes.
pub struct SemanticClassifier {
    session: Session,
    tokenizer: Tokenizer,
    model_path: PathBuf,
}

impl std::fmt::Debug for SemanticClassifier {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SemanticClassifier")
            .field("model_path", &self.model_path)
            .field("categories", &PROTOTYPE_COUNT)
            .field("dimension", &PROTOTYPE_DIM)
            .finish()
    }
}

impl SemanticClassifier {
    /// Loads `model_quantized.onnx` and `tokenizer.json` from `model_dir`.
    pub fn from_model_dir(model_dir: &Path) -> Result<Self, SemanticError> {
        Self::from_model_files(
            &model_dir.join(MODEL_FILE_NAME),
            &model_dir.join(TOKENIZER_FILE_NAME),
        )
    }

    /// Loads an explicit ONNX model and tokenizer file pair.
    pub fn from_model_files(model_path: &Path, tokenizer_path: &Path) -> Result<Self, SemanticError> {
        if !model_path.is_file() {
            return Err(SemanticError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("model file not found: {}", model_path.display()),
            )));
        }
        if !tokenizer_path.is_file() {
            return Err(SemanticError::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("tokenizer file not found: {}", tokenizer_path.display()),
            )));
        }

        let mut tokenizer = Tokenizer::from_file(tokenizer_path)
            .map_err(|error| SemanticError::Tokenizer(error.to_string()))?;
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: MAX_SEQUENCE_LENGTH,
                ..TruncationParams::default()
            }))
            .map_err(|error| SemanticError::Tokenizer(error.to_string()))?;

        let mut session = Session::builder(ort_environment()?)
            .map_err(|error| SemanticError::Ort(error.to_string()))?
            .with_optimization_level(GraphOptimizationLevel::All)
            .map_err(|error| SemanticError::Ort(error.to_string()))?
            .commit_from_file(model_path)
            .map_err(|error| SemanticError::Ort(error.to_string()))?;
        // Keep the session field mutable at runtime; `run` requires &mut self.
        let _ = &mut session;

        ACTIVE_SEMANTIC_CLASSIFIERS.fetch_add(1, Ordering::SeqCst);
        Ok(Self {
            session,
            tokenizer,
            model_path: model_path.to_path_buf(),
        })
    }

    /// Path of the loaded ONNX model (diagnostics/tests).
    pub fn model_path(&self) -> &Path {
        &self.model_path
    }

    /// Embeds a single already-assembled text chunk and returns the L2-normalized
    /// 512-dimensional `[CLS]` sentence vector.
    pub fn embed(&mut self, text: &str) -> Result<[f32; PROTOTYPE_DIM], SemanticError> {
        let prepared = truncate_chars(prepare_text(text), MAX_INPUT_CHARS);
        if prepared.trim().is_empty() {
            return Err(SemanticError::EmptyInput);
        }

        let encoding = self
            .tokenizer
            .encode(prepared.as_str(), true)
            .map_err(|error| SemanticError::Tokenizer(error.to_string()))?;
        let seq_len = encoding.get_ids().len();
        if seq_len == 0 {
            return Err(SemanticError::EmptyInput);
        }
        let ids: Vec<i64> = encoding.get_ids().iter().map(|id| i64::from(*id)).collect();
        let attention_mask: Vec<i64> = encoding
            .get_attention_mask()
            .iter()
            .map(|value| i64::from(*value))
            .collect();
        let token_type_ids: Vec<i64> = encoding
            .get_type_ids()
            .iter()
            .map(|value| i64::from(*value))
            .collect();

        let input_ids = Tensor::from_array(([1usize, seq_len], ids))
            .map_err(|error| SemanticError::Ort(error.to_string()))?;
        let attention_mask = Tensor::from_array(([1usize, seq_len], attention_mask))
            .map_err(|error| SemanticError::Ort(error.to_string()))?;
        let token_type_ids = Tensor::from_array(([1usize, seq_len], token_type_ids))
            .map_err(|error| SemanticError::Ort(error.to_string()))?;

        let outputs = self
            .session
            .run(ort::inputs![
                "input_ids" => input_ids,
                "attention_mask" => attention_mask,
                "token_type_ids" => token_type_ids,
            ])
            .map_err(|error| SemanticError::Ort(error.to_string()))?;
        if outputs.len() == 0 {
            return Err(SemanticError::InvalidOutput(
                "missing first output".to_owned(),
            ));
        }
        let output = &outputs[0];
        let (_shape, data) = output
            .try_extract_tensor::<f32>()
            .map_err(|error| SemanticError::InvalidOutput(error.to_string()))?;
        if data.len() < PROTOTYPE_DIM {
            return Err(SemanticError::InvalidOutput(format!(
                "expected at least {PROTOTYPE_DIM} floats, got {}",
                data.len()
            )));
        }

        let mut vector = [0.0_f32; PROTOTYPE_DIM];
        vector.copy_from_slice(&data[..PROTOTYPE_DIM]);
        let norm = vector.iter().map(|value| value * value).sum::<f32>().sqrt();
        if !norm.is_finite() || norm <= 1.0e-12 {
            return Err(SemanticError::InvalidOutput(
                "degenerate embedding norm".to_owned(),
            ));
        }
        for value in &mut vector {
            *value /= norm;
        }
        Ok(vector)
    }

    /// Classifies one text chunk, returning the Top-1 model category id (0..=20)
    /// and its cosine similarity against the static prototype vectors.
    pub fn classify(&mut self, text: &str) -> Result<(usize, f32), SemanticError> {
        let vector = self.embed(text)?;
        Ok(match_prototypes(&vector))
    }

    /// Builds the high signal-to-noise input text from metadata fields.
    pub fn classify_fields(
        &mut self,
        title: &str,
        description: &str,
        subject: Option<&str>,
    ) -> Result<(usize, f32), SemanticError> {
        let text = assemble_book_text(title, description, subject.unwrap_or(""));
        self.classify(&text)
    }
}

impl Drop for SemanticClassifier {
    fn drop(&mut self) {
        ACTIVE_SEMANTIC_CLASSIFIERS.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Matches an L2-normalized embedding against the 21 static prototypes.
///
/// Returns `(category_id, cosine)` where `category_id` is the model taxonomy
/// id in `0..=20` (0 = 文学与小说, 14 = 语言学习, 19 = 进口原版书, 20 = 杂志/期刊).
pub fn match_prototypes(vector: &[f32; PROTOTYPE_DIM]) -> (usize, f32) {
    let mut best_id = 0_usize;
    let mut best_score = f32::NEG_INFINITY;
    for (index, prototype) in PROTOTYPE_EMBEDDINGS.iter().enumerate() {
        let score = vector
            .iter()
            .zip(prototype.iter())
            .map(|(left, right)| left * right)
            .sum::<f32>();
        if score > best_score {
            best_score = score;
            best_id = PROTOTYPE_CATEGORY_IDS[index] as usize;
        }
    }
    (best_id, best_score)
}

/// Scores all 21 prototypes; used for diagnostics and confidence margins.
pub fn prototype_scores(vector: &[f32; PROTOTYPE_DIM]) -> [f32; PROTOTYPE_COUNT] {
    let mut scores = [0.0_f32; PROTOTYPE_COUNT];
    for (index, prototype) in PROTOTYPE_EMBEDDINGS.iter().enumerate() {
        scores[index] = vector
            .iter()
            .zip(prototype.iter())
            .map(|(left, right)| left * right)
            .sum::<f32>();
    }
    scores
}

/// Assembles the title, description and subject into one BERT input chunk.
pub fn assemble_book_text(title: &str, description: &str, subject: &str) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(3);
    for part in [title, subject, description] {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed);
        }
    }
    prepare_text(&parts.join("\n"))
}

fn prepare_text(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn truncate_chars(text: String, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        text
    } else {
        text.chars().take(max_chars).collect()
    }
}

#[cfg(test)]
pub(crate) static MODEL_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn model_dir() -> Option<PathBuf> {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("..")
            .join("assets")
            .join("models");
        if dir.join(MODEL_FILE_NAME).is_file() && dir.join(TOKENIZER_FILE_NAME).is_file() {
            Some(dir)
        } else {
            None
        }
    }

    #[test]
    fn prototype_embeddings_are_l2_normalized_and_aligned() {
        assert_eq!(PROTOTYPE_COUNT, 21);
        assert_eq!(PROTOTYPE_DIM, 512);
        assert_eq!(PROTOTYPE_CATEGORY_IDS[0], 0);
        assert_eq!(PROTOTYPE_CATEGORY_IDS[20], 20);
        for prototype in &PROTOTYPE_EMBEDDINGS {
            let norm = prototype.iter().map(|value| value * value).sum::<f32>().sqrt();
            assert!((norm - 1.0).abs() < 1.0e-3, "prototype norm {norm}");
        }
    }

    #[test]
    fn semantic_top1_translates_abstract_titles() {
        let Some(dir) = model_dir() else {
            eprintln!("skipping semantic test: model assets are not present");
            return;
        };
        let _guard = MODEL_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut classifier = SemanticClassifier::from_model_dir(&dir).expect("load model");
        let cases = [
            ("三体", "一部让人欲罢不能的畅销作品，讲述叶文洁、汪淼、史强、罗辑、章北海的故事。", 0_usize),
            ("人类简史", "十万年前，地球上至少有六种不同的人，为何最终只剩下智人一种？", 1_usize),
            ("原则", "瑞·达利欧分享了自己在数十年中积累的决策准则与反思记录。", 18_usize),
        ];
        for (title, description, expected_id) in cases {
            let (category_id, cosine) = classifier.classify_fields(title, description, None).expect("classify");
            assert_eq!(category_id, expected_id, "title={title} cosine={cosine}");
            assert!(
                cosine.is_finite() && cosine > 0.2 && cosine <= 1.0001,
                "unexpected cosine {cosine} for {title}"
            );
        }
        // Dropping the classifier releases the resident model immediately.
        assert_eq!(active_semantic_classifiers(), 1);
        drop(classifier);
        assert_eq!(active_semantic_classifiers(), 0);
    }
}
