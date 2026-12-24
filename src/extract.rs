use serde::Serialize;
use std::{
    collections::HashMap,
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
};

#[derive(Clone, Debug, Serialize)]
pub struct RawLine {
    pub page: u32,
    pub text: String,
    pub x0: f64,
    pub x1: f64,
    pub top: f64,
    pub bottom: f64,
    pub page_width: f64,
    pub page_height: f64,
    pub font: String,
    pub size: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ink_density: Option<f64>,
    /// Page-size raster with a selectable text layer.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub ocr_layer: bool,
}

pub trait ExtractionBackend {
    fn extract(&self, pdf: &Path, first_page: u32, last_page: u32) -> Result<Vec<RawLine>, String>;
}

#[derive(Default)]
pub struct PopplerBackend {
    pub max_lines: Option<usize>,
}

fn attribute<'a>(line: &'a str, name: &str) -> Option<&'a str> {
    let marker = format!("{name}=\"");
    let start = line.find(&marker)? + marker.len();
    let end = line[start..].find('"')? + start;
    Some(&line[start..end])
}

fn number(line: &str, name: &str) -> Result<f64, String> {
    let value = attribute(line, name)
        .ok_or_else(|| format!("missing {name} attribute"))?
        .parse::<f64>()
        .map_err(|error| error.to_string())?;
    if !value.is_finite() {
        return Err(format!("non-finite {name} attribute"));
    }
    Ok(value)
}

fn decode_xml(mut text: &str) -> String {
    let mut decoded = String::with_capacity(text.len());
    while let Some((start, rest)) = text.split_once('&') {
        decoded.push_str(start);
        text = rest;
        if let Some(end) = rest.bytes().take(12).position(|b| b == b';') {
            let code = &rest[..end];
            let scalar = match code {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => code
                    .strip_prefix("#x")
                    .and_then(|s| u32::from_str_radix(s, 16).ok())
                    .or_else(|| code.strip_prefix('#')?.parse::<u32>().ok())
                    .and_then(char::from_u32),
            };
            if let Some(c) = scalar {
                decoded.push(c);
                text = &rest[code.len() + 1..];
                continue;
            }
        }
        decoded.push('&');
    }
    decoded.push_str(text);
    decoded
}

fn text_content(line: &str) -> Option<String> {
    let start = line.find('>')? + 1;
    let end = line.rfind("</text>")?;
    let mut plain = String::new();
    let mut inside_tag = false;
    for character in line[start..end].chars() {
        match character {
            '<' => inside_tag = true,
            '>' => inside_tag = false,
            _ if !inside_tag => plain.push(character),
            _ => {}
        }
    }
    Some(decode_xml(&plain))
}

// Computer Modern sometimes places a spacing accent just before the vowel
// in a separate, overlapping text object. Join only a plausible overprint.
fn accent_join(left: &str, right: &str, gap: f64, size: f64) -> Option<String> {
    if !(-size..=1.0).contains(&gap) {
        return None;
    }
    let (stem, accent) = left
        .trim_end()
        .split_at_checked(left.trim_end().char_indices().next_back()?.0)?;
    let mark = match accent {
        "¨" => '\u{308}',
        "´" => '\u{301}',
        "ˆ" => '\u{302}',
        "˜" => '\u{303}',
        "ˇ" => '\u{30c}',
        "¯" => '\u{304}',
        _ => return None,
    };
    let mut rest = right.trim().chars();
    let letter = rest.next()?;
    let combined = unicode_normalization::char::compose(letter, mark)?;
    Some(format!("{stem}{combined}{}", rest.as_str()))
}

fn split_section_prefix(left: &RawLine, right: &RawLine, gap: f64) -> bool {
    let size = left.size.max(right.size);
    if !(0.0..=size * 1.6).contains(&gap)
        || left.size.min(right.size) < size * 0.8
        || (left.bottom - right.bottom).abs() > size * 0.35
    {
        return false;
    }
    let prefix = left.text.trim().trim_start_matches('§').trim();
    (left.text.trim().starts_with('§') || prefix.contains('.'))
        && prefix.bytes().any(|b| b.is_ascii_digit())
        && prefix
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'.' || b == b' ')
        && right
            .text
            .trim_start()
            .chars()
            .next()
            .is_some_and(char::is_uppercase)
}

// PDF text objects can end in the middle of a word. Respect explicit
// whitespace, and require a narrow gap in em units before joining letters.
fn tight_join(left: &RawLine, right: &RawLine, gap: f64) -> bool {
    if left.text.ends_with(char::is_whitespace) || right.text.starts_with(char::is_whitespace) {
        return false;
    }
    let (Some(a), Some(b)) = (left.text.chars().next_back(), right.text.chars().next()) else {
        return false;
    };
    let em = left.size.min(right.size);
    if em <= 0. || gap > 0.16 * em {
        return false;
    }
    if matches!(b, ',' | '.' | ';' | ':' | '?' | '!' | ')' | ']') || matches!(a, '(' | '[') {
        return true;
    }
    if left.font != right.font || (left.size - right.size).abs() > 0.25 {
        return false;
    }
    if a == '.'
        && b.is_ascii_digit()
        && left
            .text
            .split_whitespace()
            .next_back()
            .is_some_and(|s| s.bytes().all(|ch| ch.is_ascii_digit() || ch == b'.'))
    {
        return true;
    }
    gap <= 0.12 * em
        && ((a.is_alphabetic() && (b.is_lowercase() || b == '-'))
            || (a == '-' && b.is_alphabetic())
            || (a.is_ascii_digit() && b.is_ascii_digit()))
}

pub(crate) fn merge_fragments(mut lines: Vec<RawLine>) -> Vec<RawLine> {
    lines.sort_by(|left, right| {
        left.page
            .cmp(&right.page)
            .then_with(|| left.top.total_cmp(&right.top))
            .then_with(|| left.x0.total_cmp(&right.x0))
    });
    let mut clusters: Vec<Vec<RawLine>> = Vec::new();
    let mut page_cluster_start = 0usize;
    let mut current_page = 0u32;
    for line in lines {
        if line.page != current_page {
            current_page = line.page;
            page_cluster_start = clusters.len();
        }
        let matching = clusters[page_cluster_start..]
            .iter()
            .rposition(|cluster| {
                let sample = &cluster[0];
                let overlap = sample.bottom.min(line.bottom) - sample.top.max(line.top);
                let minimum_height = (sample.bottom - sample.top)
                    .min(line.bottom - line.top)
                    .max(1.0);
                overlap / minimum_height >= 0.45
                    || (sample.top - line.top).abs() <= 2.0
                    || (sample.bottom - line.bottom).abs() <= 2.0
            })
            .map(|offset| page_cluster_start + offset);
        if let Some(index) = matching {
            clusters[index].push(line);
        } else {
            clusters.push(vec![line]);
        }
    }
    let mut merged = Vec::new();
    for mut cluster in clusters {
        cluster.sort_by(|left, right| left.x0.total_cmp(&right.x0));
        let mut row: Vec<RawLine> = Vec::new();
        for line in cluster {
            if let Some(previous) = row.last_mut() {
                let gap = line.x0 - previous.x1;
                let crosses_midpoint =
                    previous.x1 < line.page_width / 2.0 && line.x0 > line.page_width / 2.0;
                let same_style =
                    previous.font == line.font && (previous.size - line.size).abs() <= 0.2;
                // A detached page number at the end of one TOC column must
                // not be swallowed by the next column's first word.
                if gap > previous.size * 1.3
                    && previous.text.trim().parse::<u32>().is_ok()
                    && previous.x0 > previous.page_width * 0.25
                {
                    row.push(line);
                    continue;
                }
                let joined = accent_join(&previous.text, &line.text, gap, previous.size);
                if previous.page == line.page
                    && (joined.is_some()
                        || split_section_prefix(previous, &line, gap)
                        || (same_style && (-1.0..=18.0).contains(&gap))
                        || (-1.0..=6.0).contains(&gap))
                    && !(crosses_midpoint && gap > 6.0)
                {
                    let previous_length = previous.text.chars().count();
                    let line_length = line.text.chars().count();
                    if let Some(text) = joined {
                        previous.text = text;
                    } else {
                        if !tight_join(previous, &line, gap)
                            && !previous.text.ends_with(char::is_whitespace)
                            && !line.text.starts_with(char::is_whitespace)
                        {
                            previous.text.push(' ');
                        }
                        previous.text.push_str(&line.text);
                    }
                    previous.top = previous.top.min(line.top);
                    previous.x1 = previous.x1.max(line.x1);
                    previous.bottom = previous.bottom.max(line.bottom);
                    if line_length > previous_length {
                        previous.font = line.font;
                        previous.size = line.size;
                    }
                    continue;
                }
            }
            row.push(line);
        }
        for mut line in row {
            line.text = line.text.trim().to_owned();
            merged.push(line);
        }
    }
    merged.sort_by(|left, right| {
        left.page
            .cmp(&right.page)
            .then_with(|| left.top.total_cmp(&right.top))
            .then_with(|| left.x0.total_cmp(&right.x0))
    });
    merged
}

impl ExtractionBackend for PopplerBackend {
    fn extract(&self, pdf: &Path, first_page: u32, last_page: u32) -> Result<Vec<RawLine>, String> {
        if first_page == 0 || last_page < first_page {
            return Err("page range must be ascending and 1-based".into());
        }
        // pdftohtml accepts signed integers. Larger page numbers can
        // wrap to a negative value and silently select the entire book.
        let first_page = i32::try_from(first_page).map_err(|_| {
            format!("requested start page {first_page} exceeds the Poppler page limit")
        })?;
        let last_page = last_page.min(i32::MAX as u32);
        // Family-only XML strips names such as Helvetica-Bold, losing
        // smaller subheadings which rely on weight rather than size.
        let mut child = Command::new("pdftohtml")
            .args([
                "-q",
                "-i",
                "-xml",
                "-hidden",
                "-fontfullname",
                "-zoom",
                "1.0",
                "-f",
            ])
            .arg(first_page.to_string())
            .arg("-l")
            .arg(last_page.to_string())
            .arg("-stdout")
            .arg(std::path::absolute(pdf).map_err(|e| e.to_string())?)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("cannot launch pdftohtml: {error}"))?;
        let result = child
            .stdout
            .take()
            .ok_or_else(|| "pdftohtml stdout is unavailable".to_owned())
            .and_then(|stdout| self.read_lines(BufReader::new(stdout)));
        if result.is_err() {
            let _ = child.kill();
        }
        // Always reap the converter, including malformed XML and guard errors.
        let status = child.wait().map_err(|e| e.to_string())?;
        let lines = result?;
        if !status.success() {
            return Err(format!("pdftohtml exited with {status}"));
        }
        Ok(merge_fragments(lines))
    }
}

impl PopplerBackend {
    fn read_lines(&self, stdout: impl BufRead) -> Result<Vec<RawLine>, String> {
        let mut page = 0;
        let mut page_width = 0.0;
        let mut page_height = 0.0;
        let mut fonts: HashMap<String, (String, f64)> = HashMap::new();
        let mut lines = Vec::new();
        for source in stdout.lines() {
            let source = source.map_err(|error| error.to_string())?;
            let source = source.trim();
            if source.starts_with("<page ") {
                page = number(source, "number")? as u32;
                page_width = number(source, "width")?;
                page_height = number(source, "height")?;
            } else if source.starts_with("<fontspec ") {
                let id = attribute(source, "id")
                    .ok_or("fontspec missing id")?
                    .to_owned();
                let family = attribute(source, "family").unwrap_or("Unknown").to_owned();
                fonts.insert(id, (family, number(source, "size")?));
            } else if source.starts_with("<text ") {
                let font_id = attribute(source, "font").unwrap_or("");
                let (font, size) = fonts
                    .get(font_id)
                    .cloned()
                    .unwrap_or_else(|| ("Unknown".into(), 0.0));
                let x0 = number(source, "left")?;
                let top = number(source, "top")?;
                let width = number(source, "width")?;
                let height = number(source, "height")?;
                let text = text_content(source).unwrap_or_default();
                if !text.trim().is_empty() {
                    if self.max_lines.is_some_and(|limit| lines.len() >= limit) {
                        return Err(format!(
                            "extraction exceeded the configured {}-line memory guard",
                            self.max_lines.unwrap_or(0)
                        ));
                    }
                    lines.push(RawLine {
                        page,
                        text,
                        x0,
                        x1: x0 + width,
                        top,
                        bottom: top + height,
                        page_width,
                        page_height,
                        font,
                        size,
                        ink_density: None,
                        ocr_layer: false,
                    });
                }
            }
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poppler_rejects_wrapping_start_pages_before_launch() {
        let error = PopplerBackend::default()
            .extract(Path::new("unused.pdf"), i32::MAX as u32 + 1, u32::MAX)
            .unwrap_err();
        assert!(error.contains("exceeds the Poppler page limit"));
    }

    #[test]
    fn joins_overprinted_accents_without_eating_word_boundaries() {
        assert_eq!(
            accent_join("§ 4 Br¨", "ucken", -3.5, 12.0).as_deref(),
            Some("§ 4 Brücken")
        );
        assert_eq!(accent_join("Br¨", "ucken", 5.0, 12.0), None);
        assert_eq!(accent_join("D", "ata", -2.0, 12.0), None);
    }

    #[test]
    fn rejoins_split_words_without_losing_explicit_spaces() {
        let parts = [
            "2.",
            "1 ",
            "A ",
            "R",
            "eport on model",
            "s",
            ":",
            " Step",
            "-",
            "by",
            "-",
            "step",
        ];
        let lines = parts
            .into_iter()
            .enumerate()
            .map(|(i, text)| RawLine {
                page: 1,
                text: text.to_owned(),
                font: "Book".into(),
                size: 12.,
                x0: 20. + i as f64 * 15.,
                x1: 34. + i as f64 * 15.,
                top: 30.,
                bottom: 42.,
                page_width: 600.,
                page_height: 800.,
                ink_density: None,
                ocr_layer: false,
            })
            .collect();
        let rows = merge_fragments(lines);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].text, "2.1 A Report on models: Step-by-step");
        assert_eq!(decode_xml("&amp;lt;"), "&lt;");
        assert_eq!(
            decode_xml("&#167; &#x2014; &amp;#32; &other;"),
            "§ — &#32; &other;"
        );
        assert!(
            PopplerBackend::default()
                .read_lines(&b"<page number=\"NaN\""[..])
                .is_err()
        );
    }

    #[test]
    fn parses_attributes_and_entities() {
        assert_eq!(attribute(r#"<text top="12">x</text>"#, "top"), Some("12"));
        assert_eq!(
            text_content("<text>A &amp; B</text>").as_deref(),
            Some("A & B")
        );
        assert_eq!(
            text_content("<text><a href=\"x\">A</a> B</text>").as_deref(),
            Some("A B")
        );
    }

    #[test]
    fn poppler_extract_does_not_create_files_in_source_dir() {
        if Command::new("pdftohtml").arg("-v").output().is_err() {
            return;
        }
        use lopdf::{Document, Object, Stream, content::Content, content::Operation, dictionary};
        let unique = format!(
            "autotoc-poppler-no-side-effects-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        let pdf_path = dir.join("with_image.pdf");

        // Build a minimal 1-page PDF containing both text and an embedded RGB image XObject.
        // Without `-i`, `pdftohtml` writes extracted `.png`/`.jpg` files next to `with_image.pdf`.
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font_id = doc.add_object(dictionary! {
            "Type" => "Font",
            "Subtype" => "Type1",
            "BaseFont" => "Helvetica",
        });
        let img_pixels: Vec<u8> = vec![255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 0];
        let image_id = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject",
                "Subtype" => "Image",
                "Width" => 2,
                "Height" => 2,
                "ColorSpace" => "DeviceRGB",
                "BitsPerComponent" => 8,
            },
            img_pixels,
        ));
        let content = Content {
            operations: vec![
                Operation::new("q", vec![]),
                Operation::new(
                    "cm",
                    vec![
                        100.into(),
                        0.into(),
                        0.into(),
                        100.into(),
                        72.into(),
                        500.into(),
                    ],
                ),
                Operation::new("Do", vec![Object::Name(b"Im0".to_vec())]),
                Operation::new("Q", vec![]),
                Operation::new("BT", vec![]),
                Operation::new("Tf", vec![Object::Name(b"F1".to_vec()), 14.into()]),
                Operation::new("Td", vec![72.into(), 700.into()]),
                Operation::new("Tj", vec![Object::string_literal("Poppler Safety Test")]),
                Operation::new("ET", vec![]),
            ],
        };
        let content_id = doc.add_object(Stream::new(dictionary! {}, content.encode().unwrap()));
        let resources_id = doc.add_object(dictionary! {
            "Font" => dictionary! { "F1" => font_id },
            "XObject" => dictionary! { "Im0" => image_id },
        });
        let page_id = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => resources_id,
            "Contents" => content_id,
        });
        doc.objects.insert(
            pages_id,
            Object::Dictionary(dictionary! {
                "Type" => "Pages",
                "Kids" => vec![page_id.into()],
                "Count" => 1,
            }),
        );
        let catalog_id = doc.add_object(dictionary! {
            "Type" => "Catalog",
            "Pages" => pages_id,
        });
        doc.trailer.set("Root", catalog_id);
        doc.save(&pdf_path).unwrap();

        let backend = PopplerBackend::default();
        let lines = backend.extract(&pdf_path, 1, 1).unwrap();
        assert!(
            lines
                .iter()
                .any(|line| line.text.contains("Poppler Safety Test")),
            "expected text to be extracted: {lines:?}"
        );

        let entries: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            entries,
            vec!["with_image.pdf".to_string()],
            "pdftohtml must not create any side-effect files in the source PDF directory"
        );
    }
}
