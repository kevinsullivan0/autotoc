use crate::ir::Candidate;

pub fn tree(candidates: &[Candidate]) -> String {
    candidates
        .iter()
        .map(|item| {
            let level = item.level.unwrap_or(1).max(1);
            let uncertain = if item.confidence_tier == "low" {
                "?"
            } else {
                " "
            };
            format!(
                "{uncertain}{}{}  p. {}  {}",
                "  ".repeat((level - 1) as usize),
                item.text,
                item.page,
                item.confidence_tier
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}
