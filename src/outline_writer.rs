use crate::{
    ir::Candidate,
    toc_links::{self, TocLinkMode, TocLinkPlan, TocLinkStyle, TocLinkWriteReport},
};
use crate::{outlines, output::Pending};
use lopdf::Document;
use std::{fs::File, io, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExistingOutlineMode {
    Error,
    Replace,
    Preserve,
    Merge,
}

#[derive(Clone, Debug, Default)]
pub struct WriteReport {
    pub bookmarks_written: usize,
    pub outline_preserved: bool,
    pub toc_links: Option<TocLinkWriteReport>,
}

/// Detect signature dictionaries without claiming to validate their signatures.
pub fn has_signature(document: &Document) -> bool {
    // Every indirect object is already in this table. Walk only inline
    // children here, so a direct /V under a form field isn't overlooked
    // and cyclic references can't send the traversal back to the root.
    use lopdf::Object;
    let mut pending = Vec::new();
    for object in document.objects.values() {
        pending.push(object);
        while let Some(obj) = pending.pop() {
            let dict = match obj {
                Object::Dictionary(dict) => dict,
                Object::Array(items) => {
                    pending.extend(
                        items
                            .iter()
                            .filter(|o| matches!(o, Object::Array(_) | Object::Dictionary(_))),
                    );
                    continue;
                }
                _ => continue,
            };
            if dict.has(b"ByteRange") && dict.has(b"Contents") {
                return true;
            }
            pending.extend(dict.iter().filter_map(|(_, value)| {
                matches!(value, Object::Array(_) | Object::Dictionary(_)).then_some(value)
            }));
        }
    }
    false
}

pub fn rewrite_allowed(document: &Document) -> Result<(), String> {
    if document.is_encrypted() || document.was_encrypted() || document.trailer.has(b"Encrypt") {
        return Err("cannot rewrite an encrypted PDF; use an unencrypted copy".into());
    }
    if has_signature(document) {
        return Err("rewriting would invalidate a PDF signature; use an unsigned copy".into());
    }
    Ok(())
}

fn copy_new(input: &Path, output: &Path) -> Result<(), String> {
    Pending::stage(output, |file| {
        let mut source = File::open(input).map_err(|e| e.to_string())?;
        io::copy(&mut source, file).map_err(|e| e.to_string())?;
        Ok(())
    })?
    .publish()
}

pub fn inject(
    input: &Path,
    output: &Path,
    candidates: &[Candidate],
    mode: ExistingOutlineMode,
) -> Result<(), String> {
    inject_with_toc_links(input, output, candidates, mode, None, None).map(|_| ())
}

pub fn inject_with_toc_links(
    input: &Path,
    output: &Path,
    candidates: &[Candidate],
    mode: ExistingOutlineMode,
    preloaded: Option<Document>,
    toc_links_request: Option<(&TocLinkPlan, TocLinkMode, TocLinkStyle)>,
) -> Result<WriteReport, String> {
    if input == output {
        return Err("output must differ from input PDF".into());
    }
    if output.symlink_metadata().is_ok() {
        return Err(format!("refusing to overwrite {}", output.display()));
    }
    let mut document = match preloaded {
        Some(doc) => doc,
        None => Document::load(input).map_err(|error| error.to_string())?,
    };
    let has_outline = document
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get(b"Outlines").ok())
        .is_some();
    if has_outline && mode == ExistingOutlineMode::Error {
        return Err("input already has bookmarks; choose --preserve-existing, --merge-existing, or --replace-existing".into());
    }

    if candidates.is_empty() && !has_outline && toc_links_request.is_none() {
        return Err("no headings selected and no existing outline to preserve".into());
    }
    // Pure byte-identical copy when preserving an existing outline and no TOC links are requested.
    if has_outline && mode == ExistingOutlineMode::Preserve && toc_links_request.is_none() {
        copy_new(input, output)?;
        return Ok(WriteReport {
            bookmarks_written: 0,
            outline_preserved: true,
            toc_links: None,
        });
    }

    let mut report = WriteReport::default();
    if has_outline && mode == ExistingOutlineMode::Preserve {
        report.outline_preserved = true;
    } else if has_outline && mode == ExistingOutlineMode::Replace && candidates.is_empty() {
        return Err(
            "--replace-existing cannot replace existing bookmarks with 0 selected headings".into(),
        );
    } else {
        let plan = outlines::Plan::new(
            &document,
            candidates,
            has_outline && mode == ExistingOutlineMode::Merge,
        )?;
        report.bookmarks_written = plan.additions;
        report.outline_preserved = has_outline && plan.additions == 0;
        if report.outline_preserved && toc_links_request.is_none() {
            copy_new(input, output)?;
            return Ok(report);
        }
        rewrite_allowed(&document)?;
        plan.apply(&mut document, candidates)?;
    }

    if let Some((plan, link_mode, link_style)) = toc_links_request {
        rewrite_allowed(&document)?;
        let link_report =
            toc_links::inject_into_document(&mut document, plan, link_mode, link_style)?;
        report.toc_links = Some(link_report);
    }

    if report.bookmarks_written == 0
        && report
            .toc_links
            .as_ref()
            .is_none_or(|r| r.annotations_written == 0)
    {
        copy_new(input, output)?;
        return Ok(report);
    }
    Pending::stage(output, |file| {
        document.save_to(file).map_err(|error| error.to_string())
    })?
    .publish()?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Object, dictionary};

    #[test]
    fn detects_inline_signature_values_without_rejecting_empty_fields() {
        let mut pdf = Document::new();
        let form =
            pdf.add_object(dictionary! {"FT"=>"Sig", "T"=>Object::string_literal("Sign here")});
        assert!(rewrite_allowed(&pdf).is_ok());
        let signed = dictionary! {"ByteRange" => vec![0.into(), 20.into(), 80.into(), 100.into()],
        "Contents" => Object::string_literal("placeholder")};
        let field = dictionary! {"FT"=>"Sig", "V"=>signed, "Parent"=>form};
        pdf.get_dictionary_mut(form)
            .unwrap()
            .set("Kids", vec![Object::Dictionary(field)]);
        assert!(has_signature(&pdf));
        assert!(rewrite_allowed(&pdf).unwrap_err().contains("signature"));
    }
}
