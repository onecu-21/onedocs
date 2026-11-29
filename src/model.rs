//! 문단과 글자 구간. 화면에 필요한 서식과, 저장에 필요한 원본 XML을 함께 가진다.

use std::{rc::Rc, sync::Arc};

use gpui::RenderImage;

/// 그림, 수식처럼 글자가 아닌 개체가 본문에서 차지하는 문자.
pub const ATOM: char = '\u{FFFC}';
/// 문단 안의 강제 줄바꿈 (Shift+Enter, `<w:br/>`).
pub const LINE_BREAK: char = '\u{2028}';

#[derive(Clone, Debug, PartialEq)]
pub struct CharStyle {
    pub font: Option<Rc<str>>,
    /// 픽셀 크기 (96 DPI).
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub caps: bool,
    pub color: u32,
    pub background: Option<u32>,
    /// 위 첨자는 1, 아래 첨자는 -1.
    pub script: i8,
}

impl Default for CharStyle {
    fn default() -> Self {
        Self {
            font: None,
            size: 11. * 96. / 72.,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            caps: false,
            color: 0x202020,
            background: None,
            script: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParaStyle {
    pub align: Align,
    pub indent_left: f32,
    pub indent_right: f32,
    /// 첫 줄 추가 들여쓰기. 내어쓰기는 음수.
    pub first_line: f32,
    pub space_before: f32,
    pub space_after: f32,
    /// 글꼴 기본 줄 높이에 곱하는 값.
    pub line_factor: f32,
    /// 고정 줄 높이.
    pub line_exact: Option<f32>,
    pub background: Option<u32>,
    /// (numId, 수준)
    pub list: Option<(u32, u8)>,
    pub page_break_before: bool,
    /// 문단 위아래 테두리 색.
    pub border_top: Option<u32>,
    pub border_bottom: Option<u32>,
}

impl Default for ParaStyle {
    fn default() -> Self {
        Self {
            align: Align::Left,
            indent_left: 0.,
            indent_right: 0.,
            first_line: 0.,
            space_before: 0.,
            space_after: 0.,
            line_factor: 1.,
            line_exact: None,
            background: None,
            list: None,
            page_break_before: false,
            border_top: None,
            border_bottom: None,
        }
    }
}

#[derive(Debug, Default)]
pub struct RunProps {
    /// 원본 `<w:rPr>` 요소 전체. 없으면 빈 문자열.
    pub xml: String,
    pub style: CharStyle,
}

#[derive(Debug, Default)]
pub struct ParaProps {
    /// 원본 `<w:pPr>` 요소 전체. 없으면 빈 문자열.
    pub xml: String,
    pub style: ParaStyle,
    /// 글자가 없는 곳에 새로 입력할 때의 서식.
    pub mark: Rc<RunProps>,
}

impl ParaProps {
    /// 이 문단이 구역의 끝인지.
    pub fn has_section(&self) -> bool {
        self.xml.contains("<w:sectPr")
    }
}

/// 내용을 감싸는 요소 (하이퍼링크, 콘텐츠 컨트롤 등).
#[derive(Debug)]
pub struct Wrapper {
    pub open: String,
    pub close: String,
    /// 문단을 나눌 때 양쪽에 복제해도 되는지.
    pub splittable: bool,
    /// 표를 이루는 요소라면 그 설정.
    pub table: Option<TablePart>,
}

/// 테두리 색. 바깥 `None`은 지정하지 않음, 안쪽 `None`은 테두리 없음.
pub type Edge = Option<Option<u32>>;

#[derive(Clone, Copy, Debug, Default)]
pub struct Borders {
    pub top: Edge,
    pub bottom: Edge,
    pub left: Edge,
    pub right: Edge,
    pub inside_h: Edge,
    pub inside_v: Edge,
}

#[derive(Debug)]
pub enum TablePart {
    Table {
        /// 격자 열 너비.
        columns: Vec<f32>,
        borders: Borders,
        /// 첫 행에만 적용되는 테두리.
        first_row: Borders,
        centered: bool,
        margin_left: f32,
        margin_right: f32,
    },
    Row {
        min_height: f32,
    },
    Cell {
        span: usize,
        fill: Option<u32>,
        borders: Borders,
        /// 세로 위치: 0 위, 1 가운데, 2 아래.
        align: u8,
        /// 위 칸과 세로로 합쳐진 칸.
        merged_up: bool,
    },
}

pub type Wrappers = Vec<Rc<Wrapper>>;

/// 개체 뒤에서 본문 흐름을 끊는 방식.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Flow {
    #[default]
    Continue,
    ColumnBreak,
    PageBreak,
}

/// 글자처럼 배치하는 그림이나 상자.
#[derive(Debug)]
pub struct Object {
    /// 0이면 설명 글자에 맞춘다.
    pub width: f32,
    pub height: f32,
    pub image: Option<Arc<RenderImage>>,
    /// 그림이 아닐 때 보여줄 설명.
    pub label: String,
    pub fill: u32,
    pub stroke: u32,
}

#[derive(Clone, Debug)]
pub enum SpanKind {
    Text(Rc<RunProps>),
    /// 화면에 한 글자로 보이는 개체. 지울 수 있다.
    Atom {
        xml: Rc<str>,
        glyph: char,
        flow: Flow,
        object: Option<Rc<Object>>,
    },
    /// 보이지 않는 요소 (책갈피, 필드 기호 등). 편집해도 지워지지 않는다.
    Marker(Rc<str>),
}

#[derive(Clone, Debug)]
pub struct Span {
    /// 문단 글자에서 차지하는 바이트 수. 표식은 0.
    pub len: usize,
    pub kind: SpanKind,
    pub wrappers: Wrappers,
}

#[derive(Clone, Debug, Default)]
pub struct Para {
    pub spans: Vec<Span>,
    pub props: Rc<ParaProps>,
    /// `<w:p>`의 속성들 (앞 공백 포함).
    pub attrs: Rc<str>,
    /// 바뀌지 않았다면 저장할 때 그대로 쓰는 원본 XML.
    pub source: Option<Rc<str>>,
    /// 아직 편집을 지원하지 않는 블록 (표 등).
    pub locked: bool,
    /// 문단 바깥을 감싸는 요소.
    pub block: Wrappers,
    /// 문단 앞에 있던 본문 수준의 보이지 않는 요소.
    pub leading: String,
    /// `leading`을 쓸 때 열려 있어야 하는 바깥 감싸기 수.
    pub leading_depth: usize,
}

/// 본문과 별도인 글 (머리글, 바닥글).
#[derive(Debug, Default)]
pub struct Story {
    pub text: String,
    pub paragraphs: Vec<Para>,
}

/// (머리글, 바닥글)
pub type HeaderFooter = (Option<Rc<Story>>, Option<Rc<Story>>);

#[derive(Clone, Debug)]
pub struct Section {
    pub page: PageSetup,
    /// 본문 왼쪽 끝을 기준으로 한 (위치, 너비).
    pub columns: Vec<(f32, f32)>,
    /// 단 사이에 선을 긋는지.
    pub separator: bool,
    /// 새 쪽에서 시작하지 않는 구역.
    pub continuous: bool,
    pub header: Option<Rc<Story>>,
    pub footer: Option<Rc<Story>>,
    /// 첫 쪽을 다르게 지정한 경우의 (머리글, 바닥글).
    pub first_page: Option<HeaderFooter>,
}

impl Default for Section {
    fn default() -> Self {
        let page = PageSetup::default();
        Self {
            columns: vec![(0., page.width - page.left - page.right)],
            page,
            separator: false,
            continuous: false,
            header: None,
            footer: None,
            first_page: None,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PageSetup {
    pub width: f32,
    pub height: f32,
    pub left: f32,
    pub right: f32,
    pub top: f32,
    pub bottom: f32,
    /// 용지 끝에서 머리글, 바닥글까지의 거리.
    pub header: f32,
    pub footer: f32,
}

impl Default for PageSetup {
    /// A4, 여백 1인치.
    fn default() -> Self {
        Self {
            width: 794.,
            height: 1123.,
            left: 96.,
            right: 96.,
            top: 96.,
            bottom: 96.,
            header: 48.,
            footer: 48.,
        }
    }
}
