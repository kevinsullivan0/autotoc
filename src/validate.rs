use crate::ir::Document;
use std::collections::HashSet;

/// Semantic checks are also applied when consuming saved IR. Older v1
/// producers may omit optional evidence or use a normalized policy level.
pub fn document(document: &Document) -> Vec<String> {
    let mut errors = Vec::new();
    if document.schema_version != "autotoc-ir-v1" {
        errors.push("schema_version must be autotoc-ir-v1".into());
    }
    let [first, last] = document.pages;
    if first == 0 || first > last {
        errors.push("IR pages must be one-based and ascending".into());
    }
    if document.pdf.trim().is_empty() {
        errors.push("IR source PDF path cannot be empty".into());
    }
    if let Some(digest) = document.extra.get("source_sha256")
        && !digest.as_str().is_some_and(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
        })
    {
        errors.push("IR source_sha256 must contain 64 lowercase hexadecimal digits".into());
    }
    if let Err(error) = crate::policy::Policy::parse(&document.policy) {
        errors.push(error);
    }
    let word_ids: HashSet<_> = document.words.iter().map(|w| w.word_id.as_str()).collect();
    if word_ids.len() != document.words.len() {
        errors.push("word identifiers are not unique".into());
    }
    let unknown_words = |ids: &[String]| ids.iter().any(|id| !word_ids.contains(id.as_str()));
    for run in &document.style_runs {
        if unknown_words(&run.source_word_ids) {
            errors.push(format!("{}: unknown source_word_id", run.run_id));
        }
    }
    let sources: HashSet<_> = document
        .raw_candidates
        .iter()
        .flat_map(|c| &c.source_line_ids)
        .collect();
    for block in &document.multiline_blocks {
        if block.source_line_ids.is_empty()
            || block.source_line_ids.iter().any(|id| !sources.contains(id))
        {
            errors.push(format!(
                "{}: empty or unknown source_line_ids",
                block.block_id
            ));
        }
    }
    let mut raw_ids = std::collections::HashMap::new();
    for item in &document.raw_candidates {
        if !item.line_id.is_empty()
            && raw_ids
                .insert(&item.line_id, (&item.text, item.page))
                .is_some()
        {
            errors.push(format!("{}: duplicate raw line identifier", item.line_id));
        }
    }
    let raw: HashSet<_> = document
        .raw_candidates
        .iter()
        .map(|c| (&c.text, c.page))
        .collect();
    for item in &document.candidates {
        if !raw.contains(&(&item.text, item.page))
            || (!item.line_id.is_empty()
                && !raw_ids.is_empty()
                && raw_ids.get(&item.line_id) != Some(&(&item.text, item.page)))
        {
            errors.push(format!(
                "{}: policy candidate not present in raw_candidates",
                item.line_id
            ));
        }
    }
    for c in document.raw_candidates.iter().chain(&document.candidates) {
        let id = &c.line_id;
        if c.text.trim().is_empty() {
            errors.push(format!("{id}: empty bookmark title"));
        }
        if !(first..=last).contains(&c.page) {
            errors.push(format!("{id}: page {} outside IR range", c.page));
        }
        if unknown_words(&c.source_word_ids) {
            errors.push(format!("{id}: unknown source_word_id"));
        }
        for field in ["top", "bottom", "x0", "x1", "page_width", "page_height"] {
            if let Some(value) = c.extra.get(field)
                && value.as_f64().is_none_or(|v| {
                    !v.is_finite()
                        || v.abs() > f32::MAX as f64
                        || (field.starts_with("page_") && v <= 0.)
                })
            {
                errors.push(format!("{id}: invalid {field}"));
            }
        }
        for (lo, hi, axis) in [("x0", "x1", "horizontal"), ("top", "bottom", "vertical")] {
            if let (Some(a), Some(b)) = (
                c.extra.get(lo).and_then(|v| v.as_f64()),
                c.extra.get(hi).and_then(|v| v.as_f64()),
            ) && a > b
            {
                errors.push(format!("{id}: inverted {axis} geometry"));
            }
        }
        if c.extra.get("page_only").is_some_and(|v| !v.is_boolean()) {
            errors.push(format!("{id}: page_only must be a boolean"));
        }
        if let Some(value) = c.extra.get("hierarchy_confidence")
            && value.as_f64().is_none_or(|v| !(0.0..=1.0).contains(&v))
        {
            errors.push(format!("{id}: invalid hierarchy confidence"));
        }
        if let Some(value) = c.extra.get("hierarchy_alternatives")
            && value.as_array().is_none_or(|levels| {
                levels
                    .iter()
                    .any(|v| v.as_u64().is_none_or(|n| !(1..=255).contains(&n)))
            })
        {
            errors.push(format!("{id}: invalid hierarchy alternatives"));
        }
        if c.level == Some(0) {
            errors.push(format!("{id}: invalid hierarchy level"));
        }
        if !(0.0..=1.0).contains(&c.confidence) {
            errors.push(format!("{id}: invalid confidence"));
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn validates_range_and_policy_geometry() {
        let mut d: Document = serde_json::from_value(serde_json::json!({
            "schema_version":"autotoc-ir-v1","pdf":"input.pdf","pages":[1,3],"policy":"publisher",
            "raw_candidates":[{"text":"Heading","page":2,"level":3}],
            "candidates":[{"text":"Heading","page":2,"level":1}]
        }))
        .unwrap();
        assert!(document(&d).is_empty());
        d.pages = [0, 1];
        d.candidates[0].extra.insert("top".into(), "bad".into());
        let errors = document(&d).join(" ");
        for reason in ["ascending", "outside IR range", "invalid top"] {
            assert!(errors.contains(reason));
        }
    }
}
