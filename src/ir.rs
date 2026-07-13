use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Word {
    pub word_id: String,
    pub line_id: String,
    #[serde(default)]
    pub text: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct StyleRun {
    pub run_id: String,
    pub line_id: String,
    #[serde(default)]
    pub source_word_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Block {
    pub block_id: String,
    #[serde(default)]
    pub source_line_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Candidate {
    #[serde(default)]
    pub line_id: String,
    pub text: String,
    pub page: u32,
    pub level: Option<u8>,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub reasons: Vec<String>,
    #[serde(default)]
    pub source_word_ids: Vec<String>,
    #[serde(default)]
    pub source_line_ids: Vec<String>,
    #[serde(default)]
    pub confidence: f64,
    #[serde(default)]
    pub confidence_tier: String,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Document {
    pub schema_version: String,
    pub pdf: String,
    pub pages: [u32; 2],
    pub policy: String,
    #[serde(default)]
    pub words: Vec<Word>,
    #[serde(default)]
    pub style_runs: Vec<StyleRun>,
    #[serde(default)]
    pub multiline_blocks: Vec<Block>,
    #[serde(default)]
    pub candidates: Vec<Candidate>,
    #[serde(default)]
    pub raw_candidates: Vec<Candidate>,
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
}
