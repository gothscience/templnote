use half::f16;
use ort::environment::Environment;
use ort::ep::DirectML;
use ort::session::Session;
use ort::value::Tensor;
use std::path::{Path, PathBuf};
use tokenizers::Tokenizer;

pub const EMBEDDING_DIM: usize = 384;

pub struct Embedder {
    _env: Environment,
    session: Session,
    tokenizer: Tokenizer,
}

impl Embedder {
    pub fn default_model_dir() -> PathBuf {
        crate::vault_db::local_app_data_dir()
            .join("Templnote")
            .join("models")
            .join("bge-small-en-v1.5")
    }

    pub fn try_load_default() -> Result<Self, String> {
        Self::load(&Self::default_model_dir())
    }

    pub fn load(model_dir: &Path) -> Result<Self, String> {
        let model_path = model_dir.join("model.onnx");
        let tok_path = model_dir.join("tokenizer.json");
        if !model_path.exists() || !tok_path.exists() {
            return Err(format!(
                "ONNX model not found in {}. Place model.onnx and tokenizer.json there to enable semantic search.",
                model_dir.display()
            ));
        }

        let env = ort::init()
            .with_name("templnote-mcp-rs")
            .build()
            .map_err(|e| format!("ort environment error: {e}"))?;

        let session = Session::builder(&env)
            .map_err(|e| format!("ort builder error: {e}"))?
            .with_execution_providers([DirectML::default().build()])
            .map_err(|e| format!("DirectML EP error: {e}"))?
            .commit_from_file(&model_path)
            .map_err(|e| format!("Failed to load ONNX model: {e}"))?;

        let tokenizer = Tokenizer::from_file(&tok_path)
            .map_err(|e| format!("Failed to load tokenizer.json: {e}"))?;

        Ok(Self {
            _env: env,
            session,
            tokenizer,
        })
    }

    /// Embeds a batch of texts into L2-normalized FP16 384-dim vectors.
    pub fn embed_fp16(&mut self, texts: &[&str]) -> Result<Vec<Vec<f16>>, String> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        let encodings = self
            .tokenizer
            .encode_batch(texts.to_vec(), true)
            .map_err(|e| format!("Tokenize error: {e}"))?;

        let batch = encodings.len();
        let seq_len = encodings
            .iter()
            .map(|e| e.get_ids().len())
            .max()
            .unwrap_or(1)
            .min(512);

        let mut input_ids = vec![0i64; batch * seq_len];
        let mut attention_mask = vec![0i64; batch * seq_len];
        let mut token_type_ids = vec![0i64; batch * seq_len];

        for (b, enc) in encodings.iter().enumerate() {
            let ids = enc.get_ids();
            let mask = enc.get_attention_mask();
            let len = ids.len().min(seq_len);
            for t in 0..len {
                input_ids[b * seq_len + t] = ids[t] as i64;
                attention_mask[b * seq_len + t] = mask[t] as i64;
                token_type_ids[b * seq_len + t] = 0;
            }
        }

        let ids_tensor = Tensor::from_array(([batch, seq_len], input_ids))
            .map_err(|e| format!("Tensor error: {e}"))?;
        let mask_tensor = Tensor::from_array(([batch, seq_len], attention_mask.clone()))
            .map_err(|e| format!("Tensor error: {e}"))?;
        let type_tensor = Tensor::from_array(([batch, seq_len], token_type_ids))
            .map_err(|e| format!("Tensor error: {e}"))?;

        let outputs = self
            .session
            .run(ort::inputs![
                "input_ids" => ids_tensor,
                "attention_mask" => mask_tensor,
                "token_type_ids" => type_tensor
            ])
            .map_err(|e| format!("ONNX inference error: {e}"))?;

        let (shape, data) = outputs[0]
            .try_extract_tensor::<f32>()
            .map_err(|e| format!("Extract tensor error: {e}"))?;

        let dims = shape.as_ref();
        let hidden = match dims.len() {
            3 => dims[2].max(0) as usize,
            2 => dims[1].max(0) as usize,
            _ => return Err(format!("Unexpected ONNX output rank: {}", dims.len())),
        };
        if hidden == 0 {
            return Err("ONNX output has zero hidden dimension".to_string());
        }
        let expected_len = if dims.len() == 3 {
            batch.saturating_mul(seq_len).saturating_mul(hidden)
        } else {
            batch.saturating_mul(hidden)
        };
        if data.len() < expected_len {
            return Err(format!(
                "ONNX output buffer too small: got {}, expected at least {}",
                data.len(),
                expected_len
            ));
        }
        let mut results = Vec::with_capacity(batch);

        for b in 0..batch {
            let mut vec_f32 = vec![0.0f32; hidden];
            if dims.len() == 3 {
                let mut count = 0.0f32;
                for t in 0..seq_len {
                    if attention_mask[b * seq_len + t] == 0 {
                        continue;
                    }
                    count += 1.0;
                    let base = (b * seq_len + t) * hidden;
                    for d in 0..hidden {
                        vec_f32[d] += data[base + d];
                    }
                }
                if count > 0.0 {
                    for v in &mut vec_f32 {
                        *v /= count;
                    }
                }
            } else {
                let base = b * hidden;
                vec_f32.copy_from_slice(&data[base..base + hidden]);
            }

            let norm: f32 = vec_f32.iter().map(|x| x * x).sum::<f32>().sqrt();
            let inv = if norm > 1e-12 { 1.0 / norm } else { 0.0 };
            let fp16_vec: Vec<f16> = vec_f32
                .into_iter()
                .map(|x| f16::from_f32(x * inv))
                .collect();
            results.push(fp16_vec);
        }

        Ok(results)
    }
}
