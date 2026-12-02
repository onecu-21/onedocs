//! 주석 모드: 도구, 마우스 조작, 글 입력.

use std::sync::Arc;

use gpui::{
    App, BorderStyle, Bounds, Context, Entity, Focusable, MouseDownEvent, PathBuilder,
    PathPromptOptions, Pixels, Point, Subscription, TextAlign, TextRun, Window, fill, font, point,
    prelude::*, px, quad, rgb, rgba, size,
};

use super::{
    PdfView,
    annot::{self, Area, Kind, Mark},
    forms::{FieldKind, OFF, Widget},
    glyphs::Fonts,
};
use crate::{
    input::{InputEvent, TextInput},
    ui,
};

/// 넣는 그림의 처음 너비(포인트)와 원본 픽셀 제한.
const IMAGE_WIDTH: f32 = 160.;
const IMAGE_PIXELS: u32 = 2000;
const INK_WIDTH: f32 = 1.5;

/// 펜 색: (0xRRGGBB, 이름)
pub const PEN_COLORS: [(u32, &str); 5] = [
    (0x202020, "검정"),
    (0xd32f2f, "빨강"),
    (0x1d4ed8, "파랑"),
    (0x15803d, "초록"),
    (0xf59e0b, "주황"),
];
/// 펜 굵기: (포인트, 이름)
pub const PEN_WIDTHS: [(f32, &str); 3] = [(1., "가늘게"), (2.5, "보통"), (5., "굵게")];

/// 펜으로 그을 획의 모양.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pen {
    pub color: u32,
    pub width: f32,
}

impl Default for Pen {
    fn default() -> Self {
        Self {
            color: PEN_COLORS[0].0,
            width: PEN_WIDTHS[1].0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Tool {
    #[default]
    Select,
    Highlight,
    Note,
    Text,
    Sign,
    /// 자유롭게 그리기. 획마다 따로 지우고 옮길 수 있다.
    Pen,
}

/// 마우스를 누른 채 하는 작업. 좌표는 보기 좌표다.
pub enum Draft {
    Highlight {
        page: usize,
        from: (f32, f32),
        to: (f32, f32),
    },
    Stroke {
        page: usize,
        points: Vec<(f32, f32)>,
    },
    Move {
        page: usize,
        id: u64,
        from: (f32, f32),
        to: (f32, f32),
    },
    /// 메모지의 오른쪽 아래 귀퉁이를 끌어 크기를 바꾼다.
    Resize {
        page: usize,
        id: u64,
        from: (f32, f32),
        to: (f32, f32),
    },
}

/// 메모지 종이의 불투명도 (0.2~1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opacity(pub f32);

impl Default for Opacity {
    fn default() -> Self {
        Self(1.)
    }
}

/// 고를 수 있는 불투명도. 단추를 누를 때마다 다음 값으로 넘어간다.
pub const OPACITIES: [f32; 4] = [1., 0.75, 0.5, 0.25];

/// 입력 중인 글이 들어갈 곳.
enum Target {
    /// `id`가 0이면 새 주석이다.
    Mark(Mark),
    Field {
        source: usize,
        widget: Widget,
    },
}

pub struct Editing {
    pub input: Entity<TextInput>,
    target: Target,
    _events: Subscription,
}

impl Editing {
    /// 고치는 중인 메모지. 메모지는 쪽 위에서 바로 글을 쓴다.
    pub fn note(&self) -> Option<&Mark> {
        match &self.target {
            Target::Mark(mark) if matches!(mark.kind, Kind::Note { .. }) => Some(mark),
            _ => None,
        }
    }
}

/// 고르는 중인 선택 목록.
pub struct Picking {
    pub source: usize,
    pub widget: Widget,
}

#[derive(Default)]
pub struct Annotating {
    pub tool: Tool,
    pub selected: Option<u64>,
    pub draft: Option<Draft>,
    pub editing: Option<Editing>,
    pub picking: Option<Picking>,
    pub pen: Pen,
    /// 새 메모지의 불투명도. 마지막으로 고른 값을 이어 쓴다.
    pub note_opacity: Opacity,
    /// 이어서 그리는 서명.
    signature: Option<u64>,
    fonts: Option<Fonts>,
}

/// 화면 위 상대 위치(0..1)를 보기 좌표로. `size`는 돌리기 전 쪽 크기.
fn unturn((u, v): (f32, f32), (w, h): (f32, f32), turn: u8) -> (f32, f32) {
    match turn % 4 {
        1 => (v * w, (1. - u) * h),
        2 => ((1. - u) * w, (1. - v) * h),
        3 => ((1. - v) * w, u * h),
        _ => (u * w, v * h),
    }
}

/// `unturn`의 반대.
fn turn_point((x, y): (f32, f32), (w, h): (f32, f32), turn: u8) -> (f32, f32) {
    match turn % 4 {
        1 => (1. - y / h, x / w),
        2 => (1. - x / w, 1. - y / h),
        3 => (y / h, 1. - x / w),
        _ => (x / w, y / h),
    }
}

/// 화면에서 바로 선 상자의 왼쪽 위가 `at`이고 크기가 `(w, h)`인 보기 좌표 영역.
fn upright_area((x, y): (f32, f32), (w, h): (f32, f32), turn: u8) -> Area {
    match turn % 4 {
        1 => [x, y - w, h, w],
        2 => [x - w, y - h, w, h],
        3 => [x - h, y, h, w],
        _ => [x, y, w, h],
    }
}

/// `upright_area`에서 준 왼쪽 위 점.
fn upright_origin([x, y, w, h]: Area, turn: u8) -> (f32, f32) {
    match turn % 4 {
        1 => (x, y + h),
        2 => (x + w, y + h),
        3 => (x + w, y),
        _ => (x, y),
    }
}

fn translate(kind: &mut Kind, (dx, dy): (f32, f32)) {
    match kind {
        Kind::Highlight(area)
        | Kind::Note { area, .. }
        | Kind::Text { area, .. }
        | Kind::Image { area, .. } => {
            area[0] += dx;
            area[1] += dy;
        }
        Kind::Ink { strokes, .. } => {
            for point in strokes.iter_mut().flatten() {
                point.0 += dx;
                point.1 += dy;
            }
        }
    }
}

/// 메모지를 화면에 그린다. 저장할 때(annot::build)와 같은 모양이다.
/// `scale`은 포인트 하나의 화면 픽셀 수다.
fn paint_note(
    bounds: Bounds<Pixels>,
    scale: Pixels,
    text: &str,
    opacity: f32,
    fonts: Option<&Fonts>,
    window: &mut Window,
    cx: &mut App,
) {
    let alpha = |color: u32| {
        let mut color = rgb(color);
        color.a = opacity.clamp(0.2, 1.);
        color
    };
    let fold = (scale * annot::NOTE_FOLD)
        .min(bounds.size.width / 3.)
        .min(bounds.size.height / 3.);
    // 종이 (오른쪽 아래 귀퉁이는 접혀 있다)
    let corner = bounds.bottom_right();
    let mut paper = PathBuilder::fill();
    paper.move_to(bounds.origin);
    paper.line_to(bounds.top_right());
    paper.line_to(point(corner.x, corner.y - fold));
    paper.line_to(point(corner.x - fold, corner.y));
    paper.line_to(bounds.bottom_left());
    paper.close();
    if let Ok(path) = paper.build() {
        window.paint_path(path, alpha(0xffed8c));
    }
    let mut flap = PathBuilder::fill();
    flap.move_to(point(corner.x, corner.y - fold));
    flap.line_to(point(corner.x - fold, corner.y));
    flap.line_to(point(corner.x - fold, corner.y - fold));
    flap.close();
    if let Ok(path) = flap.build() {
        window.paint_path(path, alpha(0xf2cc59));
    }
    window.paint_quad(quad(
        bounds,
        px(0.),
        rgba(0x00000000),
        px(0.75),
        alpha(0xd9b740),
        BorderStyle::Solid,
    ));
    // 글
    let Some(fonts) = fonts else {
        return;
    };
    let size = scale * annot::NOTE_TEXT;
    let height = size * annot::LINE;
    let inset = scale * annot::NOTE_INSET;
    let width = bounds.size.width / scale;
    window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
        for (row, line) in annot::note_lines(fonts, text, width)
            .into_iter()
            .enumerate()
        {
            if line.is_empty() {
                continue;
            }
            let run = TextRun {
                len: line.len(),
                font: font("Malgun Gothic"),
                color: rgb(0x262626).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let shaped = window
                .text_system()
                .shape_line(line.into(), size, &[run], None);
            let origin = bounds.origin + point(inset, inset + height * row as f32);
            if let Err(error) = shaped.paint(origin, height, TextAlign::Left, None, window, cx) {
                eprintln!("메모를 그리지 못했습니다: {error}");
            }
        }
    });
}

/// 메모지에서 끌어 크기를 바꾸는 오른쪽 아래 귀퉁이 (보기 좌표).
fn note_handle([x, y, w, h]: Area) -> Area {
    let side = 14_f32.min(w / 2.).min(h / 2.);
    [x + w - side, y + h - side, side, side]
}

/// 메모지의 오른쪽 아래 귀퉁이를 `(dx, dy)`만큼 옮긴다. 왼쪽 위는 그대로다.
fn stretch(kind: &mut Kind, (dx, dy): (f32, f32)) {
    if let Kind::Note { area, .. } = kind {
        let (smallest_w, smallest_h) = annot::NOTE_SMALLEST;
        area[2] = (area[2] + dx).max(smallest_w);
        area[3] = (area[3] + dy).max(smallest_h);
    }
}

#[cfg(test)]
pub(super) fn stretch_for_test(kind: &mut Kind, delta: (f32, f32)) {
    stretch(kind, delta);
}

/// 가운데를 그대로 두고 크기를 바꾼다. 글상자와 형광펜은 바꾸지 않는다.
/// 메모지는 왼쪽 위를 그대로 두고 키우거나 줄인다.
fn resize(mark: &Mark, factor: f32) -> Option<Kind> {
    let [x, y, w, h] = mark.area();
    let center = (x + w / 2., y + h / 2.);
    let scaled = |(px, py): (f32, f32)| {
        (
            center.0 + (px - center.0) * factor,
            center.1 + (py - center.1) * factor,
        )
    };
    let mut kind = mark.kind.clone();
    match &mut kind {
        Kind::Image { area, .. } => {
            let (left, top) = scaled((x, y));
            *area = [left, top, (w * factor).max(8.), (h * factor).max(8.)];
        }
        Kind::Ink { strokes, .. } => {
            for point in strokes.iter_mut().flatten() {
                *point = scaled(*point);
            }
        }
        Kind::Note { .. } => stretch(&mut kind, (w * (factor - 1.), h * (factor - 1.))),
        _ => return None,
    }
    Some(kind)
}

impl PdfView {
    /// 화면의 쪽 `index`에서 마우스 위치의 보기 좌표. 쪽 밖은 가장자리로 당긴다.
    pub(super) fn view_point(&self, index: usize, position: Point<Pixels>) -> Option<(f32, f32)> {
        let page = *self.pages.list.get(index)?;
        let place = *self.places().get(index)?;
        let local = position - self.content.origin - place.origin;
        let relative = (
            (local.x / place.size.width).clamp(0., 1.),
            (local.y / place.size.height).clamp(0., 1.),
        );
        Some(unturn(relative, self.original_size(page), page.turn))
    }

    pub(super) fn set_tool(&mut self, tool: Tool, cx: &mut Context<Self>) {
        self.commit_text(cx);
        self.annotation.tool = tool;
        self.annotation.signature = None;
        self.annotation.draft = None;
        self.annotation.picking = None;
        self.clear_selection();
        if tool != Tool::Select {
            self.annotation.selected = None;
        }
        self.status = match tool {
            Tool::Highlight => Some("칠할 글자를 끌어서 선택하세요 (낱말은 두 번 클릭)".into()),
            Tool::Note => Some("메모지를 붙일 곳을 클릭하세요".into()),
            Tool::Text => Some("글상자를 놓을 곳을 클릭하세요".into()),
            Tool::Sign => Some("쪽 위에 마우스로 서명하세요".into()),
            Tool::Pen => Some("쪽 위에 그리세요. 펜이나 손가락으로도 그릴 수 있습니다".into()),
            Tool::Select => None,
        };
        cx.notify();
    }

    pub(super) fn annotate_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_text(cx);
        self.annotation.picking = None;
        let Some(index) = self.page_at(event.position) else {
            self.annotation.selected = None;
            cx.notify();
            return;
        };
        let Some(at) = self.view_point(index, event.position) else {
            return;
        };
        let page = self.pages.list[index];
        let note_hit = self
            .pages
            .marks
            .iter()
            .rev()
            .find(|m| {
                (m.source, m.page) == (page.source, page.page)
                    && matches!(m.kind, Kind::Note { .. })
                    && annot::contains(m.area(), at)
            })
            .cloned();
        match self.annotation.tool {
            Tool::Select => {
                // 나중에 단 주석이 위에 있다.
                let hit = self
                    .pages
                    .marks
                    .iter()
                    .rev()
                    .find(|m| {
                        (m.source, m.page) == (page.source, page.page)
                            && annot::contains(m.area(), at)
                    })
                    .cloned();
                self.annotation.selected = hit.as_ref().map(|m| m.id);
                self.status = None;
                if hit.is_none()
                    && let Some(widget) = self.widget_at(page.source, page.page, at)
                {
                    self.use_widget(page.source, widget, window, cx);
                }
                if let Some(mark) = hit {
                    self.grab(mark, index, at, event.click_count, window, cx);
                }
            }
            // 메모 도구로 이미 붙인 메모지를 누르면 새로 붙이지 않고 집어 든다.
            Tool::Note if note_hit.is_some() => {
                if let Some(mark) = note_hit {
                    self.annotation.selected = Some(mark.id);
                    self.grab(mark, index, at, event.click_count, window, cx);
                }
            }
            Tool::Highlight => {
                self.clear_selection();
                // 글을 끌어 고른다. 글자가 없는 쪽(스캔본)은 영역을 끌어 지정한다.
                if self.glyphs(index).is_empty() {
                    self.annotation.draft = Some(Draft::Highlight {
                        page: index,
                        from: at,
                        to: at,
                    });
                } else {
                    self.begin_selection(event, cx);
                }
            }
            Tool::Sign | Tool::Pen => {
                self.annotation.draft = Some(Draft::Stroke {
                    page: index,
                    points: vec![at],
                });
            }
            Tool::Note | Tool::Text => {
                let kind = if self.annotation.tool == Tool::Note {
                    Kind::Note {
                        // 누른 곳이 메모지의 왼쪽 위다. 높이는 글에 맞춰 늘어난다.
                        area: [at.0, at.1, annot::NOTE_WIDTH, annot::NOTE_MIN_HEIGHT],
                        text: String::new(),
                        opacity: self.annotation.note_opacity.0,
                    }
                } else {
                    // 크기는 입력한 글에 맞춰 정한다.
                    Kind::Text {
                        area: upright_area(at, (0., 0.), page.turn),
                        text: String::new(),
                        turn: page.turn,
                    }
                };
                let mark = Mark {
                    id: 0,
                    source: page.source,
                    page: page.page,
                    kind,
                };
                self.edit_text(mark, window, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn annotate_move(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.annotation.tool == Tool::Highlight && self.is_selecting() {
            return self.extend_selection(position, cx);
        }
        let Some(index) = self.annotation.draft.as_ref().map(|d| match d {
            Draft::Highlight { page, .. }
            | Draft::Stroke { page, .. }
            | Draft::Move { page, .. }
            | Draft::Resize { page, .. } => *page,
        }) else {
            return;
        };
        let Some(at) = self.view_point(index, position) else {
            return;
        };
        match &mut self.annotation.draft {
            Some(
                Draft::Highlight { to, .. } | Draft::Move { to, .. } | Draft::Resize { to, .. },
            ) => *to = at,
            // 너무 가까운 점은 건너뛴다.
            Some(Draft::Stroke { points, .. })
                if points
                    .last()
                    .is_none_or(|last| (last.0 - at.0).hypot(last.1 - at.1) > 0.4) =>
            {
                points.push(at);
            }
            Some(Draft::Stroke { .. }) | None => {}
        }
        cx.notify();
    }

    /// 누른 주석을 집어 든다: 두 번 누르면 글을 고치고, 메모지의 오른쪽 아래 귀퉁이를
    /// 끌면 크기를 바꾸고, 그 밖은 끌어서 옮긴다.
    fn grab(
        &mut self,
        mark: Mark,
        index: usize,
        at: (f32, f32),
        clicks: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = matches!(mark.kind, Kind::Note { .. });
        if note {
            self.status = Some(
                "끌어서 옮기고, 오른쪽 아래 귀퉁이를 끌어 크기를 바꿉니다. 두 번 클릭하면 고칩니다"
                    .into(),
            );
        }
        if clicks == 2 && (note || matches!(mark.kind, Kind::Text { .. })) {
            self.edit_text(mark, window, cx);
        } else if note && annot::contains(note_handle(mark.area()), at) {
            self.annotation.draft = Some(Draft::Resize {
                page: index,
                id: mark.id,
                from: at,
                to: at,
            });
        } else {
            self.annotation.draft = Some(Draft::Move {
                page: index,
                id: mark.id,
                from: at,
                to: at,
            });
        }
    }

    /// 고른 글자를 형광펜으로 칠한다. 줄마다 하나씩 만들어 한 번에 되돌릴 수 있다.
    fn highlight_selection(&mut self, cx: &mut Context<Self>) {
        let marks: Vec<Mark> = self
            .selected_bands()
            .into_iter()
            .filter_map(|(index, area)| {
                let page = self.pages.list.get(index)?;
                Some(Mark {
                    id: 0,
                    source: page.source,
                    page: page.page,
                    kind: Kind::Highlight(area),
                })
            })
            .collect();
        self.clear_selection();
        self.pages.add_marks(marks);
        cx.notify();
    }

    pub(super) fn annotate_up(&mut self, cx: &mut Context<Self>) {
        if self.annotation.tool == Tool::Highlight && self.annotation.draft.is_none() {
            return self.highlight_selection(cx);
        }
        let Some(draft) = self.annotation.draft.take() else {
            return;
        };
        match draft {
            Draft::Highlight { page, from, to } => {
                let area = [
                    from.0.min(to.0),
                    from.1.min(to.1),
                    (from.0 - to.0).abs(),
                    (from.1 - to.1).abs(),
                ];
                if area[2] > 2. && area[3] > 2. {
                    self.add_to_page(page, Kind::Highlight(area));
                }
            }
            // 펜 획은 하나씩 따로 둔다. 잘못 그은 획만 지울 수 있다.
            Draft::Stroke { page, points } if self.annotation.tool == Tool::Pen => {
                self.add_to_page(
                    page,
                    Kind::Ink {
                        strokes: vec![points],
                        width: self.annotation.pen.width,
                        color: self.annotation.pen.color,
                    },
                );
            }
            Draft::Stroke { page, points } => {
                let Some(reference) = self.pages.list.get(page).copied() else {
                    return;
                };
                // 같은 쪽에 이어 그린 획은 하나의 서명으로 묶는다.
                let previous = self.annotation.signature.and_then(|id| {
                    self.pages.marks.iter().find(|m| {
                        m.id == id && (m.source, m.page) == (reference.source, reference.page)
                    })
                });
                if let Some(previous) = previous {
                    let mut mark = previous.clone();
                    if let Kind::Ink { strokes, .. } = &mut mark.kind {
                        strokes.push(points);
                    }
                    self.pages.replace_mark(mark);
                } else {
                    self.annotation.signature = self.add_to_page(
                        page,
                        Kind::Ink {
                            strokes: vec![points],
                            width: INK_WIDTH,
                            color: annot::SIGNATURE_COLOR,
                        },
                    );
                }
            }
            Draft::Move { id, from, to, .. } => {
                let moved = (to.0 - from.0, to.1 - from.1);
                if moved.0.hypot(moved.1) > 1.
                    && let Some(mut mark) = self.pages.marks.iter().find(|m| m.id == id).cloned()
                {
                    translate(&mut mark.kind, moved);
                    self.pages.replace_mark(mark);
                }
            }
            Draft::Resize { id, from, to, .. } => {
                let delta = (to.0 - from.0, to.1 - from.1);
                if delta.0.hypot(delta.1) > 1.
                    && let Some(mut mark) = self.pages.marks.iter().find(|m| m.id == id).cloned()
                {
                    stretch(&mut mark.kind, delta);
                    self.pages.replace_mark(mark);
                }
            }
        }
        cx.notify();
    }

    /// 선택한 메모지.
    pub(super) fn selected_note(&self) -> Option<&Mark> {
        let id = self.annotation.selected?;
        self.pages
            .marks
            .iter()
            .find(|m| m.id == id && matches!(m.kind, Kind::Note { .. }))
    }

    /// 선택한 메모지(없으면 새로 붙일 메모지)의 불투명도.
    pub(super) fn note_opacity(&self) -> f32 {
        match self.selected_note().map(|m| &m.kind) {
            Some(Kind::Note { opacity, .. }) => *opacity,
            _ => self.annotation.note_opacity.0,
        }
    }

    /// 불투명도를 다음 단계로 바꾼다. 선택한 메모지가 있으면 그 메모지에도 준다.
    pub(super) fn next_note_opacity(&mut self, cx: &mut Context<Self>) {
        let now = self.note_opacity();
        let index = OPACITIES
            .iter()
            .position(|o| (o - now).abs() < 0.01)
            .map_or(0, |i| (i + 1) % OPACITIES.len());
        let next = OPACITIES[index];
        self.annotation.note_opacity = Opacity(next);
        if let Some(mut mark) = self.selected_note().cloned() {
            if let Kind::Note { opacity, .. } = &mut mark.kind {
                *opacity = next;
            }
            self.pages.replace_mark(mark);
        }
        cx.notify();
    }

    fn add_to_page(&mut self, index: usize, kind: Kind) -> Option<u64> {
        let page = self.pages.list.get(index)?;
        let mark = Mark {
            id: 0,
            source: page.source,
            page: page.page,
            kind,
        };
        Some(self.pages.add_mark(mark))
    }

    fn widget_at(&self, source: usize, page: usize, at: (f32, f32)) -> Option<Widget> {
        self.sources
            .get(source)?
            .widgets
            .iter()
            .rev()
            .find(|w| w.page == page && annot::contains(w.area, at))
            .cloned()
    }

    /// 칸에 지금 들어 있는 값.
    fn field_value(&self, source: usize, widget: &Widget) -> String {
        self.pages
            .values
            .get(&source)
            .and_then(|v| v.get(&widget.field))
            .unwrap_or(&widget.value)
            .clone()
    }

    pub(super) fn set_field(&mut self, source: usize, widget: &Widget, value: String) {
        let current = self.field_value(source, widget);
        self.pages.set_value(source, widget.field, &current, value);
    }

    /// 양식 칸을 클릭했을 때의 처리.
    fn use_widget(
        &mut self,
        source: usize,
        widget: Widget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match &widget.kind {
            FieldKind::Text { multiline } => {
                let multiline = *multiline;
                let value = self.field_value(source, &widget);
                let target = Target::Field { source, widget };
                self.open_input(&value, multiline, target, window, cx);
            }
            FieldKind::Check { on } => {
                let value = if self.field_value(source, &widget) == *on {
                    OFF.to_string()
                } else {
                    on.clone()
                };
                self.set_field(source, &widget, value);
            }
            FieldKind::Radio { on } => {
                let on = on.clone();
                self.set_field(source, &widget, on);
            }
            FieldKind::Choice { .. } => {
                self.annotation.picking = Some(Picking { source, widget });
            }
        }
    }

    fn edit_text(&mut self, mark: Mark, window: &mut Window, cx: &mut Context<Self>) {
        let text = match &mark.kind {
            Kind::Note { text, .. } | Kind::Text { text, .. } => text.clone(),
            _ => return,
        };
        self.open_input(&text, true, Target::Mark(mark), window, cx);
    }

    /// 고치는 중인 메모지가 내용 영역에서 놓이는 곳.
    pub(super) fn note_editor(&self) -> Option<Bounds<Pixels>> {
        let mark = self.annotation.editing.as_ref()?.note()?;
        let index = self
            .pages
            .list
            .iter()
            .position(|p| (p.source, p.page) == (mark.source, mark.page))?;
        let place = *self.places().get(index)?;
        Some(self.screen_area(index, place, mark.area()))
    }

    fn open_input(
        &mut self,
        text: &str,
        multiline: bool,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let note = matches!(&target, Target::Mark(mark) if matches!(mark.kind, Kind::Note { .. }));
        let input = cx.new(|cx| {
            let input = TextInput::new(text, multiline, cx);
            if note { input.bare() } else { input }
        });
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
            match event {
                InputEvent::Confirm => this.commit_text(cx),
                InputEvent::Cancel => this.annotation.editing = None,
            }
            window.focus(&this.focus_handle, cx);
            cx.notify();
        });
        // 마우스 처리가 끝난 뒤에 입력 칸이 초점을 갖게 한다.
        let focus = input.focus_handle(cx);
        window.defer(cx, move |window, cx| window.focus(&focus, cx));
        self.annotation.editing = Some(Editing {
            input,
            target,
            _events: events,
        });
        self.status = None;
    }

    /// 입력 중인 글을 주석에 반영한다. 빈 글은 주석을 지운다.
    pub(super) fn commit_text(&mut self, cx: &mut Context<Self>) {
        let Some(editing) = self.annotation.editing.take() else {
            return;
        };
        let text = editing.input.read(cx).text().trim_end().to_string();
        let mut mark = match editing.target {
            Target::Mark(mark) => mark,
            Target::Field { source, widget } => {
                self.set_field(source, &widget, text);
                cx.notify();
                return;
            }
        };
        if text.is_empty() {
            self.pages.remove_mark(mark.id);
            cx.notify();
            return;
        }
        // 글의 크기를 재는 데 글꼴이 필요하다.
        if self.annotation.fonts.is_none() {
            match Fonts::system() {
                Ok(fonts) => self.annotation.fonts = Some(fonts),
                Err(error) => {
                    self.status = Some(error.into());
                    cx.notify();
                    return;
                }
            }
        }
        match &mut mark.kind {
            Kind::Note {
                area, text: old, ..
            } => {
                // 너비는 그대로 두고, 글이 넘치면 높이만 늘린다.
                if let Some(fonts) = &self.annotation.fonts {
                    area[3] = area[3].max(annot::note_height(fonts, &text, area[2]));
                }
                *old = text;
            }
            Kind::Text {
                area,
                text: old,
                turn,
            } => {
                if let Some(fonts) = &self.annotation.fonts {
                    let origin = upright_origin(*area, *turn);
                    *area = upright_area(origin, annot::text_size(fonts, &text), *turn);
                }
                *old = text;
            }
            _ => {}
        }
        if mark.id == 0 {
            self.pages.add_mark(mark);
        } else {
            self.pages.replace_mark(mark);
        }
        cx.notify();
    }

    pub(super) fn delete_mark(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.annotation.selected.take() {
            self.pages.remove_mark(id);
            self.status = None;
            cx.notify();
        }
    }

    /// 선택한 그림, 서명, 메모지.
    pub(super) fn resizable(&self) -> Option<&Mark> {
        let id = self.annotation.selected?;
        self.pages.marks.iter().find(|m| {
            m.id == id
                && matches!(
                    m.kind,
                    Kind::Image { .. } | Kind::Ink { .. } | Kind::Note { .. }
                )
        })
    }

    pub(super) fn resize_mark(&mut self, factor: f32, cx: &mut Context<Self>) {
        if let Some(mark) = self.resizable()
            && let Some(kind) = resize(mark, factor)
        {
            let mark = Mark {
                kind,
                ..mark.clone()
            };
            self.pages.replace_mark(mark);
            cx.notify();
        }
    }

    /// 그림 파일을 골라 보고 있는 쪽 가운데에 넣는다.
    pub(super) fn add_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tool(Tool::Select, cx);
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let loaded = cx
                .background_spawn(async move {
                    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
                    let mut limits = image::Limits::default();
                    limits.max_alloc = Some(256 * 1024 * 1024);
                    reader.limits(limits);
                    let image = reader.decode()?;
                    let image = if image.width().max(image.height()) > IMAGE_PIXELS {
                        image.thumbnail(IMAGE_PIXELS, IMAGE_PIXELS)
                    } else {
                        image
                    };
                    Ok::<_, image::ImageError>(Arc::new(image.into_rgba8()))
                })
                .await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                match loaded {
                    Ok(image) => this.place_image(image),
                    Err(error) => {
                        this.status = Some(format!("그림을 열지 못했습니다: {error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn place_image(&mut self, image: Arc<image::RgbaImage>) {
        let index = self.current_page();
        let Some(&page) = self.pages.list.get(index) else {
            return;
        };
        let (pw, ph) = self.original_size(page);
        let (shown_w, shown_h) = self.point_size(page);
        let ratio = image.height() as f32 / image.width().max(1) as f32;
        let width = IMAGE_WIDTH
            .min(shown_w * 0.8)
            .min(shown_h * 0.8 / ratio.max(0.01));
        let height = width * ratio;
        // 화면에서 쪽 가운데에 놓이도록 왼쪽 위 점을 정한다.
        let corner = (
            (shown_w - width) / 2. / shown_w,
            (shown_h - height) / 2. / shown_h,
        );
        let origin = unturn(corner, (pw, ph), page.turn);
        let kind = Kind::Image {
            area: upright_area(origin, (width, height), page.turn),
            image,
            turn: page.turn,
        };
        self.annotation.selected = self.add_to_page(index, kind);
        self.status = Some("끌어서 옮기고 − + 로 크기를 바꿀 수 있습니다".into());
    }

    /// 보기 좌표의 영역이 화면에서 놓이는 곳. `page`는 쪽의 화면 위치.
    pub(super) fn screen_area(
        &self,
        index: usize,
        page: Bounds<Pixels>,
        [x, y, w, h]: Area,
    ) -> Bounds<Pixels> {
        let reference = self.pages.list[index];
        let size_in_points = self.original_size(reference);
        let on_screen = |p: (f32, f32)| {
            let (u, v) = turn_point(p, size_in_points, reference.turn);
            page.origin + point(page.size.width * u, page.size.height * v)
        };
        let a = on_screen((x, y));
        let b = on_screen((x + w, y + h));
        Bounds::new(
            point(a.x.min(b.x), a.y.min(b.y)),
            size((a.x - b.x).abs(), (a.y - b.y).abs()),
        )
    }

    /// 끄는 중인 메모지와 끌어 바뀐 모양: (번호, 바뀐 주석).
    fn dragged_note(&self) -> Option<(u64, Kind)> {
        let (id, resizing, from, to) = match self.annotation.draft.as_ref()? {
            Draft::Move { id, from, to, .. } => (*id, false, *from, *to),
            Draft::Resize { id, from, to, .. } => (*id, true, *from, *to),
            _ => return None,
        };
        let mark = self.pages.marks.iter().find(|m| m.id == id)?;
        if !matches!(mark.kind, Kind::Note { .. }) {
            return None;
        }
        let delta = (to.0 - from.0, to.1 - from.1);
        // 누르기만 하고 아직 끌지 않았으면 쪽 그림을 다시 그리지 않는다.
        if delta == (0., 0.) {
            return None;
        }
        let mut kind = mark.kind.clone();
        if resizing {
            stretch(&mut kind, delta);
        } else {
            translate(&mut kind, delta);
        }
        Some((id, kind))
    }

    /// 쪽 그림에 아직 들어가지 않은 메모지의 번호. 끄는 중인 메모지는 쪽 그림에서 빼고
    /// 화면에 바로 그려, 손을 따라 그대로 움직인다.
    pub(super) fn hidden_note(&self) -> Option<u64> {
        self.dragged_note().map(|(id, _)| id)
    }

    /// 쪽 그림이 따라오기 전의 메모지를 화면에 바로 그린다. 끄는 중인 메모지와,
    /// 새로 붙이거나 고쳐 쪽 그림을 다시 그리는 동안의 메모지다.
    pub(super) fn paint_live_notes(
        &self,
        index: usize,
        area: Bounds<Pixels>,
        drawn: &[Mark],
        window: &mut Window,
        cx: &mut App,
    ) {
        let page = self.pages.list[index];
        // 돌린 쪽에서는 메모지도 돌아가 보이므로, 쪽 그림이 따라올 때까지 기다린다.
        if page.turn != 0 {
            return;
        }
        let dragged = self.dragged_note();
        for mark in self
            .pages
            .marks
            .iter()
            .filter(|m| (m.source, m.page) == (page.source, page.page))
        {
            let kind = match &dragged {
                Some((id, kind)) if *id == mark.id => kind,
                // 쪽 그림에 이미 그대로 들어 있으면 그것을 쓴다.
                _ if drawn.contains(mark) => continue,
                _ => &mark.kind,
            };
            let Kind::Note {
                area: note,
                text,
                opacity,
            } = kind
            else {
                continue;
            };
            let bounds = self.screen_area(index, area, *note);
            let scale = area.size.width / self.point_size(page).0;
            paint_note(
                bounds,
                scale,
                text,
                *opacity,
                self.annotation.fonts.as_ref(),
                window,
                cx,
            );
        }
    }

    /// 화면의 쪽 위에 선택 테두리와 그리는 중인 모양을 보여 준다.
    pub(super) fn paint_annotation(&self, index: usize, area: Bounds<Pixels>, window: &mut Window) {
        let page = self.pages.list[index];
        let size_in_points = self.original_size(page);
        let on_screen = |p: (f32, f32)| {
            let (u, v) = turn_point(p, size_in_points, page.turn);
            area.origin + point(area.size.width * u, area.size.height * v)
        };
        let rectangle = |inner: Area| self.screen_area(index, area, inner);
        let outline = |bounds: Bounds<Pixels>, window: &mut Window| {
            window.paint_quad(quad(
                bounds.dilate(px(2.)),
                px(2.),
                rgba(0x00000000),
                px(1.),
                rgb(ui::ACCENT),
                BorderStyle::Dashed,
            ));
        };

        // 입력할 수 있는 칸을 옅게 표시한다.
        if self.annotation.tool == Tool::Select
            && let Some(source) = self.sources.get(page.source)
        {
            for widget in source.widgets.iter().filter(|w| w.page == page.page) {
                window.paint_quad(fill(rectangle(widget.area), rgba(0x3b82f622)));
            }
        }

        // 끄는 중인 주석은 놓일 자리를 미리 보여 준다.
        let dragging = match &self.annotation.draft {
            Some(
                draft @ (Draft::Move {
                    page: on,
                    id,
                    from,
                    to,
                }
                | Draft::Resize {
                    page: on,
                    id,
                    from,
                    to,
                }),
            ) if *on == index => Some((
                *id,
                matches!(draft, Draft::Resize { .. }),
                (to.0 - from.0, to.1 - from.1),
            )),
            _ => None,
        };
        // 끄는 중인 메모지는 테두리 없이 메모지 자체가 따라 움직인다.
        let live = self.hidden_note().filter(|_| page.turn == 0);
        if let Some(mark) = self
            .annotation
            .selected
            .filter(|id| live != Some(*id))
            .and_then(|id| {
                self.pages
                    .marks
                    .iter()
                    .find(|m| m.id == id && (m.source, m.page) == (page.source, page.page))
            })
        {
            let mut kind = mark.kind.clone();
            if let Some((id, resizing, delta)) = dragging
                && id == mark.id
            {
                if resizing {
                    stretch(&mut kind, delta);
                } else {
                    translate(&mut kind, delta);
                }
            }
            let moved = Mark {
                kind,
                ..mark.clone()
            };
            let bounds = rectangle(moved.area());
            outline(bounds, window);
            if matches!(moved.kind, Kind::Note { .. }) {
                // 크기를 바꾸는 손잡이
                let handle = rectangle(note_handle(moved.area()));
                let side = handle.size.width.min(handle.size.height).min(px(12.));
                let corner = Bounds::new(
                    bounds.bottom_right() - point(side, side) + point(px(3.), px(3.)),
                    size(side, side),
                );
                window.paint_quad(quad(
                    corner,
                    px(2.),
                    rgb(ui::SURFACE),
                    px(1.5),
                    rgb(ui::ACCENT),
                    BorderStyle::Solid,
                ));
            }
        }
        match &self.annotation.draft {
            Some(Draft::Highlight { page: on, from, to }) if *on == index => {
                window.paint_quad(fill(
                    rectangle([from.0, from.1, to.0 - from.0, to.1 - from.1]),
                    rgba(0xffdd3366),
                ));
            }
            Some(Draft::Stroke { page: on, points }) if *on == index => {
                let (ink, color) = if self.annotation.tool == Tool::Pen {
                    (self.annotation.pen.width, self.annotation.pen.color)
                } else {
                    (INK_WIDTH, annot::SIGNATURE_COLOR)
                };
                let width = area.size.width * (ink / self.point_size(page).0);
                let mut path = PathBuilder::stroke(width.max(px(1.)));
                for (i, &p) in points.iter().enumerate() {
                    if i == 0 {
                        path.move_to(on_screen(p));
                    } else {
                        path.line_to(on_screen(p));
                    }
                }
                if let Ok(path) = path.build() {
                    window.paint_path(path, rgb(color));
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_and_view_coordinates_are_inverse() {
        let size = (200., 300.);
        for turn in 0..4 {
            let point = (30., 40.);
            let back = unturn(turn_point(point, size, turn), size, turn);
            assert!((back.0 - point.0).abs() < 0.001 && (back.1 - point.1).abs() < 0.001);
            let area = upright_area(point, (50., 20.), turn);
            assert_eq!(upright_origin(area, turn), point);
            // 화면에서는 항상 너비 50, 높이 20인 상자의 왼쪽 위다.
            let origin = turn_point(point, size, turn);
            let corners = [(area[0], area[1]), (area[0] + area[2], area[1] + area[3])];
            for corner in corners.map(|c| turn_point(c, size, turn)) {
                assert!(corner.0 >= origin.0 - 0.001 && corner.1 >= origin.1 - 0.001);
            }
        }
    }
}
