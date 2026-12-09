use lopdf::{Document, Object, decode_text_string};
use std::collections::BTreeMap;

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
) -> Result<(), String> {
    let dictionary = resolve(document, node)?
        .as_dict()
        .map_err(|_| "PageLabels number-tree node is not a dictionary".to_string())?;
    if let Ok(nums) = dictionary.get(b"Nums") {
        let values = resolve(document, nums)?
            .as_array()
            .map_err(|_| "PageLabels Nums is not an array".to_string())?;
        for pair in values.as_chunks::<2>().0 {
            let first_index = resolve(document, &pair[0])?
                .as_i64()
                .map_err(|_| "PageLabels index is not an integer".to_string())?;
            if first_index < 0 {
                return Err("PageLabels index cannot be negative".into());
            }
            let spec = resolve(document, &pair[1])?
                .as_dict()
                .map_err(|_| "PageLabels value is not a dictionary".to_string())?;
            let style = spec
                .get(b"S")
                .ok()
                .and_then(|value| resolve(document, value).ok())
                .and_then(|value| value.as_name().ok())
                .map(ToOwned::to_owned);
            let prefix = spec.get(b"P").ok().map(text).unwrap_or_default();
            let start = spec
                .get(b"St")
                .ok()
                .and_then(|value| resolve(document, value).ok())
                .and_then(|value| value.as_i64().ok())
                .unwrap_or(1)
                .max(1) as u32;
            ranges.push(Range {
                first_index: first_index as u32,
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
            collect_ranges(document, kid, ranges)?;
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

fn alphabetic(mut value: u32) -> String {
    let mut result = Vec::new();
    while value > 0 {
        value -= 1;
        result.push((b'A' + (value % 26) as u8) as char);
        value /= 26;
    }
    result.iter().rev().collect()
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
    collect_ranges(document, root, &mut ranges)?;
    ranges.sort_by_key(|range| range.first_index);
    let page_count = document.get_pages().len() as u32;
    let mut output = BTreeMap::new();
    for (index, range) in ranges.iter().enumerate() {
        let end = ranges
            .get(index + 1)
            .map(|next| next.first_index)
            .unwrap_or(page_count);
        for page_index in range.first_index..end.min(page_count) {
            let value = range.start + page_index - range.first_index;
            output.insert(
                page_index + 1,
                format!(
                    "{}{}",
                    range.prefix,
                    format_number(range.style.as_deref(), value)
                ),
            );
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
    }
}
