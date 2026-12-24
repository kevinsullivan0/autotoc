//! Inspect local destinations without flattening existing outline objects.
//! Retain actions, styles, open state and non-local targets during a merge.
use crate::{ir::Candidate, toc_links};
use lopdf::{Dictionary, Document, Object, ObjectId, decode_text_string, dictionary, text_string};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Serialize)]
pub struct Entry {
    pub title: String,
    pub page: Option<u32>,
    pub level: usize,
    #[serde(skip)]
    id: ObjectId,
}

fn resolve<'a>(pdf: &'a Document, obj: &'a Object) -> Option<&'a Object> {
    match obj {
        Object::Reference(id) => pdf.get_object(*id).ok(),
        other => Some(other),
    }
}

fn destination(pdf: &Document, obj: &Object) -> Option<ObjectId> {
    let mut dest = resolve(pdf, obj)?;
    if let Ok(dict) = dest.as_dict() {
        dest = resolve(pdf, dict.get(b"D").ok()?)?;
    }
    dest.as_array().ok()?.first()?.as_reference().ok()
}

fn names(pdf: &Document, catalog: &Dictionary) -> Result<HashMap<Vec<u8>, ObjectId>, String> {
    let mut result = HashMap::new();
    if let Ok(dests) = pdf.get_dict_in_dict(catalog, b"Dests") {
        for (name, value) in dests.iter() {
            if let Some(id) = destination(pdf, value) {
                result.insert(name.clone(), id);
            }
        }
    }
    let Ok(tree) = pdf
        .get_dict_in_dict(catalog, b"Names")
        .and_then(|names| pdf.get_dict_in_dict(names, b"Dests"))
    else {
        return Ok(result);
    };
    let mut todo = vec![tree];
    let mut seen = HashSet::new();
    while let Some(node) = todo.pop() {
        if let Some(children) = node
            .get(b"Kids")
            .ok()
            .and_then(|o| resolve(pdf, o))
            .and_then(|o| o.as_array().ok())
        {
            for child in children {
                if let Ok(id) = child.as_reference()
                    && !seen.insert(id)
                {
                    return Err("cycle in named destinations".into());
                }
                if let Some(dict) = resolve(pdf, child).and_then(|o| o.as_dict().ok()) {
                    todo.push(dict);
                }
            }
        }
        if let Some(values) = node
            .get(b"Names")
            .ok()
            .and_then(|o| resolve(pdf, o))
            .and_then(|o| o.as_array().ok())
        {
            for pair in values.as_chunks::<2>().0 {
                if let (Ok(key), Some(page)) = (pair[0].as_str(), destination(pdf, &pair[1])) {
                    result.insert(key.to_vec(), page);
                }
            }
        }
    }
    Ok(result)
}

pub fn read(pdf: &Document) -> Result<Vec<Entry>, String> {
    let catalog = pdf.catalog().map_err(|e| e.to_string())?;
    if !catalog.has(b"Outlines") {
        return Ok(Vec::new());
    }
    let root = pdf
        .get_dict_in_dict(catalog, b"Outlines")
        .map_err(|e| format!("cannot read outline: {e}"))?;
    let mut result = Vec::new();
    let mut todo = Vec::new();
    if let Ok(first) = root.get(b"First") {
        todo.push((first, 1));
    }
    let mut seen = HashSet::new();
    let pages: HashMap<_, _> = pdf.get_pages().into_iter().map(|(n, id)| (id, n)).collect();
    let named = names(pdf, catalog)?;
    while let Some((object, level)) = todo.pop() {
        let id = object
            .as_reference()
            .map_err(|_| "expected an indirect outline item")?;
        if !seen.insert(id) {
            return Err("cycle in PDF outline".into());
        }
        let node = pdf.get_dictionary(id).map_err(|e| e.to_string())?;
        let title = node
            .get(b"Title")
            .ok()
            .and_then(|obj| resolve(pdf, obj))
            .and_then(|obj| decode_text_string(obj).ok())
            .ok_or("missing or unreadable outline title")?;
        let target = node
            .get(b"Dest")
            .ok()
            .or_else(|| {
                let action = pdf.get_dict_in_dict(node, b"A").ok()?;
                if action.get(b"S").ok()?.as_name().ok()? != b"GoTo" {
                    return None;
                }
                action.get(b"D").ok()
            })
            .and_then(|o| resolve(pdf, o));
        let page = target
            .and_then(|obj| match obj {
                Object::Name(name) | Object::String(name, _) => named.get(name).copied(),
                _ => destination(pdf, obj),
            })
            .and_then(|id| pages.get(&id).copied());
        result.push(Entry {
            title,
            page,
            level,
            id,
        });
        if let Ok(next) = node.get(b"Next") {
            todo.push((next, level));
        }
        if let Ok(first) = node.get(b"First") {
            todo.push((first, level + 1));
        }
    }
    Ok(result)
}

fn identity(title: &str, page: u32) -> (String, u32) {
    // Preserve punctuation that distinguishes technical titles such as C
    // and C++. Spacing and capitalization are insignificant.
    (
        title
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase(),
        page,
    )
}

/// Compare a numbered heading with an unnumbered bookmark. Preserve
/// literal titles such as "A Study" and technical punctuation.
pub(crate) fn unnumbered(title: &str) -> &str {
    let text = title.trim();
    let Some((first, rest)) = text.split_once(char::is_whitespace) else {
        return text;
    };
    let unit = matches!(
        first.to_ascii_lowercase().as_str(),
        "section" | "chapter" | "part" | "appendix" | "article" | "rule" | "§"
    );
    let (number, tail) = if unit {
        let Some(pair) = rest.trim_start().split_once(char::is_whitespace) else {
            return text;
        };
        pair
    } else {
        (first, rest)
    };
    let token = number
        .trim_start_matches('§')
        .trim_end_matches(['.', ':', ')']);
    let decimal = token
        .split('.')
        .all(|s| !s.is_empty() && s.len() <= 3 && s.bytes().all(|b| b.is_ascii_digit()));
    let alpha = (unit || token != number)
        && (toc_links::parse_roman_page(token).is_some()
            || (token.len() == 1 && token.starts_with(|c: char| c.is_ascii_uppercase())));
    if !decimal && !alpha {
        return text;
    }
    let body =
        tail.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '—' | ':'));
    if body.is_empty() { text } else { body }
}

/// Keep the user's original sibling order. Insert before the next known
/// destination on a later page, or before a matched heading later on the
/// same page. Remote and unmatched same-page items keep their positions.
type Siblings = HashMap<ObjectId, BTreeMap<(u32, usize), ObjectId>>;

fn merge_index(
    pdf: &Document,
    entries: &[Entry],
    items: &[Candidate],
    existing: &HashMap<(String, u32), ObjectId>,
) -> Result<(ObjectId, Siblings), String> {
    let root = pdf
        .catalog()
        .and_then(|c| c.get(b"Outlines"))
        .and_then(Object::as_reference)
        .map_err(|_| "cannot merge a direct outline dictionary")?;
    let mut ranks = HashMap::new();
    for (position, item) in items.iter().enumerate() {
        if let Some(&id) = existing.get(&identity(&item.text, item.page)) {
            ranks.entry(id).or_insert(position + 1);
        }
    }
    let mut index = Siblings::new();
    let mut parents = vec![root];
    let mut previous = HashMap::new();
    // Validate the back-links before mutating any nodes. A malformed /Last
    // must never cause our write to splice into an unrelated sibling chain.
    for entry in entries {
        parents.truncate(entry.level);
        let parent = *parents.last().ok_or("invalid outline depth")?;
        let node = pdf.get_dictionary(entry.id).map_err(|e| e.to_string())?;
        if node.get(b"Parent").and_then(Object::as_reference).ok() != Some(parent)
            || node.get(b"Prev").and_then(Object::as_reference).ok()
                != previous.insert(parent, entry.id)
            || node.has(b"First") != node.has(b"Last")
        {
            return Err(
                "inconsistent PDF outline links. Choose preserve or replace instead of merge"
                    .into(),
            );
        }
        if let Some(page) = entry.page {
            let rank = ranks.get(&entry.id).copied().unwrap_or(0);
            index
                .entry(parent)
                .or_default()
                .entry((page, rank))
                .or_insert(entry.id);
        }
        parents.push(entry.id);
    }
    let root_dict = pdf.get_dictionary(root).map_err(|e| e.to_string())?;
    if root_dict.has(b"First") != root_dict.has(b"Last") {
        return Err("incomplete PDF outline root".into());
    }
    for (id, last) in previous {
        if pdf
            .get_dictionary(id)
            .and_then(|d| d.get(b"Last"))
            .and_then(Object::as_reference)
            .ok()
            != Some(last)
        {
            return Err("incorrect last sibling in PDF outline. Choose preserve or replace instead of merge".into());
        }
    }
    Ok((root, index))
}

pub struct Plan {
    existing: HashMap<(String, u32), ObjectId>,
    merge: Option<(ObjectId, Siblings)>,
    pub additions: usize,
}

impl Plan {
    pub fn new(pdf: &Document, items: &[Candidate], merge: bool) -> Result<Self, String> {
        let mut existing = HashMap::new();
        let mut additions = items.len();
        let mut order = None;
        if merge {
            let mut aliases = HashMap::new();
            let entries = read(pdf)?;
            for entry in &entries {
                if let Some(page) = entry.page {
                    let full = identity(&entry.title, page);
                    let bare = identity(unnumbered(&entry.title), page);
                    aliases
                        .entry(bare)
                        .and_modify(|slot| *slot = None)
                        .or_insert(Some((full.clone(), entry.id)));
                    existing.entry(full).or_insert(entry.id);
                }
            }
            let mut incoming = HashMap::new();
            for item in items {
                let bare = identity(unnumbered(&item.text), item.page);
                incoming
                    .entry(bare)
                    .and_modify(|slot| *slot = None)
                    .or_insert(Some(identity(&item.text, item.page)));
            }
            for (bare, full) in incoming {
                if let Some(full) = full
                    && let Some(Some((old, id))) = aliases.get(&bare)
                    && (old == &bare || full == bare)
                {
                    existing.entry(full).or_insert(*id);
                }
            }
            let mut seen = HashSet::new();
            additions = items
                .iter()
                .filter(|item| {
                    let key = identity(&item.text, item.page);
                    !existing.contains_key(&key) && seen.insert(key)
                })
                .count();
            if additions > 0 {
                order = Some(merge_index(pdf, &entries, items, &existing)?);
            }
        }
        Ok(Self {
            existing,
            merge: order,
            additions,
        })
    }

    pub fn apply(mut self, pdf: &mut Document, items: &[Candidate]) -> Result<(), String> {
        if self.additions == 0 {
            return Ok(());
        }
        let root = if let Some((root, _)) = &self.merge {
            *root
        } else {
            let id = pdf.add_object(dictionary! {"Type"=>"Outlines"});
            let catalog = pdf.catalog_mut().map_err(|e| e.to_string())?;
            catalog.set("Outlines", id);
            catalog.set("PageMode", Object::Name(b"UseOutlines".to_vec()));
            id
        };
        let pages = pdf.get_pages();
        let mut stack = vec![(0, root)];
        for (position, item) in items.iter().enumerate() {
            let level = item.level.unwrap_or(1).max(1);
            while stack.last().is_some_and(|&(l, _)| l >= level) {
                stack.pop();
            }
            let parent = stack.last().unwrap().1;
            let key = identity(&item.text, item.page);
            if let Some(&id) = self.existing.get(&key) {
                stack.push((level, id));
                continue;
            }
            let page = *pages
                .get(&item.page)
                .ok_or_else(|| format!("candidate page {} is outside the PDF", item.page))?;
            let top = item
                .extra
                .get("top")
                .and_then(|v| v.as_f64())
                .filter(|_| !item.is_page_only());
            let height = item.extra.get("page_height").and_then(|v| v.as_f64());
            let dest = toc_links::visual_top_to_xyz_destination_for_height(pdf, page, top, height);
            let node = dictionary! {"Title"=>text_string(&item.text),"Parent"=>parent,"Dest"=>dest};
            let id = pdf.add_object(node);
            let before = self
                .merge
                .as_ref()
                .and_then(|(_, index)| index.get(&parent))
                .and_then(|siblings| siblings.range((item.page, position + 2)..).next())
                .map(|(_, &id)| id);
            insert(pdf, parent, id, root, before)
                .map_err(|e| format!("cannot extend PDF outline: {e}"))?;
            if self.merge.is_some() {
                self.existing.insert(key, id);
            }
            stack.push((level, id));
        }
        Ok(())
    }
}

fn insert(
    pdf: &mut Document,
    parent: ObjectId,
    id: ObjectId,
    root: ObjectId,
    before: Option<ObjectId>,
) -> Result<(), String> {
    let previous = if let Some(next) = before {
        let next_node = pdf.get_dictionary_mut(next).map_err(|e| e.to_string())?;
        let prev = next_node.get(b"Prev").and_then(Object::as_reference).ok();
        next_node.set("Prev", id);
        pdf.get_dictionary_mut(id)
            .map_err(|e| e.to_string())?
            .set("Next", next);
        prev
    } else {
        let dict = pdf.get_dictionary_mut(parent).map_err(|e| e.to_string())?;
        let prev = dict.get(b"Last").and_then(Object::as_reference).ok();
        dict.set("Last", id);
        prev
    };
    if let Some(previous) = previous {
        pdf.get_dictionary_mut(previous)
            .map_err(|e| e.to_string())?
            .set("Next", id);
        pdf.get_dictionary_mut(id)
            .map_err(|e| e.to_string())?
            .set("Prev", previous);
    } else {
        pdf.get_dictionary_mut(parent)
            .map_err(|e| e.to_string())?
            .set("First", id);
    }
    // PDF Count is the number of visible descendants. A negative Count
    // denotes a closed item, so its own ancestors are unaffected.
    let mut current = parent;
    let mut seen = HashSet::new();
    loop {
        if !seen.insert(current) {
            return Err("cyclic parent chain".into());
        }
        let node = pdf.get_dictionary_mut(current).map_err(|e| e.to_string())?;
        let count = node.get(b"Count").and_then(Object::as_i64).unwrap_or(0);
        node.set(
            "Count",
            count
                .checked_add(if count < 0 { -1 } else { 1 })
                .ok_or("outline count overflow")?,
        );
        if count < 0 || current == root {
            break;
        }
        current = node
            .get(b"Parent")
            .and_then(Object::as_reference)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Document, ObjectId, ObjectId, ObjectId) {
        let mut pdf = Document::with_version("1.7");
        let pages = pdf.new_object_id();
        let page=pdf.add_object(dictionary!{
            "Type"=>"Page","Parent"=>pages, "MediaBox"=>vec![0.into(),0.into(),450.into(),600.into()]
        });
        pdf.objects.insert(
            pages,
            Object::Dictionary(dictionary! {
                "Type"=>"Pages","Kids"=>vec![page.into()],"Count"=>1
            }),
        );
        let root = pdf.new_object_id();
        let parent = pdf.new_object_id();
        let child = pdf.add_object(dictionary! {
            "Title"=>text_string("Web"),"Parent"=>parent,
            "A"=>dictionary!{"S"=>"URI","URI"=>Object::string_literal("https://example.org/")}
        });
        pdf.objects.insert(
            parent,
            Object::Dictionary(dictionary! {
                "Title"=>text_string("Éléments"),"Dest"=>Object::string_literal("intro"),
                "Parent"=>root, "First"=>child,"Last"=>child,"Count"=>-1,"F"=>2
            }),
        );
        pdf.objects.insert(
            root,
            Object::Dictionary(dictionary! {
                "Type"=>"Outlines","First"=>parent,"Last"=>parent,"Count"=>1
            }),
        );
        let names = pdf.add_object(dictionary! {"Names"=>vec![Object::string_literal("intro"),
        Object::Dictionary(dictionary!{"D"=>vec![page.into(),"Fit".into()]})]});
        let catalog = pdf.add_object(dictionary! {
            "Type"=>"Catalog","Pages"=>pages,"Outlines"=>root,
            "Names"=>dictionary!{"Dests"=>dictionary!{"Kids"=>vec![names.into()]}}
        });
        pdf.trailer.set("Root", catalog);
        (pdf, root, parent, child)
    }

    fn candidate(title: &str, level: u8) -> Candidate {
        serde_json::from_value(
            serde_json::json!({"text":title,"page":1,"level":level,"role":"heading"}),
        )
        .unwrap()
    }

    #[test]
    fn merge_preserves_named_styled_and_remote_nodes_and_closed_counts() {
        let (mut pdf, root, parent, child) = sample();
        let entries = read(&pdf).unwrap();
        assert_eq!(entries[0].page, Some(1));
        assert_eq!(entries[1].page, None);
        let items = vec![
            candidate("ÉLÉMENTS", 1),
            candidate("Δ + β", 2),
            candidate("C", 1),
            candidate("C++", 1),
        ];
        let plan = Plan::new(&pdf, &items, true).unwrap();
        assert_eq!(plan.additions, 3);
        plan.apply(&mut pdf, &items).unwrap();
        let entries = read(&pdf).unwrap();
        assert_eq!(
            entries
                .iter()
                .map(|e| (e.title.as_str(), e.level))
                .collect::<Vec<_>>(),
            [
                ("Éléments", 1),
                ("Web", 2),
                ("Δ + β", 2),
                ("C", 1),
                ("C++", 1)
            ]
        );
        assert_eq!(entries[2].page, Some(1));
        let old = pdf.get_dictionary(parent).unwrap();
        assert_eq!(old.get(b"F").unwrap().as_i64().unwrap(), 2);
        assert_eq!(old.get(b"Dest").unwrap().as_str().unwrap(), b"intro");
        assert_eq!(old.get(b"Count").unwrap().as_i64().unwrap(), -2);
        assert_eq!(
            pdf.get_dictionary(root)
                .unwrap()
                .get(b"Count")
                .unwrap()
                .as_i64()
                .unwrap(),
            3
        );
        assert!(pdf.get_dictionary(child).unwrap().has(b"A"));
        assert_eq!(Plan::new(&pdf, &items, true).unwrap().additions, 0);
    }

    #[test]
    fn merge_only_discounts_unambiguous_numbering_differences() {
        let (pdf, _, _, _) = sample();
        let one = [candidate("Chapter 3: Éléments", 1)];
        assert_eq!(Plan::new(&pdf, &one, true).unwrap().additions, 0);
        let two = [candidate("1.2 Éléments", 2), candidate("1.3 Éléments", 2)];
        assert_eq!(Plan::new(&pdf, &two, true).unwrap().additions, 2);
        assert_eq!(unnumbered("A Study"), "A Study");
        assert_eq!(unnumbered("2024 Trends"), "2024 Trends");
        assert_eq!(unnumbered("2 A Study"), "A Study");
    }

    #[test]
    fn merge_fills_gaps_in_order_without_moving_existing_items() {
        let (mut pdf, root, original, _) = sample();
        let subset = [
            candidate("Éléments", 1),
            candidate("Middle", 2),
            candidate("Last", 1),
        ];
        Plan::new(&pdf, &subset, true)
            .unwrap()
            .apply(&mut pdf, &subset)
            .unwrap();
        let items = [
            candidate("Preface", 1),
            candidate("Éléments", 1),
            candidate("First", 2),
            candidate("Middle", 2),
            candidate("End", 2),
            candidate("Another", 1),
            candidate("Last", 1),
        ];
        let plan = Plan::new(&pdf, &items, true).unwrap();
        assert_eq!(plan.additions, 4);
        plan.apply(&mut pdf, &items).unwrap();
        let entries = read(&pdf).unwrap();
        let titles: Vec<_> = entries.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(
            titles,
            [
                "Preface",
                "Éléments",
                "Web",
                "First",
                "Middle",
                "End",
                "Another",
                "Last"
            ]
        );
        assert_eq!(entries[1].id, original);
        for (id, children) in [(root, vec![0, 1, 6, 7]), (original, vec![2, 3, 4, 5])] {
            let refs: Vec<_> = children.iter().map(|&i| entries[i].id).collect();
            let reference = |id, key: &[u8]| {
                pdf.get_dictionary(id)
                    .unwrap()
                    .get(key)
                    .ok()?
                    .as_reference()
                    .ok()
            };
            assert_eq!(reference(id, b"First"), refs.first().copied());
            assert_eq!(reference(id, b"Last"), refs.last().copied());
            for (i, id) in refs.iter().enumerate() {
                assert_eq!(reference(*id, b"Prev"), i.checked_sub(1).map(|j| refs[j]));
                assert_eq!(reference(*id, b"Next"), refs.get(i + 1).copied());
            }
        }
        assert_eq!(Plan::new(&pdf, &items, true).unwrap().additions, 0);
    }

    #[test]
    fn merge_preflight_detects_unrelated_last_pointer() {
        let (mut pdf, root, _, child) = sample();
        pdf.get_dictionary_mut(root).unwrap().set("Last", child);
        assert!(Plan::new(&pdf, &[candidate("New title", 1)], true).is_err());
    }

    #[test]
    fn rejects_outline_cycles() {
        let (mut pdf, _, parent, _) = sample();
        pdf.get_dictionary_mut(parent).unwrap().set("Next", parent);
        assert!(read(&pdf).err().unwrap().contains("cycle"));
    }
}
