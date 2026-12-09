use crate::{extract::RawLine, ir::Candidate};
use lopdf::{Document, Object, ObjectId, dictionary};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TocLinkMode {
    AddMissing,
    Replace,
}

impl TocLinkMode {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "add-missing" => Ok(Self::AddMissing),
            "replace" => Ok(Self::Replace),
            other => Err(format!(
                "unknown TOC link mode: {other} (expected add-missing or replace)"
            )),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TocLinkStyle {
    Hidden,
    Box,
    Underline,
}

impl TocLinkStyle {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "hidden" => Ok(Self::Hidden),
            "box" => Ok(Self::Box),
            "underline" => Ok(Self::Underline),
            other => Err(format!(
                "unknown TOC link style: {other} (expected hidden, box, or underline)"
            )),
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct TocPageRegion {
    pub page: u32,
    pub x0: f64,
    pub x1: f64,
    pub top: f64,
    pub bottom: f64,
    pub full_page: bool,
    pub has_explicit_title: bool,
}

impl TocPageRegion {
    pub fn contains_line(&self, line: &RawLine) -> bool {
        if self.full_page {
            return true;
        }
        let cx = (line.x0 + line.x1) * 0.5;
        cx >= self.x0 && cx <= self.x1 && line.bottom >= self.top && line.top <= self.bottom
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct VisualRect {
    pub x0: f64,
    pub top: f64,
    pub x1: f64,
    pub bottom: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ParsedTocEntry {
    pub page: u32,
    pub title: String,
    pub printed_page: Option<String>,
    pub printed_page_num: Option<u32>,
    pub printed_page_is_roman: bool,
    pub rects: Vec<VisualRect>,
    pub page_width: f64,
    pub page_height: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct ResolvedTocLink {
    pub source_page: u32,
    pub title: String,
    pub printed_page: Option<String>,
    pub target_page: u32,
    pub target_top: Option<f64>,
    pub target_page_height: Option<f64>,
    pub matched_heading: Option<String>,
    pub resolution: String,
    pub confidence: f64,
    pub already_linked: bool,
    pub rects: Vec<VisualRect>,
    pub page_width: f64,
    pub page_height: f64,
}

#[derive(Clone, Debug, Serialize)]
pub struct UnresolvedTocEntry {
    pub source_page: u32,
    pub title: String,
    pub printed_page: Option<String>,
    pub reason: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct TocLinkPlan {
    pub schema_version: &'static str,
    pub toc_pages: Vec<TocPageRegion>,
    pub arabic_page_offset: Option<i64>,
    pub roman_page_offset: Option<i64>,
    pub parsed_count: usize,
    pub existing_links_count: usize,
    pub resolved: Vec<ResolvedTocLink>,
    pub unresolved: Vec<UnresolvedTocEntry>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct TocLinkWriteReport {
    pub links_added: usize,
    pub annotations_written: usize,
    pub skipped_existing: usize,
    pub replaced_existing: usize,
    pub unresolved_count: usize,
    pub toc_pages: Vec<u32>,
}

/// Returns true when a line is an explicit Table of Contents title.
pub fn is_explicit_toc_title(text: &str) -> bool {
    let cleaned = text
        .trim()
        .trim_end_matches([':', '.'])
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
    matches!(
        cleaned.as_str(),
        "contents"
            | "table of contents"
            | "contents (continued)"
            | "brief contents"
            | "detailed contents"
            | "summary of contents"
    )
}

fn dot_leader_tail_is_toc_like(tail: &str) -> bool {
    let trimmed = tail.trim();
    if trimmed.is_empty() {
        return true;
    }
    let stripped = trim_trailing_page_noise(trimmed);
    if stripped.is_empty() {
        return true;
    }
    if parse_arabic_page(stripped).is_some() || parse_roman_page(stripped).is_some() {
        return true;
    }
    // Reject prose continuations after an ellipsis (e.g. `We broke camp early. . . . At noon`).
    false
}

/// Returns true when a line contains a genuine TOC dot leader (>= 4 dots,
/// either spaced `. . . .` or dense `....`) leading to the end of the row or a
/// page number, while rejecting 3-dot math ellipses and 4-dot mid-sentence prose
/// ellipses such as `We broke camp early. . . . At noon we marched`.
pub fn has_toc_dot_leader(text: &str) -> bool {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let len = chars.len();
    let mut i = 0usize;
    while i < len {
        let (_, ch) = chars[i];
        if ch == '.' || ch == '…' {
            // Measure a maximal dot-leader run (dense or spaced with <= 2 spaces between dots).
            let mut dots = if ch == '…' { 3 } else { 1 };
            let mut last_dot_end = chars[i].0 + ch.len_utf8();
            let mut j = i + 1;
            let mut space_run = 0usize;
            while j < len {
                let (byte_idx, c) = chars[j];
                if c == '.' {
                    dots += 1;
                    space_run = 0;
                    last_dot_end = byte_idx + c.len_utf8();
                } else if c == '…' {
                    dots += 3;
                    space_run = 0;
                    last_dot_end = byte_idx + c.len_utf8();
                } else if c.is_whitespace() {
                    space_run += 1;
                    if space_run > 2 {
                        break;
                    }
                } else {
                    break;
                }
                j += 1;
            }
            if dots >= 4 && dot_leader_tail_is_toc_like(&text[last_dot_end..]) {
                return true;
            }
            i = j;
        } else {
            i += 1;
        }
    }
    false
}

fn trim_trailing_page_noise(token: &str) -> &str {
    token.trim().trim_end_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '¨' | '´' | '`' | 'ˆ' | '˜' | '¯' | '˙' | '\u{0300}'..='\u{036f}'
            )
    })
}

/// Parse a small Roman numeral (1..=100) cleanly without mistaking words.
pub fn parse_roman_page(token: &str) -> Option<u32> {
    let trimmed = token.trim();
    if trimmed.is_empty() || trimmed.len() > 8 {
        return None;
    }
    let all_lower = trimmed.chars().all(|c| c.is_ascii_lowercase());
    let all_upper = trimmed.chars().all(|c| c.is_ascii_uppercase());
    if !all_lower && !all_upper {
        return None;
    }
    let upper = trimmed.to_ascii_uppercase();
    let mut total = 0u32;
    let mut prev = 0u32;
    for ch in upper.chars().rev() {
        let val = match ch {
            'I' => 1,
            'V' => 5,
            'X' => 10,
            'L' => 50,
            'C' => 100,
            _ => return None,
        };
        if val < prev {
            total = total.checked_sub(val)?;
        } else {
            total += val;
            prev = val;
        }
    }
    if total == 0 || total > 100 {
        return None;
    }
    // Verify canonical Roman spelling so random letter strings like "IIX" fail.
    if to_roman_upper(total) == upper {
        Some(total)
    } else {
        None
    }
}

fn to_roman_upper(mut value: u32) -> String {
    let mut out = String::new();
    for (amount, digits) in [
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while value >= amount {
            value -= amount;
            out.push_str(digits);
        }
    }
    out
}

fn parse_arabic_page(token: &str) -> Option<u32> {
    let trimmed = token.trim();
    if trimmed.is_empty() || trimmed.len() > 4 || !trimmed.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let value = trimmed.parse::<u32>().ok()?;
    (1..=9999).contains(&value).then_some(value)
}

#[derive(Clone)]
struct VisualRow<'a> {
    fragments: Vec<&'a RawLine>,
    x0: f64,
    x1: f64,
    top: f64,
    bottom: f64,
    page_width: f64,
    page_height: f64,
}

impl<'a> VisualRow<'a> {
    fn from_fragments(mut fragments: Vec<&'a RawLine>) -> Self {
        fragments.sort_by(|a, b| a.x0.total_cmp(&b.x0));
        let x0 = fragments.iter().map(|l| l.x0).fold(f64::INFINITY, f64::min);
        let x1 = fragments
            .iter()
            .map(|l| l.x1)
            .fold(f64::NEG_INFINITY, f64::max);
        let top = fragments
            .iter()
            .map(|l| l.top)
            .fold(f64::INFINITY, f64::min);
        let bottom = fragments
            .iter()
            .map(|l| l.bottom)
            .fold(f64::NEG_INFINITY, f64::max);
        let page_width = fragments[0].page_width;
        let page_height = fragments[0].page_height;
        Self {
            fragments,
            x0,
            x1,
            top,
            bottom,
            page_width,
            page_height,
        }
    }

    fn joined_text(&self) -> String {
        self.fragments
            .iter()
            .map(|f| f.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn rect(&self) -> VisualRect {
        VisualRect {
            x0: self.x0,
            top: self.top,
            x1: self.x1,
            bottom: self.bottom,
        }
    }
}

fn group_into_visual_rows<'a>(lines: &[&'a RawLine]) -> Vec<VisualRow<'a>> {
    if lines.is_empty() {
        return Vec::new();
    }
    let mut sorted: Vec<&'a RawLine> = lines.to_vec();
    sorted.sort_by(|a, b| a.top.total_cmp(&b.top).then_with(|| a.x0.total_cmp(&b.x0)));
    let mut groups: Vec<Vec<&'a RawLine>> = Vec::new();
    for line in sorted {
        let center = (line.top + line.bottom) * 0.5;
        let height = (line.bottom - line.top).max(1.0);
        let matched = groups.iter().rposition(|group| {
            let g_top = group.iter().map(|l| l.top).fold(f64::INFINITY, f64::min);
            let g_bottom = group
                .iter()
                .map(|l| l.bottom)
                .fold(f64::NEG_INFINITY, f64::max);
            let g_center = (g_top + g_bottom) * 0.5;
            let g_height = (g_bottom - g_top).max(1.0);
            let overlap = g_bottom.min(line.bottom) - g_top.max(line.top);
            let min_h = g_height.min(height).max(1.0);
            let max_h = g_height.max(height).max(1.0);
            overlap / min_h >= 0.35 || (g_center - center).abs() <= max_h * 0.45
        });
        if let Some(index) = matched {
            groups[index].push(line);
        } else {
            groups.push(vec![line]);
        }
    }
    let mut rows: Vec<VisualRow<'a>> = groups.into_iter().map(VisualRow::from_fragments).collect();
    rows.sort_by(|a, b| a.top.total_cmp(&b.top).then_with(|| a.x0.total_cmp(&b.x0)));
    rows
}

/// Detect whether a page is laid out in two distinct vertical text columns
/// (as opposed to a single-column TOC whose right edge contains only page numbers).
/// Returns `Some(split_x)` if a clean two-column corridor exists.
fn detect_two_column_split(lines: &[&RawLine]) -> Option<f64> {
    if lines.len() < 8 {
        return None;
    }
    let page_width = lines[0].page_width.max(1.0);
    let mid = page_width * 0.5;
    let gutter_min = page_width * 0.42;
    let gutter_max = page_width * 0.58;

    // Find a vertical cut inside [0.42..0.58]*page_width with minimal crossing lines.
    let mut best_cut = None;
    let mut best_crossings = usize::MAX;
    for step in 0..=16 {
        let x = gutter_min + (gutter_max - gutter_min) * (step as f64 / 16.0);
        let crossings = lines
            .iter()
            .filter(|l| l.x0 < x - 2.0 && l.x1 > x + 2.0)
            .count();
        if crossings < best_crossings {
            best_crossings = crossings;
            best_cut = Some(x);
        }
    }
    let cut = best_cut.unwrap_or(mid);
    let max_crossings = (lines.len() / 8).max(2);
    if best_crossings > max_crossings {
        return None;
    }

    // Both halves must contain substantial prose/heading lines (not just page numbers).
    let substantial = |l: &&RawLine| {
        let letters = l.text.chars().filter(|c| c.is_alphabetic()).count();
        let width = l.x1 - l.x0;
        letters >= 12 && width >= page_width * 0.16
    };
    let left_sub = lines
        .iter()
        .filter(|l| l.x1 <= cut + 2.0 && substantial(l))
        .count();
    let right_sub = lines
        .iter()
        .filter(|l| l.x0 >= cut - 2.0 && substantial(l))
        .count();
    if left_sub >= 4 && right_sub >= 4 {
        Some(cut)
    } else {
        None
    }
}

fn split_page_columns<'a>(lines: &[&'a RawLine]) -> Vec<(f64, f64, Vec<&'a RawLine>)> {
    if lines.is_empty() {
        return Vec::new();
    }
    let page_width = lines[0].page_width.max(1.0);
    if let Some(cut) = detect_two_column_split(lines) {
        let mut left = Vec::new();
        let mut right = Vec::new();
        for &l in lines {
            let cx = (l.x0 + l.x1) * 0.5;
            if cx < cut {
                left.push(l);
            } else {
                right.push(l);
            }
        }
        let mut cols = Vec::new();
        if !left.is_empty() {
            cols.push((0.0, cut, left));
        }
        if !right.is_empty() {
            cols.push((cut, page_width, right));
        }
        cols
    } else {
        vec![(0.0, page_width, lines.to_vec())]
    }
}

/// Extract `(title, raw_page_token, numeric_page, is_roman)` from a visual row
/// on a TOC page. Handles:
/// - split fragments (`1 Foundations` + `3`, `Preface` + `. . . . ix`, `6.5` + `SQUID Devices` + `224`)
/// - inline spaced or unspaced dot leaders (`Assessment.....6`, `2.1 Components . . . 5`)
/// - inline trailing right-aligned page number (`§23. Oscillations ... 65`)
fn parse_row_with_page(
    row: &VisualRow<'_>,
    col_x0: f64,
    col_x1: f64,
) -> Option<(String, String, u32, bool)> {
    let full_text = row.joined_text();
    let trimmed = full_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let col_width = (col_x1 - col_x0).max(1.0);
    let col_right_55 = col_x0 + col_width * 0.55;
    let col_right_60 = col_x0 + col_width * 0.60;
    let col_right_65 = col_x0 + col_width * 0.65;

    // 1. Check if the rightmost fragment is a standalone page token.
    if row.fragments.len() >= 2 {
        let last = row.fragments.last().unwrap();
        let last_trimmed = trim_trailing_page_noise(last.text.trim());
        let prefix_text = row.fragments[..row.fragments.len() - 1]
            .iter()
            .map(|f| f.text.trim())
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        let has_leader = has_any_dot_leader(&prefix_text);
        let right_aligned = last.x1 >= col_right_55
            || (row.fragments.len() >= 2
                && last.x0 - row.fragments[row.fragments.len() - 2].x1 >= 10.0);
        if right_aligned || has_leader {
            if let Some(num) = parse_arabic_page(last_trimmed) {
                let title = clean_toc_title(&prefix_text);
                if has_enough_title_letters(&title) {
                    return Some((title, last_trimmed.to_owned(), num, false));
                }
            }
            if let Some(num) = parse_roman_page(last_trimmed) {
                let is_lowercase = last_trimmed.chars().all(|c| c.is_ascii_lowercase());
                if is_lowercase || has_leader || last.x0 >= col_right_65 {
                    let title = clean_toc_title(&prefix_text);
                    if has_enough_title_letters(&title) {
                        return Some((title, last_trimmed.to_owned(), num, true));
                    }
                }
            }
        }
    }

    // 2. Check trailing dot-leader + page token (with or without space, e.g. `Assessment.....6` or `. . . ix`).
    let noise_trimmed = trim_trailing_page_noise(trimmed);
    if let Some((prefix, raw_token, num, is_roman)) = split_dot_leader_and_page(noise_trimmed) {
        let title = clean_toc_title(prefix);
        if has_enough_title_letters(&title) {
            return Some((title, raw_token.to_owned(), num, is_roman));
        }
    }

    // 3. Check inline whitespace + trailing Arabic/Roman page token on a right-reaching row.
    if let Some((prefix, token)) = noise_trimmed.rsplit_once(char::is_whitespace) {
        let token = trim_trailing_page_noise(token);
        let has_leader = has_any_dot_leader(prefix);
        if let Some(num) = parse_arabic_page(token) {
            if has_leader || row.x1 >= col_right_60 {
                let title = clean_toc_title(prefix);
                if has_enough_title_letters(&title) {
                    return Some((title, token.to_owned(), num, false));
                }
            }
        } else if let Some(num) = parse_roman_page(token) {
            let is_lowercase = token.chars().all(|c| c.is_ascii_lowercase());
            if has_leader || (is_lowercase && row.x1 >= col_right_65) {
                let title = clean_toc_title(prefix);
                if has_enough_title_letters(&title) {
                    return Some((title, token.to_owned(), num, true));
                }
            }
        }
    }

    None
}

fn has_any_dot_leader(text: &str) -> bool {
    text.contains("...") || text.contains(". . .") || text.contains('…')
}

fn split_dot_leader_and_page(text: &str) -> Option<(&str, &str, u32, bool)> {
    // Strip trailing page token (digits or roman letters) directly after dots/spaces.
    let bytes = text.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1].is_ascii_whitespace() {
        end -= 1;
    }
    let mut token_start = end;
    while token_start > 0 && bytes[token_start - 1].is_ascii_alphanumeric() {
        token_start -= 1;
    }
    if token_start == end {
        return None;
    }
    let token = &text[token_start..end];
    let before = &text[..token_start];
    // Require dot leader right before the token (at least 2 dots in trailing dots/spaces).
    let trimmed_before = before.trim_end();
    let dot_count = trimmed_before
        .chars()
        .rev()
        .take_while(|c| *c == '.' || *c == '…' || c.is_whitespace())
        .filter(|c| *c == '.' || *c == '…')
        .count();
    if dot_count < 2 {
        return None;
    }
    if let Some(num) = parse_arabic_page(token) {
        return Some((before, token, num, false));
    }
    if let Some(num) = parse_roman_page(token) {
        return Some((before, token, num, true));
    }
    None
}

fn clean_toc_title(raw: &str) -> String {
    let mut s = raw.trim().to_owned();
    // Strip trailing dot leaders (`. . .`, `....`, `…`).
    loop {
        let before_len = s.len();
        s = s.trim_end().to_owned();
        if s.ends_with("...") || s.ends_with(". .") || s.ends_with('…') {
            s = s
                .trim_end_matches(|c: char| c == '.' || c == '…' || c.is_whitespace())
                .to_owned();
        }
        if s.len() == before_len {
            break;
        }
    }
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn has_enough_title_letters(title: &str) -> bool {
    let letters = title.chars().filter(|c| c.is_alphabetic()).count();
    letters >= 3 && title.chars().count() <= 180
}

fn is_toc_page_furniture(row: &VisualRow<'_>) -> bool {
    let text = row.joined_text();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    if is_explicit_toc_title(trimmed) {
        return true;
    }
    if trimmed.eq_ignore_ascii_case("page") || trimmed.eq_ignore_ascii_case("pages") {
        return true;
    }
    let lower_full = trimmed.to_ascii_lowercase();
    if lower_full.ends_with("continued page")
        || lower_full.ends_with("—continued")
        || lower_full.ends_with("-continued")
        || lower_full.ends_with("(continued)")
    {
        return true;
    }
    let at_top_edge = row.top <= row.page_height * 0.095;
    let at_bottom_edge = row.bottom >= row.page_height * 0.905;
    if at_top_edge || at_bottom_edge {
        if parse_arabic_page(trimmed).is_some() || parse_roman_page(trimmed).is_some() {
            return true;
        }
        let lower = trimmed.to_ascii_lowercase();
        if lower.contains("contents") && trimmed.split_whitespace().count() <= 4 {
            return true;
        }
    }
    false
}

/// Count rows in a column that look like TOC entries (dot leader or right-aligned page number).
fn toc_row_stats(
    rows: &[VisualRow<'_>],
    col_x0: f64,
    col_x1: f64,
) -> (usize, usize, Option<f64>, Option<f64>) {
    let mut dot_leader_rows = 0usize;
    let mut page_numbered_rows = 0usize;
    let mut first_toc_top: Option<f64> = None;
    let mut last_toc_bottom: Option<f64> = None;
    let mut right_x_positions: Vec<f64> = Vec::new();

    for row in rows {
        if is_toc_page_furniture(row) {
            continue;
        }
        let joined = row.joined_text();
        let has_leader = has_toc_dot_leader(&joined);
        let parsed = parse_row_with_page(row, col_x0, col_x1);
        if has_leader {
            dot_leader_rows += 1;
        }
        if parsed.is_some() {
            page_numbered_rows += 1;
            right_x_positions.push(row.x1);
        }
        if has_leader || parsed.is_some() {
            first_toc_top = Some(first_toc_top.map_or(row.top, |v| v.min(row.top)));
            last_toc_bottom = Some(last_toc_bottom.map_or(row.bottom, |v| v.max(row.bottom)));
        }
    }
    if dot_leader_rows < 3 && page_numbered_rows >= 4 {
        right_x_positions.sort_by(f64::total_cmp);
        let median_x1 = right_x_positions[right_x_positions.len() / 2];
        let aligned = right_x_positions
            .iter()
            .filter(|&&x| (x - median_x1).abs() <= 24.0)
            .count();
        page_numbered_rows = aligned;
    }
    (
        dot_leader_rows,
        page_numbered_rows,
        first_toc_top,
        last_toc_bottom,
    )
}

/// Detect printed Table of Contents pages and their vertical/column bounds.
pub fn detect_toc_regions(lines: &[RawLine]) -> BTreeMap<u32, TocPageRegion> {
    let mut by_page: BTreeMap<u32, Vec<&RawLine>> = BTreeMap::new();
    for line in lines {
        by_page.entry(line.page).or_default().push(line);
    }

    struct ColumnInfo<'a> {
        x0: f64,
        x1: f64,
        rows: Vec<VisualRow<'a>>,
        explicit_title_top: Option<f64>,
        dot_leader_rows: usize,
        page_numbered_rows: usize,
        last_entry_bottom: Option<f64>,
    }

    let mut page_columns: BTreeMap<u32, Vec<ColumnInfo<'_>>> = BTreeMap::new();
    let mut seed_pages: HashSet<u32> = HashSet::new();
    let mut explicit_title_pages: HashSet<u32> = HashSet::new();

    for (&page, plines) in &by_page {
        let cols = split_page_columns(plines);
        let mut infos = Vec::new();
        for (cx0, cx1, clines) in cols {
            let rows = group_into_visual_rows(&clines);
            let mut title_top: Option<f64> = None;
            for row in &rows {
                if is_explicit_toc_title(&row.joined_text()) {
                    title_top = Some(title_top.map_or(row.top, |v| v.min(row.top)));
                }
            }
            let (dot_leader_rows, page_numbered_rows, _, last_entry_bottom) =
                toc_row_stats(&rows, cx0, cx1);
            if title_top.is_some() {
                explicit_title_pages.insert(page);
                seed_pages.insert(page);
            }
            if dot_leader_rows >= 3 && page_numbered_rows >= 2 {
                seed_pages.insert(page);
            }
            infos.push(ColumnInfo {
                x0: cx0,
                x1: cx1,
                rows,
                explicit_title_top: title_top,
                dot_leader_rows,
                page_numbered_rows,
                last_entry_bottom,
            });
        }
        page_columns.insert(page, infos);
    }

    // Extend forward dynamically from seed pages while consecutive pages remain TOC-like.
    let mut toc_pages: HashSet<u32> = seed_pages.clone();
    let mut sorted_seeds: Vec<u32> = seed_pages.iter().copied().collect();
    sorted_seeds.sort_unstable();
    for seed in sorted_seeds {
        let seed_is_syllabus = explicit_title_pages.contains(&seed)
            && page_columns.get(&seed).is_some_and(|cols| {
                cols.iter()
                    .all(|c| c.dot_leader_rows == 0 && c.page_numbered_rows < 3)
            });
        for offset in 1..=24 {
            let page = seed + offset;
            if toc_pages.contains(&page) {
                continue;
            }
            let Some(cols) = page_columns.get(&page) else {
                break;
            };
            let dot_leader_rows: usize = cols.iter().map(|c| c.dot_leader_rows).sum();
            let page_numbered_rows: usize = cols.iter().map(|c| c.page_numbered_rows).sum();
            let has_running_contents_header = cols.iter().any(|c| {
                c.rows.iter().any(|row| {
                    row.top <= row.page_height * 0.12
                        && row.joined_text().to_ascii_lowercase().contains("contents")
                })
            });
            let short_rows: usize = cols
                .iter()
                .flat_map(|c| &c.rows)
                .filter(|r| !is_toc_page_furniture(r) && r.joined_text().chars().count() <= 130)
                .count();
            let total_non_furniture: usize = cols
                .iter()
                .flat_map(|c| &c.rows)
                .filter(|r| !is_toc_page_furniture(r))
                .count()
                .max(1);
            let numbered_entries: usize = cols
                .iter()
                .flat_map(|c| &c.rows)
                .filter(|r| {
                    !is_toc_page_furniture(r)
                        && r.joined_text().chars().count() <= 140
                        && starts_with_section_marker(&r.joined_text())
                })
                .count();
            let is_continuation = dot_leader_rows >= 3
                || (page_numbered_rows >= 4 && short_rows * 2 >= total_non_furniture)
                || (has_running_contents_header && page_numbered_rows >= 2)
                || (seed_is_syllabus && offset <= 4 && numbered_entries >= 4);
            if is_continuation {
                toc_pages.insert(page);
            } else {
                break;
            }
        }
    }

    // Compute per-page (and per-column for two-column pages) TOC region bounds.
    let mut regions = BTreeMap::new();
    let mut sorted_pages: Vec<u32> = toc_pages.into_iter().collect();
    sorted_pages.sort_unstable();

    for page in sorted_pages {
        let Some(cols) = page_columns.get(&page) else {
            continue;
        };
        let page_width = cols
            .first()
            .and_then(|c| c.rows.first())
            .map(|r| r.page_width)
            .unwrap_or(612.0);
        let page_height = cols
            .first()
            .and_then(|c| c.rows.first())
            .map(|r| r.page_height)
            .unwrap_or(792.0);

        // On a two-column page, check if ONLY ONE column holds the TOC (e.g. iOlius p. 1 & p. 2).
        let active_cols: Vec<&ColumnInfo<'_>> = if cols.len() > 1 {
            let toc_cols: Vec<&ColumnInfo<'_>> = cols
                .iter()
                .filter(|c| {
                    c.explicit_title_top.is_some()
                        || c.dot_leader_rows >= 3
                        || c.page_numbered_rows >= 4
                })
                .collect();
            if !toc_cols.is_empty() {
                toc_cols
            } else {
                cols.iter().collect()
            }
        } else {
            cols.iter().collect()
        };

        let is_single_column_subset = cols.len() > 1 && active_cols.len() < cols.len();
        let region_x0 = if is_single_column_subset {
            active_cols
                .iter()
                .map(|c| c.x0)
                .fold(f64::INFINITY, f64::min)
        } else {
            0.0
        };
        let region_x1 = if is_single_column_subset {
            active_cols
                .iter()
                .map(|c| c.x1)
                .fold(f64::NEG_INFINITY, f64::max)
        } else {
            page_width
        };

        let title_top = active_cols
            .iter()
            .filter_map(|c| c.explicit_title_top)
            .fold(None, |acc: Option<f64>, v| {
                Some(acc.map_or(v, |a| a.min(v)))
            });
        let dot_leader_rows: usize = active_cols.iter().map(|c| c.dot_leader_rows).sum();
        let page_numbered_rows: usize = active_cols.iter().map(|c| c.page_numbered_rows).sum();
        let last_entry_bottom = active_cols
            .iter()
            .filter_map(|c| c.last_entry_bottom)
            .fold(None, |acc: Option<f64>, v| {
                Some(acc.map_or(v, |a| a.max(v)))
            });

        let region_top = match title_top {
            Some(t) if t > page_height * 0.25 => (t - 4.0).max(0.0),
            _ => 0.0,
        };

        let mut region_bottom = page_height;
        let mut full_page = !is_single_column_subset && region_top == 0.0;

        if let Some(last_bottom) = last_entry_bottom {
            let below_rows: Vec<&VisualRow<'_>> = active_cols
                .iter()
                .flat_map(|c| &c.rows)
                .filter(|r| {
                    r.top > last_bottom + 10.0
                        && r.bottom < page_height * 0.90
                        && !is_toc_page_furniture(r)
                })
                .collect();
            // Require genuine body prose/heading lines below (not inline TOC sub-entries
            // like `Homotopy Invariance 110. Exact Sequences 113.` that end in a page number + `.`).
            let non_toc_below = below_rows
                .iter()
                .filter(|r| {
                    let t = r.joined_text();
                    let ends_with_page_period = t
                        .trim_end_matches('.')
                        .rsplit_once(char::is_whitespace)
                        .is_some_and(|(_, tok)| parse_arabic_page(tok).is_some());
                    !has_toc_dot_leader(&t)
                        && parse_row_with_page(r, region_x0, region_x1).is_none()
                        && !ends_with_page_period
                })
                .count();
            let gap_after_toc = below_rows
                .first()
                .map(|r| r.top - last_bottom)
                .unwrap_or(0.0);
            if non_toc_below >= 4
                && gap_after_toc >= 14.0
                && (dot_leader_rows >= 2 || page_numbered_rows >= 2 || title_top.is_some())
            {
                region_bottom = (last_bottom + 8.0).min(page_height);
                full_page = false;
            }
        }

        regions.insert(
            page,
            TocPageRegion {
                page,
                x0: region_x0,
                x1: region_x1,
                top: region_top,
                bottom: region_bottom,
                full_page,
                has_explicit_title: title_top.is_some(),
            },
        );
    }

    regions
}

/// Extract parsed TOC entries (with line rectangles) from all detected TOC regions.
pub fn extract_toc_entries(
    lines: &[RawLine],
    regions: &BTreeMap<u32, TocPageRegion>,
) -> Vec<ParsedTocEntry> {
    let mut by_page: BTreeMap<u32, Vec<&RawLine>> = BTreeMap::new();
    for line in lines {
        if let Some(region) = regions.get(&line.page)
            && region.contains_line(line)
        {
            by_page.entry(line.page).or_default().push(line);
        }
    }

    let mut entries = Vec::new();
    for (&page, plines) in &by_page {
        let region = &regions[&page];
        let page_width = plines.first().map(|l| l.page_width).unwrap_or(612.0);
        let spans_full_width = region.full_page || (region.x1 - region.x0) >= page_width * 0.85;
        let cols = if spans_full_width {
            split_page_columns(plines)
        } else {
            vec![(region.x0, region.x1, plines.clone())]
        };
        for (col_x0, col_x1, clines) in cols {
            let rows = group_into_visual_rows(&clines);
            let content_rows: Vec<&VisualRow<'_>> =
                rows.iter().filter(|r| !is_toc_page_furniture(r)).collect();

            let mut i = 0;
            while i < content_rows.len() {
                let row = content_rows[i];
                if let Some((title, raw_page, num, is_roman)) =
                    parse_row_with_page(row, col_x0, col_x1)
                {
                    entries.push(ParsedTocEntry {
                        page,
                        title,
                        printed_page: Some(raw_page),
                        printed_page_num: Some(num),
                        printed_page_is_roman: is_roman,
                        rects: vec![row.rect()],
                        page_width: row.page_width,
                        page_height: row.page_height,
                    });
                    i += 1;
                    continue;
                }

                // Check if this row is the first line of a wrapped 2- or 3-line TOC entry
                // whose final line carries the page number.
                let first_text = row.joined_text();
                if has_enough_title_letters(&first_text) && i + 1 < content_rows.len() {
                    let mut wrapped_rows = vec![row];
                    let mut found_end: Option<(String, String, u32, bool)> = None;
                    for lookahead in 1..=2 {
                        if i + lookahead >= content_rows.len() {
                            break;
                        }
                        let prev = content_rows[i + lookahead - 1];
                        let next = content_rows[i + lookahead];
                        let line_h = (prev.bottom - prev.top)
                            .max(next.bottom - next.top)
                            .max(8.0);
                        let v_gap = next.top - prev.bottom;
                        if v_gap > line_h * 1.35 || v_gap < -2.0 {
                            break;
                        }
                        if let Some((tail_title, raw_page, num, is_roman)) =
                            parse_row_with_page(next, col_x0, col_x1)
                        {
                            let next_starts_new_section = starts_with_section_marker(&tail_title);
                            let is_indented_or_continuation = next.x0 >= row.x0 - 4.0
                                && !first_text.trim().ends_with(['.', '?', '!']);
                            if !next_starts_new_section && is_indented_or_continuation {
                                wrapped_rows.push(next);
                                found_end = Some((tail_title, raw_page, num, is_roman));
                                break;
                            } else {
                                break;
                            }
                        } else if next.x0 >= row.x0 - 2.0
                            && !starts_with_section_marker(&next.joined_text())
                        {
                            wrapped_rows.push(next);
                        } else {
                            break;
                        }
                    }

                    if let Some((tail_title, raw_page, num, is_roman)) = found_end {
                        let mut combined_parts: Vec<String> = wrapped_rows
                            [..wrapped_rows.len() - 1]
                            .iter()
                            .map(|r| clean_toc_title(&r.joined_text()))
                            .collect();
                        combined_parts.push(tail_title);
                        let combined_title = combined_parts
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ");
                        let rects = wrapped_rows.iter().map(|r| r.rect()).collect();
                        entries.push(ParsedTocEntry {
                            page,
                            title: combined_title,
                            printed_page: Some(raw_page),
                            printed_page_num: Some(num),
                            printed_page_is_roman: is_roman,
                            rects,
                            page_width: row.page_width,
                            page_height: row.page_height,
                        });
                        i += wrapped_rows.len();
                        continue;
                    }
                }

                // Keep short, section-like page-numberless TOC lines (e.g., `Part I ...`
                // or `1. The Classical State` in syllabus-style TOCs) so they can still
                // match via exact unique body heading title.
                let cleaned = clean_toc_title(&first_text);
                let lower_cleaned = cleaned.to_ascii_lowercase();
                let is_placeholder = lower_cleaned.contains("[abrogated")
                    || lower_cleaned.contains("[reserved")
                    || lower_cleaned.contains("[omitted");
                let word_count = cleaned.split_whitespace().count();
                if has_enough_title_letters(&cleaned)
                    && !is_placeholder
                    && word_count <= 14
                    && !cleaned.ends_with('.')
                    && (starts_with_section_marker(&cleaned)
                        || lower_cleaned.starts_with("part ")
                        || lower_cleaned.starts_with("chapter ")
                        || lower_cleaned.starts_with("appendix "))
                {
                    entries.push(ParsedTocEntry {
                        page,
                        title: cleaned,
                        printed_page: None,
                        printed_page_num: None,
                        printed_page_is_roman: false,
                        rects: vec![row.rect()],
                        page_width: row.page_width,
                        page_height: row.page_height,
                    });
                }
                i += 1;
            }
        }
    }

    entries
}

fn starts_with_section_marker(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.starts_with('§') {
        return true;
    }
    let Some(first) = trimmed.split_whitespace().next() else {
        return false;
    };
    let lower = first.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "chapter" | "section" | "part" | "appendix" | "article" | "rule"
    ) {
        return true;
    }
    let stripped = first.trim_end_matches('.');
    !stripped.is_empty()
        && stripped.chars().all(|c| c.is_ascii_digit() || c == '.')
        && stripped.chars().any(|c| c.is_ascii_digit())
}

fn normalize_alnum(value: &str) -> String {
    value
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn strip_leading_marker(text: &str) -> String {
    let mut s = text.trim();
    if let Some(rest) = s.strip_prefix('§') {
        s = rest.trim_start();
    }
    // Strip keyword prefix (`Chapter`, `Section`, `Part`, `Appendix`, `Article`, `Rule`).
    let mut stripped_keyword = false;
    if let Some(first) = s.split_whitespace().next()
        && matches!(
            first.to_ascii_lowercase().as_str(),
            "chapter" | "section" | "part" | "appendix" | "article" | "rule"
        )
    {
        s = s[first.len()..].trim_start();
        stripped_keyword = true;
    }
    // Strip numeric / decimal / Roman / single-letter section marker (including split `3 . 6 . 2`).
    let mut tokens = s.split_whitespace().peekable();
    let mut consumed = 0usize;
    while let Some(&tok) = tokens.peek() {
        let stripped = tok.trim_end_matches(['.', ':', '-', '–', '—']);
        let is_num =
            !stripped.is_empty() && stripped.chars().all(|c| c.is_ascii_digit() || c == '.');
        let is_alpha_num = stripped.len() >= 2
            && stripped
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
            && stripped.contains('.')
            && stripped
                .chars()
                .skip(1)
                .all(|c| c.is_ascii_digit() || c == '.');
        let is_roman = parse_roman_page(stripped).is_some()
            && consumed == 0
            && (tok.ends_with(['.', ':']) || stripped_keyword);
        let is_single_upper = stripped.len() == 1
            && stripped.chars().all(|c| c.is_ascii_uppercase())
            && consumed == 0;
        let is_dot = tok == ".";
        if is_num || is_alpha_num || is_roman || is_single_upper || (is_dot && consumed > 0) {
            consumed += 1;
            tokens.next();
        } else {
            break;
        }
    }
    if consumed > 0 {
        let remainder: Vec<&str> = tokens.collect();
        if !remainder.is_empty() {
            return remainder.join(" ");
        }
    }
    s.to_owned()
}

fn title_match_score(toc_title: &str, heading_text: &str) -> f64 {
    let a_full = normalize_alnum(toc_title);
    let b_full = normalize_alnum(heading_text);
    if a_full.len() < 3 || b_full.len() < 3 {
        return 0.0;
    }
    if a_full == b_full {
        return 1.0;
    }
    let a_core = normalize_alnum(&strip_leading_marker(toc_title));
    let b_core = normalize_alnum(&strip_leading_marker(heading_text));
    if a_core.len() >= 4 && a_core == b_core {
        return 0.94;
    }
    // Check clean substring containment (e.g., heading has composed chapter prefix).
    let (short, long) = if a_core.len() <= b_core.len() {
        (&a_core, &b_core)
    } else {
        (&b_core, &a_core)
    };
    if short.len() >= 8 && long.contains(short.as_str()) {
        let ratio = short.len() as f64 / long.len().max(1) as f64;
        if ratio >= 0.65 {
            return 0.84 + 0.08 * ratio;
        }
    }
    // Token Jaccard on words >= 3 characters.
    let tokens = |s: &str| -> HashSet<String> {
        strip_leading_marker(s)
            .split(|c: char| !c.is_alphanumeric())
            .map(|w| w.to_ascii_lowercase())
            .filter(|w| w.len() >= 3)
            .collect()
    };
    let ta = tokens(toc_title);
    let tb = tokens(heading_text);
    if ta.len() >= 2 && tb.len() >= 2 {
        let intersection = ta.intersection(&tb).count();
        let union = ta.union(&tb).count();
        if intersection >= 2 && union > 0 {
            let jaccard = intersection as f64 / union as f64;
            if jaccard >= 0.68 {
                return 0.72 + 0.16 * jaccard;
            }
        }
    }
    0.0
}

fn learn_mode_offset(votes: &[i64], min_votes: usize) -> Option<i64> {
    if votes.is_empty() {
        return None;
    }
    let mut counts: HashMap<i64, usize> = HashMap::new();
    for &v in votes {
        *counts.entry(v).or_insert(0) += 1;
    }
    let (&best_offset, &best_count) = counts
        .iter()
        .max_by(|(off_a, cnt_a), (off_b, cnt_b)| cnt_a.cmp(cnt_b).then_with(|| off_b.cmp(off_a)))?;
    (best_count >= min_votes).then_some(best_offset)
}

/// Infer printed-to-physical page offsets from consecutive printed page numbers
/// (folios) appearing in the top or bottom margins of non-TOC pages.
/// Requires consistent consecutive-page agreement (`p` and `p+1` showing `n` and `n+1`)
/// to avoid mistaking stray numbers for page folios.
fn learn_folio_offsets(
    lines: &[RawLine],
    toc_regions: &BTreeMap<u32, TocPageRegion>,
) -> (Option<i64>, Option<i64>) {
    let mut arabic_by_offset: HashMap<i64, HashSet<u32>> = HashMap::new();
    let mut roman_by_offset: HashMap<i64, HashSet<u32>> = HashMap::new();

    for line in lines {
        if toc_regions.get(&line.page).is_some_and(|r| r.full_page) {
            continue;
        }
        let h = line.page_height.max(1.0);
        let w = line.page_width.max(1.0);
        let at_edge = line.top <= h * 0.11 || line.bottom >= h * 0.89;
        if !at_edge {
            continue;
        }
        let trimmed = line.text.trim();
        if trimmed.is_empty() || trimmed.len() > 50 {
            continue;
        }
        if let Some(num) = parse_arabic_page(trimmed) {
            arabic_by_offset
                .entry(line.page as i64 - num as i64)
                .or_default()
                .insert(line.page);
        } else if let Some(num) = parse_roman_page(trimmed) {
            roman_by_offset
                .entry(line.page as i64 - num as i64)
                .or_default()
                .insert(line.page);
        } else if line.top <= h * 0.08 {
            // Short top running header with corner page number, e.g. `HISTORICAL OVERVIEW 5`.
            if line.x1 >= w * 0.85
                && let Some((_, tail)) = trimmed.rsplit_once(char::is_whitespace)
                && let Some(num) = parse_arabic_page(tail)
            {
                arabic_by_offset
                    .entry(line.page as i64 - num as i64)
                    .or_default()
                    .insert(line.page);
            }
            if line.x0 <= w * 0.15
                && let Some((head, _)) = trimmed.split_once(char::is_whitespace)
                && let Some(num) = parse_arabic_page(head)
            {
                arabic_by_offset
                    .entry(line.page as i64 - num as i64)
                    .or_default()
                    .insert(line.page);
            }
        }
    }

    let pick_verified = |map: HashMap<i64, HashSet<u32>>, min_pages: usize| -> Option<i64> {
        map.into_iter()
            .filter_map(|(offset, pages)| {
                if pages.len() < min_pages {
                    return None;
                }
                let has_adjacent = pages.iter().any(|&p| pages.contains(&(p + 1)));
                has_adjacent.then_some((offset, pages.len()))
            })
            .max_by(|a, b| a.1.cmp(&b.1).then_with(|| b.0.cmp(&a.0)))
            .map(|(offset, _)| offset)
    };

    (
        pick_verified(arabic_by_offset, 3),
        pick_verified(roman_by_offset, 2),
    )
}

/// Search the extracted `RawLine`s on a verified `target_page` for a high-similarity
/// match to `toc_title` so we can recover an exact vertical scroll offset (`top`) even
/// when heading inference did not emit a candidate on that page (e.g., uniform-font OCR
/// textbooks or unnumbered front-matter headings).
fn match_raw_line_on_page(toc_title: &str, page_lines: &[&RawLine]) -> Option<(f64, f64, String)> {
    let entry_has_marker = starts_with_section_marker(toc_title);
    let mut best: Option<(f64, f64, f64, String)> = None; // (rank_score, top, page_height, text)

    for (_, _, col_lines) in split_page_columns(page_lines) {
        let rows = group_into_visual_rows(&col_lines);
        for (idx, row) in rows.iter().enumerate() {
            let single_text = row.joined_text();
            let single_trimmed = single_text.trim();
            if single_trimmed.is_empty() {
                continue;
            }
            let h = row.page_height.max(1.0);
            let in_top_header_zone = row.top <= h * 0.085;
            let row_h = (row.bottom - row.top).max(8.0);

            let mut candidate_score = title_match_score(toc_title, single_trimmed);
            let mut candidate_text = single_trimmed.to_owned();

            // Also check a wrapped 2-row heading starting at `row` within the same column.
            if let Some(next) = rows.get(idx + 1) {
                let next_text = next.joined_text();
                let next_trimmed = next_text.trim();
                let next_h = (next.bottom - next.top).max(8.0);
                if !next_trimmed.is_empty()
                    && next.top >= row.top
                    && next.top - row.bottom <= row_h.max(next_h) * 1.6
                {
                    let combined = format!("{single_trimmed} {next_trimmed}");
                    let combined_score = title_match_score(toc_title, &combined);
                    if combined_score > candidate_score + 0.02 {
                        candidate_score = combined_score;
                        candidate_text = combined;
                    }
                }
            }

            if candidate_score < 0.80 {
                continue;
            }
            // Reject top-margin running headers that omit the section marker (e.g. running
            // header `Momentum` at top of page vs actual heading `§7. Momentum` mid-page).
            if in_top_header_zone
                && entry_has_marker
                && !starts_with_section_marker(&candidate_text)
                && candidate_score < 0.99
            {
                continue;
            }
            let rank_score = if in_top_header_zone {
                candidate_score - 0.15
            } else {
                candidate_score
            };
            let is_better = best
                .as_ref()
                .is_none_or(|(best_rank, _, _, _)| rank_score > *best_rank);
            if is_better {
                best = Some((rank_score, row.top, row.page_height, candidate_text));
            }
        }
    }

    best.map(|(_, top, page_height, text)| (top, page_height, text))
}

/// Plan clickable TOC link destinations by combining `/PageLabels`, inferred
/// body headings, and learned printed-to-physical page offsets.
pub fn plan_toc_links(
    lines: &[RawLine],
    candidates: &[Candidate],
    page_labels: &BTreeMap<u32, String>,
    page_count: u32,
) -> TocLinkPlan {
    let regions = detect_toc_regions(lines);
    let entries = extract_toc_entries(lines, &regions);
    let body_candidates: Vec<&Candidate> =
        candidates.iter().filter(|c| c.role != "contents").collect();

    // Index non-TOC raw lines by page in visual top-to-bottom order so offset/page-label
    // resolutions can still recover exact mid-page `target_top` destinations.
    let mut lines_by_page: HashMap<u32, Vec<&RawLine>> = HashMap::new();
    for line in lines {
        if regions
            .get(&line.page)
            .is_some_and(|region| region.contains_line(line))
        {
            continue;
        }
        lines_by_page.entry(line.page).or_default().push(line);
    }
    for page_lines in lines_by_page.values_mut() {
        page_lines.sort_by(|a, b| a.top.total_cmp(&b.top).then_with(|| a.x0.total_cmp(&b.x0)));
    }

    // Build reverse lookup from displayed PDF page label -> physical page.
    let mut exact_label_map: HashMap<String, u32> = HashMap::new();
    let mut lower_label_map: HashMap<String, u32> = HashMap::new();
    for (&phys_page, label) in page_labels {
        let trimmed = label.trim();
        if !trimmed.is_empty() {
            exact_label_map
                .entry(trimmed.to_owned())
                .or_insert(phys_page);
            lower_label_map
                .entry(trimmed.to_ascii_lowercase())
                .or_insert(phys_page);
        }
    }

    // Learn Arabic and Roman physical-to-printed offsets from high-confidence matches.
    let mut arabic_votes = Vec::new();
    let mut roman_votes = Vec::new();
    let mut roman_scored_votes: Vec<(i64, f64)> = Vec::new();
    let arabic_entry_count = entries
        .iter()
        .filter(|e| e.printed_page_num.is_some() && !e.printed_page_is_roman)
        .count();
    let roman_entry_count = entries
        .iter()
        .filter(|e| e.printed_page_num.is_some() && e.printed_page_is_roman)
        .count();

    for entry in &entries {
        let Some(printed_num) = entry.printed_page_num else {
            continue;
        };
        let best = body_candidates
            .iter()
            .filter(|c| {
                c.page > entry.page
                    || (c.page == entry.page
                        && regions.get(&entry.page).is_some_and(|r| !r.full_page))
            })
            .map(|c| (*c, title_match_score(&entry.title, &c.text)))
            .filter(|(_, score)| *score >= 0.85)
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((cand, score)) = best {
            let offset = cand.page as i64 - printed_num as i64;
            if entry.printed_page_is_roman {
                roman_votes.push(offset);
                roman_scored_votes.push((offset, score));
            } else {
                arabic_votes.push(offset);
            }
        }
    }

    let heading_arabic_offset =
        learn_mode_offset(&arabic_votes, if arabic_entry_count <= 4 { 1 } else { 2 });
    let mut heading_roman_offset =
        learn_mode_offset(&roman_votes, if roman_entry_count <= 3 { 1 } else { 2 });
    let (folio_arabic_offset, folio_roman_offset) = learn_folio_offsets(lines, &regions);
    let (arabic_offset, arabic_from_folio) = match heading_arabic_offset {
        Some(off) => (Some(off), false),
        None => (folio_arabic_offset, folio_arabic_offset.is_some()),
    };
    // If Roman margin folios are absent and only one Roman entry matched a body heading
    // with an exact/near-exact title (`score >= 0.94`), accept that unanimous offset when
    // every Roman TOC entry maps cleanly into valid front-matter pages before Arabic page 1.
    if heading_roman_offset.is_none()
        && folio_roman_offset.is_none()
        && roman_scored_votes.len() == 1
        && roman_scored_votes[0].1 >= 0.94
    {
        let candidate_off = roman_scored_votes[0].0;
        let all_valid_front_matter = entries
            .iter()
            .filter(|e| e.printed_page_is_roman)
            .filter_map(|e| e.printed_page_num)
            .all(|n| {
                let target = n as i64 + candidate_off;
                target >= 1
                    && target <= page_count as i64
                    && arabic_offset.is_none_or(|a_off| target < a_off + 1)
            });
        if all_valid_front_matter {
            heading_roman_offset = Some(candidate_off);
        }
    }
    let (roman_offset, roman_from_folio) = match heading_roman_offset {
        Some(off) => (Some(off), false),
        None => (folio_roman_offset, folio_roman_offset.is_some()),
    };

    // Guard against broken/misaligned PDF `/PageLabels` (e.g. publisher PDFs that label
    // physical page 2 as `"1"` despite front matter before the main body). When we have a
    // verified content-derived offset from body headings or page folios, only trust
    // `/PageLabels` for that numbering system if it agrees with the verified offset.
    let label_lookup = |raw_label: &str| -> Option<u32> {
        exact_label_map
            .get(raw_label)
            .or_else(|| lower_label_map.get(&raw_label.to_ascii_lowercase()))
            .copied()
            .filter(|&p| p >= 1 && p <= page_count)
    };
    let page_labels_trustworthy = |is_roman: bool, verified_offset: Option<i64>| -> bool {
        let Some(off) = verified_offset else {
            return true;
        };
        let mut agree = 0usize;
        let mut disagree = 0usize;
        for entry in &entries {
            if entry.printed_page_is_roman != is_roman {
                continue;
            }
            let (Some(raw_label), Some(num)) = (&entry.printed_page, entry.printed_page_num) else {
                continue;
            };
            let Some(label_page) = label_lookup(raw_label) else {
                continue;
            };
            let expected = num as i64 + off;
            if (label_page as i64 - expected).abs() <= 1 {
                agree += 1;
            } else {
                disagree += 1;
            }
        }
        disagree == 0 || agree >= disagree
    };
    let arabic_labels_valid = page_labels_trustworthy(false, arabic_offset);
    let roman_labels_valid = page_labels_trustworthy(true, roman_offset);

    let mut resolved = Vec::new();
    let mut unresolved = Vec::new();

    for entry in &entries {
        // Step 1: Determine expected physical page from /PageLabels or learned offset.
        let mut expected_page: Option<(u32, &'static str)> = None;
        let use_page_labels = match (
            entry.printed_page_num.is_some(),
            entry.printed_page_is_roman,
        ) {
            (true, false) => arabic_labels_valid,
            (true, true) => roman_labels_valid,
            (false, _) => true,
        };
        if use_page_labels
            && let Some(raw_label) = &entry.printed_page
            && let Some(p) = label_lookup(raw_label)
        {
            expected_page = Some((p, "page_label"));
        }
        if expected_page.is_none()
            && let Some(num) = entry.printed_page_num
        {
            let (offset, source) = if entry.printed_page_is_roman {
                (
                    roman_offset,
                    if roman_from_folio {
                        "folio_offset"
                    } else {
                        "learned_offset"
                    },
                )
            } else {
                (
                    arabic_offset,
                    if arabic_from_folio {
                        "folio_offset"
                    } else {
                        "learned_offset"
                    },
                )
            };
            if let Some(off) = offset {
                let target = num as i64 + off;
                if target >= 1 && target <= page_count as i64 {
                    expected_page = Some((target as u32, source));
                } else {
                    unresolved.push(UnresolvedTocEntry {
                        source_page: entry.page,
                        title: entry.title.clone(),
                        printed_page: entry.printed_page.clone(),
                        reason: format!("mapped target page {target} is outside 1..={page_count}"),
                    });
                    continue;
                }
            }
        }

        // Step 2: Try to resolve to an exact inferred body heading.
        if let Some((exp_page, map_source)) = expected_page {
            let best_heading = body_candidates
                .iter()
                .filter(|c| {
                    c.page == exp_page
                        || (c.page.abs_diff(exp_page) == 1
                            && title_match_score(&entry.title, &c.text) >= 0.92)
                })
                .map(|c| (*c, title_match_score(&entry.title, &c.text)))
                .filter(|(_, score)| *score >= 0.75)
                .max_by(|a, b| a.1.total_cmp(&b.1));

            if let Some((cand, score)) = best_heading {
                let top = cand.extra.get("top").and_then(|v| v.as_f64());
                let page_h = cand.extra.get("page_height").and_then(|v| v.as_f64());
                resolved.push(ResolvedTocLink {
                    source_page: entry.page,
                    title: entry.title.clone(),
                    printed_page: entry.printed_page.clone(),
                    target_page: cand.page,
                    target_top: top,
                    target_page_height: page_h,
                    matched_heading: Some(cand.text.clone()),
                    resolution: "heading_match".into(),
                    confidence: (0.85 + 0.14 * score).min(0.99),
                    already_linked: false,
                    rects: entry.rects.clone(),
                    page_width: entry.page_width,
                    page_height: entry.page_height,
                });
            } else {
                // Guard against self-linking onto a full TOC page.
                let is_self_full_toc =
                    exp_page == entry.page && regions.get(&entry.page).is_some_and(|r| r.full_page);
                if is_self_full_toc {
                    unresolved.push(UnresolvedTocEntry {
                        source_page: entry.page,
                        title: entry.title.clone(),
                        printed_page: entry.printed_page.clone(),
                        reason: "resolved target points to the TOC page itself".into(),
                    });
                } else {
                    let (target_top, target_page_height, matched_heading) = lines_by_page
                        .get(&exp_page)
                        .and_then(|plines| match_raw_line_on_page(&entry.title, plines))
                        .map(|(top, page_h, text)| (Some(top), Some(page_h), Some(text)))
                        .unwrap_or((None, None, None));
                    resolved.push(ResolvedTocLink {
                        source_page: entry.page,
                        title: entry.title.clone(),
                        printed_page: entry.printed_page.clone(),
                        target_page: exp_page,
                        target_top,
                        target_page_height,
                        matched_heading,
                        resolution: map_source.into(),
                        confidence: if map_source == "page_label" {
                            0.94
                        } else if target_top.is_some() {
                            0.92
                        } else {
                            0.86
                        },
                        already_linked: false,
                        rects: entry.rects.clone(),
                        page_width: entry.page_width,
                        page_height: entry.page_height,
                    });
                }
            }
        } else {
            // No verified page map: allow unique high-confidence heading match only.
            let mut matches: Vec<(&Candidate, f64)> = body_candidates
                .iter()
                .filter(|c| {
                    c.page != entry.page || regions.get(&entry.page).is_some_and(|r| !r.full_page)
                })
                .map(|c| (*c, title_match_score(&entry.title, &c.text)))
                .filter(|(_, score)| *score >= 0.90)
                .collect();
            matches.sort_by(|a, b| b.1.total_cmp(&a.1));
            let is_unique =
                matches.len() == 1 || (matches.len() >= 2 && matches[0].1 - matches[1].1 >= 0.08);
            if let Some((cand, score)) = matches.first().filter(|_| is_unique) {
                let top = cand.extra.get("top").and_then(|v| v.as_f64());
                let page_h = cand.extra.get("page_height").and_then(|v| v.as_f64());
                resolved.push(ResolvedTocLink {
                    source_page: entry.page,
                    title: entry.title.clone(),
                    printed_page: entry.printed_page.clone(),
                    target_page: cand.page,
                    target_top: top,
                    target_page_height: page_h,
                    matched_heading: Some(cand.text.clone()),
                    resolution: "title_match".into(),
                    confidence: (*score * 0.92).min(0.95),
                    already_linked: false,
                    rects: entry.rects.clone(),
                    page_width: entry.page_width,
                    page_height: entry.page_height,
                });
            } else {
                unresolved.push(UnresolvedTocEntry {
                    source_page: entry.page,
                    title: entry.title.clone(),
                    printed_page: entry.printed_page.clone(),
                    reason: if matches.len() >= 2 {
                        "ambiguous heading match without verified page offset".into()
                    } else {
                        "no verified page map or unique heading match".into()
                    },
                });
            }
        }
    }

    TocLinkPlan {
        schema_version: "autotoc-toc-links-v1",
        toc_pages: regions.into_values().collect(),
        arabic_page_offset: arabic_offset,
        roman_page_offset: roman_offset,
        parsed_count: entries.len(),
        existing_links_count: 0,
        resolved,
        unresolved,
    }
}

fn resolve_object<'a>(document: &'a Document, object: &'a Object) -> Option<&'a Object> {
    match object {
        Object::Reference(id) => document.get_object(*id).ok(),
        other => Some(other),
    }
}

fn object_as_f64(object: &Object) -> Option<f64> {
    match object {
        Object::Real(v) => Some(*v as f64),
        Object::Integer(v) => Some(*v as f64),
        _ => None,
    }
}

fn read_inherited_box(document: &Document, page_id: ObjectId, key: &[u8]) -> Option<[f64; 4]> {
    let mut current = Some(page_id);
    let mut depth = 0;
    while let Some(id) = current {
        if depth > 16 {
            break;
        }
        depth += 1;
        let Ok(dict) = document.get_dictionary(id) else {
            break;
        };
        if let Ok(obj) = dict.get(key)
            && let Some(arr) = resolve_object(document, obj).and_then(|o| o.as_array().ok())
            && arr.len() == 4
        {
            let vals: Vec<f64> = arr
                .iter()
                .filter_map(|item| resolve_object(document, item).and_then(object_as_f64))
                .collect();
            if vals.len() == 4 {
                let x0 = vals[0].min(vals[2]);
                let y0 = vals[1].min(vals[3]);
                let x1 = vals[0].max(vals[2]);
                let y1 = vals[1].max(vals[3]);
                return Some([x0, y0, x1, y1]);
            }
        }
        current = dict.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
    }
    None
}

/// Intersect an optional `/CropBox` with a `/MediaBox` per ISO 32000-1 §14.11.2.1.
pub fn intersect_crop_and_media(crop: Option<[f64; 4]>, media: [f64; 4]) -> [f64; 4] {
    if let Some(c) = crop {
        let x0 = c[0].max(media[0]);
        let y0 = c[1].max(media[1]);
        let x1 = c[2].min(media[2]);
        let y1 = c[3].min(media[3]);
        if x1 > x0 && y1 > y0 {
            return [x0, y0, x1, y1];
        }
    }
    media
}

/// Read a page's visible box (`/CropBox` intersected with `/MediaBox`, walking `/Parent`).
pub fn page_visible_box(document: &Document, page_id: ObjectId) -> [f64; 4] {
    let media =
        read_inherited_box(document, page_id, b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
    let crop = read_inherited_box(document, page_id, b"CropBox");
    intersect_crop_and_media(crop, media)
}

/// Choose the PDF user-space basis box matching an extracted link's `(page_width, page_height)`.
/// PDFium extraction uses the visible box (`CropBox ∩ MediaBox`), while Poppler `pdftohtml`
/// emits coordinates relative to `/MediaBox` even when `/CropBox` differs.
fn basis_box_for_link(
    document: &Document,
    page_id: ObjectId,
    rotation: i64,
    link_page_width: f64,
    link_page_height: f64,
) -> [f64; 4] {
    let visible = page_visible_box(document, page_id);
    let visual_dims = |b: [f64; 4]| -> (f64, f64) {
        let w = (b[2] - b[0]).abs();
        let h = (b[3] - b[1]).abs();
        if matches!(rotation, 90 | 270) {
            (h, w)
        } else {
            (w, h)
        }
    };
    let (vw, vh) = visual_dims(visible);
    if (vw - link_page_width).abs() <= 2.0 && (vh - link_page_height).abs() <= 2.0 {
        return visible;
    }
    if let Some(media) = read_inherited_box(document, page_id, b"MediaBox") {
        let (mw, mh) = visual_dims(media);
        if (mw - link_page_width).abs() <= 2.0 && (mh - link_page_height).abs() <= 2.0 {
            return media;
        }
    }
    visible
}

pub fn page_rotation(document: &Document, page_id: ObjectId) -> i64 {
    let mut current = Some(page_id);
    let mut depth = 0;
    while let Some(id) = current {
        if depth > 16 {
            break;
        }
        depth += 1;
        let Ok(dict) = document.get_dictionary(id) else {
            break;
        };
        if let Ok(obj) = dict.get(b"Rotate")
            && let Some(rot) = resolve_object(document, obj).and_then(|o| o.as_i64().ok())
        {
            return rot.rem_euclid(360);
        }
        current = dict.get(b"Parent").ok().and_then(|o| o.as_reference().ok());
    }
    0
}

/// Convert a PDF user-space rectangle `[ux0, uy0, ux1, uy1]` into canonical top-down
/// visual coordinates `(vx0, vtop, vx1, vbot)` relative to `page_box` and `rotation`.
/// Exact inverse of [`visual_rect_to_pdf_rect`] (with `padding = 0.0`).
pub fn pdf_rect_to_visual(
    rect: [f64; 4],
    page_box: [f64; 4],
    rotation: i64,
) -> (f64, f64, f64, f64) {
    let [llx, lly, urx, ury] = page_box;
    let ux0 = rect[0].min(rect[2]);
    let uy0 = rect[1].min(rect[3]);
    let ux1 = rect[0].max(rect[2]);
    let uy1 = rect[1].max(rect[3]);
    let (vx0, vtop, vx1, vbot) = match rotation.rem_euclid(360) {
        90 => (uy0 - lly, ux0 - llx, uy1 - lly, ux1 - llx),
        180 => (urx - ux1, uy0 - lly, urx - ux0, uy1 - lly),
        270 => (ury - uy1, urx - ux1, ury - uy0, urx - ux0),
        _ => (ux0 - llx, ury - uy1, ux1 - llx, ury - uy0),
    };
    (vx0.min(vx1), vtop.min(vbot), vx0.max(vx1), vtop.max(vbot))
}

/// Convert a top-down visual rectangle `(x0, top, x1, bottom)` into PDF user-space
/// `/Rect [llx, lly, urx, ury]` respecting `/CropBox`, `/MediaBox`, and `/Rotate`.
pub fn visual_rect_to_pdf_rect(
    rect: &VisualRect,
    page_box: [f64; 4],
    rotation: i64,
    padding: f64,
) -> [f64; 4] {
    let [llx, lly, urx, ury] = page_box;
    let vx0 = rect.x0 - padding;
    let vx1 = rect.x1 + padding;
    let vtop = rect.top - padding;
    let vbot = rect.bottom + padding;

    let (px0, py0, px1, py1) = match rotation.rem_euclid(360) {
        90 => (llx + vtop, lly + vx0, llx + vbot, lly + vx1),
        180 => (urx - vx1, lly + vtop, urx - vx0, lly + vbot),
        270 => (urx - vbot, ury - vx1, urx - vtop, ury - vx0),
        _ => (llx + vx0, ury - vbot, llx + vx1, ury - vtop),
    };

    let rx0 = px0.min(px1).clamp(llx, urx);
    let ry0 = py0.min(py1).clamp(lly, ury);
    let rx1 = px0.max(px1).clamp(llx, urx);
    let ry1 = py0.max(py1).clamp(lly, ury);
    [rx0, ry0, rx1, ry1]
}

/// Convert a top-down visual `top` coordinate on a target page to PDF `/XYZ` y-coordinate.
pub fn visual_top_to_pdf_y(document: &Document, page_id: ObjectId, top: Option<f64>) -> f64 {
    let [_, lly, _, ury] = page_visible_box(document, page_id);
    match top {
        Some(t) => (ury - t + 6.0).clamp(lly, ury),
        None => ury,
    }
}

fn basis_box_for_visual_height(
    document: &Document,
    page_id: ObjectId,
    rotation: i64,
    expected_visual_height: Option<f64>,
) -> [f64; 4] {
    let visible = page_visible_box(document, page_id);
    let Some(expected_h) = expected_visual_height else {
        return visible;
    };
    let visual_height = |b: [f64; 4]| -> f64 {
        let w = (b[2] - b[0]).abs();
        let h = (b[3] - b[1]).abs();
        if matches!(rotation, 90 | 270) { w } else { h }
    };
    if (visual_height(visible) - expected_h).abs() <= 2.0 {
        return visible;
    }
    if let Some(media) = read_inherited_box(document, page_id, b"MediaBox")
        && (visual_height(media) - expected_h).abs() <= 2.0
    {
        return media;
    }
    visible
}

/// Build a PDF `/XYZ` destination array `[page_ref /XYZ left top null]` respecting
/// the target page's `/CropBox`, `/MediaBox`, and `/Rotate`.
pub fn visual_top_to_xyz_destination(
    document: &Document,
    page_id: ObjectId,
    top: Option<f64>,
) -> Vec<Object> {
    visual_top_to_xyz_destination_for_height(document, page_id, top, None)
}

/// Build a PDF `/XYZ` destination array using the coordinate basis box (`CropBox ∩ MediaBox`
/// for PDFium, or `/MediaBox` for Poppler) matching `extracted_page_height`.
pub fn visual_top_to_xyz_destination_for_height(
    document: &Document,
    page_id: ObjectId,
    top: Option<f64>,
    extracted_page_height: Option<f64>,
) -> Vec<Object> {
    let visible = page_visible_box(document, page_id);
    let rotation = page_rotation(document, page_id);
    let [llx, lly, urx, ury] =
        basis_box_for_visual_height(document, page_id, rotation, extracted_page_height);
    let (left_obj, top_obj) = match rotation {
        90 => {
            let x = match top {
                Some(t) => (llx + t - 6.0).clamp(visible[0], visible[2]),
                None => visible[0],
            };
            (Object::Real(x as f32), Object::Null)
        }
        180 => {
            let y = match top {
                Some(t) => (lly + t - 6.0).clamp(visible[1], visible[3]),
                None => visible[1],
            };
            (Object::Null, Object::Real(y as f32))
        }
        270 => {
            let x = match top {
                Some(t) => (urx - t + 6.0).clamp(visible[0], visible[2]),
                None => visible[2],
            };
            (Object::Real(x as f32), Object::Null)
        }
        _ => {
            let y = match top {
                Some(t) => (ury - t + 6.0).clamp(visible[1], visible[3]),
                None => visible[3],
            };
            (Object::Null, Object::Real(y as f32))
        }
    };
    vec![
        Object::Reference(page_id),
        Object::Name(b"XYZ".to_vec()),
        left_obj,
        top_obj,
        Object::Null,
    ]
}

fn page_existing_link_rects(document: &Document, page_id: ObjectId) -> Vec<(usize, [f64; 4])> {
    let Ok(page_dict) = document.get_dictionary(page_id) else {
        return Vec::new();
    };
    let annots: Vec<Object> = match page_dict.get(b"Annots") {
        Ok(Object::Array(arr)) => arr.clone(),
        Ok(Object::Reference(ref_id)) => document
            .get_object(*ref_id)
            .ok()
            .and_then(|o| o.as_array().ok())
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    annots
        .iter()
        .enumerate()
        .filter_map(|(idx, obj)| extract_link_annot_rect(document, obj).map(|r| (idx, r)))
        .collect()
}

type PageLinkCacheEntry = (ObjectId, i64, Vec<(usize, [f64; 4])>);

/// Inspect existing `/Subtype /Link` annotations on TOC pages and mark each resolved
/// entry with `already_linked` plus update `plan.existing_links_count`.
pub fn annotate_existing_links(document: &Document, plan: &mut TocLinkPlan) {
    let pages = document.get_pages();
    let mut cache: HashMap<u32, PageLinkCacheEntry> = HashMap::new();
    let mut existing_count = 0usize;

    for link in &mut plan.resolved {
        let Some(&(page_id, rotation, ref existing_rects)) = cache
            .entry(link.source_page)
            .or_insert_with(|| {
                if let Some(&pid) = pages.get(&link.source_page) {
                    let rot = page_rotation(document, pid);
                    let rects = page_existing_link_rects(document, pid);
                    (pid, rot, rects)
                } else {
                    ((0, 0), 0, Vec::new())
                }
            })
            .pipe_if_valid()
        else {
            link.already_linked = false;
            continue;
        };
        let basis_box = basis_box_for_link(
            document,
            page_id,
            rotation,
            link.page_width,
            link.page_height,
        );
        let pdf_rects: Vec<[f64; 4]> = link
            .rects
            .iter()
            .map(|r| visual_rect_to_pdf_rect(r, basis_box, rotation, 1.2))
            .filter(|r| (r[2] - r[0]) >= 2.0 && (r[3] - r[1]) >= 2.0)
            .collect();
        let overlaps = existing_rects.iter().any(|(_, ex_rect)| {
            pdf_rects
                .iter()
                .any(|r| rect_overlap_ratio(*r, *ex_rect) >= 0.25)
        });
        link.already_linked = overlaps;
        if overlaps {
            existing_count += 1;
        }
    }
    plan.existing_links_count = existing_count;
}

trait CacheEntryExt {
    fn pipe_if_valid(&self) -> Option<&Self>;
}

impl CacheEntryExt for PageLinkCacheEntry {
    fn pipe_if_valid(&self) -> Option<&Self> {
        (self.0 != (0, 0)).then_some(self)
    }
}

fn rect_overlap_ratio(a: [f64; 4], b: [f64; 4]) -> f64 {
    let ix0 = a[0].max(b[0]);
    let iy0 = a[1].max(b[1]);
    let ix1 = a[2].min(b[2]);
    let iy1 = a[3].min(b[3]);
    if ix1 <= ix0 || iy1 <= iy0 {
        return 0.0;
    }
    let inter = (ix1 - ix0) * (iy1 - iy0);
    let area_a = ((a[2] - a[0]) * (a[3] - a[1])).max(1e-6);
    let area_b = ((b[2] - b[0]) * (b[3] - b[1])).max(1e-6);
    inter / area_a.min(area_b)
}

fn extract_link_annot_rect(document: &Document, obj: &Object) -> Option<[f64; 4]> {
    let dict = resolve_object(document, obj)?.as_dict().ok()?;
    let subtype = dict.get(b"Subtype").ok()?.as_name().ok()?;
    if subtype != b"Link" {
        return None;
    }
    let rect_obj = dict.get(b"Rect").ok()?;
    let arr = resolve_object(document, rect_obj)?.as_array().ok()?;
    if arr.len() != 4 {
        return None;
    }
    let vals: Vec<f64> = arr
        .iter()
        .filter_map(|item| resolve_object(document, item).and_then(object_as_f64))
        .collect();
    if vals.len() != 4 {
        return None;
    }
    Some([
        vals[0].min(vals[2]),
        vals[1].min(vals[3]),
        vals[0].max(vals[2]),
        vals[1].max(vals[3]),
    ])
}

/// Inject clickable `/Subtype /Link` annotations into an in-memory `lopdf::Document`.
pub fn inject_into_document(
    document: &mut Document,
    plan: &TocLinkPlan,
    mode: TocLinkMode,
    style: TocLinkStyle,
) -> Result<TocLinkWriteReport, String> {
    let pages = document.get_pages();
    let mut report = TocLinkWriteReport {
        unresolved_count: plan.unresolved.len(),
        toc_pages: plan.toc_pages.iter().map(|r| r.page).collect(),
        ..Default::default()
    };

    let mut by_source_page: BTreeMap<u32, Vec<&ResolvedTocLink>> = BTreeMap::new();
    for link in &plan.resolved {
        by_source_page
            .entry(link.source_page)
            .or_default()
            .push(link);
    }

    for (source_page, links) in by_source_page {
        let Some(&page_id) = pages.get(&source_page) else {
            continue;
        };
        let rotation = page_rotation(document, page_id);

        // Read existing /Annots (supporting both direct array and indirect array reference).
        let (annots_ref_id, mut existing_annots): (Option<ObjectId>, Vec<Object>) = {
            let page_dict = document
                .get_dictionary(page_id)
                .map_err(|e| e.to_string())?;
            match page_dict.get(b"Annots") {
                Ok(Object::Array(arr)) => (None, arr.clone()),
                Ok(Object::Reference(ref_id)) => {
                    let arr = document
                        .get_object(*ref_id)
                        .ok()
                        .and_then(|o| o.as_array().ok())
                        .cloned()
                        .unwrap_or_default();
                    (Some(*ref_id), arr)
                }
                _ => (None, Vec::new()),
            }
        };

        let existing_link_rects: Vec<(usize, [f64; 4])> = existing_annots
            .iter()
            .enumerate()
            .filter_map(|(idx, obj)| extract_link_annot_rect(document, obj).map(|r| (idx, r)))
            .collect();

        let mut to_remove_indices: HashSet<usize> = HashSet::new();
        let mut new_annot_refs: Vec<Object> = Vec::new();

        for link in links {
            let Some(&target_page_id) = pages.get(&link.target_page) else {
                continue;
            };
            let page_box = basis_box_for_link(
                document,
                page_id,
                rotation,
                link.page_width,
                link.page_height,
            );
            let pdf_rects: Vec<[f64; 4]> = link
                .rects
                .iter()
                .map(|r| visual_rect_to_pdf_rect(r, page_box, rotation, 1.2))
                .filter(|r| (r[2] - r[0]) >= 2.0 && (r[3] - r[1]) >= 2.0)
                .collect();
            if pdf_rects.is_empty() {
                continue;
            }

            let overlapping_existing: Vec<usize> = existing_link_rects
                .iter()
                .filter(|(_, ex_rect)| {
                    pdf_rects
                        .iter()
                        .any(|r| rect_overlap_ratio(*r, *ex_rect) >= 0.25)
                })
                .map(|(idx, _)| *idx)
                .collect();

            if !overlapping_existing.is_empty() {
                match mode {
                    TocLinkMode::AddMissing => {
                        report.skipped_existing += 1;
                        continue;
                    }
                    TocLinkMode::Replace => {
                        for idx in overlapping_existing {
                            to_remove_indices.insert(idx);
                        }
                    }
                }
            }

            let destination = visual_top_to_xyz_destination_for_height(
                document,
                target_page_id,
                link.target_top,
                link.target_page_height,
            );
            let action_id = document.add_object(dictionary! {
                "Type" => "Action",
                "S" => "GoTo",
                "D" => Object::Array(destination),
            });

            for rect in pdf_rects {
                let mut annot = dictionary! {
                    "Type" => "Annot",
                    "Subtype" => "Link",
                    "Rect" => Object::Array(vec![
                        Object::Real(rect[0] as f32),
                        Object::Real(rect[1] as f32),
                        Object::Real(rect[2] as f32),
                        Object::Real(rect[3] as f32),
                    ]),
                    "H" => Object::Name(b"I".to_vec()),
                    "A" => Object::Reference(action_id),
                };
                match style {
                    TocLinkStyle::Hidden => {
                        annot.set("Border", Object::Array(vec![0.into(), 0.into(), 0.into()]));
                    }
                    TocLinkStyle::Box => {
                        annot.set("Border", Object::Array(vec![0.into(), 0.into(), 1.into()]));
                        annot.set(
                            "C",
                            Object::Array(vec![
                                Object::Real(0.10),
                                Object::Real(0.35),
                                Object::Real(0.75),
                            ]),
                        );
                    }
                    TocLinkStyle::Underline => {
                        annot.set("Border", Object::Array(vec![0.into(), 0.into(), 0.into()]));
                        annot.set(
                            "BS",
                            dictionary! {
                                "Type" => "Border",
                                "W" => 1,
                                "S" => "U",
                            },
                        );
                        annot.set(
                            "C",
                            Object::Array(vec![
                                Object::Real(0.10),
                                Object::Real(0.35),
                                Object::Real(0.75),
                            ]),
                        );
                    }
                }
                let annot_id = document.add_object(annot);
                new_annot_refs.push(Object::Reference(annot_id));
                report.annotations_written += 1;
            }
            report.links_added += 1;
        }

        if to_remove_indices.is_empty() && new_annot_refs.is_empty() {
            continue;
        }

        if !to_remove_indices.is_empty() {
            report.replaced_existing += to_remove_indices.len();
            let mut filtered = Vec::with_capacity(existing_annots.len());
            for (idx, obj) in existing_annots.into_iter().enumerate() {
                if !to_remove_indices.contains(&idx) {
                    filtered.push(obj);
                }
            }
            existing_annots = filtered;
        }
        existing_annots.extend(new_annot_refs);

        if let Some(ref_id) = annots_ref_id {
            document
                .objects
                .insert(ref_id, Object::Array(existing_annots));
        } else {
            document
                .get_dictionary_mut(page_id)
                .map_err(|e| e.to_string())?
                .set("Annots", Object::Array(existing_annots));
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn raw(page: u32, text: &str, x0: f64, x1: f64, top: f64) -> RawLine {
        RawLine {
            page,
            text: text.into(),
            x0,
            x1,
            top,
            bottom: top + 10.0,
            page_width: 612.0,
            page_height: 792.0,
            font: "CMR10".into(),
            size: 10.0,
            ink_density: None,
        }
    }

    fn cand(page: u32, text: &str, top: f64) -> Candidate {
        let mut extra = BTreeMap::new();
        extra.insert("top".into(), serde_json::Value::from(top));
        extra.insert("page_height".into(), serde_json::Value::from(792.0));
        Candidate {
            line_id: format!("p{page}-{text}"),
            text: text.into(),
            page,
            level: Some(1),
            role: "heading".into(),
            reasons: vec![],
            source_word_ids: vec![],
            source_line_ids: vec![],
            confidence: 0.9,
            confidence_tier: "high".into(),
            extra,
        }
    }

    #[test]
    fn distinguishes_toc_dot_leaders_from_math_ellipses() {
        assert!(!has_toc_dot_leader("{ a 1 , a 2 , . . . , a n }"));
        assert!(!has_toc_dot_leader("where i = 1, ..., N"));
        assert!(has_toc_dot_leader("1.1 Origins . . . . . . . 3"));
        assert!(has_toc_dot_leader("Assessment............6"));
        assert!(has_toc_dot_leader("A. 4 Scalars .............."));
    }

    #[test]
    fn parses_roman_pages_strictly() {
        assert_eq!(parse_roman_page("ix"), Some(9));
        assert_eq!(parse_roman_page("XIV"), Some(14));
        assert_eq!(parse_roman_page("xviii"), Some(18));
        assert_eq!(parse_roman_page("iix"), None);
        assert_eq!(parse_roman_page("Ix"), None);
    }

    #[test]
    fn parses_split_fragments_dense_dots_and_wrapped_entries() {
        let lines = vec![
            raw(2, "Contents", 72.0, 170.0, 80.0),
            // Split fragment chapter entry (no dot leader)
            raw(2, "1 Foundations", 72.0, 160.0, 140.0),
            raw(2, "3", 530.0, 538.0, 140.5),
            // Dense dot leader with no space before page number
            raw(2, "1.1 Origins..............3", 88.0, 538.0, 158.0),
            // Wrapped two-line TOC entry
            raw(
                2,
                "1.2 Elementary Properties of Adjoints and Closed",
                88.0,
                420.0,
                176.0,
            ),
            raw(2, "Operators . . . . . . . 5", 112.0, 538.0, 189.0),
            // Roman-numbered preface with split dot-leader fragment
            raw(2, "Preface", 72.0, 120.0, 120.0),
            raw(2, ". . . . . . ix", 140.0, 538.0, 120.0),
        ];
        let regions = detect_toc_regions(&lines);
        assert!(regions.contains_key(&2));
        let entries = extract_toc_entries(&lines, &regions);
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].title, "Preface");
        assert_eq!(entries[0].printed_page.as_deref(), Some("ix"));
        assert!(entries[0].printed_page_is_roman);

        assert_eq!(entries[1].title, "1 Foundations");
        assert_eq!(entries[1].printed_page_num, Some(3));

        assert_eq!(entries[2].title, "1.1 Origins");
        assert_eq!(entries[2].printed_page_num, Some(3));

        assert_eq!(
            entries[3].title,
            "1.2 Elementary Properties of Adjoints and Closed Operators"
        );
        assert_eq!(entries[3].printed_page_num, Some(5));
        assert_eq!(entries[3].rects.len(), 2);
    }

    #[test]
    fn resolves_heading_matches_and_learned_offsets() {
        let lines = vec![
            raw(2, "Contents", 72.0, 170.0, 80.0),
            raw(2, "1 Foundations . . . . . . 1", 72.0, 538.0, 140.0),
            raw(2, "2 Design . . . . . . . . 3", 72.0, 538.0, 158.0),
            raw(2, "3 Exercises . . . . . . . 5", 72.0, 538.0, 176.0),
        ];
        // Physical page = printed page + 3
        let candidates = vec![cand(4, "1 Foundations", 110.0), cand(6, "2 Design", 220.0)];
        let plan = plan_toc_links(&lines, &candidates, &BTreeMap::new(), 10);
        assert_eq!(plan.arabic_page_offset, Some(3));
        assert_eq!(plan.resolved.len(), 3);
        assert_eq!(plan.resolved[0].target_page, 4);
        assert_eq!(plan.resolved[0].target_top, Some(110.0));
        assert_eq!(plan.resolved[0].resolution, "heading_match");
        // "3 Exercises" had no inferred body heading, yet resolves via learned offset!
        assert_eq!(plan.resolved[2].target_page, 8);
        assert_eq!(plan.resolved[2].resolution, "learned_offset");
    }

    #[test]
    fn learns_folio_offsets_from_consecutive_margin_page_numbers() {
        let lines = vec![
            raw(3, "Contents", 72.0, 170.0, 80.0),
            raw(3, "Preface . . . . . . ix", 72.0, 538.0, 120.0),
            raw(3, "Chapter 1. Basics . . . . . 1", 72.0, 538.0, 140.0),
            raw(3, "Chapter 2. Theory . . . . . 21", 72.0, 538.0, 160.0),
            // Roman margin folios on physical pages 8, 9 -> offset -3
            raw(8, "xi", 520.0, 538.0, 14.0),
            raw(9, "xii", 72.0, 90.0, 14.0),
            // Arabic margin folios on physical pages 11, 12, 13 -> offset +9
            raw(11, "2", 72.0, 80.0, 14.0),
            raw(12, "3", 530.0, 538.0, 14.0),
            raw(13, "4", 72.0, 80.0, 14.0),
        ];
        let plan = plan_toc_links(&lines, &[], &BTreeMap::new(), 100);
        assert_eq!(plan.roman_page_offset, Some(-3));
        assert_eq!(plan.arabic_page_offset, Some(9));
        assert_eq!(plan.resolved.len(), 3);
        assert_eq!(plan.resolved[0].target_page, 6);
        assert_eq!(plan.resolved[1].target_page, 10);
        assert_eq!(plan.resolved[2].target_page, 30);
        assert_eq!(plan.resolved[1].resolution, "folio_offset");
    }

    #[test]
    fn transforms_cropped_page_coordinates_and_injects_links() {
        let mut doc = Document::with_version("1.7");
        let pages_id = doc.add_object(dictionary! {
            "Type" => "Pages",
            "Kids" => Vec::<Object>::new(),
            "Count" => 2,
        });
        let p1 = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "CropBox" => vec![20.into(), 30.into(), 592.into(), 762.into()],
        });
        let p2 = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        });
        doc.get_dictionary_mut(pages_id)
            .unwrap()
            .set("Kids", vec![Object::Reference(p1), Object::Reference(p2)]);
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);

        let plan = TocLinkPlan {
            schema_version: "autotoc-toc-links-v1",
            toc_pages: vec![TocPageRegion {
                page: 1,
                x0: 0.0,
                x1: 572.0,
                top: 0.0,
                bottom: 732.0,
                full_page: true,
                has_explicit_title: true,
            }],
            arabic_page_offset: Some(0),
            roman_page_offset: None,
            parsed_count: 1,
            existing_links_count: 0,
            resolved: vec![ResolvedTocLink {
                source_page: 1,
                title: "1 Intro".into(),
                printed_page: Some("2".into()),
                target_page: 2,
                target_top: Some(100.0),
                target_page_height: Some(792.0),
                matched_heading: Some("1 Intro".into()),
                resolution: "heading_match".into(),
                confidence: 0.98,
                already_linked: false,
                rects: vec![VisualRect {
                    x0: 50.0,
                    top: 100.0,
                    x1: 400.0,
                    bottom: 112.0,
                }],
                page_width: 572.0,
                page_height: 732.0,
            }],
            unresolved: vec![],
        };

        let first_report = inject_into_document(
            &mut doc,
            &plan,
            TocLinkMode::AddMissing,
            TocLinkStyle::Hidden,
        )
        .unwrap();
        assert_eq!(first_report.links_added, 1);
        assert_eq!(first_report.annotations_written, 1);
        assert_eq!(first_report.skipped_existing, 0);

        // Verify cropbox-adjusted Rect: llx=20, ury=762 -> [70-1.2, 762-112-1.2, 420+1.2, 762-100+1.2]
        let annots = doc
            .get_dictionary(p1)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(annots.len(), 1);
        let rect = extract_link_annot_rect(&doc, &annots[0]).unwrap();
        assert!((rect[0] - 68.8).abs() < 0.1);
        assert!((rect[1] - 648.8).abs() < 0.1);
        assert!((rect[2] - 421.2).abs() < 0.1);
        assert!((rect[3] - 663.2).abs() < 0.1);

        // Re-running in AddMissing mode must skip the existing overlapping link!
        let second_report = inject_into_document(
            &mut doc,
            &plan,
            TocLinkMode::AddMissing,
            TocLinkStyle::Hidden,
        )
        .unwrap();
        assert_eq!(second_report.links_added, 0);
        assert_eq!(second_report.skipped_existing, 1);

        // Re-running in Replace mode replaces the overlapping link cleanly without duplicating.
        let third_report =
            inject_into_document(&mut doc, &plan, TocLinkMode::Replace, TocLinkStyle::Box).unwrap();
        assert_eq!(third_report.links_added, 1);
        assert_eq!(third_report.replaced_existing, 1);
        let annots_after = doc
            .get_dictionary(p1)
            .unwrap()
            .get(b"Annots")
            .unwrap()
            .as_array()
            .unwrap();
        assert_eq!(annots_after.len(), 1);
    }

    #[test]
    fn rejects_four_dot_prose_ellipses_as_toc_leaders() {
        assert!(!has_toc_dot_leader(
            "Friday, 18-29 May. We broke camp early. . . . At noon we marched"
        ));
        assert!(!has_toc_dot_leader(
            "here. . . . We sailed on and crossed the creek"
        ));
        assert!(has_toc_dot_leader("1.1 Origins . . . . . . . 3"));
        assert!(has_toc_dot_leader("Preface . . . . . . ix"));
        assert!(has_toc_dot_leader("A.4 Scalars .............."));

        // A prose page with 4+ four-dot ellipses must NOT be detected as a TOC page.
        let prose_lines = vec![
            raw(
                3,
                "Friday, 18-29 May. We broke camp early. . . . At noon",
                72.0,
                530.0,
                100.0,
            ),
            raw(
                3,
                "huts, inhabited by Delawares. . . . We sailed onward",
                72.0,
                530.0,
                116.0,
            ),
            raw(
                3,
                "passage a very difficult one. . . . We crossed a creek",
                72.0,
                530.0,
                132.0,
            ),
            raw(
                3,
                "here. . . . We built a hut of bark for the night",
                72.0,
                530.0,
                148.0,
            ),
        ];
        assert!(detect_toc_regions(&prose_lines).is_empty());
    }

    #[test]
    fn roundtrips_pdf_and_visual_rects_across_all_rotations_and_negative_cropboxes() {
        let boxes = [
            [0.0, 0.0, 612.0, 792.0],
            [20.0, 30.0, 592.0, 762.0],
            [50.0, 80.0, 562.0, 712.0],
            [-10.0, -42.0, 430.9, 649.1],
        ];
        let sample_pdf_rect = [72.0, 420.0, 380.0, 434.0];
        for page_box in boxes {
            for rot in [0, 90, 180, 270] {
                let (vx0, vtop, vx1, vbot) = pdf_rect_to_visual(sample_pdf_rect, page_box, rot);
                let back = visual_rect_to_pdf_rect(
                    &VisualRect {
                        x0: vx0,
                        top: vtop,
                        x1: vx1,
                        bottom: vbot,
                    },
                    page_box,
                    rot,
                    0.0,
                );
                for idx in 0..4 {
                    assert!(
                        (back[idx] - sample_pdf_rect[idx]).abs() < 1e-6,
                        "mismatch for box={page_box:?} rot={rot} idx={idx}: got {back:?} expected {sample_pdf_rect:?}"
                    );
                }
            }
        }
        // CropBox larger than MediaBox must intersect down to MediaBox.
        assert_eq!(
            intersect_crop_and_media(Some([-50.0, -50.0, 700.0, 900.0]), [0.0, 0.0, 612.0, 792.0]),
            [0.0, 0.0, 612.0, 792.0]
        );
    }

    #[test]
    fn extracts_two_column_toc_with_partial_vertical_bounds() {
        // Two-column TOC starting mid-page (top > 25% of page height) so `full_page == false`,
        // with substantial entries in BOTH left and right columns.
        let mut lines = vec![raw(1, "Contents", 260.0, 340.0, 220.0)];
        let left_entries = [
            ("1.1 First Left Section . . . . . 1", 250.0),
            ("1.2 Second Left Section . . . . 3", 268.0),
            ("1.3 Third Left Section . . . . . 5", 286.0),
            ("1.4 Fourth Left Section . . . . 7", 304.0),
            ("1.5 Fifth Left Section . . . . . 9", 322.0),
        ];
        let right_entries = [
            ("2.1 First Right Section . . . . 11", 250.0),
            ("2.2 Second Right Section . . . 13", 268.0),
            ("2.3 Third Right Section . . . . 15", 286.0),
            ("2.4 Fourth Right Section . . . 17", 304.0),
            ("2.5 Fifth Right Section . . . . 19", 322.0),
        ];
        for (txt, top) in left_entries {
            lines.push(raw(1, txt, 40.0, 285.0, top));
        }
        for (txt, top) in right_entries {
            lines.push(raw(1, txt, 325.0, 570.0, top));
        }
        let regions = detect_toc_regions(&lines);
        assert!(regions.contains_key(&1));
        assert!(!regions[&1].full_page);
        let entries = extract_toc_entries(&lines, &regions);
        assert_eq!(
            entries.len(),
            10,
            "both left and right TOC columns must be extracted cleanly: {entries:?}"
        );
        assert_eq!(entries[0].title, "1.1 First Left Section");
        assert_eq!(entries[5].title, "2.1 First Right Section");
    }

    #[test]
    fn parses_trailing_tex_accent_and_unanimous_single_roman_match() {
        let lines = vec![
            raw(5, "Contents", 72.0, 170.0, 80.0),
            raw(5, "Preface to first edition . . . . xi", 72.0, 538.0, 120.0),
            raw(5, "Preface to second edition . . . xii", 72.0, 538.0, 136.0),
            raw(5, "Preface to third edition . . . xiii", 72.0, 538.0, 152.0),
            raw(5, "Preface to fourth edition . . . xiv", 72.0, 538.0, 168.0),
            raw(5, "Notation . . . . . . . . . . . . xv", 72.0, 538.0, 184.0),
            raw(5, "1 Basics . . . . . . . . . . . . 1", 72.0, 538.0, 200.0),
            raw(
                5,
                "3.B The General Kunneth Formula 268 ¨",
                72.0,
                538.0,
                216.0,
            ),
            // Inline multi-entry paragraph sub-line ending in `NNN.` must NOT be collapsed
            // into a single link pointing only to the last page number.
            raw(
                5,
                "The Cohomology Ring 212. A Kunneth Formula 214.",
                104.0,
                420.0,
                232.0,
            ),
        ];
        let candidates = vec![cand(14, "NOTATION", 90.0), cand(15, "1 Basics", 100.0)];
        let plan = plan_toc_links(&lines, &candidates, &BTreeMap::new(), 400);
        assert_eq!(plan.arabic_page_offset, Some(14));
        assert_eq!(plan.roman_page_offset, Some(-1));
        assert_eq!(plan.resolved.len(), 7);
        assert_eq!(plan.unresolved.len(), 0);
        assert_eq!(plan.resolved[0].target_page, 10);
        assert_eq!(plan.resolved[4].target_page, 14);
        assert_eq!(plan.resolved[6].printed_page.as_deref(), Some("268"));
        assert_eq!(plan.resolved[6].target_page, 282);
    }

    #[test]
    fn recovers_target_top_from_raw_lines_on_folio_and_page_label_links() {
        // TOC on page 2, body pages 5..=8 with margin folios `1..=4` (offset +4)
        // and NO inferred heading candidates supplied (`candidates = &[]`).
        let lines = vec![
            raw(2, "Contents", 72.0, 170.0, 80.0),
            raw(
                2,
                "§1. Generalised co-ordinates . . . . 1",
                72.0,
                538.0,
                120.0,
            ),
            raw(
                2,
                "§2. Momentum . . . . . . . . . . . . 2",
                72.0,
                538.0,
                140.0,
            ),
            raw(
                2,
                "§3. Determination of potential energy from period . . . 3",
                72.0,
                538.0,
                160.0,
            ),
            // Consecutive bottom folios establishing offset +4.
            raw(5, "1", 295.0, 315.0, 760.0),
            raw(6, "2", 295.0, 315.0, 760.0),
            raw(7, "3", 295.0, 315.0, 760.0),
            // Mid-page section heading on page 5.
            raw(5, "§1. Generalised co-ordinates", 72.0, 320.0, 210.0),
            // Page 6 has BOTH a top-margin running header `Momentum` AND the real
            // mid-page heading `§2. Momentum` — must pick the mid-page heading, not header!
            raw(6, "Momentum", 260.0, 340.0, 30.0),
            raw(6, "§2. Momentum", 72.0, 200.0, 340.0),
            // Page 7 has a wrapped 2-line heading starting at y=420.0.
            raw(7, "§3. Determination of potential", 72.0, 380.0, 420.0),
            raw(7, "energy from period", 72.0, 260.0, 434.0),
        ];
        let plan = plan_toc_links(&lines, &[], &BTreeMap::new(), 10);
        assert_eq!(plan.arabic_page_offset, Some(4));
        assert_eq!(plan.resolved.len(), 3);

        assert_eq!(plan.resolved[0].resolution, "folio_offset");
        assert_eq!(plan.resolved[0].target_page, 5);
        assert_eq!(plan.resolved[0].target_top, Some(210.0));
        assert_eq!(
            plan.resolved[0].matched_heading.as_deref(),
            Some("§1. Generalised co-ordinates")
        );

        assert_eq!(plan.resolved[1].resolution, "folio_offset");
        assert_eq!(plan.resolved[1].target_page, 6);
        assert_eq!(plan.resolved[1].target_top, Some(340.0));
        assert_eq!(
            plan.resolved[1].matched_heading.as_deref(),
            Some("§2. Momentum")
        );

        assert_eq!(plan.resolved[2].resolution, "folio_offset");
        assert_eq!(plan.resolved[2].target_page, 7);
        assert_eq!(plan.resolved[2].target_top, Some(420.0));
    }

    #[test]
    fn strips_unpunctuated_roman_chapter_and_part_markers() {
        assert_eq!(
            strip_leading_marker("CHAPTER II CONSERVATION LAWS"),
            "CONSERVATION LAWS"
        );
        assert_eq!(
            strip_leading_marker("Part III Quantum Theory"),
            "Quantum Theory"
        );
        assert!(title_match_score("II. CONSERVATION LAWS", "CHAPTER II CONSERVATION LAWS") >= 0.94);
        assert!(title_match_score("3. Quantum Theory", "Part III Quantum Theory") >= 0.94);
    }

    #[test]
    fn match_raw_line_handles_split_fragments_and_two_column_wrapped_headings() {
        // Split-fragment second line (like Tinkham p. 33 where right fragment has smaller top).
        let split_lines = [
            raw(33, "1.8 FLUCTUATIONS AND", 25.0, 170.0, 143.0),
            raw(33, "EFFECTS", 133.0, 181.0, 153.0),
            raw(33, "NONEQUILIBRIUM", 24.0, 134.0, 155.0),
        ];
        let refs: Vec<&RawLine> = split_lines.iter().collect();
        let (top, _, matched) =
            match_raw_line_on_page("1.8 Fluctuations and Nonequilibrium Effects", &refs)
                .expect("should match split-fragment wrapped heading");
        assert_eq!(top, 143.0);
        assert_eq!(matched, "1.8 FLUCTUATIONS AND NONEQUILIBRIUM EFFECTS");

        // Two-column page: wrapped heading in column 1 must NOT be broken by column 2 lines
        // at the same vertical coordinate.
        let mut two_col = Vec::new();
        for i in 0..5 {
            let y = 100.0 + i as f64 * 20.0;
            two_col.push(raw(
                4,
                "Left column body prose sentence here",
                40.0,
                280.0,
                y,
            ));
            two_col.push(raw(
                4,
                "Right column body prose sentence here",
                330.0,
                570.0,
                y,
            ));
        }
        two_col.push(raw(4, "2.3 Quantum Error", 40.0, 210.0, 240.0));
        two_col.push(raw(4, "Unrelated right column text", 330.0, 560.0, 240.0));
        two_col.push(raw(4, "Correction Thresholds", 40.0, 230.0, 254.0));
        two_col.push(raw(4, "More right column text here", 330.0, 560.0, 254.0));
        let col_refs: Vec<&RawLine> = two_col.iter().collect();
        let (col_top, _, col_matched) =
            match_raw_line_on_page("2.3 Quantum Error Correction Thresholds", &col_refs)
                .expect("should match wrapped heading inside column 1");
        assert_eq!(col_top, 240.0);
        assert_eq!(col_matched, "2.3 Quantum Error Correction Thresholds");
    }

    #[test]
    fn xyz_destination_matches_cropbox_and_mediabox_heights_consistently() {
        let mut doc = Document::with_version("1.7");
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "CropBox" => vec![20.into(), 30.into(), 592.into(), 762.into()],
        });
        // Heading sits at PDF user-space y = 600:
        // - PDFium visual top relative to CropBox (height 732) is 762 - 600 = 162.
        // - Poppler visual top relative to MediaBox (height 792) is 792 - 600 = 192.
        let pdfium_dest =
            visual_top_to_xyz_destination_for_height(&doc, page_id, Some(162.0), Some(732.0));
        let poppler_dest =
            visual_top_to_xyz_destination_for_height(&doc, page_id, Some(192.0), Some(792.0));
        assert_eq!(pdfium_dest[3], Object::Real(606.0));
        assert_eq!(poppler_dest[3], Object::Real(606.0));
    }

    #[test]
    fn prefers_verified_offset_over_misaligned_page_labels() {
        let lines = vec![
            raw(10, "Contents", 250.0, 340.0, 60.0),
            raw(10, "1 Introduction . . . . . 1", 72.0, 520.0, 110.0),
            raw(10, "2 Resultants . . . . . 27", 72.0, 520.0, 128.0),
            raw(10, "3 Local Rings . . . . . 45", 72.0, 520.0, 146.0),
            raw(12, "1 Introduction", 72.0, 220.0, 80.0),
            raw(38, "2 Resultants", 72.0, 200.0, 80.0),
            raw(56, "3 Local Rings", 72.0, 200.0, 80.0),
        ];
        let candidates = vec![
            cand(12, "1 Introduction", 80.0),
            cand(38, "2 Resultants", 80.0),
        ];
        // Simulate broken publisher /PageLabels shifted 10 pages too early ("2": "1", "28": "27", ...).
        let mut labels = BTreeMap::new();
        labels.insert(1, "C1".to_string());
        for phys in 2..=60u32 {
            labels.insert(phys, (phys - 1).to_string());
        }
        let plan = plan_toc_links(&lines, &candidates, &labels, 60);
        assert_eq!(plan.arabic_page_offset, Some(11));
        assert_eq!(plan.resolved.len(), 3);
        assert_eq!(plan.resolved[0].target_page, 12);
        assert_eq!(plan.resolved[1].target_page, 38);
        assert_eq!(plan.resolved[2].target_page, 56);
        assert_eq!(plan.resolved[2].target_top, Some(80.0));
    }
}
