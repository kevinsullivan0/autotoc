use crate::ir::Candidate;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Record<'a> {
    pub title: &'a str,
    pub level: u8,
    pub page: u32,
    pub page_label: Option<&'a str>,
    pub y: Option<f64>,
    pub parent: Option<&'a str>,
    pub end_page: u32,
    pub confidence: f64,
    pub source: &'a [String],
    pub policy: &'a str,
}

pub fn records<'a>(candidates: &'a [Candidate], policy: &'a str) -> Vec<Record<'a>> {
    let mut result = Vec::with_capacity(candidates.len());
    let mut ancestors: Vec<&Candidate> = Vec::new();
    for (index, item) in candidates.iter().enumerate() {
        let level = item.level.unwrap_or(1).max(1);
        ancestors.retain(|ancestor| ancestor.level.unwrap_or(1) < level);
        let parent = ancestors.last().map(|ancestor| ancestor.text.as_str());
        let end_page = candidates[index + 1..]
            .iter()
            .find(|next| next.level.unwrap_or(1) <= level)
            .map(|next| next.page.saturating_sub(1).max(item.page))
            .unwrap_or(
                item.page
                    .max(candidates.last().map(|last| last.page).unwrap_or(item.page)),
            );
        let y = item.extra.get("top").and_then(|value| value.as_f64());
        let page_label = item
            .extra
            .get("page_label")
            .and_then(|value| value.as_str());
        result.push(Record {
            title: &item.text,
            level,
            page: item.page,
            page_label,
            y,
            parent,
            end_page,
            confidence: item.confidence,
            source: &item.reasons,
            policy,
        });
        ancestors.push(item);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Candidate;
    use std::collections::BTreeMap;

    fn candidate(text: &str, level: u8, page: u32) -> Candidate {
        Candidate {
            line_id: text.into(),
            text: text.into(),
            page,
            level: Some(level),
            role: "heading".into(),
            reasons: vec![],
            source_word_ids: vec![],
            source_line_ids: vec![],
            confidence: 0.9,
            confidence_tier: "high".into(),
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn derives_parents_and_section_ends() {
        let input = vec![
            candidate("Main", 1, 1),
            candidate("Child", 2, 2),
            candidate("Next", 1, 4),
        ];
        let output = records(&input, "publisher");
        assert_eq!(output[1].parent, Some("Main"));
        assert_eq!(output[0].end_page, 3);
        assert_eq!(output[1].end_page, 3);
    }
}
