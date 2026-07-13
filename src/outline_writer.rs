use crate::ir::Candidate;
use lopdf::{Bookmark, Document, Object, ObjectId};
use std::{collections::BTreeMap, fs, fs::OpenOptions, io::Write, path::Path};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExistingOutlineMode {
    Error,
    Replace,
    Preserve,
    Merge,
}

fn normalized(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

fn go_to_actions(document: &Document, after_object: u32) -> Vec<ObjectId> {
    document
        .objects
        .iter()
        .filter_map(|(id, object)| {
            let dictionary = object.as_dict().ok()?;
            let action = dictionary.get(b"S").ok()?.as_name().ok()?;
            (id.0 > after_object && action == b"GoTo" && dictionary.get(b"D").is_ok())
                .then_some(*id)
        })
        .collect()
}

pub fn inject(
    input: &Path,
    output: &Path,
    candidates: &[Candidate],
    mode: ExistingOutlineMode,
) -> Result<(), String> {
    if input == output {
        return Err("output must differ from input PDF".into());
    }
    if output.exists() {
        return Err(format!("refusing to overwrite {}", output.display()));
    }
    let mut document = Document::load(input).map_err(|error| error.to_string())?;
    let has_outline = document
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get(b"Outlines").ok())
        .is_some();
    if has_outline && mode == ExistingOutlineMode::Error {
        return Err("input already has bookmarks; choose --preserve-existing, --merge-existing, or --replace-existing".into());
    }
    if has_outline && mode == ExistingOutlineMode::Preserve {
        let bytes = fs::read(input).map_err(|error| error.to_string())?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(output)
            .map_err(|error| format!("refusing to overwrite {}: {error}", output.display()))?;
        file.write_all(&bytes).map_err(|error| error.to_string())?;
        file.sync_all().map_err(|error| error.to_string())?;
        return Ok(());
    }
    let mut merged_candidates = Vec::new();
    if has_outline && mode == ExistingOutlineMode::Merge {
        if let Ok(toc) = document.get_toc() {
            for item in toc.toc {
                merged_candidates.push(Candidate {
                    line_id: format!("existing-{}", merged_candidates.len() + 1),
                    text: item.title,
                    page: item.page as u32,
                    level: Some(item.level.min(u8::MAX as usize) as u8),
                    role: "heading".into(),
                    reasons: vec!["existing PDF bookmark".into()],
                    source_word_ids: vec![],
                    source_line_ids: vec![],
                    confidence: 1.0,
                    confidence_tier: "high".into(),
                    extra: BTreeMap::new(),
                });
            }
        }
        let existing = merged_candidates
            .iter()
            .map(|item| (normalized(&item.text), item.page))
            .collect::<std::collections::HashSet<_>>();
        merged_candidates.extend(
            candidates
                .iter()
                .filter(|item| !existing.contains(&(normalized(&item.text), item.page)))
                .cloned(),
        );
    } else {
        merged_candidates.extend_from_slice(candidates);
    }
    let candidates = merged_candidates.as_slice();
    if has_outline {
        document
            .catalog_mut()
            .map_err(|error| error.to_string())?
            .remove(b"Outlines");
    }
    document.bookmarks.clear();
    document.bookmark_table.clear();
    document.max_bookmark_id = 0;

    let pages = document.get_pages();
    let mut ancestors: Vec<(u8, u32)> = Vec::new();
    for candidate in candidates {
        let level = candidate.level.unwrap_or(1).max(1);
        let page_id = *pages
            .get(&candidate.page)
            .ok_or_else(|| format!("candidate page {} is outside the PDF", candidate.page))?;
        ancestors.retain(|(ancestor_level, _)| *ancestor_level < level);
        let parent = ancestors.last().map(|(_, id)| *id);
        let id = document.add_bookmark(
            Bookmark::new(candidate.text.clone(), [0.0, 0.0, 0.0], 0, page_id),
            parent,
        );
        ancestors.push((level, id));
    }
    let previous_max_id = document.max_id;
    let outline_id = document
        .build_outline()
        .ok_or("cannot build an empty outline")?;
    {
        let catalog = document.catalog_mut().map_err(|error| error.to_string())?;
        catalog.set("Outlines", outline_id);
        catalog.set("PageMode", Object::Name(b"UseOutlines".to_vec()));
    }

    let actions = go_to_actions(&document, previous_max_id);
    if actions.len() != candidates.len() {
        return Err(format!(
            "outline action count mismatch: {} actions for {} candidates",
            actions.len(),
            candidates.len()
        ));
    }
    for (action_id, candidate) in actions.into_iter().zip(candidates) {
        let page_id = pages[&candidate.page];
        let top = candidate.extra.get("top").and_then(|value| value.as_f64());
        let page_height = candidate
            .extra
            .get("page_height")
            .and_then(|value| value.as_f64());
        let pdf_y = top
            .zip(page_height)
            .map(|(top, height)| (height - top).max(0.0));
        let destination = vec![
            Object::Reference(page_id),
            Object::Name(b"XYZ".to_vec()),
            Object::Null,
            pdf_y
                .map(|value| Object::Real(value as f32))
                .unwrap_or(Object::Null),
            Object::Null,
        ];
        document
            .get_dictionary_mut(action_id)
            .map_err(|error| error.to_string())?
            .set("D", Object::Array(destination));
    }

    let mut bytes = Vec::new();
    document
        .save_to(&mut bytes)
        .map_err(|error| error.to_string())?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(output)
        .map_err(|error| format!("refusing to overwrite {}: {error}", output.display()))?;
    file.write_all(&bytes).map_err(|error| error.to_string())?;
    file.sync_all().map_err(|error| error.to_string())?;
    Ok(())
}
