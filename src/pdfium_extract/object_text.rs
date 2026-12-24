use pdfium_render::prelude::*;
use std::collections::HashMap;

// PDFium's per-object text call scans the entire page, twice. The safe bindings
// don't expose a stable object ID. Match exact local bounds only after proving
// uniqueness across ALL text objects (including nested and reused forms).
type BoundsKey = [u32; 4];

fn bounds_key(bounds: PdfQuadPoints) -> Option<BoundsKey> {
    let coords = [bounds.left(), bounds.bottom(), bounds.right(), bounds.top()].map(|p| p.value);
    coords
        .iter()
        .all(|v| v.is_finite())
        .then(|| coords.map(|v| if v == 0. { 0 } else { v.to_bits() }))
}

// Be conservative about reordering, controls and non-BMP code units.
fn simple_scalar(c: char) -> bool {
    !c.is_control()
        && !matches!(
            c,
            '\u{590}'..='\u{8ff}'
                | '\u{200e}'..='\u{200f}'
                | '\u{202a}'..='\u{202e}'
                | '\u{2066}'..='\u{2069}'
                | '\u{fb1d}'..='\u{fdff}'
                | '\u{fe70}'..='\u{feff}'
                | '\u{10000}'..
        )
}

#[derive(Default)]
pub(super) struct ObjectText(HashMap<BoundsKey, Option<String>>);

impl ObjectText {
    fn register(
        &mut self,
        object: &PdfPageObject<'_>,
        depth: u8,
        budget: &mut usize,
    ) -> Option<()> {
        *budget = budget.checked_sub(1)?;
        if let PdfPageObject::XObjectForm(form) = object {
            if depth >= 32 {
                return None;
            }
            for child in form.iter() {
                self.register(&child, depth + 1, budget)?;
            }
        } else if let Some(text) = object.as_text_object() {
            self.0
                .entry(bounds_key(text.bounds().ok()?)?)
                .and_modify(|entry| *entry = None)
                .or_insert_with(|| Some(String::new()));
        }
        Some(())
    }

    pub(super) fn build(
        page: &PdfPage<'_>,
        text: &PdfPageText<'_>,
        remaining: usize,
    ) -> Option<Self> {
        // Index one page at a time. On tiny or unusually dense pages, keep
        // using PDFium's reference implementation without a second allocation.
        if !(64..=100_000).contains(&text.len()) || remaining < 16 {
            return None;
        }
        let mut index = Self::default();
        let mut budget = 32_768;
        for object in page.objects().iter() {
            index.register(&object, 0, &mut budget)?;
        }
        if !(16..=remaining).contains(&index.0.len()) {
            return None;
        }
        let mut previous = None;
        for ch in text.chars().iter() {
            let value = ch.unicode_char();
            let key = match ch.text_object() {
                Ok(owner) => bounds_key(owner.bounds().ok()?)?,
                Err(_) => {
                    // PDFium attaches synthetic word separators to the
                    // preceding run, but never carries them across a newline.
                    match value {
                        Some(' ') if previous.is_some() => previous?,
                        Some(' ' | '\r' | '\n') => {
                            previous = None;
                            continue;
                        }
                        _ => return None,
                    }
                }
            };
            // The leading space of one object can also appear at the end of
            // its predecessor in GetText. This can change the dominant style
            // of a joined line. Ask PDFium rather than guessing which owns it.
            if let Some(last) = previous
                && last != key
                && value == Some(' ')
            {
                *index.0.get_mut(&last)? = None;
            }
            let entry = index.0.get_mut(&key)?;
            if let Some(content) = entry {
                // A disjoint re-entry, BiDi reordering or a UTF-16 surrogate
                // can make the character enumeration differ from GetText.
                if (previous == Some(key) || content.is_empty())
                    && let Some(c) = value.filter(|&c| simple_scalar(c))
                {
                    content.push(c);
                } else {
                    *entry = None;
                }
            }
            previous = Some(key);
        }
        Some(index)
    }

    pub(super) fn take(&mut self, bounds: PdfQuadPoints) -> Option<String> {
        self.0
            .get_mut(&bounds_key(bounds)?)?
            .take()
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdfium_extract::PdfiumBackend;
    use lopdf::{Document, Stream, dictionary};

    fn spaced_objects() -> Vec<u8> {
        // Exact overprints, plus a leading space owned by the next run.
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let mut content = String::from(
            "BT /F 12 Tf 50 740 Td (Same) Tj ET\nBT /F 12 Tf 50 740 Td (Same) Tj ET\n",
        );
        for i in 0..24 {
            let y = 700 - i * 20;
            content.push_str(&format!(
                "BT /F 12 Tf 50 {y} Td (Word) Tj ( boundary {i}) Tj ET\n"
            ));
        }
        let stream = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let font = doc.add_object(dictionary! {
            "Type"=>"Font", "Subtype"=>"Type1", "BaseFont"=>"Helvetica"
        });
        let page = doc.add_object(dictionary! {
            "Type"=>"Page","Parent"=>pages,"Contents"=>stream,
            "MediaBox"=>vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources"=>dictionary!{"Font"=>dictionary!{"F"=>font}}
        });
        doc.objects.insert(
            pages,
            dictionary! {
                "Type"=>"Pages","Count"=>1,"Kids"=>vec![page.into()]
            }
            .into(),
        );
        let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", root);
        let mut bytes = Vec::new();
        doc.save_to(&mut bytes).unwrap();
        bytes
    }

    #[test]
    fn indexed_text_agrees_with_pdfium_including_whitespace() {
        let Some(library) = PdfiumBackend::discover() else {
            return;
        };
        let backend = PdfiumBackend {
            library,
            max_lines: None,
        };
        backend
            .with_pdfium(|pdfium| {
                let bytes = spaced_objects();
                let mut hits = 0;
                for (i, source) in [
                    &bytes[..],
                    include_bytes!("../../test_fixtures/printed_toc.pdf"),
                    include_bytes!("../../test_fixtures/two_column.pdf"),
                    include_bytes!("../../test_fixtures/ocr_scan.pdf"),
                ]
                .into_iter()
                .enumerate()
                {
                    let doc = pdfium.load_pdf_from_byte_slice(source, None).unwrap();
                    for page in doc.pages().iter() {
                        let text = page.text().unwrap();
                        assert!(ObjectText::build(&page, &text, 1).is_none());
                        let Some(mut index) = ObjectText::build(&page, &text, 10_000) else {
                            assert_ne!(i, 0);
                            continue;
                        };
                        let mut page_hits = 0;
                        for (n, obj) in page.objects().iter().enumerate() {
                            let Some(run) = obj.as_text_object() else {
                                continue;
                            };
                            let indexed = index.take(run.bounds().unwrap());
                            if i == 0 && n < 2 {
                                assert!(indexed.is_none(), "overprinted objects must fall back");
                            }
                            if let Some(content) = indexed {
                                page_hits += 1;
                                assert_eq!(content, text.for_object(run));
                            }
                        }
                        if i == 0 {
                            assert!(page_hits >= 20, "spaced text should still benefit");
                        }
                        hits += page_hits;
                    }
                }
                assert!(hits > 100, "the comparison must exercise the fast path");
                Ok(())
            })
            .unwrap();
    }
}
