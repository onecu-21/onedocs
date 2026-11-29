//! 문단 목록을 `document.xml` 본문으로 되돌린다.

use std::rc::Rc;

use crate::model::{LINE_BREAK, Para, SpanKind, Wrapper};

/// 열려 있는 감싸기를 `next`에 맞게 닫고 연다.
fn switch<'a>(xml: &mut String, open: &mut Vec<&'a Rc<Wrapper>>, next: &'a [Rc<Wrapper>]) {
    let common = open
        .iter()
        .zip(next)
        .take_while(|(a, b)| Rc::ptr_eq(a, b))
        .count();
    while open.len() > common {
        if let Some(wrapper) = open.pop() {
            xml.push_str(&wrapper.close);
        }
    }
    for wrapper in &next[common..] {
        xml.push_str(&wrapper.open);
        open.push(wrapper);
    }
}

pub fn body(xml: &mut String, text: &str, paragraphs: &[Para]) {
    let mut open = Vec::new();
    for (line, para) in text.split('\n').zip(paragraphs) {
        if !para.leading.is_empty() {
            let depth = para.leading_depth.min(para.block.len());
            switch(xml, &mut open, &para.block[..depth]);
            xml.push_str(&para.leading);
        }
        switch(xml, &mut open, &para.block);
        match &para.source {
            Some(source) => xml.push_str(source),
            None => paragraph(xml, line, para),
        }
    }
    switch(xml, &mut open, &[]);
}

fn paragraph(xml: &mut String, text: &str, para: &Para) {
    xml.push_str("<w:p");
    xml.push_str(&para.attrs);
    xml.push('>');
    xml.push_str(&para.props.xml);
    let mut open = Vec::new();
    let mut position = 0;
    for span in &para.spans {
        switch(xml, &mut open, &span.wrappers);
        match &span.kind {
            SpanKind::Text(props) => {
                xml.push_str("<w:r>");
                xml.push_str(&props.xml);
                content(xml, &text[position..position + span.len]);
                xml.push_str("</w:r>");
            }
            SpanKind::Atom { xml: raw, .. } => xml.push_str(raw),
            SpanKind::Marker(raw) => xml.push_str(raw),
        }
        position += span.len;
    }
    switch(xml, &mut open, &[]);
    xml.push_str("</w:p>");
}

/// 런의 글자. 탭과 줄바꿈은 전용 요소로 바꾼다.
fn content(xml: &mut String, text: &str) {
    let mut rest = text;
    while !rest.is_empty() {
        let end = rest.find(['\t', LINE_BREAK]).unwrap_or(rest.len());
        if end > 0 {
            xml.push_str(r#"<w:t xml:space="preserve">"#);
            for ch in rest[..end].chars() {
                match ch {
                    '&' => xml.push_str("&amp;"),
                    '<' => xml.push_str("&lt;"),
                    '>' => xml.push_str("&gt;"),
                    _ => xml.push(ch),
                }
            }
            xml.push_str("</w:t>");
        }
        rest = &rest[end..];
        if let Some(ch) = rest.chars().next() {
            xml.push_str(if ch == '\t' { "<w:tab/>" } else { "<w:br/>" });
            rest = &rest[ch.len_utf8()..];
        }
    }
}
