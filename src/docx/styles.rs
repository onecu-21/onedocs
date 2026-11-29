//! `styles.xml`과 `numbering.xml`을 읽어 화면에 쓸 서식을 계산한다.

use std::{collections::HashMap, rc::Rc};

use roxmltree::Node;

use super::{attr, child, elements};
use crate::model::{Align, Borders, CharStyle, ParaStyle};

/// twip(1/1440인치)을 96 DPI 픽셀로.
pub fn twips(value: &str) -> Option<f32> {
    value.parse::<f32>().ok().map(|v| v / 15.)
}

fn color(value: &str) -> Option<u32> {
    (value.len() == 6)
        .then(|| u32::from_str_radix(value, 16).ok())
        .flatten()
}

fn highlight(name: &str) -> Option<u32> {
    Some(match name {
        "yellow" => 0xffff00,
        "green" => 0x00ff00,
        "cyan" => 0x00ffff,
        "magenta" => 0xff00ff,
        "blue" => 0x0000ff,
        "red" => 0xff0000,
        "darkBlue" => 0x000080,
        "darkCyan" => 0x008080,
        "darkGreen" => 0x008000,
        "darkMagenta" => 0x800080,
        "darkRed" => 0x800000,
        "darkYellow" => 0x808000,
        "darkGray" => 0x808080,
        "lightGray" => 0xc0c0c0,
        "black" => 0x000000,
        _ => return None,
    })
}

/// 테두리 요소의 색. 테두리를 없애는 설정이면 `None`.
fn border(node: Node) -> Option<u32> {
    match attr(node, "val") {
        Some("nil" | "none") => None,
        _ => Some(attr(node, "color").and_then(color).unwrap_or(0x404040)),
    }
}

/// `tblBorders`나 `tcBorders`의 지정된 변만 덧씌운다.
pub fn apply_borders(borders: &mut Borders, node: Node) {
    for edge in elements(node) {
        let target = match edge.tag_name().name() {
            "top" => &mut borders.top,
            "bottom" => &mut borders.bottom,
            "left" | "start" => &mut borders.left,
            "right" | "end" => &mut borders.right,
            "insideH" => &mut borders.inside_h,
            "insideV" => &mut borders.inside_v,
            _ => continue,
        };
        *target = Some(border(edge));
    }
}

/// 속성 요소 안의 배경색.
pub fn shading(node: Node) -> Option<u32> {
    child(node, "shd")
        .and_then(|n| attr(n, "fill"))
        .and_then(color)
}

/// 표 스타일에서 쓰는 설정.
#[derive(Default)]
pub struct TableStyle {
    pub borders: Borders,
    pub first_row: Borders,
    pub first_row_fill: Option<u32>,
}

fn enabled(node: Node) -> bool {
    !matches!(attr(node, "val"), Some("0" | "false" | "none" | "off"))
}

/// `<w:rPr>`의 설정을 덧씌운다.
pub fn apply_run(style: &mut CharStyle, rpr: Node) {
    for node in elements(rpr) {
        match node.tag_name().name() {
            "b" => style.bold = enabled(node),
            "i" => style.italic = enabled(node),
            "u" => style.underline = enabled(node),
            "strike" | "dstrike" => style.strike = enabled(node),
            "caps" | "smallCaps" => style.caps = enabled(node),
            "sz" => {
                if let Some(half) = attr(node, "val").and_then(|v| v.parse::<f32>().ok()) {
                    style.size = (half / 2. * 96. / 72.).clamp(4., 400.);
                }
            }
            "color" => {
                style.color = attr(node, "val")
                    .and_then(color)
                    .unwrap_or_else(|| CharStyle::default().color);
            }
            "highlight" => style.background = attr(node, "val").and_then(highlight),
            "shd" => {
                // Word처럼 형광펜이 글자 음영보다 위에 보이게 한다.
                let highlighted = child(rpr, "highlight")
                    .and_then(|n| attr(n, "val"))
                    .and_then(highlight)
                    .is_some();
                if let Some(fill) = attr(node, "fill").and_then(color).filter(|_| !highlighted) {
                    style.background = Some(fill);
                }
            }
            "vertAlign" => {
                style.script = match attr(node, "val") {
                    Some("superscript") => 1,
                    Some("subscript") => -1,
                    _ => 0,
                }
            }
            "rFonts" => {
                if let Some(name) = attr(node, "ascii").or_else(|| attr(node, "eastAsia")) {
                    style.font = Some(Rc::from(name));
                }
            }
            _ => {}
        }
    }
}

/// `<w:pPr>`의 설정을 덧씌운다.
pub fn apply_para(style: &mut ParaStyle, ppr: Node) {
    for node in elements(ppr) {
        let px = |name: &str| attr(node, name).and_then(twips);
        match node.tag_name().name() {
            "jc" => {
                style.align = match attr(node, "val") {
                    Some("center") => Align::Center,
                    Some("right" | "end") => Align::Right,
                    _ => Align::Left,
                }
            }
            "ind" => {
                if let Some(v) = px("left").or_else(|| px("start")) {
                    style.indent_left = v;
                }
                if let Some(v) = px("right").or_else(|| px("end")) {
                    style.indent_right = v;
                }
                if let Some(v) = px("firstLine") {
                    style.first_line = v;
                }
                if let Some(v) = px("hanging") {
                    style.first_line = -v;
                }
            }
            "spacing" => {
                if let Some(v) = px("before") {
                    style.space_before = v;
                }
                if let Some(v) = px("after") {
                    style.space_after = v;
                }
                if let Some(line) = attr(node, "line").and_then(|v| v.parse::<f32>().ok()) {
                    if matches!(attr(node, "lineRule"), Some("exact" | "atLeast")) {
                        style.line_exact = Some(line / 15.);
                    } else {
                        style.line_factor = (line / 240.).clamp(0.5, 5.);
                        style.line_exact = None;
                    }
                }
            }
            "shd" => {
                if let Some(fill) = attr(node, "fill").and_then(color) {
                    style.background = Some(fill);
                }
            }
            "numPr" => {
                let value = |name| child(node, name).and_then(|n| attr(n, "val"));
                let level = value("ilvl").and_then(|v| v.parse().ok());
                match value("numId").and_then(|v| v.parse::<u32>().ok()) {
                    Some(0) => style.list = None,
                    Some(id) => style.list = Some((id, level.unwrap_or(0))),
                    None => {
                        if let (Some((_, current)), Some(level)) = (&mut style.list, level) {
                            *current = level;
                        }
                    }
                }
            }
            "pageBreakBefore" => style.page_break_before = enabled(node),
            "pBdr" => {
                let edge = |name| child(node, name).and_then(border);
                style.border_top = edge("top");
                style.border_bottom = edge("bottom");
            }
            _ => {}
        }
    }
}

#[derive(Default)]
pub struct Styles {
    default_para: ParaStyle,
    default_run: CharStyle,
    default_id: Option<String>,
    /// 스타일 ID → (부모, pPr, rPr)
    entries: HashMap<String, StyleEntry>,
}

struct StyleEntry {
    based_on: Option<String>,
    /// 부모부터 적용할 수 있도록 원본 XML 조각을 보관한다.
    ppr: Option<String>,
    rpr: Option<String>,
    /// 표 스타일의 `tblPr`과 첫 행 설정.
    tbl: Option<String>,
    first_row: Option<String>,
}

/// 네임스페이스 선언 없이 잘라 낸 조각을 다시 읽는다.
fn with_fragment(xml: &str, apply: impl FnOnce(Node)) {
    let wrapped = format!(r#"<root xmlns:w="{}">{xml}</root>"#, super::W);
    if let Ok(document) = roxmltree::Document::parse(&wrapped)
        && let Some(node) = elements(document.root_element()).next()
    {
        apply(node);
    }
}

impl Styles {
    pub fn parse(xml: &str) -> Self {
        let mut styles = Self::default();
        let Ok(document) = roxmltree::Document::parse(xml) else {
            return styles;
        };
        for node in elements(document.root_element()) {
            match node.tag_name().name() {
                "docDefaults" => {
                    if let Some(ppr) = child(node, "pPrDefault").and_then(|n| child(n, "pPr")) {
                        apply_para(&mut styles.default_para, ppr);
                    }
                    if let Some(rpr) = child(node, "rPrDefault").and_then(|n| child(n, "rPr")) {
                        apply_run(&mut styles.default_run, rpr);
                    }
                }
                "style" => {
                    let Some(id) = attr(node, "styleId") else {
                        continue;
                    };
                    if attr(node, "type") == Some("paragraph")
                        && matches!(attr(node, "default"), Some("1" | "true"))
                    {
                        styles.default_id = Some(id.to_string());
                    }
                    let raw = |name| child(node, name).map(|n| xml[n.range()].to_string());
                    styles.entries.insert(
                        id.to_string(),
                        StyleEntry {
                            based_on: child(node, "basedOn")
                                .and_then(|n| attr(n, "val"))
                                .map(str::to_string),
                            ppr: raw("pPr"),
                            rpr: raw("rPr"),
                            tbl: raw("tblPr"),
                            first_row: elements(node)
                                .find(|n| {
                                    n.tag_name().name() == "tblStylePr"
                                        && attr(*n, "type") == Some("firstRow")
                                })
                                .map(|n| xml[n.range()].to_string()),
                        },
                    );
                }
                _ => {}
            }
        }
        styles
    }

    /// 부모가 먼저 오는 상속 순서.
    fn chain(&self, id: Option<&str>) -> Vec<&StyleEntry> {
        let mut chain = Vec::new();
        let mut next = id;
        while let Some(entry) = next.and_then(|id| self.entries.get(id)) {
            chain.push(entry);
            if chain.len() > 16 {
                break;
            }
            next = entry.based_on.as_deref();
        }
        chain.reverse();
        chain
    }

    pub fn table(&self, id: Option<&str>) -> TableStyle {
        let mut table = TableStyle::default();
        for entry in self.chain(id) {
            if let Some(tbl) = &entry.tbl {
                with_fragment(tbl, |node| {
                    if let Some(borders) = child(node, "tblBorders") {
                        apply_borders(&mut table.borders, borders);
                    }
                });
            }
            if let Some(first) = &entry.first_row {
                with_fragment(first, |node| {
                    if let Some(tcpr) = child(node, "tcPr") {
                        if let Some(borders) = child(tcpr, "tcBorders") {
                            apply_borders(&mut table.first_row, borders);
                        }
                        table.first_row_fill = shading(tcpr).or(table.first_row_fill);
                    }
                });
            }
        }
        table
    }

    /// 문단 스타일 ID에 해당하는 문단 서식과 글자 서식.
    /// `table`은 표 안일 때의 (표 스타일 ID, 첫 행 여부).
    pub fn paragraph(
        &self,
        id: Option<&str>,
        table: Option<(Option<&str>, bool)>,
    ) -> (ParaStyle, CharStyle) {
        let mut para = self.default_para.clone();
        let mut run = self.default_run.clone();
        // 표 스타일은 문서 기본값과 문단 스타일 사이에 적용된다.
        if let Some((table_id, first_row)) = table {
            for entry in self.chain(table_id) {
                if let Some(ppr) = &entry.ppr {
                    with_fragment(ppr, |node| apply_para(&mut para, node));
                }
                if let Some(rpr) = &entry.rpr {
                    with_fragment(rpr, |node| apply_run(&mut run, node));
                }
                if let Some(first) = entry.first_row.as_ref().filter(|_| first_row) {
                    with_fragment(first, |node| {
                        if let Some(rpr) = child(node, "rPr") {
                            apply_run(&mut run, rpr);
                        }
                    });
                }
            }
        }
        for entry in self.chain(id.or(self.default_id.as_deref())) {
            if let Some(ppr) = &entry.ppr {
                with_fragment(ppr, |node| apply_para(&mut para, node));
            }
            if let Some(rpr) = &entry.rpr {
                with_fragment(rpr, |node| apply_run(&mut run, node));
            }
        }
        (para, run)
    }

    /// 글자 스타일을 덧씌운다.
    pub fn apply_character(&self, id: &str, run: &mut CharStyle) {
        for entry in self.chain(Some(id)) {
            if let Some(rpr) = &entry.rpr {
                with_fragment(rpr, |node| apply_run(run, node));
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct ListLevel {
    pub format: String,
    /// `%1.`처럼 `%N`이 N수준 번호로 바뀐다.
    pub text: String,
    pub start: u32,
    pub indent_left: Option<f32>,
    pub first_line: Option<f32>,
}

#[derive(Default)]
pub struct Numbering {
    /// (numId, 수준) → 설정
    pub levels: HashMap<(u32, u8), ListLevel>,
}

impl Numbering {
    pub fn parse(xml: &str) -> Self {
        let mut numbering = Self::default();
        let Ok(document) = roxmltree::Document::parse(xml) else {
            return numbering;
        };
        let mut abstracts: HashMap<&str, Vec<(u8, ListLevel)>> = HashMap::new();
        for node in elements(document.root_element()) {
            if node.tag_name().name() != "abstractNum" {
                continue;
            }
            let Some(id) = attr(node, "abstractNumId") else {
                continue;
            };
            for level in elements(node).filter(|n| n.tag_name().name() == "lvl") {
                let value = |name| child(level, name).and_then(|n| attr(n, "val"));
                let Some(index) = attr(level, "ilvl").and_then(|v| v.parse().ok()) else {
                    continue;
                };
                let mut indent = ParaStyle {
                    indent_left: f32::NAN,
                    first_line: f32::NAN,
                    ..ParaStyle::default()
                };
                if let Some(ppr) = child(level, "pPr") {
                    apply_para(&mut indent, ppr);
                }
                abstracts.entry(id).or_default().push((
                    index,
                    ListLevel {
                        format: value("numFmt").unwrap_or("decimal").to_string(),
                        text: value("lvlText").unwrap_or("").to_string(),
                        start: value("start").and_then(|v| v.parse().ok()).unwrap_or(1),
                        indent_left: Some(indent.indent_left).filter(|v| !v.is_nan()),
                        first_line: Some(indent.first_line).filter(|v| !v.is_nan()),
                    },
                ));
            }
        }
        for node in elements(document.root_element()) {
            if node.tag_name().name() != "num" {
                continue;
            }
            let id = attr(node, "numId").and_then(|v| v.parse::<u32>().ok());
            let target = child(node, "abstractNumId").and_then(|n| attr(n, "val"));
            if let (Some(id), Some(levels)) = (id, target.and_then(|t| abstracts.get(t))) {
                for (index, level) in levels {
                    numbering.levels.insert((id, *index), level.clone());
                }
            }
        }
        numbering
    }
}
