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
    #[serde(flatten)]
    pub extra: BTreeMap<String, Value>,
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

impl Candidate {
    pub fn hierarchy_confidence(&self) -> f64 {
        self.extra
            .get("hierarchy_confidence")
            .and_then(Value::as_f64)
            .unwrap_or(self.confidence)
    }

    pub fn hierarchy_alternatives(&self) -> &[Value] {
        self.extra
            .get("hierarchy_alternatives")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default()
    }

    pub fn has_uncertain_level(&self) -> bool {
        self.hierarchy_alternatives().len() > 1 && self.hierarchy_confidence() < 0.65
    }

    pub fn is_page_only(&self) -> bool {
        self.extra.get("page_only").and_then(Value::as_bool) == Some(true)
    }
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

impl Document {
    /// Attach page-level geometry to both candidate arrays. Extraction
    /// emits physical pages in ascending order, including for partial ranges.
    pub fn add_layout_metadata(&mut self, lines: &[crate::extract::RawLine]) {
        use serde_json::json;
        let mut templates = BTreeMap::new();
        let mut gutters = BTreeMap::new();
        let mut regions = Vec::new();
        for page_lines in lines.chunk_by(|a, b| a.page == b.page) {
            let first = &page_lines[0];
            let page = first.page;
            let width = first.page_width;
            let mut region = |column: u8, x0: f64, x1: f64, kind: &str| {
                regions.push(json!({
                    "page":page, "column_id":column, "region_id":column,
                    "x0":x0,"x1":x1,"top":0.,"bottom":first.page_height,"kind":kind,
                }));
            };
            templates.insert(
                page,
                if page.is_multiple_of(2) {
                    "left_body"
                } else {
                    "right_body"
                },
            );
            if let Some([left, right]) = crate::layout::gutter(page_lines) {
                gutters.insert(page, (left, right));
                region(0, 0., width, "page");
                region(1, 0., left, "column");
                region(2, right, width, "column");
            } else {
                region(0, 0., width, "body");
            }
        }
        for c in &self.raw_candidates {
            if c.extra.get("page_template").and_then(Value::as_str) == Some("chapter_opening") {
                templates.insert(c.page, "chapter_opening");
            }
        }
        for c in self.raw_candidates.iter_mut().chain(&mut self.candidates) {
            if let Some(template) = templates.get(&c.page) {
                c.extra
                    .insert("page_template".into(), Value::from(*template));
            }
            if let Some(&(left, right)) = gutters.get(&c.page)
                && !c.is_page_only()
            {
                let column = if c
                    .extra
                    .get("x1")
                    .and_then(Value::as_f64)
                    .is_some_and(|x| x <= left)
                {
                    1
                } else if c
                    .extra
                    .get("x0")
                    .and_then(Value::as_f64)
                    .is_some_and(|x| x >= right)
                {
                    2
                } else {
                    0
                };
                c.extra.insert("region_id".into(), Value::from(column));
                c.extra.insert("column_id".into(), Value::from(column));
            }
        }
        self.extra.insert("page_templates".into(), json!(templates));
        self.extra.insert("regions".into(), Value::Array(regions));
    }

    /// Record why a detection appears in the current navigation and how
    /// changing policy would affect it, without running extraction again.
    pub fn add_review_metadata(
        &mut self,
        active: crate::policy::Policy,
        options: &crate::policy::Options,
    ) {
        use crate::policy::{Options, Policy, decisions};
        use serde_json::json;

        self.multiline_blocks.clear();
        let raw = &self.raw_candidates;
        let defaults = [
            ("minimal", Policy::Minimal),
            ("publisher", Policy::Publisher),
            ("detailed", Policy::Detailed),
        ]
        .map(|(name, policy)| (name, decisions(raw, policy, &Options::defaults(policy))));
        let mut omitted = Vec::new();
        let mut review = Vec::with_capacity(raw.len());
        for (i, (item, decision)) in raw.iter().zip(decisions(raw, active, options)).enumerate() {
            if let Err(reason) = decision {
                omitted.push(json!({
                    "line_id": item.line_id, "text": item.text,
                    "page": item.page, "reasons": [reason],
                }));
            }
            let policies: Vec<_> = defaults
                .iter()
                .filter_map(|(name, plans)| plans[i].is_ok().then_some(name))
                .collect();
            review.push(json!({
                "decision": "accepted", "text":item.text, "page":item.page, "level":item.level,
                "confidence":item.confidence, "confidence_tier":item.confidence_tier,
                "role":item.role, "policies":policies, "evidence":item.reasons,
            }));

            // A printed entry is supporting evidence, not a second line on
            // the body page. Only group genuine multiline body detections.
            let sources: Vec<_> = item
                .source_line_ids
                .iter()
                .filter(|id| !id.contains("-entry"))
                .cloned()
                .collect();
            if sources.len() > 1 {
                let mut extra = BTreeMap::from([
                    ("page".into(), Value::from(item.page)),
                    ("text".into(), Value::from(item.text.clone())),
                ]);
                for field in ["x0", "x1", "top", "bottom"] {
                    if let Some(value) = item.extra.get(field) {
                        extra.insert(field.into(), value.clone());
                    }
                }
                self.multiline_blocks.push(Block {
                    block_id: format!("b{}", i + 1),
                    source_line_ids: sources,
                    extra,
                });
            }
        }
        self.extra.insert("review".into(), Value::Array(review));
        self.extra.insert(
            "policy_report".into(),
            json!({
                "policy":self.policy,
                "detected_count":raw.len(),
                "included_count":self.candidates.len(),
                "omitted_count":omitted.len(),
                "omitted":omitted,
            }),
        );
    }
}
