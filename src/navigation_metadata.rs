//! A read-only view for page trees, labels, outlines and existing links.
//! The writer and OCR planner need the full document, including images.
use lopdf::{Document, LoadOptions, Object};
use std::path::Path;

pub(super) struct NavigationMetadata(Document);

fn options() -> LoadOptions {
    LoadOptions::with_filter(|id, object| {
        // Page contents, fonts and images can take most of the file. The
        // parser still needs object streams to unpack compressed dictionaries.
        if let Object::Stream(stream) = object
            && !stream.dict.has_type(b"ObjStm")
            && !stream.dict.has_type(b"XRef")
        {
            return None;
        }
        Some((id, object.clone()))
    })
}

impl NavigationMetadata {
    pub(super) fn load(path: &Path) -> Result<Self, String> {
        Document::load_with_options(path, options())
            .map(Self)
            .map_err(|err| format!("cannot read PDF metadata for {}: {err}", path.display()))
    }

    pub(super) fn from_bytes(bytes: &[u8]) -> Result<Self, String> {
        Document::load_mem_with_options(bytes, options())
            .map(Self)
            .map_err(|err| format!("cannot read PDF metadata: {err}"))
    }

    pub(super) fn document(&self) -> &Document {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_compressed_page_trees_and_ignore_content_streams() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("test_fixtures/printed_toc.pdf");
        let bytes = std::fs::read(&path).unwrap();
        let full = Document::load_mem(&bytes).unwrap();
        let pages = full.get_pages();
        assert!(!pages.is_empty());
        let content = full.get_page_contents(pages[&1]);
        assert!(!content.is_empty());
        for view in [
            NavigationMetadata::load(&path).unwrap(),
            NavigationMetadata::from_bytes(&bytes).unwrap(),
        ] {
            let pdf = view.document();
            assert_eq!(pdf.get_pages(), pages);
            assert_eq!(pdf.catalog().unwrap(), full.catalog().unwrap());
            for page in pages.values() {
                assert_eq!(
                    pdf.get_dictionary(*page).unwrap(),
                    full.get_dictionary(*page).unwrap()
                );
            }
            for id in &content {
                assert!(pdf.get_object(*id).is_err());
                assert!(full.get_object(*id).unwrap().as_stream().is_ok());
            }
        }
    }
}
