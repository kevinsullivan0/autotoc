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
    if cleaned.split('.').any(str::is_empty) {
        return None;
    }
    u8::try_from(cleaned.split('.').count())
        .ok()
        .filter(|n| *n <= 32)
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
    if cleaned.split('.').any(str::is_empty) {
        return None;
    }
    u8::try_from(cleaned.split('.').count())
        .ok()
        .filter(|n| *n <= 32)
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
        // A decimal §3.2 already includes its chapter number.
        return Some(depth.max(if has_chapters { 2 } else { 1 }) + u8::from(has_parts));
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
        let depth = u8::try_from(token.matches('.').count()).ok()?;
        return depth.checked_add(if has_parts { 2 } else { 1 });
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

/// Classify once per visual line. Most lines are far from the margin or
/// the center of the sheet, and don't need an allocated text signature.
fn furniture_mask(lines: &[&RawLine], body_size: f64) -> Vec<bool> {
    let mut groups: HashMap<_, Vec<usize>> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        let width = line.page_width.max(1.);
        let height = line.page_height.max(1.);
        let y = (line.top / height * 20.).round() as i32;
        let signature = if y <= 3 || y >= 18 {
            let x = (line.x0 / width * 10.).round() as i32;
            // Mask changing folios, but preserve numbers in prominent
            // titles such as "Part 1", "Part 2", "Part 3".
            let mask = line.size < body_size * 1.1 || !line.text.chars().any(char::is_alphabetic);
            let text: String = line
                .text
                .to_lowercase()
                .chars()
                .map(|c| {
                    if mask && c.is_ascii_digit() {
                        '#'
                    } else if c.is_alphanumeric() {
                        c
                    } else {
                        ' '
                    }
                })
                .collect();
            format!(
                "edge:{x}:{y}:{}",
                text.split_whitespace().collect::<Vec<_>>().join(" ")
            )
        } else if (line.x0 + line.x1 - width).abs() <= width * 0.12
            && (line.top + line.bottom - height).abs() <= height * 0.22
            && line.size >= body_size * 1.2
        {
            // Proof stamps repeat *verbatim* across pages. Never coalesce
            // changing numbers or nearby headings in the interior.
            format!(
                "center:{:.0}:{:.0}:{:.0}:{}",
                line.x0,
                line.top,
                line.size,
                line.text.trim()
            )
        } else {
            continue;
        };
        groups.entry(signature).or_default().push(index);
    }
    let mut mask = vec![false; lines.len()];
    for indices in groups.values() {
        if indices.len() >= 3
            && indices
                .chunk_by(|&a, &b| lines[a].page == lines[b].page)
                .nth(2)
                .is_some()
        {
            for &index in indices {
                mask[index] = true;
            }
        }
    }
    mask
}

fn structural_block_label(text: &str) -> bool {
    // Inline theorem environments often put the counter *before* the label.
    let text = text.trim();
    let text = text
        .split_once(char::is_whitespace)
        .filter(|(marker, _)| {
            let marker = marker.trim_matches(['(', ')', '[', ']', '.']);
            !marker.is_empty() && marker.split('.').all(|part| part.parse::<u32>().is_ok())
        })
        .map_or(text, |(_, rest)| rest.trim_start());
    let mut words = text.split_whitespace();
    let mut repaired = words.next().unwrap_or_default().to_ascii_lowercase();
    if repaired.len() == 1
        && let Some(next) = words.next()
    {
        repaired.push_str(&next.to_ascii_lowercase());
    }
    let second = words.next();
    [
        "exercise",
        "solution",
        "problem",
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
    .any(|label| {
        match repaired.strip_prefix(label) {
            None => false,
            // Keep substantive headings such as "1.2 Problem Statement".
            Some("") => second.is_none_or(|s| {
                s.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '(' | ':' | '['))
            }),
            Some(rest) => !rest.starts_with(char::is_alphabetic),
        }
    })
}

fn is_running_entry(text: &str, relative: f64, width: f64) -> bool {
    let trimmed = text.trim();
    // Small bold lead-ins and credit rows, including labels split from their values.
    if relative < 0.98 && (trimmed.ends_with(':') || trimmed.contains(": ")) {
        return true;
    }
    if relative < 0.90 && trimmed.contains('§') {
        return true;
    }
    let Some((token, rest)) = trimmed.split_once(char::is_whitespace) else {
        return false;
    };
    let token = token.trim_matches(['§', '.']);
    let rest = rest.trim_start();
    let numeric = !token.is_empty() && token.split('.').all(|p| p.parse::<u32>().is_ok());
    if !numeric || relative >= 1.15 {
        return false;
    }
    (width > 0.64 && trimmed.split_whitespace().count() >= 9)
        || rest.ends_with(['.', ';', ','])
        || [
            "Show that ",
            "Prove that ",
            "Suppose that ",
            "Let ",
            "In fact,",
        ]
        .iter()
        .any(|s| rest.starts_with(s))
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

// A conversion can split an equation and the sentence that follows it
// across separate objects. A fragment such as "1. The ..." following "="
// is the result of the equation, even if it uses an italic body font.
fn attached_to_equation(line: &RawLine, page: &[&RawLine]) -> bool {
    let em = line.size;
    page.iter().any(|other| {
        let gap = line.x0 - other.x1;
        (-0.25 * em..=1.3 * em).contains(&gap)
            && (other.top - line.top).abs() <= 0.3 * em
            && other.text.trim_end().ends_with(['=', '≈', '≠', '≤', '≥'])
    })
}

fn beside_margin_folio(line: &RawLine, page: &[&RawLine]) -> bool {
    (line.top < line.page_height * 0.10 || line.bottom > line.page_height * 0.90)
        && page.iter().any(|other| {
            (other.top - line.top).abs() <= 0.35 * line.size
                && (line.x0 - other.x1).max(other.x0 - line.x1) >= line.size * 2.
                && other.text.trim().parse::<u32>().is_ok()
        })
}

fn tidy_section_prefix(text: &str) -> Option<String> {
    let marker = section_sign_marker(text)?;
    if !marker.contains('.') {
        return None;
    }
    let rest = text.strip_prefix('§')?;
    let title =
        rest.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.' || c.is_whitespace());
    let prefix = rest[..rest.len() - title.len()].trim();
    if !prefix.contains(char::is_whitespace) {
        return None;
    }
    let space = if rest.starts_with(char::is_whitespace) {
        " "
    } else {
        ""
    };
    let dot = if prefix.ends_with('.') { "." } else { "" };
    Some(format!("§{space}{marker}{dot} {title}"))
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

pub(crate) fn confidence_tier(confidence: f64) -> &'static str {
    if confidence >= 0.85 {
        "high"
    } else if confidence >= 0.65 {
        "medium"
    } else {
        "low"
    }
}

pub(crate) fn make_candidate(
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
    let confidence = (0.58 + (score - 4.5).max(0.0) * 0.075).clamp(0.35, 0.98);
    Candidate {
        line_id: format!("p{}-l{}", line.page, index + 1),
        text: line.text.split_whitespace().collect::<Vec<_>>().join(" "),
        page: line.page,
        level,
        role: role.into(),
        reasons,
        source_word_ids: vec![],
        source_line_ids: vec![format!("p{}-l{}", line.page, index + 1)],
        confidence,
        confidence_tier: confidence_tier(confidence).into(),
        extra,
    }
}

/// Preserve all contributing line identifiers and the union of their boxes.
pub(crate) fn include_line(item: &mut Candidate, line: &RawLine, index: usize) {
    let id = format!("p{}-l{}", line.page, index + 1);
    if !item.source_line_ids.contains(&id) {
        item.source_line_ids.push(id);
    }
    for (name, value) in [
        ("x0", line.x0),
        ("x1", line.x1),
        ("top", line.top),
        ("bottom", line.bottom),
    ] {
        let old = item.extra[name].as_f64().unwrap_or(value);
        let joined = if name == "x0" || name == "top" {
            old.min(value)
        } else {
            old.max(value)
        };
        item.extra.insert(name.into(), Value::from(joined));
    }
}

fn assign_display_levels(items: &mut [Candidate], lines: &[&RawLine]) {
    let size = |item: &Candidate| lines[item.extra["raw_index"].as_f64().unwrap() as usize].size;
    let sections: Vec<_> = items
        .iter()
        .filter(|c| c.role == "heading" && section_sign_heading(&c.text).is_some())
        .collect();
    let book = sections.len() >= 2
        || items
            .iter()
            .any(|c| starts_with_book_unit(&c.text, "chapter", false));
    let section_size = median(sections.iter().map(|c| size(c)).collect());
    let first_section = sections.first().map_or(u32::MAX, |c| c.page);
    let section_count = sections.len();
    let mut section_depth = sections.first().and_then(|c| c.level).unwrap_or(1);
    let is_chapter = |c: &Candidate| {
        c.role == "heading"
            && (starts_with_book_unit(&c.text, "chapter", false)
                || c.reasons
                    .iter()
                    .any(|reason| reason == "standalone chapter number"))
    };
    let numbered_chapters =
        section_count == 0 && items.iter().filter(|c| is_chapter(c)).nth(1).is_some();
    let mut tiers = Vec::new();
    for c in items.iter_mut() {
        if c.role != "heading" {
            continue;
        }
        if section_sign_heading(&c.text).is_some() {
            section_depth = c.level.unwrap_or(1);
        } else if c.level.is_none() {
            // Smaller unnumbered topics inside numbered textbook sections
            // belong under that section in detailed navigation.
            if book
                && size(c) < section_size * 0.93
                && (c.page >= first_section || section_count >= 3)
                && !front_matter_heading(&c.text)
                && !matches!(
                    c.text.to_ascii_lowercase().as_str(),
                    "references" | "bibliography" | "index"
                )
            {
                c.level = Some(section_depth.saturating_add(1));
                c.role = "detail".into();
                c.reasons
                    .push("smaller display within numbered sections".into());
            } else {
                tiers.push(size(c));
            }
        }
    }
    // Equivalent sizes in different fonts are peers. Ignore one-off styles
    // and insignificant fluctuations from OCR before ranking recurring sizes.
    tiers.sort_by(|a, b| b.total_cmp(a));
    let mut recurring = Vec::new();
    let mut start = 0;
    while start < tiers.len() {
        let mut end = start + 1;
        while end < tiers.len() && tiers[end] >= tiers[start] * 0.95 {
            end += 1;
        }
        if end - start >= 2 {
            recurring.push(tiers[start]);
        }
        start = end;
    }
    let mut chapter = None;
    for item in items.iter_mut() {
        if item.level.is_some() {
            if numbered_chapters && is_chapter(item) {
                chapter = Some((size(item), item.level.unwrap_or(1)));
            } else if item.role == "heading" && item.level == Some(1) {
                chapter = None;
            }
            continue;
        }
        // Numbered chapter openers aren't themselves in the unnumbered
        // style tiers. Anchor smaller, recurring displays to the chapter.
        let mut level = if item.role == "heading" && (2..=6).contains(&recurring.len()) {
            1 + recurring
                .iter()
                .position(|s| size(item) >= s * 0.95)
                .unwrap_or(recurring.len() - 1) as u8
        } else {
            1
        };
        if let Some((chapter_size, depth)) = chapter
            && item.role == "heading"
            && !front_matter_heading(&item.text)
            && !matches!(
                item.text.to_ascii_lowercase().as_str(),
                "references" | "bibliography" | "index"
            )
            && size(item) < chapter_size * 0.95
            && let Some(rank) = recurring
                .iter()
                .filter(|&&s| s < chapter_size * 0.95)
                .position(|s| (size(item) - s).abs() <= s * 0.05)
        {
            level = depth.saturating_add(1 + rank.min(5) as u8);
            item.reasons
                .push("smaller recurring display within a chapter".into());
        }
        item.level = Some(level);
        if level > 1 {
            item.reasons.push("recurring display size hierarchy".into());
        }
    }
}

/// A wrapped continuation can be short or lowercase, so it need not have
/// passed independent heading detection. Require the same non-body style,
/// an adjacent baseline and evidence that the previous line ran out of room.
fn join_numbered_continuations(
    items: &mut Vec<Candidate>,
    lines: &[&RawLine],
    styles: &[String],
    body_style: &str,
) {
    let mut consumed = HashSet::new();
    for item in items.iter_mut() {
        let i = item.extra["raw_index"].as_f64().unwrap() as usize;
        if item.role != "heading"
            || item.source_line_ids.len() != 1
            || styles[i] == body_style
            || (number_level(&item.text).is_none() && section_sign_heading(&item.text).is_none())
        {
            continue;
        }
        let first = lines[i];
        for j in i + 1..(i + 3).min(lines.len()) {
            let prev = lines[j - 1];
            let next = lines[j];
            let gap = next.top - prev.bottom;
            let text = next.text.trim();
            let near_edge = prev.x1 >= prev.page_width * 0.78
                || (prev.x0 < prev.page_width * 0.25
                    && (0.44..=0.50).contains(&(prev.x1 / prev.page_width)));
            if prev.text.chars().count() < 24
                || !(near_edge || prev.text.trim_end().ends_with(','))
                || prev.text.trim_end().ends_with(['.', ':', '?', '!', ';'])
                || next.page != first.page
                || styles[j] != styles[i]
                || gap < -first.size * 0.2
                || gap > first.size * 0.7
                || (next.x0 - first.x0).abs() > first.size * 2.0
                || text.is_empty()
                || text.chars().count() > 100
                || number_level(text).is_some()
                || section_sign_heading(text).is_some()
                || marker_kind(text).is_some()
                || !text.chars().any(char::is_alphabetic)
                || text.ends_with(['.', ';'])
            {
                break;
            }
            if !item.text.ends_with('-') {
                item.text.push(' ');
            }
            item.text.push_str(text);
            include_line(item, next, j);
            item.reasons.push("wrapped numbered heading".into());
            consumed.insert(j);
        }
    }
    items.retain(|item| !consumed.contains(&(item.extra["raw_index"].as_f64().unwrap() as usize)));
}

/// A cover and a title page can repeat the same centered title block
/// above different imprints. Keep one composed title, including smaller
/// connecting words. Both sparse pages must agree on the whole block.
fn repeated_cover(items: &mut Vec<Candidate>, lines: &[&RawLine], body_size: f64) {
    if lines[0].page != 1 {
        return;
    }
    let end = lines.partition_point(|line| line.page <= 2);
    let middle = lines[..end].partition_point(|line| line.page == 1);
    if middle > 30 || end - middle > 30 || end == middle {
        return;
    }
    let title = |page: &[&RawLine]| {
        let mut positions = Vec::new();
        for (index, line) in page.iter().enumerate() {
            if line.top >= line.page_height * 0.40 {
                break;
            }
            let centered = (line.x0 + line.x1 - line.page_width).abs() <= line.page_width * 0.10;
            if centered
                && line.size >= body_size * 1.15
                && line.text.chars().any(char::is_alphabetic)
                && !standalone_book_label(&line.text)
                && number_level(&line.text).is_none()
                && (positions.is_empty() || line.top - page[index - 1].bottom <= line.size * 1.6)
            {
                positions.push(index);
            } else if !positions.is_empty() {
                break;
            }
        }
        positions
    };
    let first = title(&lines[..middle]);
    let second = title(&lines[middle..end]);
    if !(2..=6).contains(&first.len())
        || first.len() != second.len()
        || first
            .iter()
            .zip(&second)
            .any(|(&a, &b)| lines[a].text.trim() != lines[middle + b].text.trim())
        || !first.iter().any(|&i| lines[i].size >= body_size * 1.35)
    {
        return;
    }
    let indices = first
        .iter()
        .copied()
        .chain(second.iter().map(|i| middle + i))
        .collect::<HashSet<_>>();
    let Some(anchor) = items
        .iter()
        .position(|item| item.extra["raw_index"].as_f64() == Some(first[0] as f64))
    else {
        return;
    };
    let cover = &mut items[anchor];
    cover.role = "document_title".into();
    cover.level = Some(1);
    cover.text = first
        .iter()
        .map(|&i| lines[i].text.trim())
        .collect::<Vec<_>>()
        .join(" ");
    cover.reasons.push("matching cover and title page".into());
    for &index in &first {
        include_line(cover, lines[index], index);
    }
    let on_both: HashSet<_> = items
        .iter()
        .filter(|a| a.page == 1)
        .filter(|a| items.iter().any(|b| b.page == 2 && a.text == b.text))
        .map(|a| a.text.clone())
        .collect();
    items.retain_mut(|item| {
        if item.page > 2 {
            return true;
        }
        let index = item.extra["raw_index"].as_f64().unwrap() as usize;
        if indices.contains(&index) {
            return index == first[0];
        }
        if item.role == "heading" && on_both.contains(&item.text) {
            item.role = "detail".into();
            item.reasons
                .push("repeated imprint on cover and title page".into());
        }
        true
    });
}

fn join_display_titles(
    candidates: Vec<Candidate>,
    lines: &[&RawLine],
    body_size: f64,
) -> Vec<Candidate> {
    let mut result: Vec<Candidate> = Vec::new();
    for mut item in candidates {
        let i = item.extra["raw_index"].as_f64().unwrap_or_default() as usize;
        let line = lines[i];
        if line.size >= body_size * 1.6 && item.role != "contents" && i > 0 {
            let prev = lines[i - 1];
            let gap = line.top - prev.bottom;
            let aligned = (prev.x0 - line.x0).abs() < line.size
                || (prev.x0 + prev.x1 - line.x0 - line.x1).abs() < line.size * 1.5;
            if prev.page == line.page
                && aligned
                && gap >= -line.size * 0.2
                && gap <= line.size * 0.85
            {
                if prev.text.trim().parse::<u16>().is_ok_and(|n| n > 0)
                    && prev.size >= line.size * 0.95
                    && line.top < line.page_height * 0.35
                    && number_level(&item.text).is_none()
                {
                    item.text = format!("{} {}", prev.text.trim(), item.text);
                    item.level = Some(1);
                    item.role = "heading".into();
                    include_line(&mut item, prev, i - 1);
                    item.source_line_ids.rotate_right(1);
                    item.reasons.retain(|r| r != "unnumbered display");
                    item.reasons.push("standalone chapter number".into());
                } else if let Some(last) = result.last_mut()
                    && last.page == item.page
                    && last.role == "heading"
                    && last.source_line_ids.last() == Some(&format!("p{}-l{}", item.page, i))
                    && style(line) == style(prev)
                    && number_level(&item.text).is_none()
                    && !starts_with_book_unit(&item.text, "chapter", false)
                    && !prev.text.trim_end().ends_with(['.', '?', '!'])
                {
                    last.text.push(' ');
                    last.text.push_str(&item.text);
                    include_line(last, line, i);
                    last.reasons.push("wrapped display title".into());
                    continue;
                }
            }
        }
        result.push(item);
    }
    result
}

pub fn headings(raw_lines: &[RawLine]) -> Vec<Candidate> {
    detect(raw_lines, false)
}

/// Include the full line metadata required by the interchange schema.
pub fn headings_for_ir(raw_lines: &[RawLine]) -> Vec<Candidate> {
    detect(raw_lines, true)
}

fn detect(raw_lines: &[RawLine], include_metadata: bool) -> Vec<Candidate> {
    if raw_lines.is_empty() {
        return Vec::new();
    }
    let ordered = layout::reading_order(raw_lines);
    let ambiguous_pages = ordered.ambiguous_pages;
    // Spreads often contain the neighbouring page's invisible duplicate.
    let mut lines = ordered.lines;
    lines.retain(|line| {
        line.x1 > 0.0
            && line.x0 < line.page_width
            && line.bottom > 0.0
            && line.top < line.page_height
            && line.size.is_finite()
    });
    if lines.is_empty() {
        return Vec::new();
    }
    let lines = lines.as_slice();
    let mut page_bounds: HashMap<u32, (usize, usize)> = HashMap::new();
    for (index, line) in lines.iter().enumerate() {
        page_bounds
            .entry(line.page)
            .and_modify(|(_, end)| *end = index + 1)
            .or_insert((index, index + 1));
    }
    let line_styles: Vec<String> = lines.iter().map(|line| style(line)).collect();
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
        .max_by(|(ka, a), (kb, b)| a.cmp(b).then_with(|| kb.cmp(ka)))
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
    let furniture = furniture_mask(lines, body_size);
    let body_lines = || {
        lines
            .iter()
            .copied()
            .enumerate()
            .filter(|(index, line)| !furniture[*index] && !in_toc_region(line))
            .map(|(_, line)| line)
    };
    let part_lines = || {
        body_lines().filter(|line| {
            starts_with_book_unit(&line.text, "part", false) && line.text.chars().count() <= 100
        })
    };
    let has_parts = part_lines().nth(1).is_some()
        || part_lines().any(|line| {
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
    let chapter_lines =
        || body_lines().filter(|line| starts_with_book_unit(&line.text, "chapter", false));
    let has_chapters = chapter_lines().nth(1).is_some()
        || chapter_lines().any(|line| standalone_book_label(&line.text));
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
    let has_decimal_headings = body_lines()
        .filter(|line| {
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
    let marker_candidate = |line: &RawLine| {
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
    let roman_count = body_lines()
        .filter(|line| marker_kind(&line.text) == Some("roman") && marker_candidate(line))
        .count();
    let alpha_count = body_lines()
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
    if let Some((index, line)) = lines.iter().enumerate().find(|(_, line)| {
        toc_links::is_explicit_toc_title(&line.text) && toc_regions.contains_key(&line.page)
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
        }) || furniture[index]
        {
            continue;
        }
        if in_toc_region(line) || toc_links::is_explicit_toc_title(trimmed) {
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
        if relative < 1.12
            && explicit_level.is_some()
            && trimmed.starts_with(|c: char| c.is_ascii_digit())
            && attached_to_equation(line, &lines[page_start..page_end])
        {
            continue;
        }
        // OCR can read a running section number differently from the full
        // display below it. A same-row folio is independent margin evidence.
        if line.ocr_layer
            && relative <= 1.04
            && trimmed.starts_with('§')
            && beside_margin_folio(line, &lines[page_start..page_end])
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
        let appendix = starts_with_book_unit(trimmed, "appendix", true);
        let cover_display = line.page == 1
            && line.top < line.page_height * 0.22
            && explicit_level.is_none()
            && (relative >= 1.5
                || (relative >= 1.15
                    && emphasized(&line.font)
                    && line.top < line.page_height * 0.14
                    && letter_count >= 20
                    && (line.x0 + line.x1 - line.page_width).abs() < line.page_width * 0.1))
            && style_pages[key].len() == 1
            && alpha_ratio >= 0.5;
        let scan_display = line.ocr_layer
            && key == &body_style
            && index == page_start
            && (0.09..0.35).contains(&(line.top / line.page_height))
            && (line.x0 + line.x1 - line.page_width).abs() <= line.page_width * 0.20
            && (10..=90).contains(&letter_count)
            && trimmed.split_whitespace().count() >= 2
            && line.text.chars().filter(|c| c.is_uppercase()).count() * 10 >= letter_count * 9
            && !trimmed.ends_with(['.', ',', ':', ';'])
            && lines.get(index + 1).is_some_and(|next| {
                next.page == line.page
                    && next.top - line.bottom >= (line.size * 1.25).max(typical_gap * 1.8)
            });
        if !display_styles.contains(key)
            && !explicit_supported
            && !local_change
            && !cover_display
            && !scan_display
        {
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
        let width_ratio = (line.x1 - line.x0) / line.page_width.max(1.0);
        // Separation and emphasis do not turn a numbered, body-size
        // sentence into a heading. Keep the exception for short labels
        // and larger displays, including titles ending in punctuation.
        let spaced_numbered_heading = explicit_level.is_some()
            && emphasized(&line.font)
            && relative >= 0.98
            && (relative >= 1.12
                || !trimmed.ends_with(['.', ';'])
                || trimmed.split_whitespace().count() <= 8)
            && gap >= typical_gap * 1.6;
        if !(legal_grammar || rule_grammar || appendix || spaced_numbered_heading)
            && is_running_entry(trimmed, relative, width_ratio)
        {
            continue;
        }
        let math_title = explicit_level.is_some()
            && relative >= 1.12
            && trimmed
                .split_whitespace()
                .filter(|word| word.chars().filter(|c| c.is_alphabetic()).count() >= 3)
                .count()
                >= 2;
        if (math_ratio > 0.03 && !math_title)
            || (trimmed.contains('=') && !math_title && !emphasized(&line.font))
        {
            continue;
        }
        if (explicit_level.is_none()
            || (explicit_level == Some(1) && starts_with_plain_integer(&line.text)))
            && looks_like_ocr_equation_noise(&line.text)
        {
            continue;
        }
        if explicit_level.is_none()
            && !cover_display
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
        let mut score: f64 = 0.0;
        let mut reasons = Vec::new();
        if scan_display {
            score += 2.2;
            reasons.push("isolated centered opening on a scanned page".into());
        }
        if cover_display {
            score += 1.6;
            reasons.push("prominent first-page display".into());
        }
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
        let is_detail_role = (marker_grammar && explicit_level.is_some() && !appendix)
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
            || (academic_hierarchy
                && display_font(&line.font)
                && !emphasized(&line.font)
                && !(relative >= 1.08 && explicit_level.is_some()));
        let role = if structural_block_label(&line.text)
            || lower.starts_with("effective ")
            || lower == "for the"
        {
            "detail"
        } else if line.text.trim().eq_ignore_ascii_case("abstract") && line.page == 1 {
            "abstract"
        } else if cover_display {
            "document_title"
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
        if role == "detail" && structural_block_label(trimmed) {
            reasons.push("inline structural label".into());
        }
        if level.is_none() && marker_kind(trimmed).is_none() {
            reasons.push("unnumbered display".into());
        }
        if line.ocr_layer {
            reasons.push("text over a page-size image".into());
            if scan_display && level.is_none() {
                score = score.min(4.9);
            }
        }
        output.push(make_candidate(line, level, score, reasons, role, index));
    }
    output.sort_by_key(|item| item.extra["raw_index"].as_f64().unwrap_or_default() as usize);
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
                } else if item.page == 1 && largest > 0.0 && lines[index].size >= largest * 0.90 {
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
            item.source_line_ids.clear();
            for (i, line) in lines.iter().enumerate().take(last + 1).skip(first) {
                include_line(item, line, i);
            }
            item.reasons.push("multiline cover title composed".into());
        }
    }
    repeated_cover(&mut output, lines, body_size);
    let mut covers = HashSet::new();
    output.retain(|c| c.role != "document_title" || covers.insert(c.source_line_ids.clone()));
    let mut composed = Vec::new();
    let mut index = 0;
    while index < output.len() {
        let mut item = output[index].clone();
        let is_book_label = { standalone_book_label(&item.text) };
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
                include_line(&mut item, lines[first_title_raw], first_title_raw);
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
                        include_line(&mut item, cont_line, cont_raw);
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
                    && !furniture[raw_index + offset]
                    && number_level(next_text).is_none()
                    && section_sign_heading(next_text).is_none()
                    && !standalone_book_label(next_text)
                {
                    item.text = format!(
                        "{} {}",
                        item.text,
                        next_text.split_whitespace().collect::<Vec<_>>().join(" ")
                    );
                    include_line(&mut item, next_line, raw_index + offset);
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
                include_line(&mut item, right, right_index);
                index += 1;
            }
        }
        joined.push(item);
        index += 1;
    }
    let mut composed = join_display_titles(joined, lines, body_size);
    join_numbered_continuations(&mut composed, lines, &line_styles, &body_style);
    let mut edge_snapshot = HashMap::new();
    for item in &composed {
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
        edge_snapshot
            .entry(item.page)
            .or_insert_with(Vec::new)
            .push((
                top < page_height * 0.12,
                normalized_title(&item.text),
                section_sign_marker(&item.text),
                item.extra["raw_index"].as_f64().unwrap_or_default() as usize,
            ));
    }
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
        let idx = item.extra["raw_index"].as_f64().unwrap_or_default() as usize;
        !edge_snapshot[&item.page]
            .iter()
            .any(|(other_is_edge, other, other_sec, other_idx)| {
                if other == &exact && lines[*other_idx].size > lines[idx].size * 1.10 {
                    return true;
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
    // Ignore suppressed running heads when ranking section styles.
    assign_display_levels(&mut composed, lines);
    let parsed_toc = toc_links::extract_toc_entries(raw_lines, &toc_regions);
    if !parsed_toc.is_empty() {
        crate::contents::reinforce(&mut composed, &parsed_toc);
        crate::contents::align(&mut composed, &parsed_toc, raw_lines, lines);
    }
    for item in &mut composed {
        if let Some(title) = tidy_section_prefix(&item.text) {
            item.text = title;
            item.reasons
                .push("joined spaced decimal section marker".into());
        }
        if ambiguous_pages.contains(&item.page) {
            item.extra
                .insert("reading_order_ambiguous".into(), Value::Bool(true));
        }
    }
    if include_metadata {
        for item in &mut composed {
            let i = item.extra["raw_index"].as_f64().unwrap_or_default() as usize;
            let line = lines[i];
            let key = &line_styles[i];
            let page_only = item.is_page_only();
            let template = if starts_with_book_unit(&item.text, "chapter", false) {
                "chapter_opening"
            } else if item.page.is_multiple_of(2) {
                "left_body"
            } else {
                "right_body"
            };
            let fields = serde_json::json!({
                "reading_order":i, "char_count":item.text.chars().count(),
                "font":if page_only {""} else {&line.font},
                "size":if page_only {0.} else {line.size},
                "style_key":if page_only {""} else {key},
                "cluster_count":if page_only {0} else {style_lines[key]},
                "repeated_furniture":false,
                "region_id":0,"column_id":0,
                "page_template":template, "extraction_mode":if line.ocr_layer {"ocr-layer"} else {"digital"},
                "role_scores":{(item.role.clone()):item.confidence},
                "hierarchy_confidence":item.hierarchy_confidence(),
                "hierarchy_alternatives":item.hierarchy_alternatives(),
            });
            item.extra.extend(fields.as_object().unwrap().clone());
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
            ocr_layer: false,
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
        let mask = furniture_mask(&references, 10.);
        assert!(mask[0]);
        assert!(mask[1]);
        assert!(!mask[2]);
    }

    #[test]
    fn ignores_fixed_proof_stamps_but_keeps_numbered_displays() {
        let mut lines = Vec::new();
        for page in 1..=5 {
            for (title, top) in [
                (format!("Chapter {page}"), 50.),
                ("Unrevised draft".into(), 390.),
                (format!("Example {page}"), 430.),
            ] {
                let mut row = line(page, &title, top);
                row.size = 20.;
                row.x0 = 180.;
                row.x1 = 420.;
                lines.push(row);
            }
        }
        let references: Vec<_> = lines.iter().collect();
        assert_eq!(
            furniture_mask(&references, 10.),
            [false, true, false].repeat(5)
        );
    }

    #[test]
    fn repeated_title_pages_keep_connecting_words_and_drop_duplicate_imprints() {
        let mut lines = Vec::new();
        for page in 1..=2 {
            for (text, size, top) in [
                ("A HANDY GUIDE", 16., 110.),
                ("TO", 12., 135.),
                ("TREES", 16., 160.),
                ("PUBLISHED BY THE SOCIETY", 12., 500.),
            ] {
                let mut row = line(page, text, top);
                row.size = size;
                row.x0 = 150.;
                row.x1 = 450.;
                lines.push(row);
            }
        }
        for i in 0..16 {
            lines.push(line(
                3,
                "A field sample includes leaves, stems, and roots.",
                100. + i as f64 * 16.,
            ));
        }
        let refs: Vec<_> = lines.iter().collect();
        let mut titles: Vec<_> = lines
            .iter()
            .take(8)
            .enumerate()
            .filter(|(_, l)| l.text != "TO")
            .map(|(index, l)| make_candidate(l, None, 6., vec![], "heading", index))
            .collect();
        repeated_cover(&mut titles, &refs, 10.);
        assert_eq!(titles.len(), 3);
        assert_eq!(titles[0].text, "A HANDY GUIDE TO TREES");
        assert_eq!(titles[0].role, "document_title");
        assert_eq!(titles[0].source_line_ids.len(), 3);
        assert!(titles[1..].iter().all(|c| c.role == "detail"));
    }

    #[test]
    fn smaller_recurring_displays_nest_under_chapters() {
        let mut lines = Vec::new();
        for (page, title, section) in [(1, "Rivers", "Banks"), (2, "Lakes", "Shores")] {
            for (text, size, top) in [
                (format!("Chapter {page}"), 21., 75.),
                (title.into(), 21., 100.),
                (section.into(), 15., 310.),
            ] {
                let mut row = line(page, &text, top);
                row.size = size;
                row.font = "Helvetica-Bold".into();
                lines.push(row);
            }
            for i in 0..20 {
                let y = 130. + (i % 10) as f64 * 14. + (i / 10) as f64 * 210.;
                lines.push(line(
                    page,
                    "Vegetation marks the height of water in past seasons.",
                    y,
                ));
            }
        }
        let headings = headings(&lines);
        let titles: Vec<_> = headings
            .iter()
            .filter(|c| c.role == "heading")
            .map(|c| (c.text.as_str(), c.level.unwrap()))
            .collect();
        assert_eq!(
            titles,
            [
                ("Chapter 1 Rivers", 1),
                ("Banks", 2),
                ("Chapter 2 Lakes", 1),
                ("Shores", 2)
            ]
        );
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
        assert!(!structural_block_label("1.2 Problem Statement"));
        assert!(!structural_block_label("Table of Contents"));
        assert!(structural_block_label("1.2 Definition. A set is closed"));
        assert!(structural_block_label("Exercise 4.7"));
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
    fn adjacent_equations_and_margin_folios_are_not_sections() {
        let mut left = line(4, "f(x) =", 150.);
        let mut right = line(4, "1. The resulting sequence", 150.5);
        right.x0 = left.x1 + 3.;
        assert!(attached_to_equation(&right, &[&left, &right]));
        left.top = 180.;
        assert!(!attached_to_equation(&right, &[&left, &right]));
        let heading = line(6, "§3.S. Approximations", 35.);
        let mut folio = line(6, "42", 35.5);
        folio.x0 = heading.x1 + 80.;
        assert!(beside_margin_folio(&heading, &[&heading, &folio]));
        folio.top = 70.;
        assert!(!beside_margin_folio(&heading, &[&heading, &folio]));
        assert_eq!(
            tidy_section_prefix("§3. 5. Approximations").as_deref(),
            Some("§3.5. Approximations")
        );
        assert!(tidy_section_prefix("§ 6. Energy").is_none());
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
