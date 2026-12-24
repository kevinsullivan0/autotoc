use crate::extract::RawLine;
use std::collections::BTreeSet;

#[derive(Debug)]
pub struct ReadingOrder<'a> {
    pub lines: Vec<&'a RawLine>,
    pub ambiguous: bool,
    pub ambiguous_pages: BTreeSet<u32>,
    pub alternate: Option<Vec<&'a RawLine>>,
}

#[derive(Clone, Copy)]
enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy)]
struct Cut {
    axis: Axis,
    position: f64,
    score: f64,
}

fn largest_gap(lines: &[&RawLine], axis: Axis) -> Option<Cut> {
    let mut intervals: Vec<(f64, f64)> = lines
        .iter()
        .map(|line| match axis {
            Axis::Horizontal => (line.top, line.bottom),
            Axis::Vertical => (line.x0, line.x1),
        })
        .collect();
    intervals.sort_by(|left, right| left.0.total_cmp(&right.0));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for interval in intervals {
        if let Some((_, end)) = merged.last_mut()
            && interval.0 <= *end + 1.0
        {
            *end = end.max(interval.1);
            continue;
        }
        merged.push(interval);
    }
    let extent = match axis {
        Axis::Horizontal => lines[0].page_height,
        Axis::Vertical => lines[0].page_width,
    }
    .max(1.0);
    merged
        .windows(2)
        .map(|pair| {
            let gap = pair[1].0 - pair[0].1;
            Cut {
                axis,
                position: (pair[0].1 + pair[1].0) / 2.0,
                score: gap / extent,
            }
        })
        .filter(|cut| cut.score >= 0.025)
        .max_by(|left, right| left.score.total_cmp(&right.score))
}

fn partition<'a>(lines: Vec<&'a RawLine>, depth: usize, ambiguous: &mut bool) -> Vec<&'a RawLine> {
    if lines.len() < 4 || depth >= 10 {
        let mut result = lines;
        result.sort_by(|left, right| {
            left.top
                .total_cmp(&right.top)
                .then_with(|| left.x0.total_cmp(&right.x0))
        });
        return result;
    }
    let horizontal = largest_gap(&lines, Axis::Horizontal);
    let vertical = largest_gap(&lines, Axis::Vertical);
    let cut = match (horizontal, vertical) {
        (Some(horizontal), Some(vertical)) => {
            if (horizontal.score - vertical.score).abs()
                <= horizontal.score.max(vertical.score) * 0.15
            {
                *ambiguous = true;
            }
            if vertical.score > horizontal.score {
                vertical
            } else {
                horizontal
            }
        }
        (Some(cut), None) | (None, Some(cut)) => cut,
        (None, None) => {
            let mut result = lines;
            result.sort_by(|left, right| {
                left.top
                    .total_cmp(&right.top)
                    .then_with(|| left.x0.total_cmp(&right.x0))
            });
            return result;
        }
    };
    let (mut first, mut second) = (Vec::new(), Vec::new());
    for line in lines {
        let center = match cut.axis {
            Axis::Horizontal => (line.top + line.bottom) / 2.0,
            Axis::Vertical => (line.x0 + line.x1) / 2.0,
        };
        if center < cut.position {
            first.push(line);
        } else {
            second.push(line);
        }
    }
    if first.is_empty() || second.is_empty() {
        first.extend(second);
        first.sort_by(|left, right| {
            left.top
                .total_cmp(&right.top)
                .then_with(|| left.x0.total_cmp(&right.x0))
        });
        return first;
    }
    let mut result = partition(first, depth + 1, ambiguous);
    result.extend(partition(second, depth + 1, ambiguous));
    result
}

/// Spanning footers can hide an otherwise uninterrupted column gutter.
/// Only peel off marginal spans when substantial text supports both columns.
struct Columns<'a> {
    ordered: Vec<&'a RawLine>,
    gutter: [f64; 2],
}

fn continuous_columns<'a>(page: &[&'a RawLine]) -> Option<Columns<'a>> {
    if page.len() < 12 {
        return None;
    }
    let center = page[0].page_width * 0.5;
    let mut left = Vec::new();
    let mut right = Vec::new();
    let mut header = Vec::new();
    let mut footer = Vec::new();
    let mut left_edge = 0.0_f64;
    let mut right_edge = page[0].page_width;
    for &line in page {
        let folio = line.text.trim().parse::<u32>().is_ok() && line.size <= line.page_height * 0.02;
        if folio && line.top > line.page_height * 0.9 {
            footer.push(line);
        } else if folio && line.bottom < line.page_height * 0.1 {
            header.push(line);
        } else if line.x1 <= center {
            left_edge = left_edge.max(line.x1);
            left.push(line);
        } else if line.x0 >= center {
            right_edge = right_edge.min(line.x0);
            right.push(line);
        } else if line.bottom < line.page_height * 0.25 {
            header.push(line);
        } else if line.top > line.page_height * 0.8 {
            footer.push(line);
        } else {
            return None;
        }
    }
    if right_edge - left_edge < page[0].page_width * 0.012 {
        return None;
    }
    for column in [&left, &right] {
        if column
            .iter()
            .filter(|l| l.x1 - l.x0 > l.page_width * 0.25)
            .count()
            < 5
        {
            return None;
        }
    }
    for group in [&mut header, &mut left, &mut right, &mut footer] {
        group.sort_by(|a, b| a.top.total_cmp(&b.top).then_with(|| a.x0.total_cmp(&b.x0)));
    }
    let start = left.first()?.top.min(right.first()?.top);
    let end = left.last()?.bottom.max(right.last()?.bottom);
    if header.iter().any(|l| l.bottom > start)
        || footer.iter().any(|l| l.top < end)
        || left.last()?.bottom <= right.first()?.top
        || right.last()?.bottom <= left.first()?.top
    {
        return None;
    }
    header.extend(left);
    header.extend(right);
    header.extend(footer);
    Some(Columns {
        ordered: header,
        gutter: [left_edge, right_edge],
    })
}

/// Reuse the reading-order decision for the interchange report. A negative
/// result is an undivided page, not evidence of an empty right column.
pub(crate) fn gutter(page: &[RawLine]) -> Option<[f64; 2]> {
    continuous_columns(&page.iter().collect::<Vec<_>>()).map(|c| c.gutter)
}

pub fn reading_order(lines: &[RawLine]) -> ReadingOrder<'_> {
    let mut pages: Vec<_> = lines.iter().collect();
    pages.sort_by_key(|line| line.page);
    let mut result = Vec::with_capacity(lines.len());
    let mut ambiguous_pages = BTreeSet::new();
    let mut start = 0;
    while start < pages.len() {
        let page = pages[start].page;
        let end = pages[start..]
            .iter()
            .position(|line| line.page != page)
            .map(|offset| start + offset)
            .unwrap_or(pages.len());
        let group = &pages[start..end];
        let mut ambiguous = false;
        result.extend(
            continuous_columns(group)
                .map(|c| c.ordered)
                .unwrap_or_else(|| partition(group.to_vec(), 0, &mut ambiguous)),
        );
        if ambiguous {
            ambiguous_pages.insert(page);
        }
        start = end;
    }
    let ambiguous = !ambiguous_pages.is_empty();
    let alternate = ambiguous
        .then(|| {
            pages.sort_by(|left, right| {
                left.page
                    .cmp(&right.page)
                    .then_with(|| left.top.total_cmp(&right.top))
                    .then_with(|| left.x0.total_cmp(&right.x0))
            });
            pages
        })
        .filter(|alternative| {
            alternative
                .iter()
                .zip(&result)
                .any(|(left, right)| !std::ptr::eq(*left, *right))
        });
    ReadingOrder {
        lines: result,
        ambiguous_pages,
        ambiguous,
        alternate,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str, x: f64, top: f64, width: f64) -> RawLine {
        RawLine {
            page: 1,
            text: text.into(),
            x0: x,
            x1: x + width,
            top,
            bottom: top + 10.0,
            page_width: 600.0,
            page_height: 800.0,
            font: "Body".into(),
            size: 10.0,
            ink_density: None,
            ocr_layer: false,
        }
    }

    #[test]
    fn orders_spanning_heading_then_columns() {
        let input = vec![
            line("right one", 330.0, 100.0, 200.0),
            line("left two", 50.0, 120.0, 200.0),
            line("heading", 50.0, 20.0, 480.0),
            line("right two", 330.0, 120.0, 200.0),
            line("left one", 50.0, 100.0, 200.0),
        ];
        let texts: Vec<_> = reading_order(&input)
            .lines
            .into_iter()
            .map(|line| line.text.clone())
            .collect();
        assert_eq!(
            texts,
            ["heading", "left one", "left two", "right one", "right two"]
        );
    }

    #[test]
    fn spanning_footer_does_not_invert_parent_and_child_across_columns() {
        let mut input = vec![
            line("journal footer", 50., 754., 420.),
            line("3", 542., 755., 8.),
        ];
        for i in 0..6 {
            input.push(line("right", 312., 110. + i as f64 * 100., 230.));
            input.push(line("left", 57., 120. + i as f64 * 100., 230.));
        }
        let result = reading_order(&input);
        assert_eq!(gutter(&input), Some([287., 312.]));
        assert!(result.lines[..6].iter().all(|l| l.text == "left"));
        assert!(result.lines[6..12].iter().all(|l| l.text == "right"));
        assert_eq!(result.lines[12].text, "journal footer");
        assert_eq!(result.lines[13].text, "3");
    }

    #[test]
    fn preserves_complete_row_major_alternative_when_cuts_are_ambiguous() {
        let input = vec![
            line("left top", 50.0, 100.0, 200.0),
            line("right top", 350.0, 100.0, 200.0),
            line("left bottom", 50.0, 233.0, 200.0),
            line("right bottom", 350.0, 233.0, 200.0),
        ];
        let order = reading_order(&input);
        let primary: Vec<_> = order.lines.iter().map(|line| line.text.as_str()).collect();
        let alternate: Vec<_> = order
            .alternate
            .expect("similar horizontal and vertical cuts need an alternative")
            .iter()
            .map(|line| line.text.as_str())
            .collect();

        assert!(order.ambiguous);
        assert_eq!(
            primary,
            ["left top", "left bottom", "right top", "right bottom"]
        );
        assert_eq!(
            alternate,
            ["left top", "right top", "left bottom", "right bottom"]
        );
        assert_eq!(primary.len(), input.len());
        assert_eq!(alternate.len(), input.len());
    }
}
