use crate::extract::RawLine;

#[derive(Debug)]
pub struct ReadingOrder<'a> {
    pub lines: Vec<&'a RawLine>,
    pub ambiguous: bool,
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
        if let Some((_, end)) = merged.last_mut() {
            if interval.0 <= *end + 1.0 {
                *end = end.max(interval.1);
                continue;
            }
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

pub fn reading_order(lines: &[RawLine]) -> ReadingOrder<'_> {
    let mut pages: Vec<_> = lines.iter().collect();
    pages.sort_by_key(|line| line.page);
    let mut row_major = pages.clone();
    row_major.sort_by(|left, right| {
        left.page
            .cmp(&right.page)
            .then_with(|| left.top.total_cmp(&right.top))
            .then_with(|| left.x0.total_cmp(&right.x0))
    });
    let mut result = Vec::with_capacity(lines.len());
    let mut ambiguous = false;
    let mut start = 0;
    while start < pages.len() {
        let page = pages[start].page;
        let end = pages[start..]
            .iter()
            .position(|line| line.page != page)
            .map(|offset| start + offset)
            .unwrap_or(pages.len());
        result.extend(partition(pages[start..end].to_vec(), 0, &mut ambiguous));
        start = end;
    }
    let alternate = ambiguous.then_some(row_major).filter(|alternative| {
        alternative
            .iter()
            .zip(&result)
            .any(|(left, right)| !std::ptr::eq(*left, *right))
    });
    ReadingOrder {
        lines: result,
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
