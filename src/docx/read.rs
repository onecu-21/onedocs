//! 본문, 머리글, 바닥글 XML을 문단 목록으로 읽는다.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use gpui::RenderImage;
use roxmltree::Node;

use super::{
    Error, attr, child, elements,
    object::{self, Images},
    styles::{Styles, apply_borders, apply_para, apply_run, shading, twips},
};
use crate::model::{
    ATOM, Borders, Flow, LINE_BREAK, Object, PageSetup, Para, ParaProps, ParaStyle, RunProps, Span,
    SpanKind, Story, TablePart, Wrapper, Wrappers,
};

/// 감싸기 요소가 겹칠 수 있는 최대 깊이.
const DEPTH_LIMIT: usize = 32;

pub struct Body {
    pub prefix: String,
    pub suffix: String,
    pub paragraphs: Vec<Para>,
    /// 문단별 글자.
    pub text: Vec<String>,
    /// 문서 순서의 구역 설정. 한 개 이상이다.
    pub sections: Vec<RawSection>,
}

/// 머리글과 바닥글을 아직 관계 ID로 가리키는 구역 설정.
#[derive(Default)]
pub struct RawSection {
    pub page: PageSetup,
    pub columns: Vec<(f32, f32)>,
    pub separator: bool,
    pub continuous: bool,
    pub title_page: bool,
    pub header: Option<String>,
    pub footer: Option<String>,
    pub first_header: Option<String>,
    pub first_footer: Option<String>,
}

/// 지금 읽는 위치를 감싼 표.
#[derive(Clone)]
struct TableContext {
    style: Option<String>,
    first_row: bool,
}

struct Reader<'a> {
    xml: &'a str,
    styles: &'a Styles,
    images: &'a Images,
    paragraphs: Vec<Para>,
    text: Vec<String>,
    /// 다음 문단 앞에 붙일 요소와, 그 요소가 놓인 감싸기 깊이.
    leading: String,
    leading_depth: usize,
    table: Option<TableContext>,
}

impl<'a> Reader<'a> {
    fn new(xml: &'a str, styles: &'a Styles, images: &'a Images) -> Self {
        Self {
            xml,
            styles,
            images,
            paragraphs: Vec::new(),
            text: Vec::new(),
            leading: String::new(),
            leading_depth: 0,
            table: None,
        }
    }

    fn ensure_paragraph(&mut self) {
        if self.paragraphs.is_empty() {
            let props = self.para_props(None);
            self.push(
                Para {
                    props,
                    ..Para::default()
                },
                String::new(),
            );
        }
    }
}

pub fn body(xml: &str, styles: &Styles, images: &Images) -> Result<Body, Error> {
    let document = roxmltree::Document::parse(xml)?;
    let body = child(document.root_element(), "body").ok_or("문서 본문이 없습니다")?;
    if !xml[body.range()].starts_with("<w:body") {
        return Err("지원하지 않는 XML 네임스페이스 접두사입니다".into());
    }
    let blocks: Vec<Node> = elements(body).collect();
    // 본문 마지막의 sectPr은 문단이 아니므로 뒷부분에 남긴다.
    let last_section = blocks
        .last()
        .copied()
        .filter(|n| n.tag_name().name() == "sectPr");
    let content = &blocks[..blocks.len() - usize::from(last_section.is_some())];

    let close = body.range().end - "</w:body>".len();
    let (first, end) = match (blocks.first(), last_section) {
        (Some(first), Some(section)) => (first.range().start, section.range().start),
        (Some(first), None) => (first.range().start, close),
        (None, _) => {
            return Err("본문이 비어 있습니다".into());
        }
    };

    let mut reader = Reader::new(xml, styles, images);
    for &node in content {
        reader.block(node, &Vec::new(), 0);
    }
    reader.ensure_paragraph();
    let suffix = format!("{}{}", reader.leading, &xml[end..]);

    // 문단 속성의 sectPr들과 본문 끝의 sectPr.
    let mut sections: Vec<RawSection> = body
        .descendants()
        .filter(|n| {
            n.tag_name().name() == "sectPr"
                && n.parent().is_some_and(|p| {
                    p == body
                        || (p.tag_name().name() == "pPr"
                            && p.parent().is_some_and(|g| g.tag_name().name() == "p"))
                })
        })
        .map(section)
        .collect();
    if last_section.is_none() {
        sections.push(section_default());
    }

    Ok(Body {
        prefix: xml[..first].to_string(),
        suffix,
        paragraphs: reader.paragraphs,
        text: reader.text,
        sections,
    })
}

/// 머리글이나 바닥글 파트.
pub fn story(xml: &str, styles: &Styles, images: &Images) -> Result<Story, Error> {
    let document = roxmltree::Document::parse(xml)?;
    let mut reader = Reader::new(xml, styles, images);
    for node in elements(document.root_element()) {
        reader.block(node, &Vec::new(), 0);
    }
    reader.ensure_paragraph();
    Ok(Story {
        text: reader.text.join("\n"),
        paragraphs: reader.paragraphs,
    })
}

fn section_default() -> RawSection {
    let page = PageSetup::default();
    RawSection {
        columns: vec![(0., page.width - page.left - page.right)],
        page,
        ..RawSection::default()
    }
}

fn section(node: Node) -> RawSection {
    let mut page = PageSetup::default();
    let read = |element: &str, name: &str, target: &mut f32| {
        if let Some(value) = child(node, element)
            .and_then(|n| attr(n, name))
            .and_then(twips)
        {
            *target = value.abs();
        }
    };
    read("pgSz", "w", &mut page.width);
    read("pgSz", "h", &mut page.height);
    read("pgMar", "left", &mut page.left);
    read("pgMar", "right", &mut page.right);
    read("pgMar", "top", &mut page.top);
    read("pgMar", "bottom", &mut page.bottom);
    read("pgMar", "header", &mut page.header);
    read("pgMar", "footer", &mut page.footer);
    page.width = page.width.clamp(200., 4000.);
    page.height = page.height.clamp(200., 4000.);
    page.left = page.left.min(page.width / 3.);
    page.right = page.right.min(page.width / 3.);
    page.top = page.top.min(page.height / 3.);
    page.bottom = page.bottom.min(page.height / 3.);
    page.header = page.header.min(page.height / 4.);
    page.footer = page.footer.min(page.height / 4.);

    let content = page.width - page.left - page.right;
    let cols = child(node, "cols");
    let value = |name| cols.and_then(|n| attr(n, name));
    let count = value("num")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 12);
    let space = value("space").and_then(twips).unwrap_or(48.);
    let mut columns = Vec::new();
    if matches!(value("equalWidth"), Some("0" | "false"))
        && let Some(cols) = cols
    {
        let mut x = 0.;
        for column in elements(cols) {
            let width = attr(column, "w").and_then(twips).unwrap_or(0.);
            columns.push((x, width.max(40.)));
            x += width + attr(column, "space").and_then(twips).unwrap_or(0.);
        }
    }
    if columns.is_empty() {
        let width = ((content - space * (count - 1) as f32) / count as f32).max(40.);
        columns = (0..count)
            .map(|i| (i as f32 * (width + space), width))
            .collect();
    }

    let reference = |element: &str, kind: &str| {
        elements(node)
            .find(|n| n.tag_name().name() == element && attr(*n, "type") == Some(kind))
            .and_then(|n| n.attribute((object::R, "id")))
            .map(str::to_string)
    };
    RawSection {
        page,
        columns,
        separator: matches!(value("sep"), Some("1" | "true" | "on")),
        continuous: child(node, "type").and_then(|n| attr(n, "val")) == Some("continuous"),
        title_page: child(node, "titlePg").is_some(),
        header: reference("headerReference", "default"),
        footer: reference("footerReference", "default"),
        first_header: reference("headerReference", "first"),
        first_footer: reference("footerReference", "first"),
    }
}

/// 블록 위치에 올 수 있는, 안에 문단을 담는 요소.
fn is_block(node: Node) -> bool {
    matches!(
        node.tag_name().name(),
        "p" | "tbl" | "tr" | "tc" | "sdt" | "customXml"
    )
}

/// 껍데기(sdt 등)를 벗기고 `name`인 자식들을 모은다.
fn rows_or_cells<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Vec<Node<'a, 'input>> {
    let mut found = Vec::new();
    for inner in elements(node) {
        match inner.tag_name().name() {
            n if n == name => found.push(inner),
            "sdt" | "customXml" => {
                let content = child(inner, "sdtContent").unwrap_or(inner);
                found.extend(elements(content).filter(|n| n.tag_name().name() == name));
            }
            _ => {}
        }
    }
    found
}

/// 모든 행에 칸이 있고 모든 칸에 문단이 있어야 편집할 수 있다.
fn editable_table(table: Node) -> bool {
    let rows = rows_or_cells(table, "tr");
    !rows.is_empty()
        && rows.iter().all(|&row| {
            let cells = rows_or_cells(row, "tc");
            !cells.is_empty() && cells.iter().all(|&cell| elements(cell).any(is_block))
        })
}

impl<'a> Reader<'a> {
    fn raw(&self, node: Node) -> &'a str {
        &self.xml[node.range()]
    }

    /// `content`의 첫 자식부터 마지막 자식까지를 내용으로 보는 감싸기.
    fn wrapper(
        &self,
        node: Node,
        first: Node,
        last: Node,
        splittable: bool,
        table: Option<TablePart>,
    ) -> Rc<Wrapper> {
        Rc::new(Wrapper {
            open: self.xml[node.range().start..first.range().start].to_string(),
            close: self.xml[last.range().end..node.range().end].to_string(),
            splittable,
            table,
        })
    }

    fn push(&mut self, mut para: Para, text: String) {
        para.leading = std::mem::take(&mut self.leading);
        para.leading_depth = self.leading_depth;
        self.paragraphs.push(para);
        self.text.push(text);
    }

    fn block(&mut self, node: Node, wrappers: &Wrappers, depth: usize) {
        let name = node.tag_name().name();
        match name {
            "p" => self.paragraph(node, wrappers),
            "tbl" if depth < DEPTH_LIMIT && editable_table(node) => {
                let outer = self.table.take();
                let style = child(node, "tblPr")
                    .and_then(|n| child(n, "tblStyle"))
                    .and_then(|n| attr(n, "val"))
                    .map(str::to_string);
                let part = self.table_part(node, style.as_deref());
                self.table = Some(TableContext {
                    style,
                    first_row: true,
                });
                self.container(node, node, Some(part), wrappers, depth);
                self.table = outer;
            }
            "tr" if self.table.is_some() => {
                let part = TablePart::Row {
                    min_height: child(node, "trPr")
                        .and_then(|n| child(n, "trHeight"))
                        .and_then(|n| attr(n, "val"))
                        .and_then(twips)
                        .unwrap_or(0.)
                        .min(2000.),
                };
                self.container(node, node, Some(part), wrappers, depth);
                if let Some(table) = &mut self.table {
                    table.first_row = false;
                }
            }
            "tc" if self.table.is_some() => {
                let part = self.cell_part(node);
                self.container(node, node, Some(part), wrappers, depth);
            }
            "sdt" | "customXml" if depth < DEPTH_LIMIT => {
                let content = child(node, "sdtContent").unwrap_or(node);
                if elements(content).any(is_block) {
                    self.container(node, content, None, wrappers, depth);
                } else {
                    self.locked(self.raw(node), vec!["[개체]".into()], wrappers);
                }
            }
            "tbl" => self.locked(self.raw(node), vec!["[표]".into()], wrappers),
            "bookmarkStart" | "bookmarkEnd" | "commentRangeStart" | "commentRangeEnd"
            | "proofErr" | "permStart" | "permEnd" => {
                let raw = self.raw(node);
                self.leading.push_str(raw);
                self.leading_depth = wrappers.len();
            }
            "sectPr" => {}
            _ => self.locked(self.raw(node), vec!["[개체]".into()], wrappers),
        }
    }

    /// `node`를 감싸기로 삼고 `content` 안의 블록들을 읽는다.
    fn container(
        &mut self,
        node: Node,
        content: Node,
        part: Option<TablePart>,
        wrappers: &Wrappers,
        depth: usize,
    ) {
        let children: Vec<Node> = elements(content).collect();
        let (Some(first), Some(last)) = (
            children.iter().position(|&n| is_block(n)),
            children.iter().rposition(|&n| is_block(n)),
        ) else {
            return self.locked(self.raw(node), vec!["[개체]".into()], wrappers);
        };
        let mut wrappers = wrappers.clone();
        wrappers.push(self.wrapper(node, children[first], children[last], true, part));
        for &inner in &children[first..=last] {
            self.block(inner, &wrappers, depth + 1);
        }
    }

    fn table_part(&self, node: Node, style: Option<&str>) -> TablePart {
        let style = self.styles.table(style);
        let properties = child(node, "tblPr");
        let mut borders = style.borders;
        if let Some(own) = properties.and_then(|n| child(n, "tblBorders")) {
            apply_borders(&mut borders, own);
        }
        let columns = child(node, "tblGrid")
            .map(|grid| {
                elements(grid)
                    .filter(|n| n.tag_name().name() == "gridCol")
                    .map(|n| attr(n, "w").and_then(twips).unwrap_or(0.).clamp(0., 4000.))
                    .collect()
            })
            .unwrap_or_default();
        let margin = |side| {
            properties
                .and_then(|n| child(n, "tblCellMar"))
                .and_then(|n| child(n, side))
                .and_then(|n| attr(n, "w"))
                .and_then(twips)
                .unwrap_or(7.2)
                .clamp(0., 100.)
        };
        TablePart::Table {
            columns,
            borders,
            first_row: style.first_row,
            centered: properties
                .and_then(|n| child(n, "jc"))
                .and_then(|n| attr(n, "val"))
                == Some("center"),
            margin_left: margin("left"),
            margin_right: margin("right"),
        }
    }

    fn cell_part(&self, node: Node) -> TablePart {
        let properties = child(node, "tcPr");
        let value = |name| properties.and_then(|n| child(n, name));
        let mut borders = Borders::default();
        if let Some(own) = value("tcBorders") {
            apply_borders(&mut borders, own);
        }
        let first_row_fill = self
            .table
            .as_ref()
            .filter(|t| t.first_row)
            .and_then(|t| self.styles.table(t.style.as_deref()).first_row_fill);
        TablePart::Cell {
            span: value("gridSpan")
                .and_then(|n| attr(n, "val"))
                .and_then(|v| v.parse().ok())
                .unwrap_or(1usize)
                .clamp(1, 64),
            fill: properties.and_then(shading).or(first_row_fill),
            borders,
            align: match value("vAlign").and_then(|n| attr(n, "val")) {
                Some("center") => 1,
                Some("bottom") => 2,
                _ => 0,
            },
            merged_up: value("vMerge").is_some_and(|n| attr(n, "val") != Some("restart")),
        }
    }

    /// 편집할 수 없는 블록. 첫 줄이 원본 XML을 갖는다.
    fn locked(&mut self, raw: &str, lines: Vec<String>, wrappers: &Wrappers) {
        let (style, mut run) = self.styles.paragraph(None, None);
        run.color = 0x555555;
        let run = Rc::new(RunProps {
            xml: String::new(),
            style: run,
        });
        let props = Rc::new(ParaProps {
            xml: String::new(),
            style: ParaStyle {
                background: Some(0xf1f3f5),
                list: None,
                space_before: 0.,
                space_after: 0.,
                ..style
            },
            mark: run.clone(),
        });
        for (index, line) in lines.into_iter().enumerate() {
            self.push(
                Para {
                    spans: vec![Span {
                        len: line.len(),
                        kind: SpanKind::Text(run.clone()),
                        wrappers: Vec::new(),
                    }],
                    props: props.clone(),
                    source: Some(if index == 0 { raw.into() } else { "".into() }),
                    locked: true,
                    block: wrappers.clone(),
                    ..Para::default()
                },
                line,
            );
        }
    }

    fn table_style(&self) -> Option<(Option<&str>, bool)> {
        self.table
            .as_ref()
            .map(|t| (t.style.as_deref(), t.first_row))
    }

    fn para_props(&self, ppr: Option<Node>) -> Rc<ParaProps> {
        let id = ppr
            .and_then(|n| child(n, "pStyle"))
            .and_then(|n| attr(n, "val"));
        let (mut style, mut run) = self.styles.paragraph(id, self.table_style());
        if let Some(ppr) = ppr {
            apply_para(&mut style, ppr);
        }
        let mark_rpr = ppr.and_then(|n| child(n, "rPr"));
        if let Some(rpr) = mark_rpr {
            apply_run(&mut run, rpr);
        }
        Rc::new(ParaProps {
            xml: ppr.map_or_else(String::new, |n| self.raw(n).to_string()),
            style,
            mark: Rc::new(RunProps {
                xml: mark_rpr.map_or_else(String::new, |n| self.raw(n).to_string()),
                style: run,
            }),
        })
    }

    fn run_props(&self, paragraph_style: Option<&str>, rpr: Option<Node>) -> Rc<RunProps> {
        let (_, mut style) = self.styles.paragraph(paragraph_style, self.table_style());
        if let Some(rpr) = rpr {
            if let Some(id) = child(rpr, "rStyle").and_then(|n| attr(n, "val")) {
                self.styles.apply_character(id, &mut style);
            }
            apply_run(&mut style, rpr);
        }
        Rc::new(RunProps {
            xml: rpr.map_or_else(String::new, |n| self.raw(n).to_string()),
            style,
        })
    }

    fn paragraph(&mut self, node: Node, wrappers: &Wrappers) {
        let ppr = child(node, "pPr");
        let style_id = ppr
            .and_then(|n| child(n, "pStyle"))
            .and_then(|n| attr(n, "val"));
        let raw = self.raw(node);
        let tag_end = raw.find('>').unwrap_or(raw.len());
        let attrs = raw[..tag_end]
            .trim_end_matches('/')
            .strip_prefix("<w:p")
            .unwrap_or("")
            .trim_end();

        let mut spans = Vec::new();
        let mut text = String::new();
        for inner in elements(node) {
            if inner.tag_name().name() != "pPr" {
                self.inline(inner, style_id, &Vec::new(), &mut spans, &mut text, 0);
            }
        }
        self.push(
            Para {
                spans,
                props: self.para_props(ppr),
                attrs: attrs.into(),
                source: Some(raw.into()),
                block: wrappers.clone(),
                ..Para::default()
            },
            text,
        );
    }

    fn inline(
        &self,
        node: Node,
        style_id: Option<&str>,
        wrappers: &Wrappers,
        spans: &mut Vec<Span>,
        text: &mut String,
        depth: usize,
    ) {
        let name = node.tag_name().name();
        match name {
            "r" => self.run(node, style_id, wrappers, spans, text),
            "hyperlink" | "ins" | "moveTo" | "smartTag" | "customXml" | "sdt" | "fldSimple"
                if depth < DEPTH_LIMIT =>
            {
                let content = if name == "sdt" {
                    child(node, "sdtContent")
                } else {
                    Some(node)
                };
                let found =
                    content.and_then(|c| Some((c, elements(c).next()?, elements(c).last()?)));
                match found {
                    Some((content, first, last)) => {
                        let mut wrappers = wrappers.clone();
                        wrappers.push(self.wrapper(node, first, last, name == "hyperlink", None));
                        for inner in elements(content) {
                            self.inline(inner, style_id, &wrappers, spans, text, depth + 1);
                        }
                    }
                    None => spans.push(marker(self.raw(node), wrappers)),
                }
            }
            "oMath" | "oMathPara" => atom(
                Atom {
                    xml: self.raw(node).into(),
                    glyph: '∑',
                    flow: Flow::Continue,
                    object: Some(Rc::new(object::math(node))),
                },
                wrappers,
                spans,
                text,
            ),
            _ => spans.push(marker(self.raw(node), wrappers)),
        }
    }

    fn run(
        &self,
        node: Node,
        style_id: Option<&str>,
        wrappers: &Wrappers,
        spans: &mut Vec<Span>,
        text: &mut String,
    ) {
        let rpr = child(node, "rPr");
        let props = self.run_props(style_id, rpr);
        // 개체와 표식은 같은 글자 서식을 가진 독립된 `<w:r>`로 보관한다.
        let alone = |inner: Node| format!("<w:r>{}{}</w:r>", props.xml, self.raw(inner));
        for inner in elements(node) {
            let value = match inner.tag_name().name() {
                "rPr" => continue,
                "t" => inner
                    .text()
                    .unwrap_or("")
                    .replace(['\n', '\r', ATOM, LINE_BREAK], " "),
                "tab" => "\t".to_string(),
                "cr" => LINE_BREAK.to_string(),
                "br" if matches!(attr(inner, "type"), None | Some("textWrapping"))
                    && attr(inner, "clear").is_none() =>
                {
                    LINE_BREAK.to_string()
                }
                other => {
                    let mut flow = Flow::Continue;
                    let mut object: Option<Object> = None;
                    let glyph = match other {
                        "br" => {
                            flow = match attr(inner, "type") {
                                Some("page") => Flow::PageBreak,
                                Some("column") => Flow::ColumnBreak,
                                _ => Flow::Continue,
                            };
                            Some(if flow == Flow::PageBreak {
                                '↡'
                            } else {
                                '↵'
                            })
                        }
                        "drawing" | "AlternateContent" | "pict" | "object" => {
                            object = Some(object::drawing(inner, self.images));
                            Some('▣')
                        }
                        "footnoteReference" => Some('†'),
                        "endnoteReference" => Some('‡'),
                        "sym" => Some('□'),
                        "noBreakHyphen" => Some('‑'),
                        _ => None,
                    };
                    match glyph {
                        Some(glyph) => atom(
                            Atom {
                                xml: alone(inner).into(),
                                glyph,
                                flow,
                                object: object.map(Rc::new),
                            },
                            wrappers,
                            spans,
                            text,
                        ),
                        None => spans.push(marker(&alone(inner), wrappers)),
                    }
                    continue;
                }
            };
            if value.is_empty() {
                continue;
            }
            text.push_str(&value);
            spans.push(Span {
                len: value.len(),
                kind: SpanKind::Text(props.clone()),
                wrappers: wrappers.clone(),
            });
        }
    }
}

fn marker(raw: &str, wrappers: &Wrappers) -> Span {
    Span {
        len: 0,
        kind: SpanKind::Marker(raw.into()),
        wrappers: wrappers.clone(),
    }
}

struct Atom {
    xml: Rc<str>,
    glyph: char,
    flow: Flow,
    object: Option<Rc<Object>>,
}

fn atom(atom: Atom, wrappers: &Wrappers, spans: &mut Vec<Span>, text: &mut String) {
    text.push(ATOM);
    spans.push(Span {
        len: ATOM.len_utf8(),
        kind: SpanKind::Atom {
            xml: atom.xml,
            glyph: atom.glyph,
            flow: atom.flow,
            object: atom.object,
        },
        wrappers: wrappers.clone(),
    });
}

/// 관계 ID로 찾는 그림 모음.
pub type ImageMap = HashMap<String, Arc<RenderImage>>;
