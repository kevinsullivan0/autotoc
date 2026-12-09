use crate::ir::Document;
use std::collections::HashSet;

pub fn document(document: &Document) -> Vec<String> {
    let mut errors = Vec::new();
    if document.schema_version != "autotoc-ir-v1" {
        errors.push("schema_version must be autotoc-ir-v1".into());
    }
    let word_ids: HashSet<&str> = document
        .words
        .iter()
        .map(|word| word.word_id.as_str())
        .collect();
    if word_ids.len() != document.words.len() {
        errors.push("word identifiers are not unique".into());
    }
    let mut raw_signatures: HashSet<(&str, u32)> = HashSet::new();
    for candidate in &document.raw_candidates {
        raw_signatures.insert((candidate.text.as_str(), candidate.page));
        if candidate
            .source_word_ids
            .iter()
            .any(|id| !word_ids.contains(id.as_str()))
        {
            errors.push(format!("{}: unknown source_word_id", candidate.line_id));
        }
        if let (Some(x0), Some(x1)) = (
            candidate.extra.get("x0").and_then(|v| v.as_f64()),
            candidate.extra.get("x1").and_then(|v| v.as_f64()),
        ) && x0 > x1
        {
            errors.push(format!(
                "{}: inverted horizontal geometry",
                candidate.line_id
            ));
        }
        if let (Some(top), Some(bottom)) = (
            candidate.extra.get("top").and_then(|v| v.as_f64()),
            candidate.extra.get("bottom").and_then(|v| v.as_f64()),
        ) && top > bottom
        {
            errors.push(format!("{}: inverted vertical geometry", candidate.line_id));
        }
        if let Some(level) = candidate.level
            && level == 0
        {
            errors.push(format!("{}: invalid hierarchy level", candidate.line_id));
        }
        if !(0.0..=1.0).contains(&candidate.confidence) {
            errors.push(format!("{}: invalid confidence", candidate.line_id));
        }
    }
    for candidate in &document.candidates {
        if !raw_signatures.contains(&(candidate.text.as_str(), candidate.page)) {
            errors.push(format!(
                "{}: policy candidate not present in raw_candidates",
                candidate.line_id
            ));
        }
        if let Some(level) = candidate.level
            && level == 0
        {
            errors.push(format!("{}: invalid hierarchy level", candidate.line_id));
        }
        if !(0.0..=1.0).contains(&candidate.confidence) {
            errors.push(format!("{}: invalid confidence", candidate.line_id));
        }
    }
    errors
}
