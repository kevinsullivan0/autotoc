mod object_text;
use crate::{
    extract::{ExtractionBackend, RawLine, merge_fragments},
    toc_links::{intersect_crop_and_media, pdf_rect_to_visual},
};
use object_text::ObjectText;
use pdfium_render::prelude::*;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::{
    cell::RefCell,
    env,
    path::{Path, PathBuf},
};

thread_local! {
    static PDFIUM_INSTANCE: RefCell<Option<(PathBuf, Pdfium)>> = const { RefCell::new(None) };
}

struct Fragment {
    text: String,
    x0: f64,
    x1: f64,
    top: f64,
    bottom: f64,
    font: String,
    size: f64,
    pending_space: bool,
}

fn pdf_rect_array(rect: PdfRect) -> [f64; 4] {
    let x0 = rect.left().value as f64;
    let y0 = rect.bottom().value as f64;
    let x1 = rect.right().value as f64;
    let y1 = rect.top().value as f64;
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

fn quad_rect_array(quad: PdfQuadPoints) -> [f64; 4] {
    let x0 = quad.left().value as f64;
    let y0 = quad.bottom().value as f64;
    let x1 = quad.right().value as f64;
    let y1 = quad.top().value as f64;
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

/// Return `(visible_box, rotation_degrees, visual_width, visual_height)` for a PDFium page.
/// PDFium object/character bounds are in unrotated, unshifted PDF user space while
/// `page.width()` / `page.height()` are in cropped and rotated visual space.
fn page_box_and_rotation(page: &PdfPage) -> ([f64; 4], i64, f64, f64) {
    let rotation = match page.rotation() {
        Ok(PdfPageRenderRotation::Degrees90) => 90,
        Ok(PdfPageRenderRotation::Degrees180) => 180,
        Ok(PdfPageRenderRotation::Degrees270) => 270,
        _ => 0,
    };
    let raw_w = page.width().value as f64;
    let raw_h = page.height().value as f64;
    let fallback = if matches!(rotation, 90 | 270) {
        [0.0, 0.0, raw_h, raw_w]
    } else {
        [0.0, 0.0, raw_w, raw_h]
    };
    let media = page
        .boundaries()
        .media()
        .ok()
        .map(|b| pdf_rect_array(b.bounds))
        .unwrap_or(fallback);
    let crop = page
        .boundaries()
        .crop()
        .ok()
        .map(|b| pdf_rect_array(b.bounds));
    let visible = intersect_crop_and_media(crop, media);
    let w = (visible[2] - visible[0]).abs().max(1.0);
    let h = (visible[3] - visible[1]).abs().max(1.0);
    let (visual_w, visual_h) = if matches!(rotation, 90 | 270) {
        (h, w)
    } else {
        (w, h)
    };
    (visible, rotation, visual_w, visual_h)
}

fn finish_fragment(
    fragment: Option<Fragment>,
    output: &mut Vec<RawLine>,
    page_number: u32,
    page_width: f64,
    page_height: f64,
) {
    if let Some(fragment) = fragment
        && !fragment.text.trim().is_empty()
    {
        output.push(RawLine {
            page: page_number,
            text: fragment.text,
            x0: fragment.x0,
            x1: fragment.x1,
            top: fragment.top,
            bottom: fragment.bottom,
            page_width,
            page_height,
            font: fragment.font,
            size: fragment.size,
            ink_density: None,
            ocr_layer: false,
        });
    }
}

pub struct PdfiumBackend {
    pub library: PathBuf,
    pub max_lines: Option<usize>,
}

#[derive(Clone, Debug, Serialize)]
pub struct VisualRegion {
    pub page: u32,
    pub kind: String,
    pub x0: f64,
    pub x1: f64,
    pub top: f64,
    pub bottom: f64,
    pub evidence: Vec<String>,
}

impl PdfiumBackend {
    pub fn discover() -> Option<PathBuf> {
        let lib_name = Pdfium::pdfium_platform_library_name();
        if let Some(path) = env::var_os("AUTOTOC_PDFIUM_LIB").map(PathBuf::from)
            && path.is_file()
        {
            return Some(path);
        }
        if let Ok(executable) = env::current_exe()
            && let Some(directory) = executable.parent()
        {
            let sibling = directory.join(&lib_name);
            if sibling.is_file() {
                return Some(sibling);
            }
            // A development build can find the bootstrapped library from
            // its Cargo target directory. Never load code from the current
            // working directory of a user opening an unrelated document.
            for target in directory.ancestors().take(5) {
                if target.file_name().is_some_and(|s| s == "target")
                    && let Some(root) = target.parent()
                    && root.join("Cargo.toml").is_file()
                {
                    let candidate = root.join("vendor/pdfium/lib").join(&lib_name);
                    if candidate.is_file() {
                        return Some(candidate);
                    }
                }
            }
        }
        None
    }

    fn with_pdfium<R>(
        &self,
        operation: impl FnOnce(&Pdfium) -> Result<R, String>,
    ) -> Result<R, String> {
        PDFIUM_INSTANCE.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.is_none() {
                let bindings = Pdfium::bind_to_library(&self.library).map_err(|error| {
                    format!(
                        "cannot load PDFium from {}: {error}",
                        self.library.display()
                    )
                })?;
                *slot = Some((self.library.clone(), Pdfium::new(bindings)));
            }
            let (path, pdfium) = slot.as_ref().expect("PDFium initialized above");
            if path != &self.library {
                return Err(format!(
                    "PDFium is already initialized from {}; cannot switch to {} in one process",
                    path.display(),
                    self.library.display()
                ));
            }
            operation(pdfium)
        })
    }

    /// PDFium caches resources even after individual pages close. Release
    /// the document periodically but keep the file handle, so a path rename
    /// cannot splice pages from a different PDF into an extraction. Callers
    /// supply ascending page numbers, optionally through u32::MAX.
    fn visit_pages(
        &self,
        pdf: &Path,
        pages: impl IntoIterator<Item = u32>,
        mut visit: impl FnMut(u32, &PdfPage<'_>) -> Result<(), String>,
    ) -> Result<(), String> {
        const BATCH: usize = 64;
        self.with_pdfium(|pdfium| {
            let file = std::fs::File::open(pdf)
                .map_err(|err| format!("cannot open {}: {err}", pdf.display()))?;
            let open = || {
                pdfium
                    .load_pdf_from_reader(&file, None)
                    .map_err(|err| format!("PDFium cannot open {}: {err}", pdf.display()))
            };
            let mut document = open()?;
            let count = document.pages().len() as u32;
            for (index, number) in pages.into_iter().enumerate() {
                if number == 0 || (index == 0 && number > count) {
                    return Err(format!(
                        "requested start page {number}, but the PDF has {count} pages"
                    ));
                }
                if number > count {
                    break;
                }
                if index > 0 && index.is_multiple_of(BATCH) {
                    drop(document);
                    document = open()?;
                    if document.pages().len() as u32 != count {
                        return Err("PDF page count changed during extraction".into());
                    }
                }
                let page = document
                    .pages()
                    .get((number - 1) as PdfPageIndex)
                    .map_err(|err| err.to_string())?;
                visit(number, &page)?;
            }
            Ok(())
        })
    }

    pub fn analyze_regions(
        &self,
        pdf: &Path,
        first_page: u32,
        last_page: u32,
        lines: &[RawLine],
    ) -> Result<Vec<VisualRegion>, String> {
        let mut regions = Vec::new();
        let mut by_page: HashMap<u32, Vec<&RawLine>> = HashMap::new();
        for line in lines {
            by_page.entry(line.page).or_default().push(line);
        }
        self.visit_pages(pdf, first_page..=last_page, |page_number, page| {
            let (page_box, rotation, width, height) = page_box_and_rotation(page);
            let mut table_paths: Vec<(f64, f64, f64, f64)> = Vec::new();
            for object in page.objects().iter() {
                let classified = match &object {
                    PdfPageObject::Image(_) => {
                        Some(("figure", "PDFium image page object".to_string()))
                    }
                    PdfPageObject::XObjectForm(form) => {
                        let mut images = 0;
                        let mut paths = 0;
                        let mut texts = 0;
                        for child in form.iter() {
                            match child {
                                PdfPageObject::Image(_) => images += 1,
                                PdfPageObject::Path(_) => paths += 1,
                                PdfPageObject::Text(_) => texts += 1,
                                _ => {}
                            }
                        }
                        let kind = if images > 0 || paths >= 4 {
                            "figure"
                        } else {
                            "form_xobject"
                        };
                        Some((
                            kind,
                            format!(
                                "form contains {images} images, {paths} paths, {texts} text objects"
                            ),
                        ))
                    }
                    PdfPageObject::Path(_) => {
                        if let Ok(bounds) = object.bounds() {
                            let (vx0, vtop, vx1, vbot) =
                                pdf_rect_to_visual(quad_rect_array(bounds), page_box, rotation);
                            let object_width = vx1 - vx0;
                            let object_height = vbot - vtop;
                            if (object_width >= width * 0.08 && object_height <= 3.0)
                                || (object_height >= height * 0.04 && object_width <= 3.0)
                            {
                                table_paths.push((vx0, vtop, vx1, vbot));
                            }
                        }
                        None
                    }
                    _ => None,
                };
                let Some((kind, evidence)) = classified else {
                    continue;
                };
                let bounds = object.bounds().map_err(|error| error.to_string())?;
                let (vx0, vtop, vx1, vbot) =
                    pdf_rect_to_visual(quad_rect_array(bounds), page_box, rotation);
                let area = (vx1 - vx0) * (vbot - vtop);
                if area < width * height * 0.005 {
                    continue;
                }
                let kind = if kind == "figure" && area >= width * height * 0.80 {
                    "page_image"
                } else {
                    kind
                };
                regions.push(VisualRegion {
                    page: page_number,
                    kind: kind.into(),
                    x0: vx0,
                    x1: vx1,
                    top: vtop,
                    bottom: vbot,
                    evidence: vec![evidence],
                });
            }
            if table_paths.len() >= 4 {
                let x0 = table_paths
                    .iter()
                    .map(|(vx0, _, _, _)| *vx0)
                    .fold(f64::INFINITY, f64::min);
                let x1 = table_paths
                    .iter()
                    .map(|(_, _, vx1, _)| *vx1)
                    .fold(f64::NEG_INFINITY, f64::max);
                let top = table_paths
                    .iter()
                    .map(|(_, vtop, _, _)| *vtop)
                    .fold(f64::INFINITY, f64::min);
                let bottom = table_paths
                    .iter()
                    .map(|(_, _, _, vbot)| *vbot)
                    .fold(f64::NEG_INFINITY, f64::max);
                regions.push(VisualRegion {
                    page: page_number,
                    kind: "table".into(),
                    x0,
                    x1,
                    top,
                    bottom,
                    evidence: vec![format!("{} aligned vector rules", table_paths.len())],
                });
            }
            let sidebar_lines: Vec<_> = by_page
                .remove(&page_number)
                .unwrap_or_default()
                .into_iter()
                .filter(|line| {
                    (line.x1 - line.x0) <= width * 0.30
                        && ((line.x0 + line.x1) / 2.0 <= width * 0.22
                            || (line.x0 + line.x1) / 2.0 >= width * 0.78)
                })
                .collect();
            if sidebar_lines.len() >= 3 {
                regions.push(VisualRegion {
                    page: page_number,
                    kind: "sidebar".into(),
                    x0: sidebar_lines
                        .iter()
                        .map(|line| line.x0)
                        .fold(f64::INFINITY, f64::min),
                    x1: sidebar_lines
                        .iter()
                        .map(|line| line.x1)
                        .fold(f64::NEG_INFINITY, f64::max),
                    top: sidebar_lines
                        .iter()
                        .map(|line| line.top)
                        .fold(f64::INFINITY, f64::min),
                    bottom: sidebar_lines
                        .iter()
                        .map(|line| line.bottom)
                        .fold(f64::NEG_INFINITY, f64::max),
                    evidence: vec![format!("{} narrow margin lines", sidebar_lines.len())],
                });
            }
            Ok(())
        })?;
        let mut occurrences: HashMap<(i64, i64, i64, i64), HashSet<u32>> = HashMap::new();
        for region in &regions {
            if matches!(region.kind.as_str(), "figure" | "form_xobject") {
                occurrences
                    .entry((
                        (region.x0 / 4.0).round() as i64,
                        (region.x1 / 4.0).round() as i64,
                        (region.top / 4.0).round() as i64,
                        (region.bottom / 4.0).round() as i64,
                    ))
                    .or_default()
                    .insert(region.page);
            }
        }
        for region in &mut regions {
            let key = (
                (region.x0 / 4.0).round() as i64,
                (region.x1 / 4.0).round() as i64,
                (region.top / 4.0).round() as i64,
                (region.bottom / 4.0).round() as i64,
            );
            if occurrences.get(&key).is_some_and(|pages| pages.len() >= 3) {
                region.kind = "repeated_stamp".into();
                region
                    .evidence
                    .push("same object geometry on at least three pages".into());
            }
        }
        Ok(regions)
    }

    pub fn annotate_ink_density(&self, pdf: &Path, lines: &mut [RawLine]) -> Result<(), String> {
        let mut by_page: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for (index, line) in lines.iter().enumerate() {
            by_page.entry(line.page).or_default().push(index);
        }
        self.visit_pages(pdf, by_page.keys().copied(), |page_number, page| {
            let target_width = page.width().value.round().max(1.0) as i32;
            let bitmap = page
                .render_with_config(
                    &PdfRenderConfig::new()
                        .set_target_width(target_width)
                        .set_maximum_width(4096)
                        .set_maximum_height(4096),
                )
                .map_err(|error| error.to_string())?;
            let pixels = bitmap.as_rgba_bytes();
            let bitmap_width = bitmap.width().max(1) as usize;
            let bitmap_height = bitmap.height().max(1) as usize;
            let page_width = page.width().value.max(1.0) as f64;
            let page_height = page.height().value.max(1.0) as f64;
            let scale_x = bitmap_width as f64 / page_width;
            let scale_y = bitmap_height as f64 / page_height;
            for &index in &by_page[&page_number] {
                let line = &mut lines[index];
                let x0 = (line.x0 * scale_x).floor().clamp(0.0, bitmap_width as f64) as usize;
                let x1 = (line.x1 * scale_x).ceil().clamp(0.0, bitmap_width as f64) as usize;
                let y0 = (line.top * scale_y)
                    .floor()
                    .clamp(0.0, bitmap_height as f64) as usize;
                let y1 = (line.bottom * scale_y)
                    .ceil()
                    .clamp(0.0, bitmap_height as f64) as usize;
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                let mut dark = 0usize;
                let mut count = 0usize;
                for y in y0..y1 {
                    for x in x0..x1 {
                        let offset = (y * bitmap_width + x) * 4;
                        if offset + 2 >= pixels.len() {
                            continue;
                        }
                        let luminance = (pixels[offset] as u32 * 21
                            + pixels[offset + 1] as u32 * 72
                            + pixels[offset + 2] as u32 * 7)
                            / 100;
                        dark += usize::from(luminance < 180);
                        count += 1;
                    }
                }
                if count > 0 {
                    line.ink_density = Some(dark as f64 / count as f64);
                }
            }
            Ok(())
        })
    }
}

/// Text bound to a form is in the form's coordinate system. A page may have
/// top-level running headers while the entire body lives inside nested forms.
struct PageText<'a> {
    index: ObjectText,
    text: &'a PdfPageText<'a>,
    page: u32,
    bounds: [f64; 4],
    rotation: i64,
    width: f64,
    height: f64,
    max_lines: usize,
}

impl PageText<'_> {
    fn collect(
        &mut self,
        object: &PdfPageObject<'_>,
        parent: PdfMatrix,
        depth: u8,
        output: &mut Vec<RawLine>,
    ) -> Result<(), String> {
        if let PdfPageObject::XObjectForm(form) = object {
            if depth >= 32 {
                return Err(format!("form nesting limit exceeded on page {}", self.page));
            }
            let transform = form.matrix().map_err(|e| e.to_string())?.multiply(parent);
            for child in form.iter() {
                self.collect(&child, transform, depth + 1, output)?;
            }
        } else if let Some(text) = object.as_text_object() {
            let bounds = text.bounds();
            let content = bounds
                .as_ref()
                .ok()
                .and_then(|b| self.index.take(*b))
                .unwrap_or_else(|| self.text.for_object(text));
            if content.trim().is_empty() {
                return Ok(());
            }
            if output.len() >= self.max_lines {
                return Err(format!(
                    "extraction exceeded the configured {}-line memory guard",
                    self.max_lines
                ));
            }
            let mut bounds = bounds.map_err(|e| e.to_string())?;
            let mut size = text.scaled_font_size().value;
            if depth > 0 {
                bounds = bounds.transform(parent);
                size *= parent.c().hypot(parent.d());
            }
            let (x0, top, x1, bottom) =
                pdf_rect_to_visual(quad_rect_array(bounds), self.bounds, self.rotation);
            output.push(RawLine {
                page: self.page,
                text: content,
                x0,
                x1,
                top,
                bottom,
                page_width: self.width,
                page_height: self.height,
                font: text.font().name(),
                size: f64::from(size),
                ink_density: None,
                ocr_layer: false,
            });
        }
        Ok(())
    }
}

impl ExtractionBackend for PdfiumBackend {
    fn extract(&self, pdf: &Path, first_page: u32, last_page: u32) -> Result<Vec<RawLine>, String> {
        if first_page == 0 || last_page < first_page {
            return Err("page range must be ascending and 1-based".into());
        }
        let mut result = Vec::new();
        self.visit_pages(pdf, first_page..=last_page, |page_number, page| {
            let (page_box, rotation, page_width, page_height) = page_box_and_rotation(page);
            let page_start = result.len();
            let page_text = page.text().map_err(|error| error.to_string())?;
            let limit = self.max_lines.unwrap_or(usize::MAX);
            let mut collector = PageText {
                index: ObjectText::build(page, &page_text, limit.saturating_sub(page_start))
                    .unwrap_or_default(),
                text: &page_text,
                page: page_number,
                bounds: page_box,
                rotation,
                width: page_width,
                height: page_height,
                max_lines: limit,
            };
            let mut image_backed = false;
            for object in page.objects().iter() {
                if !image_backed
                    && matches!(object, PdfPageObject::Image(_))
                    && let Ok(bounds) = object.bounds()
                {
                    let (x0, top, x1, bottom) =
                        pdf_rect_to_visual(quad_rect_array(bounds), page_box, rotation);
                    let w = (x1.min(page_width) - x0.max(0.)).max(0.);
                    let h = (bottom.min(page_height) - top.max(0.)).max(0.);
                    image_backed = w * h >= page_width * page_height * 0.80;
                }
                collector.collect(&object, PdfMatrix::IDENTITY, 0, &mut result)?;
            }
            // Some OCR layers expose text only through the character API.
            if result.len() == page_start {
                let mut fragment: Option<Fragment> = None;
                for character in page_text.chars().iter() {
                    if result.len() > collector.max_lines {
                        return Err(format!(
                            "extraction exceeded the configured {}-line memory guard",
                            collector.max_lines
                        ));
                    }
                    let Some(value) = character.unicode_char() else {
                        continue;
                    };
                    if value.is_control() && !matches!(value, '\r' | '\n') {
                        continue;
                    }
                    if matches!(value, '\r' | '\n') {
                        finish_fragment(
                            fragment.take(),
                            &mut result,
                            page_number,
                            page_width,
                            page_height,
                        );
                        continue;
                    }
                    if value.is_whitespace() {
                        if let Some(current) = fragment.as_mut() {
                            current.pending_space = true;
                        }
                        continue;
                    }
                    let bounds = character
                        .tight_bounds()
                        .or_else(|_| character.loose_bounds())
                        .map_err(|error| error.to_string())?;
                    let (x0, top, x1, bottom) =
                        pdf_rect_to_visual(pdf_rect_array(bounds), page_box, rotation);
                    let font = character.font_name();
                    let size = character.scaled_font_size().value as f64;
                    let starts_new = fragment.as_ref().is_some_and(|current| {
                        (current.top - top).abs() > current.size.max(size) * 0.65
                            || x0 + 2.0 < current.x1
                            || current.font != font
                            || (current.size - size).abs() > 0.25
                    });
                    if starts_new {
                        finish_fragment(
                            fragment.take(),
                            &mut result,
                            page_number,
                            page_width,
                            page_height,
                        );
                    }
                    let current = fragment.get_or_insert_with(|| Fragment {
                        text: String::new(),
                        x0,
                        x1,
                        top,
                        bottom,
                        font: font.clone(),
                        size,
                        pending_space: false,
                    });
                    if current.pending_space && !current.text.is_empty() {
                        current.text.push(' ');
                    }
                    current.pending_space = false;
                    current.text.push(value);
                    current.x1 = current.x1.max(x1);
                    current.top = current.top.min(top);
                    current.bottom = current.bottom.max(bottom);
                }
                finish_fragment(
                    fragment.take(),
                    &mut result,
                    page_number,
                    page_width,
                    page_height,
                );
            }
            if image_backed {
                for line in &mut result[page_start..] {
                    line.ocr_layer = true;
                }
            }
            Ok(())
        })?;
        if self.max_lines.is_some_and(|limit| result.len() > limit) {
            return Err(format!(
                "extraction exceeded the configured {}-line memory guard",
                self.max_lines.unwrap_or(0)
            ));
        }
        Ok(merge_fragments(result))
    }
}
