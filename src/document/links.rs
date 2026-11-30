//! 본문의 링크와 책갈피를 찾는다.
//!
//! 링크는 `<w:hyperlink>` 요소이거나, HYPERLINK·REF·PAGEREF 필드의 결과 글자다.

use super::Document;
use crate::model::{Para, SpanKind};

#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    /// 문서 안의 책갈피 이름.
    Anchor(String),
    /// 관계 ID로 가리키는 바깥 주소.
    Relation(String),
    Url(String),
}

fn unescape(value: &str) -> String {
    value
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// 원본 XML 태그에서 속성 값을 읽는다.
fn attribute(xml: &str, name: &str) -> Option<String> {
    let start = xml.find(&format!(" {name}=\""))? + name.len() + 3;
    let length = xml[start..].find('"')?;
    Some(unescape(&xml[start..start + length]))
}

/// 필드 명령이 가리키는 곳.
fn instruction(text: &str) -> Option<Link> {
    // 따옴표 안의 빈칸은 나누지 않는다.
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for ch in text.chars() {
        match ch {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            c => word.push(c),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    let mut words = words.into_iter();
    let command = words.next()?.to_ascii_uppercase();
    match command.as_str() {
        "REF" | "PAGEREF" => words.next().map(Link::Anchor),
        "HYPERLINK" => {
            let first = words.next()?;
            if first == "\\l" {
                return words.next().map(Link::Anchor);
            }
            // "주소" \l "책갈피"처럼 둘 다 있으면 바깥 주소를 따른다.
            Some(Link::Url(first))
        }
        _ => None,
    }
}

/// 감싸기 요소가 가리키는 곳.
fn wrapper_link(open: &str) -> Option<Link> {
    if open.starts_with("<w:hyperlink") {
        let tag = &open[..open.find('>').map_or(open.len(), |i| i + 1)];
        return attribute(tag, "r:id")
            .map(Link::Relation)
            .or_else(|| attribute(tag, "w:anchor").map(Link::Anchor));
    }
    if open.starts_with("<w:fldSimple") {
        return instruction(&attribute(open, "w:instr")?);
    }
    None
}

#[derive(Default)]
struct Field {
    instruction: String,
    result: bool,
}

/// 필드 표식을 읽어 열린 필드들을 갱신한다.
fn track(fields: &mut Vec<Field>, xml: &str) {
    if xml.contains(r#"fldCharType="begin""#) {
        fields.push(Field::default());
    } else if xml.contains(r#"fldCharType="separate""#) {
        if let Some(field) = fields.last_mut() {
            field.result = true;
        }
    } else if xml.contains(r#"fldCharType="end""#) {
        fields.pop();
    } else if let Some(field) = fields.last_mut()
        && let Some(start) = xml.find("<w:instrText")
        && let Some(open) = xml[start..].find('>')
        && let Some(end) = xml[start + open..].find("</w:instrText>")
    {
        field
            .instruction
            .push_str(&unescape(&xml[start + open + 1..start + open + end]));
    }
}

fn names_bookmark(xml: &str, name: &str) -> bool {
    xml.split("<w:bookmarkStart").skip(1).any(|tag| {
        let tag = &tag[..tag.find('>').map_or(tag.len(), |i| i + 1)];
        attribute(tag, "w:name").as_deref() == Some(name)
    })
}

impl Document {
    /// `offset`에서 시작하는 글자의 링크.
    pub fn link_at(&self, offset: usize) -> Option<Link> {
        let mut fields = Vec::new();
        let mut start = 0;
        for (line, para) in self.text.split('\n').zip(&self.paragraphs) {
            let mut position = start;
            for span in &para.spans {
                if let SpanKind::Marker(xml) = &span.kind {
                    track(&mut fields, xml);
                }
                if offset >= position && offset < position + span.len {
                    return span
                        .wrappers
                        .iter()
                        .rev()
                        .find_map(|w| wrapper_link(&w.open))
                        .or_else(|| {
                            fields
                                .iter()
                                .rev()
                                .filter(|f| f.result)
                                .find_map(|f| instruction(&f.instruction))
                        });
                }
                position += span.len;
            }
            start += line.len() + 1;
            if offset < start {
                break;
            }
        }
        None
    }

    /// 책갈피가 시작하는 위치.
    pub fn bookmark(&self, name: &str) -> Option<usize> {
        if name == "_top" {
            return Some(0);
        }
        let mut start = 0;
        for (line, para) in self.text.split('\n').zip(&self.paragraphs) {
            if let Some(offset) = bookmark_in(para, name) {
                return Some(start + offset);
            }
            start += line.len() + 1;
        }
        None
    }
}

fn bookmark_in(para: &Para, name: &str) -> Option<usize> {
    // 문단 밖(앞)과 감싸기의 여는 부분에 있는 책갈피는 문단 처음이다.
    if names_bookmark(&para.leading, name)
        || para.block.iter().any(|w| names_bookmark(&w.open, name))
    {
        return Some(0);
    }
    // 잠긴 블록은 원본 XML 안에서 찾는다.
    if para.locked
        && para
            .source
            .as_ref()
            .is_some_and(|source| names_bookmark(source, name))
    {
        return Some(0);
    }
    let mut position = 0;
    for span in &para.spans {
        if matches!(&span.kind, SpanKind::Marker(xml) if names_bookmark(xml, name)) {
            return Some(position);
        }
        position += span.len;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_field_instructions() {
        assert_eq!(
            instruction(r" PAGEREF _Toc1 \h "),
            Some(Link::Anchor("_Toc1".into()))
        );
        assert_eq!(
            instruction(r#"HYPERLINK \l "두 번째 장""#),
            Some(Link::Anchor("두 번째 장".into()))
        );
        assert_eq!(
            instruction(r#" HYPERLINK "https://example.com/a?b=1" "#),
            Some(Link::Url("https://example.com/a?b=1".into()))
        );
        assert_eq!(instruction("PAGE"), None);
    }

    #[test]
    fn reads_attributes() {
        let tag = r#"<w:hyperlink w:history="1" w:anchor="a&amp;b">"#;
        assert_eq!(wrapper_link(tag), Some(Link::Anchor("a&b".into())));
    }
}
