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
    attribute(line, name)
        .ok_or_else(|| format!("missing {name} attribute"))?
        .parse::<f64>()
        .map_err(|error| error.to_string())
}

fn decode_xml(text: &str) -> String {
    text.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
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
                if previous.page == line.page
                    && ((same_style && (-1.0..=18.0).contains(&gap)) || (-1.0..=6.0).contains(&gap))
                    && !(crosses_midpoint && gap > 6.0)
                {
                    let previous_length = previous.text.chars().count();
                    let line_length = line.text.chars().count();
                    previous.text.push(' ');
                    previous.text.push_str(line.text.trim());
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
        merged.extend(row);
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
        let mut child = Command::new("pdftohtml")
            .args(["-q", "-i", "-xml", "-hidden", "-zoom", "1.0", "-f"])
            .arg(first_page.to_string())
            .arg("-l")
            .arg(last_page.to_string())
            .arg("-stdout")
            .arg(pdf)
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| format!("cannot launch pdftohtml: {error}"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or("pdftohtml stdout is unavailable")?;
        let mut page = 0;
        let mut page_width = 0.0;
        let mut page_height = 0.0;
        let mut fonts: HashMap<String, (String, f64)> = HashMap::new();
        let mut lines = Vec::new();
        for source in BufReader::new(stdout).lines() {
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
                        let _ = child.kill();
                        let _ = child.wait();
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
                    });
                }
            }
        }
        let status = child.wait().map_err(|error| error.to_string())?;
        if !status.success() {
            return Err(format!("pdftohtml exited with {status}"));
        }
        Ok(merge_fragments(lines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
