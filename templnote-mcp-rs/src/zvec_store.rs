use crate::chunker::{TextChunk, chunk_blocks};
use crate::embedder::{EMBEDDING_DIM, Embedder};
use crate::vault_db::{SearchHit, VaultBlock, default_cache_dir, truncate_with_ellipsis};
use half::f16;
use rusqlite::{Connection, params};
use std::collections::HashMap;
use std::path::Path;
use zvec_rust::{
    Collection, CollectionSchema, DataType, Doc, FieldSchema, IndexParams, MetricType, SearchQuery,
    initialize,
};

pub struct ZvecStore {
    collection: Collection,
    state_conn: Connection,
}

impl ZvecStore {
    pub fn open_default(documents_root: &Path) -> Result<Self, String> {
        let hex = crate::vault_db::vault_hash_hex(documents_root);
        let dir = default_cache_dir().join("zvec").join(hex);
        Self::open(&dir)
    }

    pub fn open(dir: &Path) -> Result<Self, String> {
        let _ = initialize(None);
        std::fs::create_dir_all(dir).map_err(|e| format!("Failed to create zvec dir: {e}"))?;
        let col_dir = dir.join("collection");
        let col_str = col_dir.to_string_lossy();
        let state_db = dir.join("sync_state.db");

        let state_conn =
            Connection::open(&state_db).map_err(|e| format!("sync_state.db error: {e}"))?;
        state_conn
            .execute_batch(
                "CREATE TABLE IF NOT EXISTS chunk_hashes (
                    chunk_id TEXT PRIMARY KEY,
                    content_hash TEXT NOT NULL
                );",
            )
            .map_err(|e| format!("sync_state schema error: {e}"))?;

        let collection = if col_dir.exists() {
            Collection::open(&col_str, None).map_err(|e| format!("zvec open error: {e}"))?
        } else {
            let schema = CollectionSchema::builder("templnote_chunks")
                .add_field(
                    FieldSchema::new("path", DataType::String, false, 0)
                        .map_err(|e| e.to_string())?,
                )
                .add_field(
                    FieldSchema::new("title", DataType::String, false, 0)
                        .map_err(|e| e.to_string())?,
                )
                .add_field(
                    FieldSchema::new("block_id", DataType::String, false, 0)
                        .map_err(|e| e.to_string())?,
                )
                .add_field(
                    FieldSchema::new("snippet", DataType::String, false, 0)
                        .map_err(|e| e.to_string())?,
                )
                .add_vector_field(
                    "embedding",
                    DataType::VectorFp16,
                    EMBEDDING_DIM as u32,
                    IndexParams::hnsw(MetricType::Cosine, 16, 200).map_err(|e| e.to_string())?,
                )
                .build()
                .map_err(|e| e.to_string())?;

            Collection::create_and_open(&col_str, &schema, None)
                .map_err(|e| format!("zvec create error: {e}"))?
        };

        Ok(Self {
            collection,
            state_conn,
        })
    }

    pub fn sync_blocks(
        &mut self,
        blocks: &[VaultBlock],
        embedder: &mut Embedder,
    ) -> Result<usize, String> {
        let chunks = chunk_blocks(blocks, 300);

        let mut existing: HashMap<String, String> = HashMap::new();
        {
            let mut stmt = self
                .state_conn
                .prepare("SELECT chunk_id, content_hash FROM chunk_hashes")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?;
            for r in rows {
                let (id, h) = r.map_err(|e| e.to_string())?;
                existing.insert(id, h);
            }
        }

        let mut seen = HashMap::with_capacity(chunks.len());
        let mut dirty: Vec<TextChunk> = Vec::new();
        for c in chunks {
            seen.insert(c.chunk_id.clone(), c.content_hash.clone());
            if existing.get(&c.chunk_id) != Some(&c.content_hash) {
                dirty.push(c);
            }
        }

        let deleted: Vec<String> = existing
            .keys()
            .filter(|k| !seen.contains_key(*k))
            .cloned()
            .collect();

        if !deleted.is_empty() {
            let del_refs: Vec<&str> = deleted.iter().map(|s| s.as_str()).collect();
            self.collection
                .delete(&del_refs)
                .map_err(|e| format!("zvec delete error: {e}"))?;
            let tx = self.state_conn.transaction().map_err(|e| e.to_string())?;
            {
                let mut stmt = tx
                    .prepare_cached("DELETE FROM chunk_hashes WHERE chunk_id = ?1")
                    .map_err(|e| e.to_string())?;
                for id in &deleted {
                    stmt.execute(params![id]).map_err(|e| e.to_string())?;
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
        }

        let mut upserted = 0usize;
        for batch in dirty.chunks(32) {
            let texts: Vec<&str> = batch.iter().map(|c| c.text.as_str()).collect();
            let vecs = embedder.embed_fp16(&texts)?;
            let mut docs = Vec::with_capacity(batch.len());

            for (chunk, vec) in batch.iter().zip(vecs) {
                let mut doc = Doc::new().map_err(|e| e.to_string())?;
                doc.set_pk(&chunk.chunk_id);
                let snippet = truncate_with_ellipsis(&chunk.text, 200);
                doc.add_string("path", &chunk.path)
                    .map_err(|e| e.to_string())?;
                doc.add_string("title", &chunk.title)
                    .map_err(|e| e.to_string())?;
                doc.add_string("block_id", &chunk.start_block_id)
                    .map_err(|e| e.to_string())?;
                doc.add_string("snippet", &snippet)
                    .map_err(|e| e.to_string())?;
                let f32_vec: Vec<f32> = vec.iter().map(|x| x.to_f32()).collect();
                doc.add_vector_f32("embedding", &f32_vec)
                    .map_err(|e| e.to_string())?;
                docs.push(doc);
            }

            let doc_refs: Vec<&Doc> = docs.iter().collect();
            self.collection
                .upsert(&doc_refs)
                .map_err(|e| format!("zvec upsert error: {e}"))?;

            let tx = self.state_conn.transaction().map_err(|e| e.to_string())?;
            {
                let mut stmt = tx
                    .prepare_cached(
                        "INSERT OR REPLACE INTO chunk_hashes (chunk_id, content_hash) VALUES (?1, ?2)",
                    )
                    .map_err(|e| e.to_string())?;
                for chunk in batch {
                    stmt.execute(params![chunk.chunk_id, chunk.content_hash])
                        .map_err(|e| e.to_string())?;
                }
            }
            tx.commit().map_err(|e| e.to_string())?;
            upserted += batch.len();
        }

        if upserted > 0 || !deleted.is_empty() {
            let _ = self.collection.flush();
        }

        Ok(upserted)
    }

    pub fn query_fp16(&self, query_vec: &[f16], topk: usize) -> Result<Vec<SearchHit>, String> {
        let f32_vec: Vec<f32> = query_vec.iter().map(|x| x.to_f32()).collect();
        let q = SearchQuery::new("embedding", &f32_vec, topk as i32).map_err(|e| e.to_string())?;

        let docs = self
            .collection
            .query(&q)
            .map_err(|e| format!("zvec query error: {e}"))?;

        let mut hits = Vec::with_capacity(docs.len());
        for doc in docs {
            let path = doc
                .get_string("path")
                .unwrap_or_default()
                .unwrap_or_default();
            let title = doc
                .get_string("title")
                .unwrap_or_default()
                .unwrap_or_default();
            let block_id = doc
                .get_string("block_id")
                .unwrap_or_default()
                .unwrap_or_default();
            let snippet = doc
                .get_string("snippet")
                .unwrap_or_default()
                .unwrap_or_default();
            hits.push(SearchHit {
                item_id: 0,
                kind: "note".to_string(),
                path,
                block_id,
                title,
                snippet,
                score: doc.get_score() as f64,
            });
        }
        Ok(hits)
    }
}
