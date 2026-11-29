//! `<w:rPr>`, `<w:pPr>`의 자식 하나만 바꾼다. 다른 내용은 글자 그대로 남긴다.

use std::ops::Range;

/// `<w:rPr>` 자식의 스키마 순서.
pub const RUN_ORDER: &[&str] = &[
    "rStyle",
    "rFonts",
    "b",
    "bCs",
    "i",
    "iCs",
    "caps",
    "smallCaps",
    "strike",
    "dstrike",
    "outline",
    "shadow",
    "emboss",
    "imprint",
    "noProof",
    "snapToGrid",
    "vanish",
    "webHidden",
    "color",
    "spacing",
    "w",
    "kern",
    "position",
    "sz",
    "szCs",
    "highlight",
    "u",
    "effect",
    "bdr",
    "shd",
    "fitText",
    "vertAlign",
    "rtl",
    "cs",
    "em",
    "lang",
    "eastAsianLayout",
    "specVanish",
    "oMath",
];

/// `<w:pPr>` 자식의 스키마 순서.
pub const PARAGRAPH_ORDER: &[&str] = &[
    "pStyle",
    "keepNext",
    "keepLines",
    "pageBreakBefore",
    "framePr",
    "widowControl",
    "numPr",
    "suppressLineNumbers",
    "pBdr",
    "shd",
    "tabs",
    "suppressAutoHyphens",
    "kinsoku",
    "wordWrap",
    "overflowPunct",
    "topLinePunct",
    "autoSpaceDE",
    "autoSpaceDN",
    "bidi",
    "adjustRightInd",
    "snapToGrid",
    "spacing",
    "ind",
    "contextualSpacing",
    "mirrorIndents",
    "suppressOverlap",
    "jc",
    "textDirection",
    "textAlignment",
    "textboxTightWrap",
    "outlineLvl",
    "divId",
    "cnfStyle",
    "rPr",
    "sectPr",
    "pPrChange",
];

/// 태그를 닫는 `>`의 위치. 따옴표 안의 `>`는 건너뛴다.
fn tag_end(xml: &str, start: usize) -> Option<usize> {
    let mut quote = None;
    for (index, byte) in xml.bytes().enumerate().skip(start) {
        match (quote, byte) {
            (None, b'"' | b'\'') => quote = Some(byte),
            (Some(open), _) if byte == open => quote = None,
            (None, b'>') => return Some(index),
            _ => {}
        }
    }
    None
}

/// 바깥 요소의 바로 아래 자식들: (이름, 범위).
fn children(xml: &str) -> Vec<(&str, Range<usize>)> {
    let mut found = Vec::new();
    let mut depth = 0usize;
    let mut open: Option<(&str, usize)> = None;
    let mut position = 0;
    while let Some(start) = xml[position..].find('<').map(|i| position + i) {
        let Some(end) = tag_end(xml, start) else {
            break;
        };
        let tag = &xml[start + 1..end];
        position = end + 1;
        if tag.starts_with(['!', '?']) {
            continue;
        }
        if tag.starts_with('/') {
            depth = depth.saturating_sub(1);
            if depth == 1
                && let Some((name, from)) = open.take()
            {
                found.push((name, from..end + 1));
            }
            continue;
        }
        let name = tag
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        if tag.ends_with('/') {
            if depth == 1 {
                found.push((name, start..end + 1));
            }
        } else {
            if depth == 1 {
                open = Some((name, start));
            }
            depth += 1;
        }
    }
    found
}

/// `container`(예: `rPr`) 요소의 `name` 자식을 `element`로 바꾸거나 순서에 맞게 넣는다.
/// `element`가 `None`이면 지운다. `xml`이 비어 있으면 요소를 새로 만든다.
pub fn set_child(
    xml: &str,
    container: &str,
    name: &str,
    element: Option<&str>,
    order: &[&str],
) -> String {
    let mut result = if xml.is_empty() {
        format!("<w:{container}></w:{container}>")
    } else if xml.ends_with("/>") && children(xml).is_empty() && !xml.contains("</") {
        format!("{}></w:{container}>", &xml[..xml.len() - 2])
    } else {
        xml.to_string()
    };
    let qualified = format!("w:{name}");
    let rank = |tag: &str| {
        tag.strip_prefix("w:")
            .and_then(|local| order.iter().position(|&o| o == local))
            .unwrap_or(usize::MAX)
    };
    let element = element.unwrap_or("");
    let found = children(&result);
    if let Some((_, range)) = found.iter().find(|(tag, _)| *tag == qualified) {
        let range = range.clone();
        result.replace_range(range, element);
    } else {
        let at = found
            .iter()
            .find(|(tag, _)| rank(tag) > rank(&qualified))
            .map(|(_, range)| range.start)
            .or_else(|| result.rfind("</"));
        if let Some(at) = at {
            result.insert_str(at, element);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inserts_in_schema_order_and_keeps_others() {
        let xml =
            r#"<w:rPr><w:rFonts w:ascii="a>b"/><w:sz w:val="20"/><w14:x><w:b/></w14:x></w:rPr>"#;
        let bold = set_child(xml, "rPr", "b", Some("<w:b/>"), RUN_ORDER);
        assert_eq!(
            bold,
            r#"<w:rPr><w:rFonts w:ascii="a>b"/><w:b/><w:sz w:val="20"/><w14:x><w:b/></w14:x></w:rPr>"#
        );
        let sized = set_child(&bold, "rPr", "sz", Some(r#"<w:sz w:val="30"/>"#), RUN_ORDER);
        assert!(sized.contains(r#"<w:b/><w:sz w:val="30"/><w14:x>"#));
        assert_eq!(set_child(&bold, "rPr", "b", None, RUN_ORDER), xml);
    }

    #[test]
    fn creates_missing_containers() {
        for empty in ["", "<w:rPr/>"] {
            assert_eq!(
                set_child(empty, "rPr", "i", Some("<w:i/>"), RUN_ORDER),
                "<w:rPr><w:i/></w:rPr>"
            );
        }
        let ppr = "<w:pPr><w:rPr><w:b/></w:rPr></w:pPr>";
        assert_eq!(
            set_child(ppr, "pPr", "jc", Some("<w:jc/>"), PARAGRAPH_ORDER),
            "<w:pPr><w:jc/><w:rPr><w:b/></w:rPr></w:pPr>"
        );
    }
}
