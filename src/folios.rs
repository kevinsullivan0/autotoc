//! Conservative mapping for abridged books. Physical page order can be
//! continuous while large intervals of the original foliation are absent.
use crate::extract::RawLine;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FolioRange {
    pub printed_first: u32,
    pub printed_last: u32,
    pub physical_first: u32,
}

impl FolioRange {
    pub fn physical(&self, printed: u32) -> Option<u32> {
        (self.printed_first..=self.printed_last)
            .contains(&printed)
            .then(|| {
                self.physical_first
                    .checked_add(printed - self.printed_first)
            })?
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Template<'a> {
    font: &'a str,
    band: i32,
    centered: bool,
}

/// Require at least three geometrically consistent hits per run. Bridge at
/// most two silent pages (including recto-only folios). A long interval of
/// plates is unverified even if the offset on both sides happens to agree.
/// None denotes conflicting evidence, distinct from no evidence at all.
pub fn verified_ranges(lines: &[RawLine]) -> Option<Vec<FolioRange>> {
    let mut tracks = BTreeMap::<Template, BTreeMap<u32, BTreeSet<u32>>>::new();
    for line in lines {
        if line.page_width <= 0.
            || line.page_height <= 0.
            || line.x0 >= line.page_width
            || line.x1 <= 0.
            || line.top >= line.page_height
            || line.bottom <= 0.
            || (line.top > line.page_height * 0.09 && line.bottom < line.page_height * 0.91)
        {
            continue;
        }
        let text = line.text.trim();
        if text.len() > 5 || !text.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let Ok(n @ 1..) = text.parse::<u32>() else {
            continue;
        };
        let x = (line.x0 + line.x1) * 0.5 / line.page_width;
        let template = Template {
            font: line.font.rsplit('+').next().unwrap_or_default(),
            band: ((line.top + line.bottom) * 10. / line.page_height).round() as i32,
            centered: (0.35..=0.65).contains(&x),
        };
        tracks
            .entry(template)
            .or_default()
            .entry(line.page)
            .or_default()
            .insert(n);
    }

    let mut runs = Vec::new();
    for pages in tracks.into_values() {
        let mut offsets = BTreeMap::<i64, Vec<u32>>::new();
        for (&page, labels) in &pages {
            if labels.len() == 1 {
                let n = *labels.first()?;
                offsets
                    .entry(i64::from(page) - i64::from(n))
                    .or_default()
                    .push(page);
            }
        }
        for (delta, hits) in offsets {
            let mut start = 0;
            while start < hits.len() {
                let mut end = start + 1;
                while end < hits.len()
                    && hits[end] - hits[end - 1] <= 3
                    && (hits[end - 1] + 1..hits[end]).all(|p| !pages.contains_key(&p))
                {
                    end += 1;
                }
                if end - start >= 3 {
                    runs.push((
                        FolioRange {
                            printed_first: (i64::from(hits[start]) - delta) as u32,
                            printed_last: (i64::from(hits[end - 1]) - delta) as u32,
                            physical_first: hits[start],
                        },
                        end - start,
                    ));
                }
                start = end;
            }
        }
    }
    // A small sequence of margin counters entirely contained in a much
    // better-supported run should not displace the true folios.
    runs.sort_by_key(|(run, count)| (run.physical_first, std::cmp::Reverse(*count)));
    let mut accepted: Vec<(FolioRange, usize)> = Vec::new();
    for (run, count) in runs {
        if let Some((prev, hits)) = accepted.last_mut() {
            let last = prev.physical(prev.printed_last)?;
            let end = run.physical(run.printed_last)?;
            if run.physical_first <= last {
                if prev.physical(run.printed_first) == Some(run.physical_first) {
                    prev.printed_last = prev.printed_last.max(run.printed_last);
                    *hits = (*hits).max(count);
                    continue;
                }
                if end <= last && count * 2 <= *hits {
                    continue;
                }
                return None;
            }
            if run.printed_first <= prev.printed_last {
                return None;
            }
            if run.physical_first - last == 1 && run.printed_first - prev.printed_last == 1 {
                prev.printed_last = run.printed_last;
                *hits += count;
                continue;
            }
        }
        accepted.push((run, count));
    }
    let merged = accepted.into_iter().map(|(r, _)| r).collect();
    Some(merged)
}
