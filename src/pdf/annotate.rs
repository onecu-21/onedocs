//! 주석 모드: 도구, 마우스 조작, 글 입력.

use std::sync::Arc;

use gpui::{
    BorderStyle, Bounds, Context, Entity, Focusable, MouseDownEvent, PathBuilder,
    PathPromptOptions, Pixels, Point, Subscription, Window, fill, point, prelude::*, px, quad, rgb,
    rgba, size,
};

use super::{
    PdfView,
    annot::{self, Area, Kind, Mark, NOTE_SIZE},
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
}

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

/// 가운데를 그대로 두고 크기를 바꾼다. 글과 메모는 바꾸지 않는다.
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
            Tool::Note => Some("메모를 붙일 곳을 클릭하세요".into()),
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
                    if let Kind::Note { text, .. } = &mark.kind {
                        self.status = Some(format!("메모: {}", text.replace('\n', " ")).into());
                    }
                    if event.click_count == 2
                        && matches!(mark.kind, Kind::Note { .. } | Kind::Text { .. })
                    {
                        self.edit_text(mark, window, cx);
                    } else {
                        self.annotation.draft = Some(Draft::Move {
                            page: index,
                            id: mark.id,
                            from: at,
                            to: at,
                        });
                    }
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
                        area: upright_area(at, (NOTE_SIZE, NOTE_SIZE), page.turn),
                        text: String::new(),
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
            | Draft::Move { page, .. } => *page,
        }) else {
            return;
        };
        let Some(at) = self.view_point(index, position) else {
            return;
        };
        match &mut self.annotation.draft {
            Some(Draft::Highlight { to, .. } | Draft::Move { to, .. }) => *to = at,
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

    fn open_input(
        &mut self,
        text: &str,
        multiline: bool,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| TextInput::new(text, multiline, cx));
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
        match &mut mark.kind {
            Kind::Note { text: old, .. } => *old = text,
            Kind::Text {
                area,
                text: old,
                turn,
            } => {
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

    /// 선택한 그림이나 서명.
    pub(super) fn resizable(&self) -> Option<&Mark> {
        let id = self.annotation.selected?;
        self.pages
            .marks
            .iter()
            .find(|m| m.id == id && matches!(m.kind, Kind::Image { .. } | Kind::Ink { .. }))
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

        let moving = match &self.annotation.draft {
            Some(Draft::Move {
                page: on,
                id,
                from,
                to,
            }) if *on == index => Some((*id, (to.0 - from.0, to.1 - from.1))),
            _ => None,
        };
        if let Some(mark) = self.annotation.selected.and_then(|id| {
            self.pages
                .marks
                .iter()
                .find(|m| m.id == id && (m.source, m.page) == (page.source, page.page))
        }) {
            let mut kind = mark.kind.clone();
            if let Some((id, delta)) = moving
                && id == mark.id
            {
                translate(&mut kind, delta);
            }
            let moved = Mark {
                kind,
                ..mark.clone()
            };
            outline(rectangle(moved.area()), window);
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
