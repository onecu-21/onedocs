//! DOCX 열기와 저장.
//!
//! 원본 패키지의 다른 파트는 압축된 그대로 복사하고, `word/document.xml`에서도
//! 바뀌지 않은 문단은 원본 XML을 그대로 쓴다.

mod object;
mod read;
pub mod styles;
mod write;

use std::{
    collections::HashMap,
    io::{Cursor, Read, Seek, Write},
    path::Path,
    rc::Rc,
};

use roxmltree::Node;
use zip::{ZipArchive, ZipWriter, result::ZipResult, write::SimpleFileOptions};

use crate::{
    document::Document,
    model::{Para, Section, Story},
};
use styles::{Numbering, Styles};

pub const W: &str = "http://schemas.openxmlformats.org/wordprocessingml/2006/main";
const DOCUMENT_PART: &str = "word/document.xml";
/// 압축을 푼 파트 하나의 최대 크기.
const PART_LIMIT: u64 = 64 * 1024 * 1024;

pub type Error = Box<dyn std::error::Error + Send + Sync>;

pub fn elements<'a, 'input>(node: Node<'a, 'input>) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children().filter(|n| n.is_element())
}

pub fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    elements(node).find(|n| n.tag_name().name() == name)
}

pub fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attribute((W, name))
}

/// 저장에 필요한 원본 정보.
pub struct Package {
    /// 원본 파일 전체. 새 문서는 빈 틀이다.
    bytes: Vec<u8>,
    /// `document.xml`에서 첫 블록 앞부분.
    prefix: String,
    /// 마지막 블록 뒷부분 (마지막 구역 설정과 닫는 태그).
    suffix: String,
}

pub struct Loaded {
    pub document: Document,
    pub package: Package,
    /// 문서 순서의 구역. 한 개 이상이다.
    pub sections: Vec<Section>,
    /// 관계 ID → 바깥 링크 주소.
    pub links: HashMap<String, String>,
    pub numbering: Numbering,
}

impl Loaded {
    /// 빈 새 문서.
    pub fn blank() -> Self {
        Self {
            document: Document::default(),
            package: Package {
                bytes: blank_package().expect("빈 문서 틀을 만들 수 있어야 합니다"),
                prefix: format!(
                    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><w:document xmlns:w="{W}"><w:body>"#
                ),
                suffix: concat!(
                    r#"<w:sectPr><w:pgSz w:w="11906" w:h="16838"/>"#,
                    r#"<w:pgMar w:top="1440" w:right="1440" w:bottom="1440" w:left="1440" "#,
                    r#"w:header="708" w:footer="708" w:gutter="0"/></w:sectPr></w:body></w:document>"#
                )
                .to_string(),
            },
            sections: vec![Section::default()],
            links: HashMap::new(),
            numbering: Numbering::default(),
        }
    }
}

pub fn open(path: &Path) -> Result<Loaded, Error> {
    load(std::fs::read(path)?)
}

pub fn load(bytes: Vec<u8>) -> Result<Loaded, Error> {
    let mut archive = ZipArchive::new(Cursor::new(&bytes))?;
    let xml = read_part(&mut archive, DOCUMENT_PART)?.ok_or("word/document.xml이 없습니다")?;
    let styles = read_part(&mut archive, "word/styles.xml")?
        .map_or_else(Styles::default, |xml| Styles::parse(&xml));
    let numbering = read_part(&mut archive, "word/numbering.xml")?
        .map_or_else(Numbering::default, |xml| Numbering::parse(&xml));
    let images = read_images(&mut archive, DOCUMENT_PART)?;
    let body = read::body(&xml, &styles, &images)?;
    let sections = sections(&mut archive, body.sections, &styles)?;
    let links = external_links(&mut archive)?;
    let text = body.text.join("\n");
    Ok(Loaded {
        document: Document::new(text, body.paragraphs),
        sections,
        links,
        numbering,
        package: Package {
            prefix: body.prefix,
            suffix: body.suffix,
            bytes,
        },
    })
}

/// 파트의 관계 목록: (ID, 종류, 패키지 안의 경로). 외부 대상은 뺀다.
fn relationships<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    part: &str,
) -> Result<Vec<(String, String, String)>, Error> {
    let (directory, name) = part.rsplit_once('/').unwrap_or(("", part));
    let Some(xml) = read_part(archive, &format!("{directory}/_rels/{name}.rels"))? else {
        return Ok(Vec::new());
    };
    let document = roxmltree::Document::parse(&xml)?;
    Ok(elements(document.root_element())
        .filter(|n| n.attribute("TargetMode") != Some("External"))
        .filter_map(|n| {
            let target = n.attribute("Target")?;
            let path = match target.strip_prefix('/') {
                Some(absolute) => absolute.to_string(),
                None => format!("{directory}/{target}"),
            };
            Some((
                n.attribute("Id")?.to_string(),
                n.attribute("Type")?.to_string(),
                path,
            ))
        })
        .collect())
}

/// 본문의 바깥 링크: 관계 ID → 주소.
fn external_links<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
) -> Result<HashMap<String, String>, Error> {
    let Some(xml) = read_part(archive, "word/_rels/document.xml.rels")? else {
        return Ok(HashMap::new());
    };
    let document = roxmltree::Document::parse(&xml)?;
    Ok(elements(document.root_element())
        .filter(|n| n.attribute("TargetMode") == Some("External"))
        .filter(|n| {
            n.attribute("Type")
                .is_some_and(|t| t.ends_with("/hyperlink"))
        })
        .filter_map(|n| {
            Some((
                n.attribute("Id")?.to_string(),
                n.attribute("Target")?.to_string(),
            ))
        })
        .collect())
}

/// 파트가 참조하는 그림들. 풀 수 없는 그림은 건너뛴다.
fn read_images<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    part: &str,
) -> Result<object::Images, Error> {
    let mut images = HashMap::new();
    for (id, kind, path) in relationships(archive, part)? {
        if !kind.ends_with("/image") {
            continue;
        }
        let Ok(file) = archive.by_name(&path) else {
            continue;
        };
        let mut bytes = Vec::new();
        file.take(PART_LIMIT).read_to_end(&mut bytes)?;
        if let Some(image) = object::decode(&bytes) {
            images.insert(id, image);
        }
    }
    Ok(images)
}

/// 머리글과 바닥글을 읽어 구역 설정을 완성한다.
fn sections<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    raw: Vec<read::RawSection>,
    styles: &Styles,
) -> Result<Vec<Section>, Error> {
    let mut stories: HashMap<String, Rc<Story>> = HashMap::new();
    for (id, kind, path) in relationships(archive, DOCUMENT_PART)? {
        if !(kind.ends_with("/header") || kind.ends_with("/footer")) {
            continue;
        }
        if let Some(xml) = read_part(archive, &path)? {
            let images = read_images(archive, &path)?;
            stories.insert(id, Rc::new(read::story(&xml, styles, &images)?));
        }
    }
    let find = |id: &Option<String>| id.as_ref().and_then(|id| stories.get(id).cloned());

    // 지정하지 않은 머리글과 바닥글은 앞 구역의 것을 이어받는다.
    let mut inherited: [Option<Rc<Story>>; 4] = Default::default();
    Ok(raw
        .into_iter()
        .map(|section| {
            let ids = [
                &section.header,
                &section.footer,
                &section.first_header,
                &section.first_footer,
            ];
            for (slot, id) in inherited.iter_mut().zip(ids) {
                if let Some(story) = find(id) {
                    *slot = Some(story);
                }
            }
            let [header, footer, first_header, first_footer] = inherited.clone();
            Section {
                page: section.page,
                columns: section.columns,
                separator: section.separator,
                continuous: section.continuous,
                header,
                footer,
                first_page: section.title_page.then_some((first_header, first_footer)),
            }
        })
        .collect())
}

fn read_part<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    name: &str,
) -> Result<Option<String>, Error> {
    let file = match archive.by_name(name) {
        Ok(file) => file,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut text = String::new();
    file.take(PART_LIMIT + 1).read_to_string(&mut text)?;
    if text.len() as u64 > PART_LIMIT {
        return Err(format!("{name}이 너무 큽니다").into());
    }
    Ok(Some(text))
}

impl Package {
    pub fn document_xml(&self, text: &str, paragraphs: &[Para]) -> String {
        let mut xml = self.prefix.clone();
        write::body(&mut xml, text, paragraphs);
        xml.push_str(&self.suffix);
        xml
    }

    fn build(&self, text: &str, paragraphs: &[Para]) -> Result<Vec<u8>, Error> {
        self.build_xml(&self.document_xml(text, paragraphs))
    }

    fn build_xml(&self, xml: &str) -> Result<Vec<u8>, Error> {
        // 깨진 XML은 파일에 쓰지 않는다.
        roxmltree::Document::parse(xml)?;

        let mut source = ZipArchive::new(Cursor::new(&self.bytes))?;
        let mut output = ZipWriter::new(Cursor::new(Vec::new()));
        for index in 0..source.len() {
            let file = source.by_index_raw(index)?;
            if file.name().is_ok_and(|name| name == DOCUMENT_PART) {
                output.start_file(DOCUMENT_PART, SimpleFileOptions::default())?;
                output.write_all(xml.as_bytes())?;
            } else {
                output.raw_copy_file(file)?;
            }
        }
        Ok(output.finish()?.into_inner())
    }

    /// 임시 파일에 다 쓴 뒤 바꿔치기한다.
    pub fn save(&self, text: &str, paragraphs: &[Para], path: &Path) -> Result<(), Error> {
        let bytes = self.build(text, paragraphs)?;
        Ok(crate::files::write_atomic(path, &bytes)?)
    }
}

fn blank_package() -> ZipResult<Vec<u8>> {
    let parts = [
        (
            "[Content_Types].xml",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                r#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">"#,
                r#"<Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>"#,
                r#"<Default Extension="xml" ContentType="application/xml"/>"#,
                r#"<Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/>"#,
                r#"</Types>"#
            ),
        ),
        (
            "_rels/.rels",
            concat!(
                r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
                r#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">"#,
                r#"<Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/>"#,
                r#"</Relationships>"#
            ),
        ),
        (DOCUMENT_PART, ""),
    ];
    let mut output = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in parts {
        output.start_file(name, SimpleFileOptions::default())?;
        output.write_all(content.as_bytes())?;
    }
    Ok(output.finish()?.into_inner())
}

#[cfg(test)]
mod tests;
