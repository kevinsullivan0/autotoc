use lopdf::{Document, Object, decode_text_string};
use std::collections::{BTreeMap, HashSet};

#[derive(Clone, Debug)]
struct Range {
    first_index: u32,
    style: Option<Vec<u8>>,
    prefix: String,
    start: u32,
}

fn resolve<'a>(document: &'a Document, object: &'a Object) -> Result<&'a Object, String> {
    match object {
        Object::Reference(id) => document.get_object(*id).map_err(|error| error.to_string()),
        value => Ok(value),
    }
}

fn text(object: &Object) -> String {
    decode_text_string(object).unwrap_or_default()
}

fn collect_ranges(
    document: &Document,
    node: &Object,
    ranges: &mut Vec<Range>,
    visited: &mut HashSet<lopdf::ObjectId>,
    depth: usize,
) -> Result<(), String> {
    if depth > 64 {
        return Err("PageLabels number tree is too deep".into());
    }
    if let Ok(id) = node.as_reference()
        && !visited.insert(id)
    {
        return Err("cycle in PageLabels number tree".into());
    }
    let dictionary = resolve(document, node)?
        .as_dict()
        .map_err(|_| "PageLabels number-tree node is not a dictionary".to_string())?;
    if let Ok(nums) = dictionary.get(b"Nums") {
        let values = resolve(document, nums)?
            .as_array()
            .map_err(|_| "PageLabels Nums is not an array".to_string())?;
        if !values.len().is_multiple_of(2) {
            return Err("incomplete PageLabels Nums pair".into());
        }
        for pair in values.as_chunks::<2>().0 {
            let first_index = resolve(document, &pair[0])?
                .as_i64()
                .map_err(|_| "PageLabels index is not an integer".to_string())?;
            let first_index = u32::try_from(first_index).map_err(|_| "invalid PageLabels index")?;
            let spec = resolve(document, &pair[1])?
                .as_dict()
                .map_err(|_| "PageLabels value is not a dictionary".to_string())?;
            let style = spec
                .get(b"S")
                .ok()
                .and_then(|value| resolve(document, value).ok())
                .and_then(|value| value.as_name().ok())
                .map(ToOwned::to_owned);
            let prefix = spec
                .get(b"P")
                .ok()
                .map(|value| resolve(document, value).map(text))
                .transpose()?
                .unwrap_or_default();
            let start = match spec.get(b"St") {
                Ok(value) => resolve(document, value)?
                    .as_i64()
                    .ok()
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|&n| n > 0)
                    .ok_or("invalid PageLabels start")?,
                Err(_) => 1,
            };
            ranges.push(Range {
                first_index,
                style,
                prefix,
                start,
            });
        }
    }
    if let Ok(kids) = dictionary.get(b"Kids") {
        for kid in resolve(document, kids)?
            .as_array()
            .map_err(|_| "PageLabels Kids is not an array".to_string())?
        {
            collect_ranges(document, kid, ranges, visited, depth + 1)?;
        }
    }
    Ok(())
}

fn roman(mut value: u32) -> String {
    let mut result = String::new();
    for (amount, digits) in [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ] {
        while value >= amount {
            value -= amount;
            result.push_str(digits);
        }
    }
    result
}

fn alphabetic(value: u32) -> String {
    // PDF repeats the same letter for each group of 26: Z, AA, BB, ... ZZ, AAA.
    let Some(index) = value.checked_sub(1) else {
        return String::new();
    };
    let ch = char::from(b'A' + (index % 26) as u8);
    std::iter::repeat_n(ch, (index / 26 + 1) as usize).collect()
}

fn format_number(style: Option<&[u8]>, value: u32) -> String {
    match style {
        Some(b"D") => value.to_string(),
        Some(b"R") => roman(value),
        Some(b"r") => roman(value).to_lowercase(),
        Some(b"A") => alphabetic(value),
        Some(b"a") => alphabetic(value).to_lowercase(),
        _ => String::new(),
    }
}

/// Return one-based physical page numbers mapped to their displayed PDF labels.
pub fn labels(document: &Document) -> Result<BTreeMap<u32, String>, String> {
    let Some(root) = document
        .catalog()
        .ok()
        .and_then(|catalog| catalog.get(b"PageLabels").ok())
    else {
        return Ok(BTreeMap::new());
    };
    let mut ranges = Vec::new();
    collect_ranges(document, root, &mut ranges, &mut HashSet::new(), 0)?;
    ranges.sort_by_key(|range| range.first_index);
    let page_count = document.get_pages().len() as u32;
    if ranges
        .windows(2)
        .any(|pair| pair[0].first_index == pair[1].first_index)
    {
        return Err("duplicate PageLabels index".into());
    }
    let mut output = BTreeMap::new();
    let mut bytes_left = 16 * 1024 * 1024usize;
    for (index, range) in ranges.iter().enumerate() {
        let end = ranges
            .get(index + 1)
            .map(|next| next.first_index)
            .unwrap_or(page_count);
        for page_index in range.first_index..end.min(page_count) {
            let value = range
                .start
                .checked_add(page_index - range.first_index)
                .ok_or("PageLabels number overflow")?;
            // Reject a huge /St before expanding repeated letters or M's.
            let style = range.style.as_deref();
            if matches!(style, Some(b"R" | b"r")) && value > 4_096_000
                || matches!(style, Some(b"A" | b"a")) && value > 4096 * 26
            {
                return Err("PageLabels number is too long".into());
            }
            let suffix = format_number(style, value);
            bytes_left = bytes_left
                .checked_sub(range.prefix.len() + suffix.len())
                .ok_or("PageLabels text exceeds 16 MiB")?;
            output.insert(page_index + 1, format!("{}{suffix}", range.prefix));
        }
    }
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    use lopdf::{Object, StringFormat, dictionary};

    #[test]
    fn formats_common_numbering_styles() {
        assert_eq!(roman(14), "XIV");
        assert_eq!(alphabetic(27), "AA");
        assert_eq!(alphabetic(28), "BB");
        assert_eq!(alphabetic(53), "AAA");
        assert_eq!(format_number(Some(b"r"), 9), "ix");
    }

    #[test]
    fn decodes_utf16_page_label_prefixes() {
        let prefix = Object::String(
            vec![0xfe, 0xff, 0x00, b'A', 0x00, b'-'],
            StringFormat::Hexadecimal,
        );
        assert_eq!(text(&prefix), "A-");
    }

    #[test]
    fn refuses_circular_or_incomplete_label_trees() {
        let mut doc = Document::with_version("1.7");
        let id = doc.new_object_id();
        doc.objects.insert(
            id,
            Object::Dictionary(dictionary! {"Kids"=>vec![id.into()]}),
        );
        let root = doc.add_object(dictionary! {"Type"=>"Catalog","PageLabels"=>id});
        doc.trailer.set("Root", root);
        assert!(labels(&doc).unwrap_err().contains("cycle"));
        doc.objects
            .insert(id, Object::Dictionary(dictionary! {"Nums"=>vec![1.into()]}));
        assert!(labels(&doc).unwrap_err().contains("incomplete"));
    }

    #[test]
    fn extracts_front_matter_and_body_ranges() {
        let mut document = Document::with_version("1.7");
        let pages_id = document.add_object(
            dictionary! { "Type" => "Pages", "Kids" => Vec::<Object>::new(), "Count" => 5 },
        );
        let labels_id = document.add_object(dictionary! {
            "Nums" => vec![
                Object::Integer(0),
                Object::Dictionary(dictionary! { "S" => "r" }),
                Object::Integer(2),
                Object::Dictionary(dictionary! {
                    "S" => "D",
                    "P" => Object::String(b"A-".to_vec(), StringFormat::Literal),
                    "St" => 3,
                }),
            ]
        });
        let catalog_id = document.add_object(dictionary! {
            "Type" => "Catalog", "Pages" => pages_id, "PageLabels" => labels_id
        });
        document.trailer.set("Root", catalog_id);
        for _ in 0..5 {
            let page_id =
                document.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id });
            document
                .get_dictionary_mut(pages_id)
                .unwrap()
                .get_mut(b"Kids")
                .unwrap()
                .as_array_mut()
                .unwrap()
                .push(page_id.into());
        }
        let output = labels(&document).unwrap();
        assert_eq!(output.get(&1).map(String::as_str), Some("i"));
        assert_eq!(output.get(&2).map(String::as_str), Some("ii"));
        assert_eq!(output.get(&3).map(String::as_str), Some("A-3"));
        assert_eq!(output.get(&5).map(String::as_str), Some("A-5"));
        for style in ["A", "R", "D"] {
            document.get_dictionary_mut(labels_id).unwrap().set(
                "Nums",
                vec![
                    Object::Integer(0),
                    Object::Dictionary(dictionary! {"S"=>style,"St"=>i64::from(u32::MAX)}),
                ],
            );
            assert!(labels(&document).is_err());
        }
    }
}
