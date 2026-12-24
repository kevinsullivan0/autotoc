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

/// The visible level or the reason this candidate was omitted. Keep the
/// policy report and the actual writer on the same decision path.
pub(crate) fn decisions(
    candidates: &[Candidate],
    policy: Policy,
    options: &Options,
) -> Vec<Result<u8, &'static str>> {
    let mut ancestors = Vec::new();
    let mut appendix = None;
    candidates
        .iter()
        .map(|original| {
            let requested = original.level.unwrap_or(1).max(1);
            if matches!(policy, Policy::Minimal | Policy::Publisher) && original.role == "detail" {
                return Err("detail outside selected policy");
            }

            // Compare requested levels, including hidden parents, before applying
            // the user's depth cap. Partial ranges often start at level 2 or 3.
            while ancestors.last().is_some_and(|&parent| parent >= requested) {
                ancestors.pop();
            }
            if original.role == "heading" {
                if appendix.is_some_and(|n| n >= requested) {
                    appendix = None;
                }
                if original.text.split_whitespace().next().is_some_and(|s| {
                    let label = s.trim_end_matches(['.', ':']);
                    label.eq_ignore_ascii_case("appendix")
                        || label.eq_ignore_ascii_case("appendices")
                }) {
                    appendix = Some(requested);
                }
            }

            let level = (ancestors.len() + 1) as u8;
            if policy == Policy::Minimal && level > 1 {
                return Err("below minimal-policy depth");
            }
            if options.max_depth.is_some_and(|depth| level > depth) {
                return Err("below maximum depth");
            }
            match original.role.as_str() {
                "document_title" if !options.include_title => {
                    return Err("document title excluded");
                }
                "abstract" if !options.include_abstract => return Err("abstract excluded"),
                "contents" if !options.include_contents => return Err("contents excluded"),
                _ => {}
            }
            if !options.include_references
                && matches!(
                    normalized(crate::outlines::unnumbered(&original.text)).as_str(),
                    "references" | "bibliography"
                )
            {
                return Err("references excluded");
            }
            if !options.include_appendix_details
                && (appendix.is_some_and(|n| requested > n)
                    || original
                        .reasons
                        .iter()
                        .any(|r| r == "decimal child in appendix column"))
            {
                return Err("appendix detail excluded");
            }
            if !options.include_unnumbered
                && original.reasons.iter().any(|r| r.contains("unnumbered"))
            {
                return Err("unnumbered heading excluded");
            }
            ancestors.push(requested);
            Ok(level)
        })
        .collect()
}

fn at_level(original: &Candidate, level: u8) -> Candidate {
    let mut item = original.clone();
    let requested = item.level.unwrap_or(1);
    if level != requested {
        // When a missing parent collapses both alternatives to the same
        // visible level, the output has no remaining nesting choice.
        if item.has_uncertain_level()
            && item
                .hierarchy_alternatives()
                .iter()
                .all(|v| v.as_u64().is_some_and(|n| n >= u64::from(level)))
        {
            item.extra
                .insert("hierarchy_alternatives".into(), serde_json::json!([level]));
            item.extra
                .insert("hierarchy_confidence".into(), item.confidence.into());
        }
        item.reasons.push(format!(
            "policy hierarchy normalized from level {requested} to {level}"
        ));
    }
    item.level = Some(level);
    item
}

/// Deleting a parent during manual review can leave a gap. Keep every saved
/// title in its original order and match the hierarchy the PDF can represent.
pub fn reviewed(candidates: &[Candidate]) -> Vec<Candidate> {
    let mut ancestors = Vec::new();
    candidates
        .iter()
        .map(|c| {
            let requested = c.level.unwrap_or(1).max(1);
            while ancestors.last().is_some_and(|&parent| parent >= requested) {
                ancestors.pop();
            }
            ancestors.push(requested);
            at_level(c, ancestors.len() as u8)
        })
        .collect()
}

pub fn select_with_options(
    candidates: &[Candidate],
    policy: Policy,
    options: &Options,
) -> Vec<Candidate> {
    candidates
        .iter()
        .zip(decisions(candidates, policy, options))
        .filter_map(|(c, decision)| decision.ok().map(|level| at_level(c, level)))
        .collect()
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
    fn depth_limits_follow_the_visible_tree_and_filters_are_reversible() {
        let input = vec![
            candidate("1.3 Preview", Some(2), "heading"),
            candidate("1.3.1 Samples", Some(3), "heading"),
            candidate("2. References", Some(1), "heading"),
            candidate("Appendix A: Derivations", Some(1), "heading"),
            candidate("A.1 Proof", Some(2), "heading"),
            candidate("Index", Some(1), "heading"),
            candidate("Index by Author", Some(2), "heading"),
        ];
        let mut options = Options::defaults(Policy::Detailed);
        options.include_appendix_details = false;
        options.include_references = false;
        let filtered = select_with_options(&input, Policy::Detailed, &options);
        let titles = |v: Vec<Candidate>| v.into_iter().map(|c| c.text).collect::<Vec<_>>();
        assert_eq!(
            titles(filtered),
            [
                "1.3 Preview",
                "1.3.1 Samples",
                "Appendix A: Derivations",
                "Index",
                "Index by Author"
            ]
        );
        options.max_depth = Some(1);
        assert_eq!(
            titles(select_with_options(&input, Policy::Detailed, &options)),
            ["1.3 Preview", "Appendix A: Derivations", "Index"]
        );
        assert_eq!(titles(select(&input, Policy::Minimal))[0], "1.3 Preview");
        assert_eq!(select(&input, Policy::Detailed).len(), input.len());
        assert_eq!(input[0].level, Some(2));
    }

    #[test]
    fn keeps_partial_range_siblings_at_the_same_level() {
        let input = [3, 3, 4, 2, 3, 1, 3, 3].map(|n| candidate("Topic", Some(n), "heading"));
        let selected = select(&input, Policy::Publisher);
        assert_eq!(
            selected
                .iter()
                .map(|c| c.level.unwrap())
                .collect::<Vec<_>>(),
            [1, 1, 2, 1, 2, 1, 2, 2]
        );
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
            [Some(1), Some(1), Some(2)]
        );
    }
}
