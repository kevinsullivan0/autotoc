use crate::{extract::RawLine, ir::Candidate, layout};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

fn font_name(value: &str) -> String {
    let bytes = value.as_bytes();
    if bytes.len() > 7 && bytes[..6].iter().all(u8::is_ascii_uppercase) && bytes[6] == b'+' {
        value[7..].to_owned()
    } else {
        value.to_owned()
    }
}

fn emphasized(font: &str) -> bool {
    let compact = font.to_ascii_lowercase().replace(['-', '_'], "");
    ["bold", "semibold", "demi", "heavy", "black", "cmbx", "sfbx"]
        .iter()
        .any(|marker| compact.contains(marker))
}

fn display_font(font: &str) -> bool {
    let compact = font.to_ascii_lowercase().replace(['-', '_'], "");
    emphasized(font)
        || ["italic", "oblique", "slanted", "cmti"]
            .iter()
            .any(|marker| compact.contains(marker))
}

fn legal_level(text: &str) -> Option<u8> {
    if text.trim().to_ascii_uppercase().starts_with("ARTICLE ") {
        return Some(1);
    }
    let trimmed = text.trim();
    if trimmed.starts_with('(') {
        let end = trimmed.find(')')?;
        let token = &trimmed[1..end];
        if token
            .chars()
            .all(|character| character.is_ascii_alphabetic())
        {
            return Some(if token.len() > 1 { 4 } else { 3 });
        }
    }
    number_level(text)
}

fn marker_kind(text: &str) -> Option<&'static str> {
    let token = text.split_whitespace().next()?.trim_end_matches('.');
    if token.len() == 1 && matches!(token, "I" | "V" | "X") {
        return Some("roman");
    }
    if token.len() == 1
        && token
            .chars()
            .all(|character| character.is_ascii_uppercase())
    {
        return Some("alpha");
    }
    if !token.is_empty()
        && token.chars().all(|character| {
            matches!(
                character.to_ascii_uppercase(),
                'I' | 'V' | 'X' | 'L' | 'C' | 'D' | 'M'
            )
        })
    {
        return Some("roman");
    }
    None
}

fn normalized_title(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn printed_toc_entry(text: &str) -> Option<(String, u32)> {
    let trimmed = text.trim();
    let split = trimmed.rfind(char::is_whitespace)?;
    let page = trimmed[split..].trim().parse().ok()?;
    let title = trimmed[..split]
        .trim_end_matches(|character: char| character == '.' || character.is_whitespace())
        .replace(". . .", " ");
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    (title
        .chars()
        .filter(|character| character.is_alphabetic())
        .count()
        >= 3)
        .then_some((title, page))
}

fn style(line: &RawLine) -> String {
    format!("{}|{:.1}", font_name(&line.font), line.size)
}

fn number_level(text: &str) -> Option<u8> {
    let mut remainder = text.trim();
    if let Some(first) = remainder.split_whitespace().next()
        && matches!(
            first.to_ascii_lowercase().as_str(),
            "section" | "chapter" | "part" | "article" | "rule"
        )
    {
        remainder = remainder[first.len()..].trim_start();
    }
    let prefix_end = remainder
        .char_indices()
        .find_map(|(index, character)| {
            (!character.is_ascii_digit() && character != '.' && !character.is_whitespace())
                .then_some(index)
        })
        .unwrap_or(remainder.len());
    let (prefix, title) = remainder.split_at(prefix_end);
    if !title
        .trim_start()
        .chars()
        .next()
        .is_some_and(|character| character.is_alphabetic())
    {
        return None;
    }
    // PDF text objects occasionally split a decimal marker as `2. 1`. Treat
    // whitespace inside the numeric prefix as extraction noise, while retaining
    // the existing alphabetic-title guard that rejects equations and bare lists.
    let token: String = prefix
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let cleaned = token.trim_end_matches('.');
    if cleaned.is_empty()
        || !cleaned
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
    {
        return None;
    }
    Some((cleaned.matches('.').count() + 1) as u8)
}

fn starts_with_plain_integer(text: &str) -> bool {
    text.split_whitespace()
        .next()
        .is_some_and(|token| token.chars().all(|character| character.is_ascii_digit()))
}

fn book_level(text: &str, has_parts: bool, has_chapters: bool) -> Option<u8> {
    let lower = text.trim().to_ascii_lowercase();
    if lower.starts_with("part ") {
        return Some(1);
    }
    if lower.starts_with("chapter ") {
        return Some(if has_parts { 2 } else { 1 });
    }
    if lower.starts_with("appendix ") {
        return Some(if has_parts { 2 } else { 1 });
    }
    let token = text.split_whitespace().next()?.trim_end_matches('.');
    let mut components = token.split('.');
    let first = components.next()?;
    if first.len() == 1
        && first
            .chars()
            .all(|character| character.is_ascii_alphabetic())
        && components.clone().all(|component| {
            !component.is_empty()
                && component
                    .chars()
                    .all(|character| character.is_ascii_digit())
        })
        && token.contains('.')
    {
        return Some(token.matches('.').count() as u8 + if has_parts { 2 } else { 1 });
    }
    let numeric = number_level(text)?;
    Some(if has_parts && has_chapters && numeric >= 2 {
        numeric + 1
    } else {
        numeric
    })
}

fn rule_document_level(text: &str, has_titles: bool, has_articles: bool) -> Option<u8> {
    let lower = text.trim().to_ascii_lowercase();
    if lower.starts_with("title ") {
        return Some(1);
    }
    if lower.starts_with("article ") {
        return Some(if has_titles { 2 } else { 1 });
    }
    if lower.starts_with("rule ") {
        return Some(1 + u8::from(has_titles) + u8::from(has_articles));
    }
    None
}

fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    values.sort_by(f64::total_cmp);
    let middle = values.len() / 2;
    if values.len() % 2 == 0 {
        (values[middle - 1] + values[middle]) / 2.0
    } else {
        values[middle]
    }
}

fn furniture_signature(line: &RawLine) -> String {
    let text: String = line
        .text
        .to_lowercase()
        .chars()
        .map(|character| {
            if character.is_ascii_digit() {
                '#'
            } else if character.is_alphanumeric() {
                character
            } else {
                ' '
            }
        })
        .collect();
    let compact = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let x_bucket = (line.x0 / line.page_width.max(1.0) * 10.0).round() as i32;
    let y_bucket = (line.top / line.page_height.max(1.0) * 20.0).round() as i32;
    format!("{x_bucket}:{y_bucket}:{compact}")
}

fn furniture_signatures(lines: &[&RawLine]) -> HashSet<String> {
    // Three exact recurrences at a stable page-edge position are stronger
    // furniture evidence than a document-wide percentage. The latter misses
    // alternating book headers when front matter is included in a short range.
    let threshold = 3;
    let mut occurrences: HashMap<String, HashSet<u32>> = HashMap::new();
    for line in lines {
        occurrences
            .entry(furniture_signature(line))
            .or_default()
            .insert(line.page);
    }
    occurrences
        .into_iter()
        .filter_map(|(signature, seen)| {
            let y_bucket = signature
                .split(':')
                .nth(1)
                .and_then(|value| value.parse::<i32>().ok())
                .unwrap_or(10);
            let at_edge = y_bucket <= 3 || y_bucket >= 18;
            (at_edge && seen.len() >= threshold).then_some(signature)
        })
        .collect()
}

fn structural_block_label(text: &str) -> bool {
    let words: Vec<_> = text.split_whitespace().take(2).collect();
    let first = words
        .first()
        .copied()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let repaired = if first.len() == 1 && words.len() == 2 {
        format!("{first}{}", words[1].to_ascii_lowercase())
    } else {
        first
    };
    [
        "example",
        "theorem",
        "definition",
        "lemma",
        "proposition",
        "corollary",
        "proof",
        "table",
        "figure",
        "fig",
    ]
    .iter()
    .any(|label| repaired.trim_end_matches(['.', ':']).starts_with(label))
}

fn front_matter_heading(text: &str) -> bool {
    matches!(
        text.trim().to_ascii_lowercase().as_str(),
        "preface" | "foreword" | "prologue" | "acknowledgments" | "acknowledgements"
    )
}

fn line_gap(index: usize, lines: &[&RawLine]) -> f64 {
    let line = &lines[index];
    lines[..index]
        .iter()
        .filter(|other| {
            other.page == line.page && other.bottom <= line.top && (other.x0 - line.x0).abs() < 45.0
        })
        .map(|other| other.bottom)
        .max_by(f64::total_cmp)
        .map(|bottom| line.top - bottom)
        .unwrap_or(0.0)
}

fn make_candidate(
    line: &RawLine,
    level: Option<u8>,
    score: f64,
    reasons: Vec<String>,
    role: &str,
    index: usize,
) -> Candidate {
    let mut extra = BTreeMap::new();
    for (name, value) in [
        ("top", line.top),
        ("bottom", line.bottom),
        ("x0", line.x0),
        ("x1", line.x1),
        ("page_width", line.page_width),
        ("page_height", line.page_height),
        ("score", score),
        ("raw_index", index as f64),
    ] {
        extra.insert(name.into(), Value::from(value));
    }
    Candidate {
        line_id: format!("p{}-l{}", line.page, index + 1),
        text: line.text.clone(),
        page: line.page,
        level,
        role: role.into(),
        reasons,
        source_word_ids: vec![],
        source_line_ids: vec![],
        confidence: (0.58 + (score - 4.5).max(0.0) * 0.075).clamp(0.35, 0.98),
        confidence_tier: if score >= 7.5 {
            "high"
        } else if score >= 5.0 {
            "medium"
        } else {
            "low"
        }
        .into(),
        extra,
    }
}

pub fn headings(lines: &[RawLine]) -> Vec<Candidate> {
    if lines.is_empty() {
        return Vec::new();
    }
    let ordered = layout::reading_order(lines);
    let reading_order_ambiguous = ordered.ambiguous;
    let lines = ordered.lines;
    let lines = lines.as_slice();
    let furniture = furniture_signatures(lines);
    let mut style_chars: HashMap<String, usize> = HashMap::new();
    let mut style_lines: HashMap<String, usize> = HashMap::new();
    let mut style_pages: HashMap<String, HashSet<u32>> = HashMap::new();
    for line in lines {
        *style_chars.entry(style(line)).or_default() += line.text.chars().count();
        *style_lines.entry(style(line)).or_default() += 1;
        style_pages
            .entry(style(line))
            .or_default()
            .insert(line.page);
    }
    let body_style = style_chars
        .iter()
        .max_by_key(|(_, count)| *count)
        .map(|(key, _)| key.clone())
        .unwrap();
    let mut leader_counts: HashMap<u32, usize> = HashMap::new();
    for line in lines.iter().filter(|line| line.text.contains(". . .")) {
        *leader_counts.entry(line.page).or_default() += 1;
    }
    let mut toc_pages: HashSet<u32> = lines
        .iter()
        .filter(|line| {
            matches!(
                line.text.trim().to_ascii_lowercase().as_str(),
                "contents" | "table of contents"
            )
        })
        .map(|line| line.page)
        .chain(
            leader_counts
                .into_iter()
                .filter_map(|(page, count)| (count >= 3).then_some(page)),
        )
        .collect();
    if let Some(first_toc_page) = toc_pages.iter().copied().min() {
        for page in (first_toc_page + 1)..=(first_toc_page + 4) {
            if toc_pages.contains(&page) {
                continue;
            }
            let numbered_entries = lines
                .iter()
                .filter(|line| {
                    line.page == page
                        && line.text.chars().count() <= 140
                        && number_level(&line.text).is_some()
                })
                .count();
            if numbered_entries >= 4 {
                toc_pages.insert(page);
            } else {
                break;
            }
        }
    }
    let mut toc_cutoffs: HashMap<u32, f64> = HashMap::new();
    for page in toc_pages.iter().map(|page| page + 1) {
        let leaders: Vec<_> = lines
            .iter()
            .filter(|line| line.page == page && line.text.contains(". . ."))
            .collect();
        if leaders.len() >= 3 {
            toc_cutoffs.insert(
                page,
                leaders.iter().map(|line| line.bottom).fold(0.0, f64::max) + 24.0,
            );
        }
    }
    let legal_grammar = lines
        .iter()
        .filter(|line| {
            line.text
                .trim()
                .to_ascii_uppercase()
                .starts_with("ARTICLE ")
        })
        .count()
        >= 2
        && lines
            .iter()
            .filter(|line| number_level(&line.text) == Some(2))
            .count()
            >= 2;
    let has_parts = lines
        .iter()
        .filter(|line| line.text.trim().to_ascii_lowercase().starts_with("part "))
        .count()
        >= 1;
    let has_chapters = lines
        .iter()
        .filter(|line| {
            line.text
                .trim()
                .to_ascii_lowercase()
                .starts_with("chapter ")
        })
        .count()
        >= 2;
    let rule_grammar = lines
        .iter()
        .filter(|line| {
            line.text.trim().to_ascii_lowercase().starts_with("rule ")
                && number_level(&line.text).is_some()
        })
        .count()
        >= 3;
    let first_rule_page = lines
        .iter()
        .find(|line| {
            line.text.trim().to_ascii_lowercase().starts_with("rule ")
                && number_level(&line.text).is_some()
        })
        .map(|line| line.page)
        .unwrap_or(1);
    let has_title_labels = lines.iter().any(|line| {
        line.page >= first_rule_page && line.text.trim().to_ascii_lowercase().starts_with("title ")
    });
    let has_article_labels = lines.iter().any(|line| {
        line.page >= first_rule_page
            && line
                .text
                .trim()
                .to_ascii_lowercase()
                .starts_with("article ")
    });
    let academic_hierarchy = lines
        .iter()
        .filter(|line| number_level(&line.text).unwrap_or(0) >= 2)
        .count()
        >= 3;
    let body_size = body_style
        .rsplit_once('|')
        .and_then(|(_, value)| value.parse::<f64>().ok())
        .unwrap_or(10.0);
    let body_font = body_style
        .rsplit_once('|')
        .map(|(font, _)| font)
        .unwrap_or("");
    let body_ink = median(
        lines
            .iter()
            .filter(|line| style(line) == body_style)
            .filter_map(|line| line.ink_density)
            .collect(),
    );
    let marker_candidate = |line: &&RawLine| {
        line.text.split_whitespace().count() >= 2
            && line
                .text
                .chars()
                .filter(|character| character.is_alphabetic())
                .count()
                >= 5
            && (emphasized(&line.font) || line.size >= body_size * 1.05)
    };
    let roman_count = lines
        .iter()
        .filter(|line| marker_kind(&line.text) == Some("roman") && marker_candidate(line))
        .count();
    let alpha_count = lines
        .iter()
        .filter(|line| marker_kind(&line.text) == Some("alpha") && marker_candidate(line))
        .count();
    let marker_grammar = roman_count >= 2 && alpha_count >= 2;
    let typical_gap = median(
        lines
            .iter()
            .enumerate()
            .filter(|(_, line)| style(line) == body_style)
            .map(|(index, _)| line_gap(index, lines))
            .collect(),
    )
    .max(1.0);
    let mut display_support: HashMap<String, usize> = HashMap::new();
    for line in lines {
        let alpha = line
            .text
            .chars()
            .filter(|character| character.is_alphabetic())
            .count() as f64
            / line.text.chars().count().max(1) as f64;
        if (line.size >= body_size * 1.08
            || emphasized(&line.font)
            || number_level(&line.text).unwrap_or(0) >= 2)
            && (3..=120).contains(&line.text.chars().count())
            && alpha >= 0.45
        {
            *display_support.entry(style(line)).or_default() += 1;
        }
    }
    let display_styles: HashSet<_> = display_support
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .map(|(key, _)| key)
        .collect();
    let mut positive_counts: Vec<f64> = style_lines
        .values()
        .filter(|count| **count > 1)
        .map(|count| *count as f64)
        .collect();
    let recurring_cutoff = median(std::mem::take(&mut positive_counts)).max(2.0);
    let mut output = Vec::new();
    for (index, line) in lines.iter().enumerate().filter(|(_, line)| {
        matches!(
            line.text.trim().to_ascii_lowercase().as_str(),
            "contents" | "table of contents"
        )
    }) {
        output.push(make_candidate(
            line,
            Some(1),
            8.0,
            vec!["printed TOC title".into()],
            "contents",
            index,
        ));
    }
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.text.trim();
        if trimmed.chars().all(|character| {
            character.is_ascii_digit() || matches!(character, '-' | '–' | '—' | ' ')
        }) || furniture.contains(&furniture_signature(line))
        {
            continue;
        }
        if toc_pages.contains(&line.page)
            || toc_cutoffs
                .get(&line.page)
                .is_some_and(|cutoff| line.top <= *cutoff)
        {
            continue;
        }
        let key = style(line);
        let relative = line.size / body_size;
        let explicit_level = if rule_grammar {
            rule_document_level(&line.text, has_title_labels, has_article_labels)
        } else if legal_grammar {
            legal_level(&line.text)
        } else {
            book_level(&line.text, has_parts, has_chapters)
        };
        let level = explicit_level;
        let gap = line_gap(index, lines);
        let alpha_ratio = line
            .text
            .chars()
            .filter(|character| character.is_alphabetic())
            .count() as f64
            / line.text.chars().count().max(1) as f64;
        let letter_count = line
            .text
            .chars()
            .filter(|character| character.is_alphabetic())
            .count();
        let first_alpha = line
            .text
            .chars()
            .find(|character| character.is_alphabetic());
        let math_ratio = line
            .text
            .chars()
            .filter(|character| "=+−∑∫√^_{}[]|⟩⟨×".contains(*character))
            .count() as f64
            / line.text.chars().count().max(1) as f64;
        if explicit_level == Some(1)
            && starts_with_plain_integer(&line.text)
            && line.x0 > line.page_width * 0.20
            && relative < 1.05
        {
            continue;
        }
        let following_body = lines[index + 1..]
            .iter()
            .find(|other| {
                other.page == line.page
                    && other.top >= line.bottom
                    && (other.x0 - line.x0).abs() < 45.0
            })
            .is_some_and(|other| style(other) == body_style);
        let page_top = line.page > 1 && line.top <= line.page_height * 0.16;
        let local_change = line.text.chars().count() <= 100
            && alpha_ratio >= 0.55
            && following_body
            && (gap >= typical_gap * 1.6 || page_top)
            && (relative >= 1.05 || display_font(&line.font));
        let explicit_supported = explicit_level.is_some_and(|depth| {
            rule_grammar
                || depth >= 2
                || relative >= 1.05
                || emphasized(&line.font)
                || font_name(&line.font) != body_font
        });
        if !display_styles.contains(&key) && !explicit_supported && !local_change {
            continue;
        }
        if letter_count < 4 || alpha_ratio < 0.40 {
            continue;
        }
        if explicit_level.is_none()
            && first_alpha.is_some_and(char::is_lowercase)
            && !structural_block_label(&line.text)
        {
            continue;
        }
        if math_ratio > 0.03 {
            continue;
        }
        let width_ratio = (line.x1 - line.x0) / line.page_width.max(1.0);
        if explicit_level.is_none()
            && line.text.split_whitespace().count() > 10
            && width_ratio > 0.70
        {
            continue;
        }
        if explicit_level == Some(1)
            && starts_with_plain_integer(&line.text)
            && line.text.chars().count() > 45
            && relative < 1.05
        {
            continue;
        }
        let mut score = 0.0;
        let mut reasons = Vec::new();
        if relative >= 1.18 {
            score += 2.4;
            reasons.push(format!("size {relative:.2}x body"));
        } else if relative >= 1.08 {
            score += 1.2;
            reasons.push(format!("size {relative:.2}x body"));
        }
        if emphasized(&line.font) {
            score += 2.0;
            reasons.push("emphasized font".into());
        }
        let uppercase_ratio = line
            .text
            .chars()
            .filter(|character| character.is_alphabetic())
            .filter(|character| character.is_uppercase())
            .count() as f64
            / letter_count.max(1) as f64;
        if letter_count >= 5 && uppercase_ratio >= 0.80 {
            score += 2.0;
            reasons.push("all-caps display line".into());
        }
        if body_ink > 0.0
            && line
                .ink_density
                .is_some_and(|density| density >= body_ink * 1.25)
        {
            score += 0.7;
            reasons.push("rendered ink density above body style".into());
        }
        if font_name(&line.font) != body_font {
            score += 1.3;
            reasons.push("non-body font".into());
        }
        let count = style_lines[&key];
        if count >= 2 && count as f64 <= (recurring_cutoff * 3.0).max(14.0) {
            score += 1.2;
            reasons.push(format!("stable rare style ({count} lines)"));
        }
        if let Some(depth) = level {
            score += 2.8;
            reasons.push(format!("numbering depth {depth}"));
        }
        if gap >= typical_gap * 1.6 {
            score += 0.8;
            reasons.push("large gap above".into());
        }
        if local_change && !display_styles.contains(&key) {
            score += 2.7;
            reasons.push("column-local display change followed by body".into());
        } else if following_body && relative >= 1.18 {
            score += 0.8;
            reasons.push("display line followed by body resumption".into());
        }
        if line.text.chars().count() <= 100 {
            score += 0.5;
            reasons.push("title-like length".into());
        }
        if line.text.ends_with(['.', ',', ';', ':']) && level.is_none() {
            score -= 1.0;
            reasons.push("sentence punctuation".into());
        }
        if score < 4.5 {
            continue;
        }
        let lower = line.text.trim().to_ascii_lowercase();
        let role = if structural_block_label(&line.text)
            || lower.starts_with("effective ")
            || lower == "for the"
        {
            "detail"
        } else if line.text.trim().eq_ignore_ascii_case("abstract") && line.page == 1 {
            "abstract"
        } else if marker_grammar && explicit_level.is_some() {
            "detail"
        } else if marker_grammar
            && marker_kind(&line.text).is_none()
            && explicit_level.is_none()
            && uppercase_ratio < 0.80
            && !line
                .text
                .trim()
                .to_ascii_lowercase()
                .starts_with("appendix ")
        {
            "detail"
        } else if academic_hierarchy
            && explicit_level.is_none()
            && line.text.split_whitespace().count() == 1
            && width_ratio < 0.20
        {
            "detail"
        } else if explicit_level.is_none()
            && display_font(&line.font)
            && !emphasized(&line.font)
            && line.x0 > line.page_width * 0.25
            && width_ratio < 0.55
        {
            "detail"
        } else if academic_hierarchy && display_font(&line.font) && !emphasized(&line.font) {
            "detail"
        } else if line.page == 1
            && line.top < line.page_height * 0.22
            && relative >= 1.25
            && style_pages[&key].len() == 1
        {
            "document_title"
        } else {
            "heading"
        };
        output.push(make_candidate(line, level, score, reasons, role, index));
    }
    if legal_grammar {
        for item in &mut output {
            if let Some(level) = legal_level(&item.text) {
                item.level = Some(level);
                item.reasons.push(format!("legal grammar level {level}"));
            }
        }
    }
    if marker_grammar {
        for item in &mut output {
            match marker_kind(&item.text) {
                Some("roman") => item.level = Some(1),
                Some("alpha") => item.level = Some(2),
                _ => {
                    let letters: Vec<_> = item
                        .text
                        .chars()
                        .filter(|character| character.is_alphabetic())
                        .collect();
                    let uppercase = letters
                        .iter()
                        .filter(|character| character.is_uppercase())
                        .count();
                    if letters.len() >= 5 && uppercase as f64 / letters.len() as f64 >= 0.80 {
                        item.level = Some(1);
                    }
                }
            }
        }
    }
    if let Some(first_toc_page) = toc_pages.iter().copied().min() {
        let front_sizes: Vec<_> = output
            .iter()
            .filter(|item| item.page < first_toc_page)
            .filter_map(|item| {
                let index = item.extra["raw_index"].as_f64()? as usize;
                Some(lines[index].size)
            })
            .collect();
        let largest = front_sizes.into_iter().fold(0.0_f64, f64::max);
        for item in output.iter_mut().filter(|item| item.page < first_toc_page) {
            let index = item.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
            item.role = if front_matter_heading(&item.text) {
                "heading"
            } else if largest > 0.0 && lines[index].size >= largest * 0.90 {
                "document_title"
            } else {
                "detail"
            }
            .into();
            item.reasons.push("pre-TOC front matter".into());
        }
    }
    for item in output
        .iter_mut()
        .filter(|item| item.role == "document_title")
    {
        let raw_index = item.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
        let anchor = lines[raw_index];
        let mut first = raw_index;
        while first > 0 {
            let previous = lines[first - 1];
            if previous.page != anchor.page
                || style(previous) != style(anchor)
                || previous.top >= anchor.page_height * 0.30
                || lines[first].top - previous.bottom > anchor.size * 0.85
            {
                break;
            }
            first -= 1;
        }
        let mut last = raw_index;
        while last + 1 < lines.len() {
            let next = lines[last + 1];
            if next.page != anchor.page
                || style(next) != style(anchor)
                || next.top >= anchor.page_height * 0.30
                || next.top - lines[last].bottom > anchor.size * 0.85
            {
                break;
            }
            last += 1;
        }
        if first != raw_index || last != raw_index {
            item.text = lines[first..=last]
                .iter()
                .map(|line| line.text.trim())
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            item.reasons.push("multiline cover title composed".into());
        }
    }
    let mut unknown_styles: HashMap<String, usize> = HashMap::new();
    for item in &output {
        if item.level.is_none() {
            let index = item.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
            *unknown_styles.entry(style(&lines[index])).or_default() += 1;
        }
    }
    let mut recurring: Vec<_> = unknown_styles
        .into_iter()
        .filter(|(_, count)| *count >= 2)
        .map(|(key, _)| key)
        .collect();
    if output.iter().filter(|item| item.level.is_none()).count() >= 2 {
        if recurring.len() >= 2 {
            recurring.sort_by(|left, right| {
                let l = left
                    .rsplit_once('|')
                    .and_then(|(_, x)| x.parse::<f64>().ok())
                    .unwrap_or(0.0);
                let r = right
                    .rsplit_once('|')
                    .and_then(|(_, x)| x.parse::<f64>().ok())
                    .unwrap_or(0.0);
                r.total_cmp(&l)
            });
            for item in &mut output {
                if item.level.is_none() {
                    let index = item.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
                    item.level = recurring
                        .iter()
                        .position(|key| *key == style(&lines[index]))
                        .map(|position| position as u8 + 1);
                }
            }
        } else {
            for item in &mut output {
                if item.level.is_none() {
                    item.level = Some(1);
                }
            }
        }
    }
    let mut composed = Vec::new();
    let mut index = 0;
    while index < output.len() {
        let mut item = output[index].clone();
        let is_book_label = {
            let lower = item.text.to_ascii_lowercase();
            lower.starts_with("chapter ") || lower.starts_with("part ")
        };
        if is_book_label && index + 1 < output.len() {
            let title = &output[index + 1];
            let label_top = item.extra.get("top").and_then(Value::as_f64).unwrap_or(0.0);
            let title_top = title
                .extra
                .get("top")
                .and_then(Value::as_f64)
                .unwrap_or(f64::MAX);
            if title.page == item.page && title_top >= label_top && title_top - label_top <= 80.0 {
                item.text = format!("{} {}", item.text, title.text);
                item.level = Some(1);
                item.reasons.push("book label and title composed".into());
                index += 1;
            }
        }
        composed.push(item);
        index += 1;
    }
    let mut joined = Vec::with_capacity(composed.len());
    let mut index = 0;
    while index < composed.len() {
        let mut item = composed[index].clone();
        if let Some(next) = composed.get(index + 1) {
            let left_index = item.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
            let right_index = next.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
            let left = lines[left_index];
            let right = lines[right_index];
            let union_width = left.x1.max(right.x1) - left.x0.min(right.x0);
            let horizontal_gap = (left.x0.max(right.x0) - left.x1.min(right.x1)).max(0.0);
            if item.page == next.page
                && item.role == next.role
                && item.level == next.level
                && style(left) == style(right)
                && (left.top - right.top).abs() <= left.size.max(right.size) * 0.20
                && horizontal_gap <= left.size.max(right.size) * 2.0
                && union_width <= left.page_width * 0.50
            {
                let mut fragments = [
                    (left.x0, item.text.as_str()),
                    (right.x0, next.text.as_str()),
                ];
                fragments.sort_by(|a, b| a.0.total_cmp(&b.0));
                item.text = fragments
                    .iter()
                    .map(|(_, text)| text.trim())
                    .collect::<Vec<_>>()
                    .join(" ");
                item.reasons.push("same-baseline fragments composed".into());
                item.extra
                    .insert("x0".into(), Value::from(left.x0.min(right.x0)));
                item.extra
                    .insert("x1".into(), Value::from(left.x1.max(right.x1)));
                index += 1;
            }
        }
        joined.push(item);
        index += 1;
    }
    let mut composed = joined;
    let edge_snapshot: Vec<_> = composed
        .iter()
        .map(|item| (item.page, normalized_title(&item.text)))
        .collect();
    composed.retain(|item| {
        let top = item
            .extra
            .get("top")
            .and_then(Value::as_f64)
            .unwrap_or(f64::MAX);
        let page_height = item
            .extra
            .get("page_height")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        if top >= page_height * 0.12 {
            return true;
        }
        let key = normalized_title(&item.text);
        !edge_snapshot.iter().any(|(page, other)| {
            *page == item.page && other.len() >= key.len() + 4 && other.starts_with(&key)
        })
    });
    let mut edge_titles = HashSet::new();
    composed.retain(|item| {
        let top = item
            .extra
            .get("top")
            .and_then(Value::as_f64)
            .unwrap_or(f64::MAX);
        let page_height = item
            .extra
            .get("page_height")
            .and_then(Value::as_f64)
            .unwrap_or(1.0);
        if top >= page_height * 0.12 {
            return true;
        }
        let key = normalized_title(&item.text);
        key.is_empty() || edge_titles.insert(key)
    });
    if reading_order_ambiguous {
        for item in &mut composed {
            item.extra
                .insert("reading_order_ambiguous".into(), Value::Bool(true));
        }
    }
    let toc_entries: Vec<_> = lines
        .iter()
        .filter(|line| {
            toc_pages.contains(&line.page)
                || toc_cutoffs
                    .get(&line.page)
                    .is_some_and(|cutoff| line.top <= *cutoff)
        })
        .filter_map(|line| printed_toc_entry(&line.text))
        .collect();
    let mut offsets = Vec::new();
    for item in &composed {
        let body = normalized_title(&item.text);
        if let Some((_, printed_page)) = toc_entries.iter().find(|(title, _)| {
            let toc = normalized_title(title);
            toc.len() >= 4 && (body.contains(&toc) || toc.contains(&body))
        }) {
            offsets.push(item.page as i64 - *printed_page as i64);
        }
    }
    let offset = offsets
        .into_iter()
        .fold(HashMap::new(), |mut counts, value| {
            *counts.entry(value).or_insert(0usize) += 1;
            counts
        })
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map(|(value, _)| value);
    if let Some(offset) = offset {
        for item in &mut composed {
            let body = normalized_title(&item.text);
            if toc_entries.iter().any(|(title, printed_page)| {
                let toc = normalized_title(title);
                toc.len() >= 4
                    && (body.contains(&toc) || toc.contains(&body))
                    && item.page as i64 - *printed_page as i64 == offset
            }) {
                item.reasons.push("printed TOC ordered match".into());
                item.confidence = (item.confidence + 0.07).min(0.98);
                item.extra
                    .insert("printed_page_offset".into(), Value::from(offset));
            }
        }
    }
    composed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(page: u32, text: &str, top: f64) -> RawLine {
        RawLine {
            page,
            text: text.into(),
            x0: 50.0,
            x1: 250.0,
            top,
            bottom: top + 12.0,
            page_width: 600.0,
            page_height: 800.0,
            font: "Body".into(),
            size: 10.0,
            ink_density: None,
        }
    }

    #[test]
    fn identifies_repeated_edge_furniture_and_variable_page_numbers() {
        let mut lines = Vec::new();
        for page in 1..=4 {
            lines.push(line(page, "JOURNAL OF SMALL EXAMPLES", 20.0));
            lines.push(line(page, &page.to_string(), 770.0));
            lines.push(line(page, "ordinary body text", 200.0));
        }
        let references: Vec<_> = lines.iter().collect();
        let signatures = furniture_signatures(&references);
        assert!(signatures.contains(&furniture_signature(&lines[0])));
        assert!(signatures.contains(&furniture_signature(&lines[1])));
        assert!(!signatures.contains(&furniture_signature(&lines[2])));
    }

    #[test]
    fn parses_printed_toc_leaders() {
        assert_eq!(
            printed_toc_entry("2.1 Components . . . . 5"),
            Some(("2.1 Components".into(), 5))
        );
        assert_eq!(printed_toc_entry("ordinary prose"), None);
    }

    #[test]
    fn tolerates_pdf_object_spacing_inside_decimal_markers() {
        assert_eq!(
            number_level("2. 1 Novelty as the defining characteristic"),
            Some(2)
        );
        assert_eq!(number_level("Section 3. 2 Scope"), Some(2));
        assert_eq!(number_level("2. 1 + 4 = 7"), None);
        assert_eq!(number_level("Rule 101. Scope"), Some(1));
    }

    #[test]
    fn recognizes_split_structural_block_labels() {
        assert!(structural_block_label("Example 0.1 A graph"));
        assert!(structural_block_label("E xample 0.1 A graph"));
        assert!(structural_block_label("Theorem 2"));
        assert!(!structural_block_label("Experimental setup"));
    }

    #[test]
    fn assigns_title_article_rule_hierarchy_document_locally() {
        assert_eq!(rule_document_level("TITLE I. SCOPE", true, true), Some(1));
        assert_eq!(
            rule_document_level("ARTICLE I. GENERAL", true, true),
            Some(2)
        );
        assert_eq!(rule_document_level("Rule 101. Scope", true, true), Some(3));
        assert_eq!(rule_document_level("Rule 1. Scope", true, false), Some(2));
    }

    #[test]
    fn contextual_book_grammar_handles_parts_and_appendix_resets() {
        assert_eq!(book_level("Part II Methods", true, true), Some(1));
        assert_eq!(book_level("Chapter 3 Design", true, true), Some(2));
        assert_eq!(book_level("3.2 Components", true, true), Some(3));
        assert_eq!(book_level("Appendix A Proofs", true, true), Some(2));
        assert_eq!(book_level("A.1 Auxiliary result", true, true), Some(3));
        assert_eq!(book_level("2.1 Methods", false, false), Some(2));
    }
}
