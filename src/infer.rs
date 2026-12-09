use crate::{extract::RawLine, ir::Candidate, layout, toc_links};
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
    let mut tokens = text.split_whitespace();
    let first = tokens.next()?;
    let second = tokens.next()?;
    let token = first.strip_suffix('.')?;
    if token.is_empty()
        || !token
            .chars()
            .all(|character| character.is_ascii_uppercase())
    {
        return None;
    }
    // Require a title-like following token so author initials (`L. D. LANDAU`)
    // and equation fragments (`I. = ...`) do not masquerade as section markers.
    if !second.chars().next().is_some_and(char::is_alphanumeric)
        || !second.chars().any(char::is_alphabetic)
        || (second.chars().count() == 2 && second.ends_with('.'))
    {
        return None;
    }
    if token.len() == 1 && matches!(token, "I" | "V" | "X") {
        return Some("roman");
    }
    if token.len() == 1 {
        return Some("alpha");
    }
    if toc_links::parse_roman_page(token).is_some() {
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

fn strip_edge_folio(value: &str) -> Option<String> {
    let tokens: Vec<_> = value.split_whitespace().collect();
    if tokens.len() < 3 {
        return None;
    }
    let stripped = if tokens
        .last()
        .is_some_and(|token| token.chars().all(|character| character.is_ascii_digit()))
    {
        &tokens[..tokens.len() - 1]
    } else if tokens
        .first()
        .is_some_and(|token| token.chars().all(|character| character.is_ascii_digit()))
    {
        &tokens[1..]
    } else {
        return None;
    };
    let joined = stripped.join(" ");
    if joined
        .chars()
        .filter(|character| character.is_alphabetic())
        .count()
        < 3
    {
        return None;
    }
    let key = normalized_title(&joined);
    (!key.is_empty()).then_some(key)
}

fn is_cjk_or_kana(ch: char) -> bool {
    matches!(
        ch as u32,
        0x3040..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
    )
}

fn has_stray_closing_delimiter(text: &str) -> bool {
    let trimmed = text.trim();
    // Allow a leading list marker like `1)` or `a)` before checking delimiter balance.
    let body = trimmed
        .split_whitespace()
        .next()
        .and_then(|first| {
            let prefix = first.strip_suffix(')')?;
            (!prefix.is_empty()
                && prefix.len() <= 3
                && prefix.chars().all(|c| c.is_ascii_alphanumeric()))
            .then(|| trimmed[first.len()..].trim_start())
        })
        .unwrap_or(trimmed);
    let mut parens = 0i32;
    let mut brackets = 0i32;
    let mut braces = 0i32;
    for ch in body.chars() {
        match ch {
            '(' => parens += 1,
            ')' => {
                parens -= 1;
                if parens < 0 {
                    return true;
                }
            }
            '[' => brackets += 1,
            ']' => {
                brackets -= 1;
                if brackets < 0 {
                    return true;
                }
            }
            '{' => braces += 1,
            '}' => {
                braces -= 1;
                if braces < 0 {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}

/// Reject garbled OCR equation/glyph lines that slip past simple alpha-ratio checks
/// (e.g. `T - >co r`, `VK« ~E)(E-U)Y`, `JJJJ 2`, `1 d P I p( e i) cL`,
/// `Tp J rWv'U -P z lr 2 )`, `JJ 2 d q t dpi,`, `WfT p G IM)`, `/ PTMPrM`).
fn looks_like_ocr_equation_noise(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.chars().next().is_some_and(|ch| {
        matches!(
            ch,
            '=' | '/'
                | '\\'
                | '?'
                | '~'
                | '>'
                | '<'
                | ','
                | ';'
                | ')'
                | ']'
                | '}'
                | '|'
                | '^'
                | '*'
        )
    }) {
        return true;
    }
    if trimmed.contains('\\')
        || trimmed.contains('~')
        || trimmed.contains("->")
        || trimmed.contains("-*")
        || (trimmed.contains('«') && !trimmed.contains('»'))
        || has_stray_closing_delimiter(trimmed)
    {
        return true;
    }

    let mut max_alpha_run = 0usize;
    let mut current_run = 0usize;
    let mut distinct_letters: HashSet<char> = HashSet::new();
    let mut has_repeated_glyph_run = false;
    let mut has_cjk = false;
    let mut prev_letter: Option<char> = None;
    let mut same_letter_run = 0usize;

    for ch in trimmed.chars() {
        if is_cjk_or_kana(ch) {
            has_cjk = true;
        }
        if ch.is_alphabetic() {
            current_run += 1;
            max_alpha_run = max_alpha_run.max(current_run);
            for lower in ch.to_lowercase() {
                distinct_letters.insert(lower);
            }
            if prev_letter == Some(ch) {
                same_letter_run += 1;
                if same_letter_run >= 4 {
                    has_repeated_glyph_run = true;
                }
            } else {
                prev_letter = Some(ch);
                same_letter_run = 1;
            }
        } else {
            current_run = 0;
            prev_letter = None;
            same_letter_run = 0;
        }
    }

    if distinct_letters.len() < 2 || has_repeated_glyph_run {
        return true;
    }
    if (trimmed.contains('>') || trimmed.contains('<')) && max_alpha_run < 4 {
        return true;
    }
    if !has_cjk {
        if max_alpha_run < 2 {
            return true;
        }
        if max_alpha_run < 3 {
            let has_noise_punct = trimmed.chars().any(|ch| {
                !ch.is_alphanumeric()
                    && !ch.is_whitespace()
                    && !matches!(ch, '.' | ':' | '&' | '-' | '–' | '—' | '\'' | '’')
            });
            let has_weird_short_case = trimmed.split_whitespace().any(|tok| {
                let letters: Vec<char> = tok.chars().filter(|c| c.is_alphabetic()).collect();
                letters.len() == 2 && letters[0].is_lowercase() && letters[1].is_uppercase()
            });
            if has_noise_punct || has_weird_short_case {
                return true;
            }
        }
    }

    let tokens: Vec<String> = trimmed
        .split_whitespace()
        .map(|tok| {
            tok.chars()
                .filter(|c| c.is_alphanumeric())
                .collect::<String>()
        })
        .filter(|tok| !tok.is_empty())
        .collect();
    if tokens.len() >= 5 {
        let single_char_tokens = tokens.iter().filter(|tok| tok.chars().count() == 1).count();
        if single_char_tokens >= 3 && single_char_tokens * 2 >= tokens.len() && max_alpha_run < 4 {
            return true;
        }
    }

    false
}

#[cfg(test)]
fn printed_toc_entry(text: &str) -> Option<(String, u32)> {
    let trimmed = text.trim();
    let split = trimmed
        .rfind(char::is_whitespace)
        .or_else(|| trimmed.rfind('.'))?;
    let page = trimmed[split + 1..].trim().parse().ok()?;
    let title = trimmed[..=split]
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

fn title_word_is_heading_like(word: &str) -> bool {
    let Some(first_alpha) = word.chars().find(|character| character.is_alphabetic()) else {
        return false;
    };
    if !first_alpha.is_lowercase() {
        return true;
    }
    // Allow technical lowercase-initial tokens like `p-adic`, `k-means`, `iOS`, `mRNA`,
    // while rejecting ordinary lowercase prose continuations (`implies`, `of`, `develops`,
    // `https://...`).
    let clean = word.trim_matches(|ch: char| {
        matches!(
            ch,
            '"' | '\'' | '“' | '”' | '‘' | '’' | '(' | ')' | ':' | ','
        )
    });
    !clean.is_empty()
        && clean.chars().all(|ch| ch.is_alphabetic() || ch == '-')
        && (clean.contains('-') || clean.chars().any(char::is_uppercase))
}

fn number_level(text: &str) -> Option<u8> {
    let mut remainder = text.trim();
    if let Some(first) = remainder.split_whitespace().next()
        && matches!(
            first.to_ascii_lowercase().as_str(),
            "section" | "chapter" | "part" | "article" | "rule"
        )
    {
        if first.chars().next().is_some_and(char::is_lowercase) {
            return None;
        }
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
    // Require whitespace (or trailing dot) between the numeric prefix and the title so
    // ordinals and alphanumeric tokens like `1st edition`, `2nd`, or `3D` are rejected.
    if !prefix.ends_with(char::is_whitespace) && !prefix.ends_with('.') {
        return None;
    }
    let title_trimmed = title.trim_start();
    let first_title_char = title_trimmed.chars().next()?;
    if !first_title_char.is_alphabetic() {
        return None;
    }
    let first_title_word = title_trimmed.split_whitespace().next()?;
    if !title_word_is_heading_like(first_title_word) {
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

fn is_small_roman(token: &str) -> bool {
    let upper = token.to_ascii_uppercase();
    !upper.is_empty()
        && upper.len() <= 7
        && upper
            .chars()
            .all(|c| matches!(c, 'I' | 'V' | 'X' | 'L' | 'C'))
}

fn standalone_book_label(text: &str) -> bool {
    let tokens: Vec<_> = text.split_whitespace().collect();
    if tokens.len() != 2 {
        return false;
    }
    let keyword = tokens[0].to_ascii_lowercase();
    if !matches!(keyword.as_str(), "chapter" | "part") {
        return false;
    }
    let num = tokens[1].trim_end_matches(['.', ':']);
    if num.is_empty() {
        return false;
    }
    num.parse::<u16>().is_ok_and(|n| (1..=99).contains(&n)) || is_small_roman(num)
}

/// Match textbook section headings marked with `§` (e.g., `§1. Generalised co-ordinates`,
/// `§ 6 . Energy`, `§2.1 Conservation laws`). Rejects bare running headers (`§2`),
/// footnotes (`§ 2 ).`), and wrapped sentence fragments starting with lowercase text or
/// ending in sentence punctuation.
fn section_sign_heading(text: &str) -> Option<u8> {
    let trimmed = text.trim();
    let rest = trimmed.strip_prefix('§')?.trim_start();
    if trimmed.chars().count() > 110 || trimmed.ends_with(['.', ',', ';', ':']) {
        return None;
    }
    let prefix_end = rest
        .char_indices()
        .find_map(|(index, character)| {
            (!character.is_ascii_digit() && character != '.' && !character.is_whitespace())
                .then_some(index)
        })
        .unwrap_or(rest.len());
    let (prefix, title) = rest.split_at(prefix_end);
    if !prefix.ends_with(char::is_whitespace) && !prefix.ends_with('.') {
        return None;
    }
    let title = title.trim_start();
    let first_char = title.chars().next()?;
    if !first_char.is_alphabetic() || !first_char.is_uppercase() {
        return None;
    }
    if title.chars().filter(|c| c.is_alphabetic()).count() < 3 {
        return None;
    }
    let token: String = prefix
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let cleaned = token.trim_end_matches('.');
    if cleaned.is_empty()
        || !cleaned
            .chars()
            .all(|character| character.is_ascii_digit() || character == '.')
        || !cleaned.chars().any(|character| character.is_ascii_digit())
    {
        return None;
    }
    Some((cleaned.matches('.').count() + 1) as u8)
}

fn section_sign_marker(text: &str) -> Option<String> {
    section_sign_heading(text)?;
    let rest = text.trim().strip_prefix('§')?.trim_start();
    let prefix_end = rest
        .char_indices()
        .find_map(|(index, character)| {
            (!character.is_ascii_digit() && character != '.' && !character.is_whitespace())
                .then_some(index)
        })
        .unwrap_or(rest.len());
    let cleaned: String = rest[..prefix_end]
        .chars()
        .filter(|character| !character.is_whitespace())
        .collect();
    let cleaned = cleaned.trim_end_matches('.');
    (!cleaned.is_empty()).then(|| cleaned.to_owned())
}

fn starts_with_book_unit(text: &str, keyword: &str, allow_single_letter: bool) -> bool {
    let trimmed = text.trim();
    let mut tokens = trimmed.split_whitespace();
    let Some(first) = tokens.next() else {
        return false;
    };
    if !first.eq_ignore_ascii_case(keyword) || !first.chars().next().is_some_and(char::is_uppercase)
    {
        return false;
    }
    let Some(second) = tokens.next() else {
        return false;
    };
    let num = second.trim_end_matches(['.', ':', '-', '–', '—']);
    if num.is_empty() {
        return false;
    }
    let valid_num = num.parse::<u16>().is_ok_and(|n| (1..=99).contains(&n))
        || (num.chars().all(|c| c.is_ascii_uppercase())
            && toc_links::parse_roman_page(num).is_some())
        || (allow_single_letter && num.len() == 1 && num.chars().all(|c| c.is_ascii_uppercase()));
    if !valid_num {
        return false;
    }
    // Check optional title tokens after the unit number so body prose like
    // `Chapter 2 develops the theory.` or `Part 1 of the proof is trivial.`
    // is rejected while standalone labels (`CHAPTER I`) and titled headings
    // (`Chapter 2 Design`, `Part II: Methods`, `Appendix A Proofs`) are kept.
    let next_word = tokens.find(|tok| {
        !tok.chars()
            .all(|c| matches!(c, '-' | '–' | '—' | ':' | '.'))
    });
    let Some(third) = next_word else {
        return true;
    };
    if trimmed.ends_with(['.', ',', ';']) {
        return false;
    }
    title_word_is_heading_like(third)
}

fn book_level(text: &str, has_parts: bool, has_chapters: bool) -> Option<u8> {
    if starts_with_book_unit(text, "part", false) {
        return Some(1);
    }
    if starts_with_book_unit(text, "chapter", false) {
        return Some(if has_parts { 2 } else { 1 });
    }
    if starts_with_book_unit(text, "appendix", true) {
        return Some(if has_parts { 2 } else { 1 });
    }
    if let Some(depth) = section_sign_heading(text) {
        return Some(depth + u8::from(has_parts) + u8::from(has_chapters));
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
    if values.len().is_multiple_of(2) {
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
    let trimmed = text.trim();
    if trimmed.chars().count() > 65 {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "preface" | "foreword" | "prologue" | "acknowledgments" | "acknowledgements"
    ) || lower.starts_with("preface ")
        || lower.starts_with("foreword ")
        || lower.starts_with("acknowledgments ")
        || lower.starts_with("acknowledgements ")
}

fn line_gap(index: usize, page_start: usize, lines: &[&RawLine]) -> f64 {
    let line = &lines[index];
    lines[page_start..index]
        .iter()
        .filter(|other| other.bottom <= line.top && (other.x0 - line.x0).abs() < 45.0)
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

pub fn headings(raw_lines: &[RawLine]) -> Vec<Candidate> {
    if raw_lines.is_empty() {
        return Vec::new();
    }
    let ordered = layout::reading_order(raw_lines);
    let reading_order_ambiguous = ordered.ambiguous;
    let lines = ordered.lines;
    let lines = lines.as_slice();
    let mut page_bounds: HashMap<u32, (usize, usize)> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        page_bounds
            .entry(line.page)
            .and_modify(|(_, end)| *end = index + 1)
            .or_insert((index, index + 1));
    }
    let line_styles: Vec<String> = lines.iter().map(|line| style(line)).collect();
    let furniture = furniture_signatures(lines);
    let mut style_chars: HashMap<String, usize> = HashMap::new();
    let mut style_lines: HashMap<String, usize> = HashMap::new();
    let mut style_pages: HashMap<String, HashSet<u32>> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        let key = &line_styles[index];
        *style_chars.entry(key.clone()).or_default() += line.text.chars().count();
        *style_lines.entry(key.clone()).or_default() += 1;
        style_pages
            .entry(key.clone())
            .or_default()
            .insert(line.page);
    }
    let body_style = style_chars
        .iter()
        .max_by_key(|(_, count)| *count)
        .map(|(key, _)| key.clone())
        .unwrap();
    let toc_regions = toc_links::detect_toc_regions(raw_lines);
    let in_toc_region = |line: &RawLine| -> bool {
        toc_regions
            .get(&line.page)
            .is_some_and(|region| region.contains_line(line))
    };
    let body_size = body_style
        .rsplit_once('|')
        .and_then(|(_, value)| value.parse::<f64>().ok())
        .unwrap_or(10.0);
    let body_font = body_style
        .rsplit_once('|')
        .map(|(font, _)| font)
        .unwrap_or("");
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
    let is_book_part_line = |line: &RawLine| {
        !in_toc_region(line)
            && !furniture.contains(&furniture_signature(line))
            && starts_with_book_unit(&line.text, "part", false)
            && line.text.chars().count() <= 100
    };
    let part_lines_count = lines.iter().filter(|line| is_book_part_line(line)).count();
    let has_parts = part_lines_count >= 2
        || lines.iter().any(|line| {
            if !is_book_part_line(line) {
                return false;
            }
            let letters = line.text.chars().filter(|c| c.is_alphabetic()).count();
            let upper = line
                .text
                .chars()
                .filter(|c| c.is_alphabetic() && c.is_uppercase())
                .count();
            standalone_book_label(&line.text)
                || emphasized(&line.font)
                || line.size >= body_size * 1.05
                || font_name(&line.font) != body_font
                || (letters >= 5 && upper as f64 / letters.max(1) as f64 >= 0.80)
        });
    let has_chapters = lines
        .iter()
        .filter(|line| {
            !in_toc_region(line)
                && !furniture.contains(&furniture_signature(line))
                && starts_with_book_unit(&line.text, "chapter", false)
        })
        .count()
        >= 2
        || lines.iter().any(|line| {
            !in_toc_region(line)
                && !furniture.contains(&furniture_signature(line))
                && standalone_book_label(&line.text)
                && starts_with_book_unit(&line.text, "chapter", false)
        });
    let section_sign_grammar = lines
        .iter()
        .filter(|line| !in_toc_region(line) && section_sign_heading(&line.text).is_some())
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
    let has_decimal_headings = lines
        .iter()
        .filter(|line| {
            if in_toc_region(line) || furniture.contains(&furniture_signature(line)) {
                return false;
            }
            let math_ratio = line
                .text
                .chars()
                .filter(|character| "=+−∑∫√^_{}[]|⟩⟨×".contains(*character))
                .count() as f64
                / line.text.chars().count().max(1) as f64;
            math_ratio <= 0.03
                && number_level(&line.text).unwrap_or(0) >= 2
                && (emphasized(&line.font)
                    || line.size >= body_size * 1.05
                    || font_name(&line.font) != body_font)
        })
        .count()
        >= 3;
    let body_ink = median(
        lines
            .iter()
            .enumerate()
            .filter(|(index, _)| line_styles[*index] == body_style)
            .filter_map(|(_, line)| line.ink_density)
            .collect(),
    );
    let marker_candidate = |line: &&RawLine| {
        if in_toc_region(line) || furniture.contains(&furniture_signature(line)) {
            return false;
        }
        let math_ratio = line
            .text
            .chars()
            .filter(|character| "=+−∑∫√^_{}[]|⟩⟨×".contains(*character))
            .count() as f64
            / line.text.chars().count().max(1) as f64;
        math_ratio <= 0.03
            && line.text.split_whitespace().count() >= 2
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
    let marker_grammar = !has_chapters
        && !has_parts
        && !section_sign_grammar
        && !legal_grammar
        && !rule_grammar
        && !has_decimal_headings
        && roman_count >= 2
        && alpha_count >= 2;
    let typical_gap = median(
        lines
            .iter()
            .enumerate()
            .filter(|(index, _)| line_styles[*index] == body_style)
            .map(|(index, line)| {
                let (page_start, _) = page_bounds[&line.page];
                line_gap(index, page_start, lines)
            })
            .collect(),
    )
    .max(1.0);
    let mut display_support: HashMap<String, usize> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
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
            *display_support
                .entry(line_styles[index].clone())
                .or_default() += 1;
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
        if in_toc_region(line) {
            continue;
        }
        let key = &line_styles[index];
        let relative = line.size / body_size;
        let explicit_level = if rule_grammar {
            rule_document_level(&line.text, has_title_labels, has_article_labels)
        } else if legal_grammar {
            legal_level(&line.text)
        } else {
            book_level(&line.text, has_parts, has_chapters)
        };
        let level = explicit_level;
        let (page_start, page_end) = page_bounds[&line.page];
        let gap = line_gap(index, page_start, lines);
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
        let following_body = ((index + 1)..page_end)
            .find(|&other_idx| {
                let other = lines[other_idx];
                other.top >= line.bottom && (other.x0 - line.x0).abs() < 45.0
            })
            .is_some_and(|other_idx| line_styles[other_idx] == body_style);
        let page_top = line.page > 1 && line.top <= line.page_height * 0.16;
        let local_change = line.text.chars().count() <= 100
            && alpha_ratio >= 0.55
            && following_body
            && (gap >= typical_gap * 1.6 || page_top)
            && (relative >= 1.05 || display_font(&line.font));
        let is_section_sign = section_sign_grammar && section_sign_heading(&line.text).is_some();
        let is_standalone_book = standalone_book_label(&line.text);
        let explicit_supported = explicit_level.is_some_and(|depth| {
            rule_grammar
                || is_section_sign
                || is_standalone_book
                || depth >= 2
                || relative >= 1.05
                || emphasized(&line.font)
                || font_name(&line.font) != body_font
        });
        if !display_styles.contains(key) && !explicit_supported && !local_change {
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
        if (explicit_level.is_none()
            || (explicit_level == Some(1) && starts_with_plain_integer(&line.text)))
            && looks_like_ocr_equation_noise(&line.text)
        {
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
        let count = style_lines[key];
        if count >= 2 && count as f64 <= (recurring_cutoff * 3.0).max(14.0) {
            score += 1.2;
            reasons.push(format!("stable rare style ({count} lines)"));
        }
        if let Some(depth) = level {
            score += 2.8;
            reasons.push(format!("numbering depth {depth}"));
        }
        if is_section_sign {
            score += 1.2;
            reasons.push("explicit section sign marker".into());
        }
        if gap >= typical_gap * 1.6 {
            score += 0.8;
            reasons.push("large gap above".into());
        }
        if local_change && !display_styles.contains(key) {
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
        let is_detail_role = (marker_grammar && explicit_level.is_some())
            || (marker_grammar
                && marker_kind(&line.text).is_none()
                && explicit_level.is_none()
                && uppercase_ratio < 0.80
                && !lower.starts_with("appendix "))
            || (academic_hierarchy
                && explicit_level.is_none()
                && line.text.split_whitespace().count() == 1
                && width_ratio < 0.20)
            || (explicit_level.is_none()
                && display_font(&line.font)
                && !emphasized(&line.font)
                && line.x0 > line.page_width * 0.25
                && width_ratio < 0.55)
            || (academic_hierarchy && display_font(&line.font) && !emphasized(&line.font));
        let role = if structural_block_label(&line.text)
            || lower.starts_with("effective ")
            || lower == "for the"
        {
            "detail"
        } else if line.text.trim().eq_ignore_ascii_case("abstract") && line.page == 1 {
            "abstract"
        } else if is_detail_role {
            "detail"
        } else if line.page == 1
            && line.top < line.page_height * 0.22
            && relative >= 1.25
            && style_pages[key].len() == 1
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
    if let Some((&first_toc_page, first_toc_region)) = toc_regions.iter().next() {
        // Guard against supplementary-materials/appendix TOCs appearing after an
        // already-started multi-page main body (do not demote main-body sections).
        let mut body_lines_per_page: HashMap<u32, usize> = HashMap::new();
        for (index, line) in lines.iter().enumerate() {
            if line.page < first_toc_page && line_styles[index] == body_style {
                *body_lines_per_page.entry(line.page).or_default() += 1;
            }
        }
        let dense_body_pages_before = body_lines_per_page
            .values()
            .filter(|&&count| count >= 45)
            .count();
        let numbered_headings_before = output
            .iter()
            .filter(|item| {
                item.page < first_toc_page
                    && item.role == "heading"
                    && (number_level(&item.text).is_some() || marker_kind(&item.text).is_some())
            })
            .count();
        let is_pre_toc = |item: &Candidate| -> bool {
            if item.page < first_toc_page {
                return true;
            }
            if item.page == first_toc_page && first_toc_region.top > 0.0 && item.role != "contents"
            {
                let top = item
                    .extra
                    .get("top")
                    .and_then(Value::as_f64)
                    .unwrap_or(f64::MAX);
                return top < first_toc_region.top;
            }
            false
        };
        if dense_body_pages_before < 5 && numbered_headings_before < 2 {
            let front_sizes: Vec<_> = output
                .iter()
                .filter(|item| is_pre_toc(item))
                .filter_map(|item| {
                    let index = item.extra["raw_index"].as_f64()? as usize;
                    Some(lines[index].size)
                })
                .collect();
            let largest = front_sizes.into_iter().fold(0.0_f64, f64::max);
            for item in output.iter_mut().filter(|item| is_pre_toc(item)) {
                if item.role == "abstract" {
                    continue;
                }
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
            *unknown_styles.entry(style(lines[index])).or_default() += 1;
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
                        .position(|key| *key == style(lines[index]))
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
        let label_top = item.extra.get("top").and_then(Value::as_f64).unwrap_or(0.0);
        let mut composed_from_candidate = false;
        if is_book_label && index + 1 < output.len() {
            let title = &output[index + 1];
            let title_top = title
                .extra
                .get("top")
                .and_then(Value::as_f64)
                .unwrap_or(f64::MAX);
            let next_is_section = number_level(&title.text).is_some()
                || section_sign_heading(&title.text).is_some()
                || standalone_book_label(&title.text);
            if !next_is_section
                && title.page == item.page
                && title_top >= label_top
                && title_top - label_top <= 80.0
            {
                let first_title_raw = title.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
                let first_title_style = style(lines[first_title_raw]);
                let mut prev_bottom = lines[first_title_raw].bottom;
                let mut prev_size = lines[first_title_raw].size;
                item.text = format!("{} {}", item.text, title.text);
                item.level = item.level.or(Some(1));
                item.reasons.push("book label and title composed".into());
                composed_from_candidate = true;
                index += 1;
                // Also fold wrapped continuation title lines of the same display style
                // (e.g. `CHAPTER I` / `THE BASIC CONCEPTS OF` / `QUANTUM MECHANICS`).
                let mut extra_lines = 0usize;
                while extra_lines < 2 && index + 1 < output.len() {
                    let cont = &output[index + 1];
                    let cont_is_section = number_level(&cont.text).is_some()
                        || section_sign_heading(&cont.text).is_some()
                        || standalone_book_label(&cont.text);
                    let cont_raw = cont.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
                    let cont_line = lines[cont_raw];
                    if !cont_is_section
                        && cont.page == item.page
                        && style(cont_line) == first_title_style
                        && cont_line.top >= prev_bottom - 2.0
                        && cont_line.top - prev_bottom <= prev_size.max(8.0) * 1.8
                    {
                        item.text = format!("{} {}", item.text, cont.text);
                        prev_bottom = cont_line.bottom;
                        prev_size = cont_line.size;
                        extra_lines += 1;
                        index += 1;
                    } else {
                        break;
                    }
                }
            }
        }
        if !composed_from_candidate && standalone_book_label(&item.text) {
            let raw_index = item.extra["raw_index"].as_f64().unwrap_or(0.0) as usize;
            let mut prev_top = label_top;
            let mut prev_bottom = lines[raw_index].bottom;
            let mut first_style: Option<String> = None;
            for offset in 1..=2 {
                let Some(next_line) = lines.get(raw_index + offset) else {
                    break;
                };
                let next_text = next_line.text.trim();
                let next_letters = next_text.chars().filter(|c| c.is_alphabetic()).count();
                let next_upper = next_text
                    .chars()
                    .filter(|c| c.is_alphabetic() && c.is_uppercase())
                    .count();
                let next_is_display = (next_letters >= 4
                    && next_upper as f64 / next_letters.max(1) as f64 >= 0.80)
                    || emphasized(&next_line.font)
                    || next_line.size >= body_size * 1.08;
                let vertical_ok = if offset == 1 {
                    next_line.top >= prev_top && next_line.top - prev_top <= 45.0
                } else {
                    next_line.top >= prev_bottom - 2.0
                        && next_line.top - prev_bottom <= next_line.size.max(8.0) * 1.8
                };
                let style_ok = first_style
                    .as_ref()
                    .is_none_or(|expected| *expected == style(next_line));
                if next_line.page == item.page
                    && vertical_ok
                    && style_ok
                    && !next_text.is_empty()
                    && next_text.chars().count() <= 80
                    && next_is_display
                    && !furniture.contains(&furniture_signature(next_line))
                    && number_level(next_text).is_none()
                    && section_sign_heading(next_text).is_none()
                    && !standalone_book_label(next_text)
                {
                    item.text = format!("{} {}", item.text, next_text);
                    if offset == 1 {
                        item.level = item.level.or(Some(1));
                        item.reasons.push("book label and title composed".into());
                        first_style = Some(style(next_line));
                    }
                    prev_top = next_line.top;
                    prev_bottom = next_line.bottom;
                } else {
                    break;
                }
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
        .map(|item| {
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
            (
                item.page,
                top < page_height * 0.12,
                normalized_title(&item.text),
                section_sign_marker(&item.text),
            )
        })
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
        let exact = normalized_title(&item.text);
        let stripped = strip_edge_folio(&item.text);
        let sec = section_sign_marker(&item.text);
        !edge_snapshot
            .iter()
            .any(|(page, other_is_edge, other, other_sec)| {
                if *page != item.page {
                    return false;
                }
                let matches_key = |key: &str| {
                    !key.is_empty()
                        && ((other.len() >= key.len() + 4 && other.starts_with(key))
                            || (!*other_is_edge && other == key))
                };
                matches_key(&exact)
                    || stripped.as_deref().is_some_and(matches_key)
                    || (!*other_is_edge && sec.is_some() && *other_sec == sec)
            })
    });
    let mut edge_titles = HashSet::new();
    let mut seen_numbered_titles = HashSet::new();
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
        let is_numbered =
            section_sign_heading(&item.text).is_some() || number_level(&item.text).is_some();
        let exact = normalized_title(&item.text);
        if top >= page_height * 0.12 {
            if is_numbered && !exact.is_empty() {
                seen_numbered_titles.insert(exact);
            }
            return true;
        }
        if exact.is_empty() {
            return true;
        }
        let stripped = strip_edge_folio(&item.text);
        if seen_numbered_titles.contains(&exact)
            || stripped
                .as_deref()
                .is_some_and(|key| seen_numbered_titles.contains(key))
        {
            return false;
        }
        if !edge_titles.insert(exact.clone()) {
            return false;
        }
        if is_numbered {
            seen_numbered_titles.insert(exact);
        }
        true
    });
    if reading_order_ambiguous {
        for item in &mut composed {
            item.extra
                .insert("reading_order_ambiguous".into(), Value::Bool(true));
        }
    }
    let parsed_toc = toc_links::extract_toc_entries(raw_lines, &toc_regions);
    let toc_entries: Vec<(String, u32)> = parsed_toc
        .into_iter()
        .filter_map(|entry| {
            (!entry.printed_page_is_roman)
                .then_some(entry.printed_page_num.map(|num| (entry.title, num)))
                .flatten()
        })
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
        assert_eq!(
            book_level("§1. Generalised co-ordinates", false, true),
            Some(2)
        );
        assert_eq!(
            book_level("§1. Generalised co-ordinates", true, true),
            Some(3)
        );
        // Prose lines starting with "part " or "chapter " must not be misclassified as book units.
        assert_eq!(book_level("part of the wave function", false, true), None);
        assert_eq!(book_level("Part of the system", false, true), None);
        assert_eq!(book_level("chapter discusses energy", false, true), None);
    }

    #[test]
    fn recognizes_section_sign_headings_and_rejects_citations_and_headers() {
        assert_eq!(
            section_sign_heading("§1. Generalised co-ordinates"),
            Some(1)
        );
        assert_eq!(section_sign_heading("§ 6 . Energy"), Some(1));
        assert_eq!(section_sign_heading("§2.1 Conservation laws"), Some(2));
        // Running header, footnote, wrapped lowercase prose, and sentence-ending lines rejected.
        assert_eq!(section_sign_heading("§2"), None);
        assert_eq!(section_sign_heading("§ 2 )."), None);
        assert_eq!(section_sign_heading("§1983 does not permit relief"), None);
        assert_eq!(section_sign_heading("§1. See the appendix."), None);
        assert!(standalone_book_label("CHAPTER I"));
        assert!(standalone_book_label("Chapter 12"));
        assert!(!standalone_book_label("Chapter 1 introduces the subject."));
    }

    #[test]
    fn infers_uniform_font_ocr_textbook_chapters_and_section_sign_headings() {
        let mut lines = Vec::new();
        // Uniform-font OCR layer (same font & size for headings and body).
        lines.push(line(1, "CHAPTER I", 45.0));
        lines.push(line(1, "THE EQUATIONS OF MOTION", 60.0));
        lines.push(line(1, "§1. Generalised co-ordinates", 80.0));
        for i in 0..8 {
            lines.push(line(
                1,
                "The relations between accelerations and velocities determine motion.",
                100.0 + i as f64 * 14.0,
            ));
        }
        lines.push(line(2, "§2", 18.0)); // bare running header
        lines.push(line(
            2,
            "part of the trajectory is determined by boundary conditions.",
            40.0,
        ));
        lines.push(line(2, "§2. The principle of least action", 75.0));
        for i in 0..8 {
            lines.push(line(
                2,
                "Mechanical systems obey the principle of least action in general.",
                95.0 + i as f64 * 14.0,
            ));
        }
        lines.push(line(3, "CHAPTER II", 45.0));
        lines.push(line(3, "CONSERVATION LAWS", 60.0));
        lines.push(line(3, "§3. Energy", 80.0));
        lines.push(line(4, "CHAPTER III", 45.0));
        lines.push(line(4, "THE BASIC CONCEPTS OF", 60.0));
        lines.push(line(4, "QUANTUM MECHANICS", 72.0));
        lines.push(line(4, "§4. The uncertainty principle", 92.0));

        let detected = headings(&lines);
        let summary: Vec<(&str, Option<u8>)> = detected
            .iter()
            .filter(|c| c.role == "heading")
            .map(|c| (c.text.as_str(), c.level))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("CHAPTER I THE EQUATIONS OF MOTION", Some(1)),
                ("§1. Generalised co-ordinates", Some(2)),
                ("§2. The principle of least action", Some(2)),
                ("CHAPTER II CONSERVATION LAWS", Some(1)),
                ("§3. Energy", Some(2)),
                (
                    "CHAPTER III THE BASIC CONCEPTS OF QUANTUM MECHANICS",
                    Some(1)
                ),
                ("§4. The uncertainty principle", Some(2)),
            ]
        );
    }

    #[test]
    fn marker_kind_accepts_section_markers_and_rejects_equations_and_initials() {
        assert_eq!(marker_kind("I. INTRODUCTION"), Some("roman"));
        assert_eq!(marker_kind("IV. RESULTS"), Some("roman"));
        assert_eq!(marker_kind("A. Flip-vine codes"), Some("alpha"));
        assert_eq!(marker_kind("A. 2D Surface Codes"), Some("alpha"));
        assert_eq!(marker_kind("L. D. LANDAU and E. M. LIFSHITZ"), None);
        assert_eq!(marker_kind("T - >co r"), None);
        assert_eq!(marker_kind("X (t) = x(t)+m"), None);
        assert_eq!(marker_kind("ii d(r/^)-id(s 2 /^ 2 ) J"), None);
        assert_eq!(marker_kind("d F= % Pt d?"), None);
        assert_eq!(marker_kind("A particle moves in a field"), None);
        assert_eq!(marker_kind("CIVIL. Society"), None);
    }

    #[test]
    fn filters_ocr_equation_noise_without_rejecting_real_headings() {
        assert!(looks_like_ocr_equation_noise("T - >co r"));
        assert!(looks_like_ocr_equation_noise("VK« ~E)(E-U)Y"));
        assert!(looks_like_ocr_equation_noise("JJJJ  2"));
        assert!(looks_like_ocr_equation_noise("1  d P I p( e i) cL"));
        assert!(looks_like_ocr_equation_noise("Tp  J rWv'U -P z lr 2 )"));
        assert!(looks_like_ocr_equation_noise("JJ  2 d q t dpi,"));
        assert!(looks_like_ocr_equation_noise("WfT p G IM)"));
        assert!(looks_like_ocr_equation_noise("?,4  G kifk,"));
        assert!(looks_like_ocr_equation_noise(
            "=  I im'mrtjm'yDyjwKtnwljmy, (110.1)"
        ));
        assert!(looks_like_ocr_equation_noise("/  PTMPrM"));
        assert!(looks_like_ocr_equation_noise("Pn  PSh\\"));
        assert!(looks_like_ocr_equation_noise(
            "U(r)  -* 0 when r -> co in the right half-plane"
        ));

        assert!(!looks_like_ocr_equation_noise("§6. Energy"));
        assert!(!looks_like_ocr_equation_noise("CHAPTER VIII"));
        assert!(!looks_like_ocr_equation_noise("I. INTRODUCTION"));
        assert!(!looks_like_ocr_equation_noise("A. 2D Surface Codes"));
        assert!(!looks_like_ocr_equation_noise("Section 1: A, B, and C"));
        assert!(!looks_like_ocr_equation_noise("第1章 概述"));
        assert!(!looks_like_ocr_equation_noise("1. AI in ML"));
        assert!(!looks_like_ocr_equation_noise("On AI in US"));
        assert!(!looks_like_ocr_equation_noise("Q & A on TV"));
        assert!(!looks_like_ocr_equation_noise("A vs B"));
        assert!(!looks_like_ocr_equation_noise("5) Exact calculation"));
        assert!(!looks_like_ocr_equation_noise("C++ <vector> Internals"));
    }

    #[test]
    fn rejects_prose_continuations_in_book_units_and_number_levels() {
        assert_eq!(
            book_level(
                "Chapter 2 essentially deferred until treated carefully in later chapters.",
                false,
                true
            ),
            None
        );
        assert_eq!(
            book_level(
                "Chapter 4 develops the Ginzburg-Landau theory from the same phenomen",
                false,
                true
            ),
            None
        );
        assert_eq!(
            book_level(
                "Part 1 of the experiment shows that the bound holds.",
                false,
                false
            ),
            None
        );
        assert_eq!(number_level("3.15 implies that"), None);
        assert_eq!(number_level("2.1 kg"), None);
        assert_eq!(
            number_level("40 https://github.com/quantumgizmos/ldpc"),
            None
        );
        assert_eq!(number_level("104 is essentially"), None);

        assert_eq!(number_level("1.1 概述"), Some(2));
        assert_eq!(number_level("2.1 p-adic Numbers"), Some(2));
        assert_eq!(number_level("3.1 iOS Architecture"), Some(2));
        assert_eq!(book_level("Chapter 2 Design", false, true), Some(1));
        assert_eq!(book_level("Part II: Methods", true, true), Some(1));
    }

    #[test]
    fn book_chapters_and_section_signs_do_not_collapse_under_marker_grammar() {
        let mut lines = Vec::new();
        let styled = |page: u32, text: &str, top: f64, size: f64, font: &str| {
            let mut l = line(page, text, top);
            l.size = size;
            l.bottom = top + size;
            l.font = font.into();
            l
        };

        // Cover/author initials and incidental Roman/Alpha emphasized lines across the book
        // must NOT trigger marker_grammar or demote chapters / § headings to detail.
        lines.push(styled(
            1,
            "L. D. LANDAU and E. M. LIFSHITZ",
            100.0,
            14.0,
            "Times-Roman",
        ));
        lines.push(styled(2, "CHAPTER I", 80.0, 10.0, "Times-Roman"));
        lines.push(styled(
            2,
            "THE EQUATIONS OF MOTION",
            96.0,
            10.0,
            "Times-Roman",
        ));
        lines.push(styled(
            2,
            "§1. Generalised co-ordinates",
            130.0,
            10.0,
            "Times-Roman",
        ));
        for i in 0..8 {
            lines.push(styled(
                2,
                "The relations between accelerations and velocities determine motion.",
                155.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        // Incidental Roman/Alpha bold lines inside a chapter book
        lines.push(styled(
            3,
            "I. First remark on coordinates",
            120.0,
            12.0,
            "Times-Bold",
        ));
        lines.push(styled(
            3,
            "II. Second remark on coordinates",
            150.0,
            12.0,
            "Times-Bold",
        ));
        lines.push(styled(3, "A. First subremark", 180.0, 12.0, "Times-Bold"));
        lines.push(styled(3, "B. Second subremark", 210.0, 12.0, "Times-Bold"));
        // OCR equation/glyph noise with larger bounding boxes followed by body
        lines.push(styled(3, "T - >co r", 260.0, 17.5, "Times-Roman"));
        lines.push(styled(
            3,
            "Ordinary body line after garbled OCR.",
            285.0,
            10.0,
            "Times-Roman",
        ));
        lines.push(styled(3, "VK« ~E)(E-U)Y", 330.0, 12.5, "Times-Roman"));
        lines.push(styled(
            3,
            "Ordinary body line after garbled OCR.",
            355.0,
            10.0,
            "Times-Roman",
        ));
        lines.push(styled(3, "JJJJ  2", 400.0, 27.5, "Times-Roman"));
        lines.push(styled(
            3,
            "Ordinary body line after garbled OCR.",
            440.0,
            10.0,
            "Times-Roman",
        ));
        // Running header echoing §2 with trailing page number on same and following pages
        lines.push(styled(
            4,
            "§2 Oscillations of systems with more than one degree of freedom 65",
            40.0,
            10.0,
            "Times-Roman",
        ));
        lines.push(styled(
            4,
            "§2. Oscillations of systems with more than one degree of freedom",
            200.0,
            10.0,
            "Times-Roman",
        ));
        for i in 0..6 {
            lines.push(styled(
                4,
                "Mechanical systems obey the principle of least action in general.",
                230.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        lines.push(styled(
            5,
            "§2 Oscillations of systems with more than one degree of freedom 67",
            40.0,
            10.0,
            "Times-Roman",
        ));
        lines.push(styled(5, "CHAPTER II", 120.0, 10.0, "Times-Roman"));
        lines.push(styled(5, "CONSERVATION LAWS", 136.0, 10.0, "Times-Roman"));
        lines.push(styled(5, "§3. Energy", 170.0, 10.0, "Times-Roman"));

        let detected = headings(&lines);
        let heading_titles: Vec<(&str, Option<u8>)> = detected
            .iter()
            .filter(|c| c.role == "heading")
            .map(|c| (c.text.as_str(), c.level))
            .collect();

        assert!(heading_titles.contains(&("CHAPTER I THE EQUATIONS OF MOTION", Some(1))));
        assert!(heading_titles.contains(&("§1. Generalised co-ordinates", Some(2))));
        assert!(heading_titles.contains(&(
            "§2. Oscillations of systems with more than one degree of freedom",
            Some(2)
        )));
        assert!(heading_titles.contains(&("CHAPTER II CONSERVATION LAWS", Some(1))));
        assert!(heading_titles.contains(&("§3. Energy", Some(2))));
        assert!(
            !heading_titles
                .iter()
                .any(|(t, _)| t.contains("T - >co") || t.contains("VK«") || t.contains("JJJJ"))
        );
        assert_eq!(
            heading_titles
                .iter()
                .filter(|(t, _)| t.starts_with("§2"))
                .count(),
            1,
            "running headers repeating §2 must be suppressed: {heading_titles:?}"
        );
    }

    #[test]
    fn marker_grammar_still_handles_roman_and_alpha_papers() {
        let mut lines = Vec::new();
        let styled = |page: u32, text: &str, top: f64, size: f64, font: &str| {
            let mut l = line(page, text, top);
            l.size = size;
            l.bottom = top + size;
            l.font = font.into();
            l
        };
        lines.push(styled(1, "I. INTRODUCTION", 100.0, 12.0, "Times-Bold"));
        for i in 0..8 {
            lines.push(styled(
                1,
                "Ordinary body prose discussing the problem setup in detail.",
                125.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        lines.push(styled(1, "A. First subsection", 260.0, 11.0, "Times-Bold"));
        for i in 0..4 {
            lines.push(styled(
                1,
                "More ordinary body prose inside the first subsection.",
                280.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        lines.push(styled(2, "II. METHODS", 100.0, 12.0, "Times-Bold"));
        lines.push(styled(
            2,
            "1. Inline numbered point",
            130.0,
            11.0,
            "Times-Bold",
        ));
        lines.push(styled(2, "B. Second subsection", 160.0, 11.0, "Times-Bold"));
        for i in 0..6 {
            lines.push(styled(
                2,
                "Ordinary body prose inside the second subsection.",
                185.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }

        let detected = headings(&lines);
        let summary: Vec<(&str, Option<u8>)> = detected
            .iter()
            .filter(|c| c.role == "heading")
            .map(|c| (c.text.as_str(), c.level))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("I. INTRODUCTION", Some(1)),
                ("A. First subsection", Some(2)),
                ("II. METHODS", Some(1)),
                ("B. Second subsection", Some(2)),
            ]
        );
    }

    #[test]
    fn prose_part_and_chapter_references_do_not_disable_marker_grammar() {
        let mut lines = Vec::new();
        let styled = |page: u32, text: &str, top: f64, size: f64, font: &str| {
            let mut l = line(page, text, top);
            l.size = size;
            l.bottom = top + size;
            l.font = font.into();
            l
        };
        lines.push(styled(1, "I. INTRODUCTION", 100.0, 12.0, "Times-Bold"));
        lines.push(styled(
            1,
            "Part 1 of the experiment shows that the threshold holds.",
            125.0,
            10.0,
            "Times-Roman",
        ));
        lines.push(styled(
            1,
            "Chapter 2 discusses the circuit model in detail.",
            140.0,
            10.0,
            "Times-Roman",
        ));
        lines.push(styled(
            1,
            "Chapter 3 reviews the decoding algorithm.",
            155.0,
            10.0,
            "Times-Roman",
        ));
        for i in 0..6 {
            lines.push(styled(
                1,
                "Ordinary body prose discussing the problem setup in detail.",
                170.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        lines.push(styled(1, "A. First subsection", 270.0, 11.0, "Times-Bold"));
        lines.push(styled(2, "II. METHODS", 100.0, 12.0, "Times-Bold"));
        lines.push(styled(
            2,
            "1. Inline numbered point",
            130.0,
            11.0,
            "Times-Bold",
        ));
        lines.push(styled(2, "B. Second subsection", 160.0, 11.0, "Times-Bold"));
        for i in 0..6 {
            lines.push(styled(
                2,
                "Ordinary body prose inside the second subsection.",
                185.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }

        let detected = headings(&lines);
        let summary: Vec<(&str, Option<u8>)> = detected
            .iter()
            .filter(|c| c.role == "heading")
            .map(|c| (c.text.as_str(), c.level))
            .collect();
        assert_eq!(
            summary,
            vec![
                ("I. INTRODUCTION", Some(1)),
                ("A. First subsection", Some(2)),
                ("II. METHODS", Some(1)),
                ("B. Second subsection", Some(2)),
            ]
        );
    }

    #[test]
    fn decimal_numbered_papers_do_not_collapse_under_marker_grammar() {
        let mut lines = Vec::new();
        let styled = |page: u32, text: &str, top: f64, size: f64, font: &str| {
            let mut l = line(page, text, top);
            l.size = size;
            l.bottom = top + size;
            l.font = font.into();
            l
        };
        // Bold author initials that match Roman/Alpha markers must not collapse decimal sections.
        lines.push(styled(1, "I. Smith", 60.0, 11.0, "Times-Bold"));
        lines.push(styled(1, "V. Jones", 75.0, 11.0, "Times-Bold"));
        lines.push(styled(1, "A. Chen", 90.0, 11.0, "Times-Bold"));
        lines.push(styled(1, "B. Park", 105.0, 11.0, "Times-Bold"));
        lines.push(styled(1, "1. Introduction", 150.0, 13.0, "Times-Bold"));
        for i in 0..6 {
            lines.push(styled(
                1,
                "Ordinary body prose introducing the problem.",
                175.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        lines.push(styled(1, "1.1 Background", 275.0, 11.5, "Times-Bold"));
        lines.push(styled(2, "2. Methods", 100.0, 13.0, "Times-Bold"));
        lines.push(styled(
            2,
            "2.1 Experimental Setup",
            140.0,
            11.5,
            "Times-Bold",
        ));
        lines.push(styled(
            2,
            "2.2 Statistical Analysis",
            240.0,
            11.5,
            "Times-Bold",
        ));
        for i in 0..6 {
            lines.push(styled(
                2,
                "Ordinary body prose describing the experimental setup.",
                265.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }

        let detected = headings(&lines);
        let heading_titles: Vec<(&str, Option<u8>)> = detected
            .iter()
            .filter(|c| c.role == "heading")
            .map(|c| (c.text.as_str(), c.level))
            .collect();
        assert!(heading_titles.contains(&("1. Introduction", Some(1))));
        assert!(heading_titles.contains(&("1.1 Background", Some(2))));
        assert!(heading_titles.contains(&("2. Methods", Some(1))));
        assert!(heading_titles.contains(&("2.1 Experimental Setup", Some(2))));
        assert!(heading_titles.contains(&("2.2 Statistical Analysis", Some(2))));
    }

    #[test]
    fn edge_dedup_keeps_distinct_numbered_headings_and_suppresses_recto_verso_and_same_page_headers()
     {
        let mut lines = Vec::new();
        let styled = |page: u32, text: &str, top: f64, size: f64, font: &str| {
            let mut l = line(page, text, top);
            l.size = size;
            l.bottom = top + size;
            l.font = font.into();
            l
        };
        // Two distinct top-of-page numbered headings ending in digits must BOTH be kept.
        lines.push(styled(1, "3.1 Study of Case 1", 50.0, 12.0, "Times-Bold"));
        for i in 0..6 {
            lines.push(styled(
                1,
                "Ordinary body prose explaining the first case in detail.",
                80.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        lines.push(styled(2, "3.1 Study of Case 2", 50.0, 12.0, "Times-Bold"));
        for i in 0..6 {
            lines.push(styled(
                2,
                "Ordinary body prose explaining the second case in detail.",
                80.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        // Short 3-token recto and verso folio running headers for §6. Energy must be suppressed.
        lines.push(styled(3, "§6. Energy", 50.0, 10.0, "Times-Roman"));
        for i in 0..6 {
            lines.push(styled(
                3,
                "Ordinary body prose explaining energy conservation.",
                80.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }
        lines.push(styled(4, "§6 Energy 14", 40.0, 10.0, "Times-Roman"));
        lines.push(styled(5, "15 §6 Energy", 40.0, 10.0, "Times-Roman"));
        // Same-page §104 running header above a wrapped body §104 heading must be suppressed.
        lines.push(styled(
            6,
            "§104 Interaction between the vibrations and the rotation of the molecule 421",
            40.0,
            10.0,
            "Times-Roman",
        ));
        lines.push(styled(
            6,
            "§104. The interaction between the vibrations and the rotation of the",
            200.0,
            10.0,
            "Times-Roman",
        ));
        for i in 0..6 {
            lines.push(styled(
                6,
                "Ordinary body prose explaining molecular vibrations.",
                230.0 + i as f64 * 14.0,
                10.0,
                "Times-Roman",
            ));
        }

        let detected = headings(&lines);
        let heading_titles: Vec<&str> = detected
            .iter()
            .filter(|c| c.role == "heading")
            .map(|c| c.text.as_str())
            .collect();
        assert!(
            heading_titles.contains(&"3.1 Study of Case 1"),
            "{heading_titles:?}"
        );
        assert!(
            heading_titles.contains(&"3.1 Study of Case 2"),
            "{heading_titles:?}"
        );
        assert_eq!(
            heading_titles
                .iter()
                .filter(|t| t.contains("Energy"))
                .count(),
            1,
            "short recto/verso folio headers for §6 must be suppressed: {heading_titles:?}"
        );
        assert_eq!(
            heading_titles
                .iter()
                .filter(|t| t.starts_with("§104"))
                .count(),
            1,
            "same-page §104 running header must be suppressed: {heading_titles:?}"
        );
    }
}
