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
    for candidate in &document.raw_candidates {
        if candidate
            .source_word_ids
            .iter()
            .any(|id| !word_ids.contains(id.as_str()))
        {
            errors.push(format!("{}: unknown source_word_id", candidate.line_id));
        }
        if let Some(level) = candidate.level {
            if level == 0 {
                errors.push(format!("{}: invalid hierarchy level", candidate.line_id));
            }
        }
        if !(0.0..=1.0).contains(&candidate.confidence) {
            errors.push(format!("{}: invalid confidence", candidate.line_id));
        }
    }
    errors
}
