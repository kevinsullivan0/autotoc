use crate::ir::Candidate;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Policy {
    Minimal,
    Publisher,
    Detailed,
    Custom,
}

impl Policy {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "minimal" => Ok(Self::Minimal),
            "publisher" => Ok(Self::Publisher),
            "detailed" => Ok(Self::Detailed),
            "custom" => Ok(Self::Custom),
            other => Err(format!("unknown policy: {other}")),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Options {
    pub max_depth: Option<u8>,
    pub include_title: bool,
    pub include_abstract: bool,
    pub include_contents: bool,
    pub include_references: bool,
    pub include_appendix_details: bool,
    pub include_unnumbered: bool,
}

impl Options {
    pub fn defaults(policy: Policy) -> Self {
        let detailed = policy == Policy::Detailed;
        Self {
            max_depth: None,
            include_title: detailed,
            include_abstract: detailed,
            include_contents: detailed,
            include_references: true,
            include_appendix_details: detailed,
            include_unnumbered: true,
        }
    }
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub fn select_with_options(
    candidates: &[Candidate],
    policy: Policy,
    options: &Options,
) -> Vec<Candidate> {
    let mut selected: Vec<_> = candidates
        .iter()
        .filter(|item| match policy {
            Policy::Detailed | Policy::Custom => true,
            Policy::Minimal => item.level == Some(1),
            Policy::Publisher => !matches!(item.role.as_str(), "detail"),
        })
        .filter(|item| {
            options
                .max_depth
                .is_none_or(|depth| item.level.is_none_or(|level| level <= depth))
        })
        .filter(|item| options.include_title || item.role != "document_title")
        .filter(|item| options.include_abstract || item.role != "abstract")
        .filter(|item| options.include_contents || item.role != "contents")
        .filter(|item| {
            options.include_references
                || !matches!(
                    normalized(&item.text).as_str(),
                    "references" | "bibliography"
                )
        })
        .filter(|item| {
            options.include_appendix_details
                || !item
                    .reasons
                    .iter()
                    .any(|reason| reason == "decimal child in appendix column")
        })
        .filter(|item| {
            options.include_unnumbered
                || !item
                    .reasons
                    .iter()
                    .any(|reason| reason.contains("unnumbered"))
        })
        .cloned()
        .collect();
    let mut previous_level = 0u8;
    for item in &mut selected {
        let requested = item.level.unwrap_or(1).max(1);
        let level = if previous_level == 0 {
            1
        } else {
            requested.min(previous_level.saturating_add(1))
        };
        if level != requested {
            item.reasons.push(format!(
                "policy hierarchy normalized from level {requested} to {level}"
            ));
        }
        item.level = Some(level);
        previous_level = level;
    }
    selected
}

pub fn select(candidates: &[Candidate], policy: Policy) -> Vec<Candidate> {
    select_with_options(candidates, policy, &Options::defaults(policy))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::Candidate;
    use std::collections::BTreeMap;

    fn candidate(text: &str, level: Option<u8>, role: &str) -> Candidate {
        Candidate {
            line_id: text.into(),
            text: text.into(),
            page: 1,
            level,
            role: role.into(),
            reasons: vec![],
            source_word_ids: vec![],
            source_line_ids: vec![],
            confidence: 1.0,
            confidence_tier: "high".into(),
            extra: BTreeMap::new(),
        }
    }

    #[test]
    fn publisher_excludes_title_and_abstract() {
        let input = vec![
            candidate("Title", Some(1), "document_title"),
            candidate("Methods", Some(1), "heading"),
        ];
        assert_eq!(select(&input, Policy::Publisher)[0].text, "Methods");
    }

    #[test]
    fn custom_controls_depth_and_references() {
        let input = vec![
            candidate("Methods", Some(1), "heading"),
            candidate("Details", Some(2), "heading"),
            candidate("References", Some(1), "heading"),
        ];
        let mut options = Options::defaults(Policy::Custom);
        options.max_depth = Some(1);
        options.include_references = false;
        let selected = select_with_options(&input, Policy::Custom, &options);
        assert_eq!(selected.len(), 1);
        assert_eq!(selected[0].text, "Methods");
    }

    #[test]
    fn normalizes_root_and_unsupported_hierarchy_jumps() {
        let input = vec![
            candidate("Foreword", Some(3), "heading"),
            candidate("Rules", Some(2), "heading"),
            candidate("Rule 1", Some(5), "heading"),
        ];
        let selected = select(&input, Policy::Publisher);
        assert_eq!(
            selected.iter().map(|item| item.level).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
    }
}
