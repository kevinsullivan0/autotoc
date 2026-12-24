use crate::ir::Candidate;

/// Keep untrusted PDF and review text on a single terminal line. JSON and
/// written bookmarks retain the original text.
pub fn single_line(value: &str) -> std::borrow::Cow<'_, str> {
    if value.chars().any(char::is_control) {
        value.replace(char::is_control, " ").into()
    } else {
        value.into()
    }
}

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
            let nesting = if item.has_uncertain_level() {
                "  [check level]"
            } else {
                ""
            };
            format!(
                "{uncertain}{}{}  p. {}  {}{nesting}",
                "  ".repeat((level - 1) as usize),
                single_line(&item.text),
                item.page,
                single_line(&item.confidence_tier)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn keeps_human_titles_on_one_line() {
        assert_eq!(single_line("π and β — §2"), "π and β — §2");
        assert_eq!(single_line("alpha\n\x1bbeta\r"), "alpha  beta ");
    }
}
