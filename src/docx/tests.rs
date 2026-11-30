use std::{collections::BTreeMap, io::Cursor, io::Read};

use zip::ZipArchive;

use super::*;
use crate::{
    document::{CharFormat, Link},
    model::{Align, SpanKind},
};

/// 프로젝트 폴더의 시험 문서. 없으면 해당 시험을 건너뛴다.
fn sample() -> Option<Vec<u8>> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("DOCX_Feature_Lab.docx")).ok()
}

fn parts(bytes: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
    (0..archive.len())
        .map(|index| {
            let mut file = archive.by_index(index).unwrap();
            let mut content = Vec::new();
            file.read_to_end(&mut content).unwrap();
            (file.name().unwrap().into_owned(), content)
        })
        .collect()
}

/// 편집해도 개수가 달라지면 안 되는 요소들.
fn structure(xml: &str) -> BTreeMap<String, usize> {
    let document = roxmltree::Document::parse(xml).unwrap();
    let mut counts = BTreeMap::new();
    for node in document.descendants().filter(|n| n.is_element()) {
        let name = node.tag_name().name();
        if !matches!(name, "r" | "t" | "rPr" | "tab" | "br")
            && !node
                .ancestors()
                .skip(1)
                .any(|a| a.tag_name().name() == "rPr")
        {
            *counts.entry(name.to_string()).or_default() += 1;
        }
    }
    counts
}

fn xml_of(loaded: &Loaded) -> String {
    loaded
        .package
        .document_xml(loaded.document.text(), loaded.document.paragraphs())
}

#[test]
fn untouched_sample_is_written_back_exactly() {
    let Some(bytes) = sample() else { return };
    let original = String::from_utf8(parts(&bytes)[DOCUMENT_PART].clone()).unwrap();
    let loaded = load(bytes).unwrap();
    assert_eq!(xml_of(&loaded), original);
}

#[test]
fn regenerated_sample_keeps_text_style_and_structure() {
    let Some(bytes) = sample() else { return };
    let loaded = load(bytes).unwrap();
    let mut paragraphs = loaded.document.paragraphs().to_vec();
    for para in paragraphs.iter_mut().filter(|p| !p.locked) {
        para.source = None;
    }
    let xml = loaded
        .package
        .document_xml(loaded.document.text(), &paragraphs);
    assert_eq!(structure(&xml), structure(&xml_of(&loaded)));

    let package = Package {
        bytes: loaded.package.build_xml(&xml).unwrap(),
        prefix: String::new(),
        suffix: String::new(),
    };
    let again = load(package.bytes).unwrap();
    assert_eq!(again.document.text(), loaded.document.text());
    for (a, b) in again.document.paragraphs().iter().zip(&paragraphs) {
        assert_eq!(a.props.style, b.props.style);
    }
}

#[test]
fn editing_every_paragraph_preserves_the_rest() {
    let Some(bytes) = sample() else { return };
    let mut loaded = load(bytes.clone()).unwrap();
    let before = structure(&xml_of(&loaded));

    let mut offset = 0;
    let mut edited = 0;
    for index in 0..loaded.document.paragraphs().len() {
        if !loaded.document.paragraphs()[index].locked {
            assert!(loaded.document.replace(offset..offset, "가<&>"));
            edited += 1;
        }
        offset = loaded.document.paragraph_at(offset).end + 1;
    }
    assert!(edited > 50);

    let saved = loaded
        .package
        .build(loaded.document.text(), loaded.document.paragraphs())
        .unwrap();
    let (old, new) = (parts(&bytes), parts(&saved));
    assert_eq!(
        old.keys().collect::<Vec<_>>(),
        new.keys().collect::<Vec<_>>()
    );
    for (name, content) in &old {
        if name != DOCUMENT_PART {
            assert_eq!(content, &new[name], "{name}");
        }
    }
    let again = load(saved).unwrap();
    assert_eq!(again.document.text(), loaded.document.text());
    assert_eq!(structure(&xml_of(&again)), before);
}

#[test]
fn splitting_every_paragraph_stays_valid() {
    let Some(bytes) = sample() else { return };
    let paragraphs = load(bytes.clone()).unwrap().document.paragraphs().len();
    for index in 0..paragraphs {
        let mut loaded = load(bytes.clone()).unwrap();
        let line = loaded
            .document
            .text()
            .split('\n')
            .take(index)
            .map(|l| l.len() + 1)
            .sum::<usize>();
        let range = loaded.document.paragraph_at(line);
        let mut middle = (range.start + range.end) / 2;
        while !loaded.document.text().is_char_boundary(middle) {
            middle -= 1;
        }
        if !loaded.document.replace(middle..middle, "\n") {
            continue;
        }
        let saved = loaded
            .package
            .build(loaded.document.text(), loaded.document.paragraphs())
            .unwrap();
        let again = load(saved).unwrap();
        assert_eq!(
            again.document.text(),
            loaded.document.text(),
            "문단 {index}"
        );
        assert_eq!(xml_of(&again).matches("<w:sectPr").count(), 3);
    }
}

#[test]
fn new_document_round_trips_through_a_file() {
    let mut loaded = Loaded::blank();
    assert!(
        loaded
            .document
            .replace(0..0, "첫 줄\t<탭>\u{2028}이어짐\n둘째 줄")
    );
    let path = std::env::temp_dir().join(format!("onedocs-test-{}.docx", std::process::id()));
    loaded
        .package
        .save(loaded.document.text(), loaded.document.paragraphs(), &path)
        .unwrap();
    let again = open(&path);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(again.unwrap().document.text(), loaded.document.text());
}

#[test]
fn locked_blocks_and_section_breaks_are_protected() {
    let mut loaded = Loaded::blank();
    let xml = format!(
        concat!(
            r#"<w:document xmlns:w="{}"><w:body>"#,
            r#"<w:p><w:pPr><w:sectPr/></w:pPr><w:r><w:t>앞</w:t></w:r></w:p>"#,
            r#"<w:p><w:r><w:t>뒤</w:t></w:r></w:p>"#,
            r#"<w:tbl><w:tr><w:tc><w:p><w:r><w:t>칸</w:t></w:r></w:p></w:tc></w:tr></w:tbl>"#,
            r#"<w:sectPr/></w:body></w:document>"#
        ),
        W
    );
    loaded = load(loaded.package.build_xml(&xml).unwrap()).unwrap();
    let document = &mut loaded.document;
    assert_eq!(document.text(), "앞\n뒤\n칸");
    // 구역 나누기를 없애는 합치기와, 표 안팎을 합치기는 거절한다.
    assert!(!document.replace(3..4, ""));
    assert!(!document.replace(7..8, ""));
    assert!(!document.is_modified());
    // 칸 안에서는 편집하고 문단을 나눌 수 있다.
    assert!(document.replace(11..11, "\n둘"));
    assert!(xml_of(&loaded).contains("</w:p></w:tc></w:tr></w:tbl>"));
    assert_eq!(xml_of(&loaded).matches("<w:tc>").count(), 1);
    let document = &mut loaded.document;
    // 구역 끝 문단을 나누면 구역 나누기는 뒤쪽에만 남는다.
    assert!(document.replace(3..3, "\n"));
    assert_eq!(xml_of(&loaded).matches("<w:sectPr").count(), 2);
    assert!(loaded.document.paragraphs()[1].props.has_section());
}

#[test]
fn sample_has_tables_images_headers_and_columns() {
    let Some(bytes) = sample() else { return };
    let loaded = load(bytes).unwrap();
    let in_table = loaded
        .document
        .paragraphs()
        .iter()
        .filter(|p| p.block.iter().any(|w| w.table.is_some()))
        .count();
    assert!(in_table >= 14);
    assert!(loaded.document.paragraphs().iter().all(|p| !p.locked));
    let images = loaded
        .document
        .paragraphs()
        .iter()
        .flat_map(|p| &p.spans)
        .filter(|s| matches!(&s.kind, SpanKind::Atom { object: Some(o), .. } if o.image.is_some()))
        .count();
    assert_eq!(images, 1);
    let columns: Vec<usize> = loaded.sections.iter().map(|s| s.columns.len()).collect();
    assert_eq!(columns, [1, 2, 1]);
    assert!(loaded.sections[1].page.width > loaded.sections[1].page.height);
    assert!(
        loaded
            .sections
            .iter()
            .all(|s| s.header.is_some() && s.footer.is_some())
    );
}

/// 표 안팎의 본문 수준 표식은 제자리에 다시 써야 한다.
#[test]
fn markers_between_table_rows_stay_in_place() {
    let row = r#"<w:tr><w:tc><w:p><w:r><w:t>칸</w:t></w:r></w:p></w:tc></w:tr>"#;
    let marker = r#"<w:bookmarkStart w:id="1" w:name="a"/>"#;
    let xml = format!(
        r#"<w:document xmlns:w="{W}"><w:body><w:tbl><w:tblPr/>{row}{marker}{row}</w:tbl><w:sectPr/></w:body></w:document>"#
    );
    let loaded = load(Loaded::blank().package.build_xml(&xml).unwrap()).unwrap();
    assert_eq!(xml_of(&loaded), xml);
}

#[test]
fn formatting_every_paragraph_survives_saving() {
    let Some(bytes) = sample() else { return };
    let mut loaded = load(bytes).unwrap();
    let before = structure(&xml_of(&loaded));
    let length = loaded.document.text().len();
    let text = loaded.document.text().to_string();
    loaded.document.select(0, length);
    for format in [
        CharFormat::Bold(true),
        CharFormat::Italic(false),
        CharFormat::Underline(true),
        CharFormat::Size(13.),
        CharFormat::Color(0x2563eb),
        CharFormat::Highlight(true),
    ] {
        assert!(loaded.document.apply_char(format));
    }
    assert!(loaded.document.apply_alignment(Align::Right));

    let saved = loaded
        .package
        .build(loaded.document.text(), loaded.document.paragraphs())
        .unwrap();
    let again = load(saved).unwrap();
    assert_eq!(again.document.text(), text);
    for para in again.document.paragraphs() {
        assert_eq!(para.props.style.align, Align::Right);
        for span in &para.spans {
            if let SpanKind::Text(props) = &span.kind {
                let style = &props.style;
                assert!(style.bold && !style.italic && style.underline);
                assert_eq!(style.color, 0x2563eb);
                assert_eq!(style.background, Some(0xffff00));
                assert!((style.size - 13. * 96. / 72.).abs() < 0.01);
            }
        }
    }
    // 서식과 정렬 요소 말고는 구조가 그대로여야 한다.
    let mut after = structure(&xml_of(&again));
    let mut before = before;
    for counts in [&mut before, &mut after] {
        counts.remove("jc");
        counts.remove("pPr");
    }
    assert_eq!(after, before);
}

#[test]
fn sample_links_lead_to_bookmarks_and_addresses() {
    let Some(bytes) = sample() else { return };
    let loaded = load(bytes).unwrap();
    let document = &loaded.document;
    let text = document.text();
    let link = |label: &str| {
        let at = text.find(label).unwrap_or_else(|| panic!("{label}"));
        document.link_at(at)
    };
    // 문서 안 링크는 모두 해당 제목의 책갈피로 간다.
    for (label, heading) in [
        ("02  글자", "01  글자"),
        ("03  표", "02  표"),
        ("04  필드", "03  필드"),
        ("05  페이지", "04  페이지"),
        ("06  수식", "05  수식"),
        ("표와 차트 섹션으로 이동", "02  표"),
    ] {
        let Some(Link::Anchor(name)) = link(label) else {
            panic!("{label}: {:?}", link(label));
        };
        let target = document.bookmark(&name).expect(&name);
        let paragraph = &text[document.paragraph_at(target)];
        assert!(paragraph.starts_with(heading), "{label} → {paragraph}");
    }
    let Some(Link::Relation(id)) = link("Microsoft Learn") else {
        panic!("바깥 링크");
    };
    assert!(loaded.links[&id].starts_with("https://learn.microsoft.com/"));
    // 필드로 만든 상호 참조.
    let reference = text.find("표 상호 참조").unwrap();
    let result = reference + text[reference..].find("표 1").unwrap();
    assert!(matches!(document.link_at(result), Some(Link::Anchor(_))));
    assert_eq!(document.link_at(0), None);
}
