use crate::ir::Candidate;
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Record<'a> {
    /// Links to the detection in IR. Older producers may have no identifiers.
    pub line_id: Option<&'a str>,
    pub parent_id: Option<&'a str>,
    pub source_line_ids: &'a [String],
    pub title: &'a str,
    pub level: u8,
    pub page: u32,
    pub page_label: Option<&'a str>,
    pub y: Option<f64>,
    pub parent: Option<&'a str>,
    pub end_page: u32,
    pub confidence: f64,
    pub hierarchy_confidence: f64,
    pub hierarchy_alternatives: &'a [serde_json::Value],
    pub confidence_tier: &'a str,
    pub page_only: bool,
    pub source: &'a [String],
    pub policy: &'a str,
}

pub fn records<'a>(candidates: &'a [Candidate], policy: &'a str) -> Vec<Record<'a>> {
    records_through(candidates, policy, candidates.last().map_or(0, |c| c.page))
}

/// Close still-open sections at the end of the inspected range, even when
/// its last pages have no headings.
pub fn records_through<'a>(
    candidates: &'a [Candidate],
    policy: &'a str,
    last_page: u32,
) -> Vec<Record<'a>> {
    let mut result: Vec<Record<'a>> = Vec::with_capacity(candidates.len());
    let mut ancestors: Vec<usize> = Vec::new();
    for item in candidates {
        let level = item.level.unwrap_or(1).max(1);
        while let Some(&index) = ancestors.last() {
            if result[index].level < level {
                break;
            }
            ancestors.pop();
            result[index].end_page = item.page.saturating_sub(1).max(result[index].page);
        }
        let parent = ancestors.last().map(|&idx| result[idx].title);
        let parent_id = ancestors.last().and_then(|&idx| result[idx].line_id);
        let end_page = last_page.max(item.page);
        let y = item
            .extra
            .get("top")
            .and_then(|value| value.as_f64())
            .filter(|_| !item.is_page_only());
        let page_label = item
            .extra
            .get("page_label")
            .and_then(|value| value.as_str());
        result.push(Record {
            line_id: (!item.line_id.is_empty()).then_some(item.line_id.as_str()),
            parent_id,
            source_line_ids: &item.source_line_ids,
            title: &item.text,
            level,
            page: item.page,
            page_label,
            y,
            parent,
            end_page,
            confidence: item.confidence,
            hierarchy_confidence: item.hierarchy_confidence(),
            hierarchy_alternatives: item.hierarchy_alternatives(),
            confidence_tier: &item.confidence_tier,
            page_only: y.is_none(),
            source: &item.reasons,
            policy,
        });
        ancestors.push(result.len() - 1);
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
    fn repeated_titles_link_to_the_correct_parent_and_page_only_skips_y() {
        let mut input = vec![
            candidate("Overview", 1, 1),
            candidate("Data", 2, 1),
            candidate("Overview", 1, 2),
            candidate("Data", 2, 2),
        ];
        for (i, item) in input.iter_mut().enumerate() {
            item.line_id = format!("line-{i}");
            item.extra.insert("top".into(), 50.into());
            item.extra.insert("page_only".into(), (i == 3).into());
        }
        let rows = records_through(&input, "publisher", 4);
        assert_eq!(rows[1].parent_id, Some("line-0"));
        assert_eq!(rows[3].parent_id, Some("line-2"));
        assert_eq!(rows[1].y, Some(50.));
        assert_eq!(rows[3].y, None);
        assert!(rows[3].page_only);
    }

    #[test]
    fn reloading_a_review_preserves_pdfium_coordinates_exactly() {
        let mut item = candidate("Methods", 1, 1);
        // PDFium supplies single-precision positions. Some need more than
        // 15 significant digits to round-trip after conversion to f64.
        for index in 0..128 {
            let value = f32::from_bits(384f32.to_bits() + index) as f64;
            item.extra.insert("top".into(), value.into());
            let encoded = serde_json::to_vec(&item).unwrap();
            let reopened: Candidate = serde_json::from_slice(&encoded).unwrap();
            assert_eq!(records(&[reopened], "publisher")[0].y, Some(value));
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
        assert_eq!(records_through(&input, "publisher", 9)[2].end_page, 9);
    }
}
