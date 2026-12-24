//! Body evidence supervised by a printed contents list. The printed list is
//! never used as evidence for a destination outside verified page runs.
use crate::{
    extract::RawLine,
    folios,
    infer::{include_line, make_candidate},
    ir::Candidate,
    toc_links::{ParsedTocEntry, normalize_alnum},
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Reinforce exact, unambiguous titles. One recurring "Introduction" must
/// not be allowed to vote for an offset on every chapter.
pub(crate) fn reinforce(items: &mut [Candidate], entries: &[ParsedTocEntry]) {
    let mut printed: HashMap<String, Option<u32>> = HashMap::new();
    for entry in entries.iter().filter(|entry| !entry.printed_page_is_roman) {
        let key = normalize_alnum(&entry.title);
        if key.len() >= 4
            && let Some(n) = entry.printed_page_num
        {
            printed
                .entry(key)
                .and_modify(|v| *v = None)
                .or_insert(Some(n));
        }
    }
    let mut matches = Vec::new();
    let mut votes = BTreeMap::new();
    for (index, item) in items.iter().enumerate() {
        if let Some(&Some(n)) = printed.get(&normalize_alnum(&item.text)) {
            let offset = i64::from(item.page) - i64::from(n);
            votes.entry(offset).or_insert_with(HashSet::new).insert(n);
            matches.push((index, offset));
        }
    }
    let Some((&offset, hits)) = votes.iter().max_by_key(|(_, set)| set.len()) else {
        return;
    };
    if hits.len() < 2 || votes.values().filter(|set| set.len() == hits.len()).count() > 1 {
        return;
    }
    for (index, delta) in matches {
        if delta == offset {
            let item = &mut items[index];
            item.reasons.push("printed TOC ordered match".into());
            item.confidence = (item.confidence + 0.07).min(0.98);
            item.confidence_tier = crate::infer::confidence_tier(item.confidence).into();
            item.extra
                .insert("printed_page_offset".into(), Value::from(offset));
        }
    }
}

fn marker(title: &str) -> bool {
    title.starts_with(['>', '›', '»', '▸', '•'])
}

fn clean_title(title: &str) -> &str {
    title.trim_start_matches(['>', '›', '»', '▸', '•']).trim()
}

fn size(entry: &ParsedTocEntry) -> i32 {
    (entry.title_size * 4.).round() as i32
}

// A symbol can indicate a sidebar or one deeper level. Bucket the
// left edge in quarter-ems to compare with unmarked rows of the same
// size, keeping columns on a multi-column contents page independent.
fn left_edge(entry: &ParsedTocEntry) -> Option<i32> {
    let rect = entry.rects.first()?;
    Some((rect.x0 * 4. / entry.title_size.max(1.)).round() as i32)
}

/// Return the actual matched indices. A multi-column page can interleave
/// unrelated lines between two parts of a wrapped heading.
fn body_anchor(
    key: &str,
    indices: &[usize],
    lines: &[&RawLine],
    used: &HashSet<usize>,
) -> Vec<usize> {
    let mut best = Vec::new();
    let mut best_size = -1.;
    for &start in indices {
        let line = lines[start];
        if used.contains(&start)
            || (line.top < line.page_height * 0.045 && line.size < line.page_height * 0.05)
            || line.text.len() > 512
            || line.size <= best_size
        {
            continue;
        }
        let mut candidate = normalize_alnum(&line.text);
        if candidate.is_empty() || !key.starts_with(&candidate) {
            continue;
        }
        if candidate == key {
            // A sentence ending in a body-text fragment is weak evidence.
            let text = line.text.trim();
            if text.starts_with(char::is_lowercase) && text.ends_with(['.', ',', ';']) {
                continue;
            }
            best = vec![start];
            best_size = line.size;
            continue;
        }
        let stem_len = candidate.len();
        for end in start + 1..(start + 3).min(lines.len()) {
            let prev = lines[end - 1];
            let next = lines[end];
            if next.page != line.page
                || used.contains(&end)
                || next.top < prev.top - 2.
                || next.top - prev.bottom > line.size * 1.5
            {
                break;
            }
            candidate.push_str(&normalize_alnum(&next.text));
            if candidate == key {
                best = (start..=end).collect();
                best_size = line.size;
                break;
            }
            if !key.starts_with(&candidate) {
                break;
            }
        }
        if best_size < line.size
            && stem_len >= 3
            && let Some(&next) = indices.iter().find(|&&idx| {
                let l = lines[idx];
                l.top > line.top
                    && l.top - line.bottom < line.size * 1.3
                    && (l.x0 - line.x0).abs() <= line.size
                    && !used.contains(&idx)
                    && normalize_alnum(&l.text) == key[stem_len..]
            })
        {
            best = vec![start, next];
            best_size = line.size;
        }
    }
    best
}

fn display_title(title: &str) -> String {
    let mut out = String::new();
    let mut words = clean_title(title).split_whitespace().peekable();
    while let Some(word) = words.next() {
        if word == "."
            && out.ends_with(|c: char| c.is_ascii_digit())
            && words
                .peek()
                .is_some_and(|s| s.starts_with(|c: char| c.is_ascii_digit()))
        {
            out.push('.');
            out.push_str(words.next().unwrap());
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// A long, unnumbered, multi-style TOC provides better hierarchy evidence
/// than ranking every bold body font. Only switch when independent folios and
/// exact body text corroborate the list. Keep other detections for review.
pub(crate) fn align(
    items: &mut Vec<Candidate>,
    entries: &[ParsedTocEntry],
    raw: &[RawLine],
    lines: &[&RawLine],
) {
    if entries.len() < 12 {
        return;
    }
    let Some(ranges) = folios::verified_ranges(raw) else {
        return;
    };
    if ranges.is_empty() {
        return;
    }
    let mapped: Vec<_> = entries
        .iter()
        .enumerate()
        .filter_map(|(index, e)| {
            if e.printed_page_is_roman {
                return None;
            }
            let n = e.printed_page_num?;
            let page = ranges.iter().find_map(|r| r.physical(n))?;
            (page > e.page).then_some((index, e, page))
        })
        .collect();
    if mapped.len() < 12
        || mapped.windows(2).any(|w| w[0].2 > w[1].2)
        || mapped
            .iter()
            .filter(|(_, e, _)| e.title.starts_with(char::is_numeric))
            .count()
            * 4
            > mapped.len()
    {
        return;
    }
    let mut counts = BTreeMap::new();
    for (_, e, _) in &mapped {
        *counts.entry(size(e)).or_insert(0usize) += 1;
    }
    let tiers: Vec<i32> = counts
        .into_iter()
        .rev()
        .filter(|(_, c)| *c >= 2)
        .map(|(s, _)| s)
        .collect();
    if !(2..=5).contains(&tiers.len()) {
        return;
    }
    let mut pages = HashMap::new();
    for (idx, line) in lines.iter().enumerate() {
        pages.entry(line.page).or_insert_with(Vec::new).push(idx);
    }
    let mut anchors = Vec::new();
    let mut hits = HashSet::new();
    let mut used = HashSet::new();
    for &(order, e, page) in &mapped {
        let key = normalize_alnum(&e.title);
        let Some(indices) = pages.get(&page) else {
            continue;
        };
        let mut found = body_anchor(&key, indices, lines, &used);
        let mut title = display_title(&e.title);
        let mut expanded = false;
        // Sidebars often abbreviate a nearby section in the contents. Only
        // expand a suffix when we can find the complete title verbatim in
        // both the printed list and on the mapped page.
        if found.is_empty() && marker(&e.title) && key.len() >= 8 {
            for prior in entries[..order].iter().rev().take(4) {
                let full = normalize_alnum(&prior.title);
                if full.len() <= key.len() || !full.ends_with(&key) {
                    continue;
                }
                found = body_anchor(&full, indices, lines, &used);
                if !found.is_empty() {
                    title = display_title(&prior.title);
                    expanded = true;
                    break;
                }
            }
        }
        if !found.is_empty() {
            used.extend(found.iter().copied());
            hits.insert(page);
        }
        anchors.push((order, e, page, found, title, expanded));
    }
    if hits.len() < 4 || anchors.iter().filter(|a| !a.3.is_empty()).count() * 2 < mapped.len() {
        return;
    }
    let first = mapped[0].2;
    let last = mapped.last().unwrap().2;
    let end = lines.last().map_or(last, |l| l.page.max(last));
    // A short tail after a dense outline often consists of forms, credits
    // or tabular matter in the same styles. Retain it for detailed review.
    let last = if end - last <= (end - first) / 20 {
        end
    } else {
        last
    };
    let peer_edges: HashSet<_> = entries
        .iter()
        .filter(|e| !marker(&e.title))
        .filter_map(|e| Some((e.page, size(e), left_edge(e)?)))
        .collect();
    let mut new: Vec<Candidate> = Vec::new();
    for (order, e, page, found, title, expanded) in anchors {
        if title.is_empty() || title.contains('�') || title.chars().any(char::is_control) {
            continue;
        }
        let rank = tiers.iter().min_by_key(|s| (*s - size(e)).abs()).unwrap();
        let level =
            1 + tiers.iter().position(|s| s == rank).unwrap() as u8 + u8::from(marker(&e.title));
        let anchor = found.first().copied().unwrap_or(pages[&page][0]);
        let line = lines[anchor];
        let mut item = make_candidate(
            line,
            Some(level),
            if found.is_empty() { 4.5 } else { 8.5 },
            vec![
                "printed TOC style hierarchy".into(),
                "verified page folios".into(),
                "unnumbered display".into(),
            ],
            "heading",
            anchor,
        );
        item.text = title;
        if marker(&e.title)
            && let Some(x) = left_edge(e)
            && (-1..=1).any(|dx| peer_edges.contains(&(e.page, size(e), x.saturating_add(dx))))
        {
            item.reasons
                .push("marked contents row aligned with a peer. Check nesting".into());
            item.extra.insert(
                "hierarchy_alternatives".into(),
                serde_json::json!([level - 1, level]),
            );
            item.extra.insert(
                "hierarchy_confidence".into(),
                Value::from(item.confidence.min(0.6)),
            );
        }
        if marker(&e.title)
            && new
                .iter()
                .rev()
                .take_while(|c: &&Candidate| c.page == page)
                .any(|c| c.text == item.text)
        {
            item.text = format!("{} {}", e.title.chars().next().unwrap(), item.text);
        }
        item.line_id = format!("p{page}-toc{}", order + 1);
        item.source_line_ids = vec![crate::toc_links::entry_id(e.page, order)];
        item.extra
            .insert("toc_source_page".into(), Value::from(e.page));
        item.extra
            .insert("toc_rects".into(), serde_json::json!(e.rects));
        if !found.is_empty() {
            if expanded {
                item.reasons
                    .push("abbreviated contents label matched a nearby full title".into());
            }
            item.reasons.push("exact body title".into());
            for index in found {
                include_line(&mut item, lines[index], index);
            }
        } else {
            // Page target only. Never present another line's position as a match.
            for field in ["top", "bottom", "x0", "x1"] {
                item.extra.insert(field.into(), Value::from(0.));
            }
            item.extra.insert("page_only".into(), Value::Bool(true));
            item.reasons
                .push("page only; body title unconfirmed".into());
        }
        new.push(item);
    }
    items.retain_mut(|c| {
        if !(first..=last).contains(&c.page) || c.role == "contents" {
            return true;
        }
        if c.extra
            .get("raw_index")
            .and_then(Value::as_f64)
            .is_some_and(|n| used.contains(&(n as usize)))
        {
            return false;
        }
        if c.role == "heading" {
            c.role = "detail".into();
            c.reasons
                .push("outside corroborated printed outline".into());
        }
        true
    });
    items.extend(new);
    items.sort_by_key(|c| c.page);
}
