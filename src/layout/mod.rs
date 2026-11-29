//! 문서를 화면 줄로 나누고 구역의 용지, 단, 머리글에 맞춰 배치한다.
//! 좌표는 가장 넓은 쪽의 왼쪽 위(첫 쪽 위)를 원점으로 한다.

mod lists;
mod table;
mod text;

use std::{borrow::Cow, collections::HashSet, ops::Range, rc::Rc};

use gpui::{Bounds, Pixels, Point, ShapedLine, Window, point, px, size};

use crate::{
    document::Document,
    docx::styles::Numbering,
    model::{CharStyle, Flow, Object, Para, Section, SpanKind, Story, TablePart},
};
use lists::Counters;
use text::{Context, Line};

pub const PAGE_GAP: f32 = 24.0;
const SEPARATOR: u32 = 0x9ca3af;

/// 한 글자 구간의 실제로 적용한 서식. 인쇄에 쓴다.
#[derive(Clone)]
pub struct TextStyle {
    /// 구간의 바이트 길이.
    pub len: usize,
    pub family: String,
    pub size: f32,
    pub style: CharStyle,
    /// 개체를 대신하는 기호.
    pub atom: bool,
    pub flow: Flow,
}

/// 한 줄에서 글자 크기가 같은 부분 또는 개체 하나.
pub struct Segment {
    /// 줄 안에서의 바이트 범위.
    range: Range<usize>,
    /// 줄 시작점에서의 가로 위치.
    pub x: Pixels,
    /// 기준선을 맞추기 위한 세로 이동.
    pub rise: Pixels,
    pub width: Pixels,
    /// 글자. 개체라면 설명 글자.
    pub line: ShapedLine,
    /// `line`의 글자를 순서대로 덮는 서식.
    pub styles: Vec<TextStyle>,
    /// 개체와 화면에 그릴 높이.
    pub object: Option<(Rc<Object>, Pixels)>,
}

impl Segment {
    fn x_for_index(&self, index: usize) -> Pixels {
        match &self.object {
            Some(_) if index == 0 => px(0.),
            Some(_) => self.width,
            None => self.line.x_for_index(index),
        }
    }

    fn index_for_x(&self, x: Pixels) -> usize {
        match &self.object {
            Some(_) if x < self.width / 2. => 0,
            Some(_) => self.range.len(),
            None => self.line.closest_index_for_x(x),
        }
    }
}

/// 문단 폭에 걸친 장식: (색, 왼쪽, 너비)
pub type Band = Option<(u32, Pixels, Pixels)>;

pub struct Row {
    /// 이 줄에 해당하는 문서 범위 (줄바꿈 문자 제외).
    pub range: Range<usize>,
    /// 자동 줄바꿈으로 끝나 다음 줄이 같은 문단인지.
    pub soft_wrapped: bool,
    pub segments: Vec<Segment>,
    /// 줄 왼쪽 위 위치.
    pub origin: Point<Pixels>,
    pub height: Pixels,
    /// 글자를 그릴 때의 줄 높이. 큰 개체가 있으면 `height`보다 작다.
    pub text_height: Pixels,
    /// 목록 번호나 글머리 기호와 그 가로 위치.
    pub label: Option<(ShapedLine, Pixels)>,
    pub label_style: Option<TextStyle>,
    pub background: Band,
    pub border_top: Band,
    pub border_bottom: Band,
    /// 이 줄이 속한 단이나 표 칸의 가로 범위.
    pub left: Pixels,
    pub right: Pixels,
    /// 표 안이라면 (표, 행, 열).
    pub cell: Option<(usize, usize, usize)>,
}

impl Row {
    pub fn x_for_offset(&self, offset: usize) -> Pixels {
        let local = offset.clamp(self.range.start, self.range.end) - self.range.start;
        let segment = self
            .segments
            .iter()
            .find(|s| local < s.range.end)
            .or(self.segments.last());
        self.origin.x
            + segment.map_or(px(0.), |s| {
                s.x + s.x_for_index(local.saturating_sub(s.range.start))
            })
    }

    pub fn offset_for_x(&self, x: Pixels) -> usize {
        let x = x - self.origin.x;
        let segment = self
            .segments
            .iter()
            .find(|s| x < s.x + s.width)
            .or(self.segments.last());
        self.range.start + segment.map_or(0, |s| s.range.start + s.index_for_x(x - s.x))
    }

    fn translate(&mut self, dx: Pixels, dy: Pixels) {
        self.origin += point(dx, dy);
        self.left += dx;
        self.right += dx;
        if let Some((_, x)) = &mut self.label {
            *x += dx;
        }
        for band in [
            &mut self.background,
            &mut self.border_top,
            &mut self.border_bottom,
        ]
        .into_iter()
        .flatten()
        {
            band.1 += dx;
        }
    }
}

/// 색을 채운 사각형.
#[derive(Clone, Copy)]
pub struct Rect {
    pub bounds: Bounds<Pixels>,
    pub color: u32,
}

fn rect(x: Pixels, y: Pixels, width: Pixels, height: Pixels, color: u32) -> Rect {
    Rect {
        bounds: Bounds::new(point(x, y), size(width, height)),
        color,
    }
}

/// 함께 옮길 수 있는 배치 결과 (표의 행, 칸 내용, 머리글).
#[derive(Default)]
struct Block {
    rows: Vec<Row>,
    rects: Vec<Rect>,
    height: Pixels,
}

impl Block {
    fn append(&mut self, mut other: Block, dx: Pixels, dy: Pixels) {
        for row in &mut other.rows {
            row.translate(dx, dy);
        }
        for rect in &mut other.rects {
            rect.bounds.origin += point(dx, dy);
        }
        self.height = self.height.max(dy + other.height);
        self.rows.append(&mut other.rows);
        self.rects.append(&mut other.rects);
    }
}

/// 배치할 문단들.
struct Source<'a, 'w> {
    context: &'a Context<'w>,
    paragraphs: &'a [Para],
    lines: Vec<&'a str>,
    /// 문단별 시작 오프셋.
    starts: Vec<usize>,
    marked: Range<usize>,
    counters: Counters,
}

impl<'a, 'w> Source<'a, 'w> {
    fn new(context: &'a Context<'w>, text: &'a str, paragraphs: &'a [Para]) -> Self {
        let lines: Vec<&str> = text.split('\n').collect();
        let starts = lines
            .iter()
            .scan(0, |next, line| {
                let start = *next;
                *next += line.len() + 1;
                Some(start)
            })
            .collect();
        Self {
            context,
            paragraphs,
            lines,
            starts,
            marked: 0..0,
            counters: Counters::default(),
        }
    }

    fn lines(&mut self, index: usize, width: f32) -> Vec<Line> {
        self.context.paragraph(
            self.lines[index],
            &self.paragraphs[index],
            self.starts[index],
            &self.marked,
            width,
            &mut self.counters,
        )
    }
}

/// 머리글의 쪽 번호 필드를 실제 값으로 바꾼다.
fn fill_page_fields(story: &Story, page: usize, total: usize) -> (String, Cow<'_, [Para]>) {
    let has_field = story.paragraphs.iter().flat_map(|p| &p.spans).any(|s| {
        matches!(&s.kind, SpanKind::Marker(xml) if xml.contains("fldChar"))
            || s.wrappers.iter().any(|w| w.open.contains("fldSimple"))
    });
    if !has_field {
        return (story.text.clone(), Cow::Borrowed(&story.paragraphs));
    }
    let value_of = |instruction: &str| match instruction.split_whitespace().next() {
        Some("PAGE") => Some(page.to_string()),
        Some("NUMPAGES") => Some(total.to_string()),
        _ => None,
    };
    // (명령, 결과 부분인지, 값을 이미 넣었는지)
    let mut fields: Vec<(String, bool, bool)> = Vec::new();
    let mut simple_done: Vec<*const crate::model::Wrapper> = Vec::new();
    let mut paragraphs = story.paragraphs.clone();
    let mut lines = Vec::new();
    for (line, para) in story.text.split('\n').zip(&mut paragraphs) {
        let mut text = String::new();
        let mut position = 0;
        for span in &mut para.spans {
            let original = &line[position..position + span.len];
            position += span.len;
            if let SpanKind::Marker(xml) = &span.kind {
                if xml.contains(r#"fldCharType="begin""#) {
                    fields.push((String::new(), false, false));
                } else if xml.contains(r#"fldCharType="separate""#) {
                    if let Some(field) = fields.last_mut() {
                        field.1 = true;
                    }
                } else if xml.contains(r#"fldCharType="end""#) {
                    fields.pop();
                } else if let Some(field) = fields.last_mut()
                    && let Some(start) = xml.find("<w:instrText")
                    && let Some(open) = xml[start..].find('>')
                    && let Some(end) = xml[start + open..].find("</w:instrText>")
                {
                    field.0.push_str(&xml[start + open + 1..start + open + end]);
                }
                continue;
            }
            let simple = span.wrappers.iter().find_map(|w| {
                let rest = w.open.split_once("w:instr=\"")?.1;
                Some((Rc::as_ptr(w), value_of(rest.split('"').next()?)?))
            });
            let replacement = if let Some((wrapper, value)) = simple {
                let first = !simple_done.contains(&wrapper);
                simple_done.push(wrapper);
                Some(if first { value } else { String::new() })
            } else {
                fields.last_mut().filter(|f| f.1).and_then(|field| {
                    let value = value_of(&field.0)?;
                    let first = !field.2;
                    field.2 = true;
                    Some(if first { value } else { String::new() })
                })
            };
            let shown = replacement.as_deref().unwrap_or(original);
            text.push_str(shown);
            span.len = shown.len();
        }
        lines.push(text);
    }
    (lines.join("\n"), Cow::Owned(paragraphs))
}

fn story_block(context: &Context, story: &Story, page: usize, total: usize, width: f32) -> Block {
    let (text, paragraphs) = fill_page_fields(story, page, total);
    let mut source = Source::new(context, &text, &paragraphs);
    source.stack(0..paragraphs.len(), 0, width)
}

/// 쪽에 쓸 (머리글, 바닥글).
fn stories(section: &Section, first_page: bool) -> (Option<&Rc<Story>>, Option<&Rc<Story>>) {
    match &section.first_page {
        Some((header, footer)) if first_page => (header.as_ref(), footer.as_ref()),
        _ => (section.header.as_ref(), section.footer.as_ref()),
    }
}

struct Page {
    section: usize,
    first_of_section: bool,
    top: f32,
}

/// 본문이 흘러가는 현재 위치.
struct Cursor<'a> {
    sections: &'a [Section],
    /// 각 구역의 본문 (위, 아래) 위치. 쪽 위가 0이다.
    body: Vec<(f32, f32)>,
    width: f32,
    pages: Vec<Page>,
    section: usize,
    column: usize,
    y: f32,
    /// 현재 쪽에서 이 구역의 단이 시작하는 위치.
    column_top: f32,
    /// 현재 쪽에서 가장 아래까지 쓴 위치.
    deepest: f32,
    rects: Vec<Rect>,
    /// 지금 단을 그리고 있는 구역. 구분선을 그릴 때 쓴다.
    drawn: usize,
}

impl Cursor<'_> {
    fn page(&self) -> &Page {
        &self.pages[self.pages.len() - 1]
    }

    fn page_left(&self) -> f32 {
        (self.width - self.sections[self.page().section].page.width) / 2.
    }

    fn column_box(&self) -> (f32, f32) {
        let section = &self.sections[self.section];
        let (x, width) = section.columns[self.column.min(section.columns.len() - 1)];
        (self.page_left() + section.page.left + x, width)
    }

    fn bottom(&self) -> f32 {
        self.page().top + self.body[self.section].1
    }

    fn new_page(&mut self, first_of_section: bool) {
        self.finish_columns();
        let top = self.pages.last().map_or(0., |p| {
            p.top + self.sections[p.section].page.height + PAGE_GAP
        });
        self.pages.push(Page {
            section: self.section,
            first_of_section,
            top,
        });
        self.column = 0;
        self.column_top = top + self.body[self.section].0;
        self.y = self.column_top;
        self.deepest = self.y;
    }

    fn next_column(&mut self) {
        if self.column + 1 < self.sections[self.section].columns.len() {
            self.column += 1;
            self.y = self.column_top;
        } else {
            self.new_page(false);
        }
    }

    /// 단 구분선을 긋는다.
    fn finish_columns(&mut self) {
        if self.pages.is_empty() {
            return;
        }
        let section = &self.sections[self.drawn];
        if !section.separator || self.deepest <= self.column_top {
            return;
        }
        let left = self.page_left() + section.page.left;
        for pair in section.columns.windows(2) {
            let x = left + (pair[0].0 + pair[0].1 + pair[1].0) / 2.;
            self.rects.push(rect(
                px(x),
                px(self.column_top),
                px(1.),
                px(self.deepest - self.column_top),
                SEPARATOR,
            ));
        }
    }

    fn start_section(&mut self, index: usize) {
        let index = index.min(self.sections.len() - 1);
        if index == self.section {
            return;
        }
        let new = &self.sections[index];
        let old = &self.sections[self.page().section].page;
        if new.continuous && new.page.width == old.width && new.page.height == old.height {
            self.finish_columns();
            self.section = index;
            self.drawn = index;
            self.column = 0;
            self.column_top = self.deepest;
            self.y = self.deepest;
        } else {
            self.section = index;
            self.new_page(true);
            self.drawn = index;
        }
    }

    /// 높이 `height`가 들어갈 자리로 간다.
    fn make_room(&mut self, height: f32) {
        if self.y + height > self.bottom() && self.y > self.column_top {
            self.next_column();
        }
    }

    fn advance(&mut self, height: f32) {
        self.y += height;
        self.deepest = self.deepest.max(self.y);
    }
}

pub struct Layout {
    /// 본문 줄. 문서 순서이며 항상 한 줄 이상이다.
    pub rows: Vec<Row>,
    /// 머리글과 바닥글 줄. 편집 대상이 아니다.
    pub margin_rows: Vec<Row>,
    /// 줄보다 먼저 그릴 사각형.
    pub rects: Vec<Rect>,
    pub pages: Vec<Bounds<Pixels>>,
    pub width: f32,
}

impl Layout {
    pub fn new(
        document: &Document,
        sections: &[Section],
        numbering: &Numbering,
        fonts: &HashSet<String>,
        window: &Window,
    ) -> Self {
        let context = Context {
            window,
            fonts,
            numbering,
        };
        let width = sections.iter().map(|s| s.page.width).fold(0., f32::max);

        // 머리글이나 바닥글이 높으면 본문 영역을 줄인다.
        let body = sections
            .iter()
            .map(|section| {
                let page = section.page;
                let content = page.width - page.left - page.right;
                let (header, footer) = stories(section, false);
                let height = |story: Option<&Rc<Story>>| {
                    story.map_or(0., |s| {
                        f32::from(story_block(&context, s, 1, 1, content).height)
                    })
                };
                let top = page.top.max(page.header + height(header));
                let bottom = page.height - page.bottom.max(page.footer + height(footer));
                (top, bottom.max(top + 40.))
            })
            .collect();

        let mut cursor = Cursor {
            sections,
            body,
            width,
            pages: Vec::new(),
            section: 0,
            column: 0,
            y: 0.,
            column_top: 0.,
            deepest: 0.,
            rects: Vec::new(),
            drawn: 0,
        };
        cursor.new_page(true);

        let paragraphs = document.paragraphs();
        let mut source = Source::new(&context, document.text(), paragraphs);
        source.marked = document.marked().unwrap_or(0..0);
        let mut rows = Vec::new();
        let mut section = 0;
        let mut pending = Flow::Continue;
        let mut index = 0;
        while index < paragraphs.len() {
            cursor.start_section(section);
            let table = paragraphs[index]
                .block
                .iter()
                .enumerate()
                .find(|(_, w)| matches!(w.table, Some(TablePart::Table { .. })));
            if let Some((depth, wrapper)) = table {
                let end = (index..paragraphs.len())
                    .find(|&i| {
                        !paragraphs[i]
                            .block
                            .get(depth)
                            .is_some_and(|w| Rc::ptr_eq(w, wrapper))
                    })
                    .unwrap_or(paragraphs.len());
                apply_flow(&mut cursor, std::mem::take(&mut pending));
                let (_, column_width) = cursor.column_box();
                for block in source.table(index..end, depth, wrapper, column_width) {
                    cursor.make_room(f32::from(block.height));
                    let (x, _) = cursor.column_box();
                    let height = f32::from(block.height);
                    let mut placed = Block::default();
                    placed.append(block, px(x), px(cursor.y));
                    rows.append(&mut placed.rows);
                    cursor.rects.append(&mut placed.rects);
                    cursor.advance(height);
                }
                section += paragraphs[index..end]
                    .iter()
                    .filter(|p| p.props.has_section())
                    .count();
                index = end;
                continue;
            }

            let style = &paragraphs[index].props.style;
            if style.page_break_before && cursor.y > cursor.column_top {
                pending = Flow::PageBreak;
            }
            apply_flow(&mut cursor, std::mem::take(&mut pending));
            if cursor.y > cursor.column_top {
                cursor.advance(style.space_before);
            }
            let (_, mut column_width) = cursor.column_box();
            let lines = source.lines(index, column_width);
            for line in lines {
                apply_flow(&mut cursor, std::mem::take(&mut pending));
                let mut row = line.row;
                cursor.make_room(f32::from(row.height));
                let (x, new_width) = cursor.column_box();
                // 너비가 다른 단으로 넘어가면 오른쪽 경계만 맞춘다.
                if new_width != column_width {
                    column_width = new_width;
                    row.right = px(new_width);
                }
                row.translate(px(x), px(cursor.y));
                cursor.advance(f32::from(row.height));
                rows.push(row);
                pending = line.flow;
            }
            cursor.advance(style.space_after);
            if paragraphs[index].props.has_section() {
                section += 1;
            }
            index += 1;
        }
        // 문서 끝의 쪽 나누기 뒤에도 빈 쪽을 보여 준다.
        apply_flow(&mut cursor, pending);
        cursor.finish_columns();

        // 쪽 수가 정해진 뒤에 머리글과 바닥글을 놓는다.
        let total = cursor.pages.len();
        let mut margin = Block::default();
        let mut pages = Vec::with_capacity(total);
        for (number, page) in cursor.pages.iter().enumerate() {
            let section = &sections[page.section];
            let setup = section.page;
            let left = (width - setup.width) / 2.;
            pages.push(Bounds::new(
                point(px(left), px(page.top)),
                size(px(setup.width), px(setup.height)),
            ));
            let content = setup.width - setup.left - setup.right;
            let (header, footer) = stories(section, page.first_of_section);
            for (story, is_footer) in [(header, false), (footer, true)] {
                let Some(story) = story else { continue };
                let block = story_block(&context, story, number + 1, total, content);
                let y = if is_footer {
                    page.top + setup.height - setup.footer - f32::from(block.height)
                } else {
                    page.top + setup.header
                };
                margin.append(block, px(left + setup.left), px(y));
            }
        }
        cursor.rects.append(&mut margin.rects);

        Self {
            rows,
            margin_rows: margin.rows,
            rects: cursor.rects,
            pages,
            width,
        }
    }

    pub fn height(&self) -> Pixels {
        self.pages.last().map_or(px(0.), |page| page.bottom())
    }

    /// 커서가 놓일 줄. 자동 줄바꿈 지점은 두 줄에 모두 속하므로
    /// `at_row_end`가 참이면 앞 줄을 고른다.
    pub fn row_for_offset(&self, offset: usize, at_row_end: bool) -> usize {
        let index = self
            .rows
            .partition_point(|row| row.range.start <= offset)
            .saturating_sub(1);
        if at_row_end
            && index > 0
            && self.rows[index].range.start == offset
            && self.rows[index - 1].soft_wrapped
        {
            index - 1
        } else {
            index
        }
    }

    /// 점에서 가장 가까운 줄. 세로 거리를 먼저, 가로 거리를 다음으로 본다.
    pub fn row_for_point(&self, position: Point<Pixels>) -> usize {
        let distance = |value: Pixels, low: Pixels, high: Pixels| {
            f32::from((low - value).max(value - high).max(px(0.)))
        };
        self.rows
            .iter()
            .map(|row| {
                (
                    distance(
                        position.y,
                        row.origin.y,
                        row.origin.y + row.height - px(0.01),
                    ),
                    distance(position.x, row.left, row.right),
                )
            })
            .enumerate()
            .min_by(|(_, a), (_, b)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)))
            .map_or(0, |(index, _)| index)
    }

    /// 위나 아래 줄. 표에서는 같은 열의 윗칸이나 아랫칸으로 간다.
    pub fn vertical(&self, from: usize, down: bool, x: Pixels) -> Option<usize> {
        let step = |index: usize| {
            if down {
                Some(index + 1).filter(|&i| i < self.rows.len())
            } else {
                index.checked_sub(1)
            }
        };
        let current = self.rows[from].cell;
        let mut next = step(from)?;
        // 같은 표 행의 다른 칸은 건너뛴다.
        if let Some((table, row, _)) = current {
            while self.rows[next].cell != current
                && self.rows[next]
                    .cell
                    .is_some_and(|c| c.0 == table && c.1 == row)
            {
                next = step(next)?;
            }
            if self.rows[next].cell == current {
                return Some(next);
            }
        }
        let Some((table, row, _)) = self.rows[next].cell else {
            return Some(next);
        };
        // 들어가는 표 행에서 가로 위치가 맞는 칸의 첫 줄(올라갈 때는 마지막 줄)을 고른다.
        let mut index = next;
        loop {
            let candidate = &self.rows[index];
            if candidate.cell.is_none_or(|c| c.0 != table || c.1 != row) {
                return Some(next);
            }
            if x >= candidate.left && x < candidate.right {
                return Some(index);
            }
            match step(index) {
                Some(following) => index = following,
                None => return Some(next),
            }
        }
    }
}

fn apply_flow(cursor: &mut Cursor, flow: Flow) {
    match flow {
        Flow::Continue => {}
        Flow::ColumnBreak => cursor.next_column(),
        Flow::PageBreak => cursor.new_page(false),
    }
}
