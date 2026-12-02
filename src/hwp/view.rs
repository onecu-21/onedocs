//! 한글 문서(hwp, hwpx)를 보고 고치는 화면.
//!
//! 문서의 읽기, 쪽 배치, 글 고치기는 rhwp가 하고, 이 화면은 쪽을 그림으로 보여 주며
//! 커서, 선택, 키 입력(한글 IME 포함), 저장을 맡는다.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    App, BorderStyle, Bounds, ClipboardItem, Context, Corners, DispatchPhase, ElementInputHandler,
    EntityInputHandler, FocusHandle, Focusable, KeyBinding, LongPressEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, PinchEvent, Pixels, Point,
    PromptLevel, RenderImage, ScrollEvent, ScrollHandle, SharedString, TouchPhase, UTF16Selection,
    Window, actions, canvas, div, fill, point, prelude::*, px, quad, rgb, rgba, size,
};

use super::{
    engine::{Caret, Engine, Format, Pos, PosExt, Rect, byte_at, length},
    raster::{self, Fonts},
};
use crate::{
    files,
    pdf::render::{self, Input},
    print, ui,
};

const GAP: f32 = 16.;
const PADDING: f32 = 24.;
const ZOOMS: [f32; 12] = [0.25, 0.33, 0.5, 0.67, 0.75, 1., 1.25, 1.5, 2., 2.5, 3., 4.];
/// 같은 묶음으로 되돌릴 입력 사이의 최대 간격.
const GROUP_PAUSE: Duration = Duration::from_secs(2);

actions!(
    hwp_view,
    [
        Left,
        Right,
        Up,
        Down,
        Home,
        End,
        DocumentStart,
        DocumentEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        PageUp,
        PageDown,
        Backspace,
        Delete,
        Enter,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Open,
        Save,
        SaveAs,
        Print,
        ExportPdf,
        ZoomIn,
        ZoomOut,
        ActualSize,
        FitWidth,
    ]
);

pub fn bind_keys(cx: &mut App) {
    macro_rules! bind {
        ($($key:literal => $action:ident),* $(,)?) => {
            cx.bind_keys([$(KeyBinding::new($key, $action, Some("Hwp"))),*])
        };
    }
    bind!(
        "left" => Left,
        "right" => Right,
        "up" => Up,
        "down" => Down,
        "home" => Home,
        "end" => End,
        "ctrl-home" => DocumentStart,
        "ctrl-end" => DocumentEnd,
        "shift-left" => SelectLeft,
        "shift-right" => SelectRight,
        "shift-up" => SelectUp,
        "shift-down" => SelectDown,
        "shift-home" => SelectHome,
        "shift-end" => SelectEnd,
        "pageup" => PageUp,
        "pagedown" => PageDown,
        "backspace" => Backspace,
        "delete" => Delete,
        "enter" => Enter,
        "ctrl-a" => SelectAll,
        "ctrl-c" => Copy,
        "ctrl-x" => Cut,
        "ctrl-v" => Paste,
        "ctrl-z" => Undo,
        "ctrl-y" => Redo,
        "ctrl-shift-z" => Redo,
        "ctrl-o" => Open,
        "ctrl-s" => Save,
        "ctrl-shift-s" => SaveAs,
        "ctrl-p" => Print,
        "ctrl-shift-e" => ExportPdf,
        "ctrl-=" => ZoomIn,
        "ctrl-+" => ZoomIn,
        "ctrl--" => ZoomOut,
        "ctrl-0" => ActualSize,
        "ctrl-9" => FitWidth,
    );
}

#[derive(Clone, Copy)]
enum Step {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    DocumentStart,
    DocumentEnd,
}

struct Rendered {
    revision: u64,
    scale: f32,
    image: Option<Arc<RenderImage>>,
}

/// `offset`(글자 번호)에 있는 낱말의 (시작, 끝). 낱말 글자가 아니면 `None`.
/// 글자 사이 위치가 낱말 끝이면 그 낱말로 본다.
fn word_range(text: &str, offset: usize) -> Option<(usize, usize)> {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let chars: Vec<char> = text.chars().collect();
    let hit = [offset, offset.wrapping_sub(1)]
        .into_iter()
        .find(|&i| chars.get(i).is_some_and(|&c| word(c)))?;
    let mut start = hit;
    while start > 0 && word(chars[start - 1]) {
        start -= 1;
    }
    let mut end = hit + 1;
    while end < chars.len() && word(chars[end]) {
        end += 1;
    }
    Some((start, end))
}

/// 길게 누르면 낱말을 고르고, 누른 채 끌면 선택을 넓힌다.
fn select_with_long_press(entity: &gpui::Entity<HwpView>, window: &mut Window) {
    let entity = entity.clone();
    let area = window.content_mask().bounds;
    window.on_mouse_event(move |event: &LongPressEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        match event.phase {
            TouchPhase::Started if area.contains(&event.start_position) => {
                let claimed = entity.update(cx, |view, cx| {
                    view.touch_select(event.start_position, window, cx)
                });
                // 가져가야 이어지는 끌기가 스크롤이 되지 않는다.
                if claimed {
                    window.prevent_default();
                }
            }
            TouchPhase::Moved => {
                entity.update(cx, |view, cx| view.touch_extend(event.position, window, cx));
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                entity.update(cx, |view, _| view.touch_selecting = false);
            }
            TouchPhase::Started => {}
        }
    });
}

/// 글자 번호를 UTF-16 단위로.
fn to_utf16(text: &str, index: usize) -> usize {
    text[..byte_at(text, index)].encode_utf16().count()
}

/// UTF-16 단위를 글자 번호로.
fn from_utf16(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (index, ch) in text.chars().enumerate() {
        if seen >= units {
            return index;
        }
        seen += ch.len_utf16();
    }
    length(text)
}

pub struct HwpView {
    /// 열지 못했으면 비어 있다.
    engine: Option<Engine>,
    /// 처음 연 파일.
    source: Option<PathBuf>,
    /// 마지막으로 저장한 파일. 저장하기 전에는 비어 있다.
    saved_as: Option<PathBuf>,
    /// 원본을 덮어쓰기 전에 백업해야 하는지.
    needs_backup: bool,
    /// 문서가 바뀔 때마다 오른다. 그림이 옛것인지 가린다.
    revision: u64,
    saved_revision: u64,
    sizes: Vec<(f32, f32)>,
    zoom: f32,
    caret: Option<Pos>,
    /// 선택을 시작한 곳. 커서와 같으면 선택이 없다.
    anchor: Option<Pos>,
    caret_rect: Option<Caret>,
    selection_rects: Vec<Rect>,
    marked_rects: Vec<Rect>,
    paragraph_text: String,
    /// 한글 조합 중인 글자 범위 (문단 안의 글자 번호).
    marked: Option<Range<usize>>,
    /// 위아래로 움직일 때 지킬 가로 위치.
    preferred_x: Option<f64>,
    dragging: bool,
    /// 길게 눌러 글을 고르는 중인지.
    touch_selecting: bool,
    /// 마지막 입력이 끝난 곳과 시각. 이어지는 입력을 한 번에 되돌리게 한다.
    typing: Option<(Pos, Instant)>,
    reveal: bool,
    fonts: Fonts,
    rendered: HashMap<usize, Rendered>,
    /// 그리는 중인 쪽: (문서 버전, 배율)
    pending: HashMap<usize, (u64, f32)>,
    status: Option<SharedString>,
    title: String,
    saving: bool,
    discard: bool,
    content: Bounds<Pixels>,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
}

fn format_of(path: &Path) -> Format {
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("hwpx"))
    {
        Format::Hwpx
    } else {
        Format::Hwp
    }
}

impl HwpView {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| {
            for rendered in std::mem::take(&mut this.rendered).into_values() {
                if let Some(image) = rendered.image {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        let mut view = Self {
            engine: None,
            source: None,
            saved_as: None,
            needs_backup: false,
            revision: 0,
            saved_revision: 0,
            sizes: Vec::new(),
            zoom: 1.,
            caret: None,
            anchor: None,
            caret_rect: None,
            selection_rects: Vec::new(),
            marked_rects: Vec::new(),
            paragraph_text: String::new(),
            marked: None,
            preferred_x: None,
            dragging: false,
            touch_selecting: false,
            typing: None,
            reveal: false,
            fonts: raster::fonts(),
            rendered: HashMap::new(),
            pending: HashMap::new(),
            status: None,
            title: String::new(),
            saving: false,
            discard: false,
            content: Bounds::default(),
            focus_handle: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        };
        view.load(path, None, cx);
        view
    }

    fn dirty(&self) -> bool {
        self.revision != self.saved_revision
    }

    fn name(&self) -> String {
        self.saved_as
            .as_deref()
            .or(self.source.as_deref())
            .map_or_else(|| "문서".into(), crate::file_name)
    }

    fn drop_images(&mut self, mut window: Option<&mut Window>, cx: &mut Context<Self>) {
        for rendered in std::mem::take(&mut self.rendered).into_values() {
            if let Some(image) = rendered.image {
                cx.drop_image(image, window.as_deref_mut());
            }
        }
        self.pending.clear();
    }

    /// 지금 문서를 버리고 `path`를 연다.
    fn load(&mut self, path: PathBuf, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let opened = render::read(&path)
            .and_then(|bytes| Engine::open(&bytes, format_of(&path)))
            .and_then(|engine| Ok((engine.page_sizes()?, engine)));
        match opened {
            Ok((sizes, engine)) => {
                self.drop_images(window, cx);
                self.revision += 1;
                self.saved_revision = self.revision;
                self.caret = engine.first_position();
                self.engine = Some(engine);
                self.sizes = sizes;
                self.source = Some(path.clone());
                self.saved_as = None;
                self.needs_backup = true;
                self.anchor = None;
                self.marked = None;
                self.typing = None;
                self.preferred_x = None;
                self.status = None;
                self.scroll.set_offset(Point::default());
                self.refresh();
            }
            Err(error) => self.status = Some(format!("열지 못했습니다: {error}").into()),
        }
        cx.notify();
    }

    // ---- 상태 갱신 ----

    /// 커서와 선택에서 파생되는 값을 다시 계산한다.
    fn refresh(&mut self) {
        self.caret_rect = None;
        self.selection_rects.clear();
        self.marked_rects.clear();
        self.paragraph_text.clear();
        let (Some(engine), Some(caret)) = (&self.engine, &self.caret) else {
            return;
        };
        self.paragraph_text = engine.text(caret).unwrap_or_default();
        self.caret_rect = engine.caret(caret).ok();
        if let Some(anchor) = self.anchor.as_ref().filter(|a| *a != caret) {
            self.selection_rects = engine.selection(anchor, caret).unwrap_or_default();
        }
        if let Some(marked) = self.marked.clone().filter(|m| !m.is_empty()) {
            let at = |offset: usize| Pos {
                scalar_offset: offset as u32,
                ..caret.clone()
            };
            self.marked_rects = engine
                .selection(&at(marked.start), &at(marked.end))
                .unwrap_or_default();
        }
    }

    fn selection_range(&self) -> Option<(Pos, Pos)> {
        let (anchor, caret) = (self.anchor.as_ref()?, self.caret.as_ref()?);
        (anchor != caret).then(|| {
            if anchor.order() <= caret.order() {
                (anchor.clone(), caret.clone())
            } else {
                (caret.clone(), anchor.clone())
            }
        })
    }

    /// 문서가 바뀐 뒤의 정리.
    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revision += 1;
        if let Some(engine) = &self.engine
            && engine.page_count() != self.sizes.len()
            && let Ok(sizes) = engine.page_sizes()
        {
            self.sizes = sizes;
        }
        self.refresh();
        self.reveal = true;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    /// 커서만 바뀐 뒤의 정리.
    fn moved(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.refresh();
        self.reveal = true;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn fail(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.status = Some(message.into());
        cx.notify();
    }

    // ---- 고치기 ----

    /// 문서를 고친다. `typing`이면 이어지는 입력과 한 번에 되돌린다.
    /// `change`는 (엔진, 커서, 선택의 반대쪽 끝)을 받아 고친 뒤의 커서를 돌려준다.
    fn edit(
        &mut self,
        typing: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
        change: impl FnOnce(&mut Engine, &Pos, Option<&Pos>) -> Result<Pos, String>,
    ) {
        let (Some(engine), Some(caret)) = (self.engine.as_mut(), self.caret.clone()) else {
            return;
        };
        let selecting = self.anchor.as_ref().filter(|a| **a != caret).cloned();
        let group = typing
            && selecting.is_none()
            && self
                .typing
                .as_ref()
                .is_some_and(|(end, at)| *end == caret && at.elapsed() < GROUP_PAUSE);
        if let Err(error) = engine.checkpoint(&caret, group) {
            return self.fail(error, cx);
        }
        let created = !group;
        match change(engine, &caret, selecting.as_ref()) {
            Ok(next) => {
                self.typing = typing.then(|| (next.clone(), Instant::now()));
                self.caret = Some(next);
                self.anchor = None;
                self.preferred_x = None;
                self.status = None;
                self.changed(window, cx);
            }
            Err(error) => {
                if created {
                    engine.forget_checkpoint();
                }
                // 일부만 적용됐을 수 있으므로 화면을 다시 맞춘다.
                self.fail(error, cx);
                self.refresh();
            }
        }
    }

    /// 선택이 있으면 지우고 그 자리의 위치를, 없으면 커서를 돌려준다.
    fn clear_selection(
        engine: &mut Engine,
        caret: &Pos,
        selecting: Option<&Pos>,
    ) -> Result<Pos, String> {
        match selecting {
            Some(anchor) => engine.delete_range(anchor, caret),
            None => Ok(caret.clone()),
        }
    }

    fn insert(&mut self, text: &str, typing: bool, window: &mut Window, cx: &mut Context<Self>) {
        let text = text.to_string();
        self.edit(typing, window, cx, move |engine, caret, selecting| {
            let at = Self::clear_selection(engine, caret, selecting)?;
            engine.insert(&at, &text)
        });
    }

    fn erase(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(
            true,
            window,
            cx,
            move |engine, caret, selecting| match selecting {
                Some(anchor) => engine.delete_range(anchor, caret),
                None => engine.erase(caret, forward),
            },
        );
    }

    fn enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit(false, window, cx, |engine, caret, selecting| {
            let at = Self::clear_selection(engine, caret, selecting)?;
            engine.split(&at)
        });
    }

    fn history(&mut self, undo: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(engine), Some(caret)) = (self.engine.as_mut(), self.caret.clone()) else {
            return;
        };
        match engine.travel(&caret, undo) {
            Ok(Some(next)) => {
                self.caret = Some(next);
                self.anchor = None;
                self.marked = None;
                self.typing = None;
                self.status = None;
                self.changed(window, cx);
            }
            Ok(None) => self.fail(
                if undo {
                    "되돌릴 내용이 없습니다"
                } else {
                    "다시 실행할 내용이 없습니다"
                },
                cx,
            ),
            Err(error) => self.fail(error, cx),
        }
    }

    // ---- 클립보드 ----

    fn selected_text(&self) -> Option<String> {
        let (start, end) = self.selection_range()?;
        self.engine.as_ref()?.selected_text(&start, &end).ok()
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.fail("복사했습니다", cx);
        }
    }

    fn cut(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
            self.erase(false, window, cx);
        }
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.insert(&text, false, window, cx);
        }
    }

    // ---- 이동과 선택 ----

    fn step(&mut self, step: Step, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(engine), Some(caret)) = (self.engine.as_ref(), self.caret.clone()) else {
            return;
        };
        let selection = self.selection_range();
        let mut keep_preferred = false;
        let target = match step {
            // 선택이 있으면 그 끝으로 접는다.
            Step::Left | Step::Right if !extend && selection.is_some() => {
                let (start, end) = selection
                    .clone()
                    .unwrap_or_else(|| (caret.clone(), caret.clone()));
                Ok(if matches!(step, Step::Left) {
                    start
                } else {
                    end
                })
            }
            Step::Left => engine.step(&caret, false),
            Step::Right => engine.step(&caret, true),
            Step::Up | Step::Down => {
                keep_preferred = true;
                engine
                    .vertical(&caret, matches!(step, Step::Up), self.preferred_x)
                    .map(|(position, x)| {
                        self.preferred_x = Some(x);
                        position
                    })
            }
            Step::LineStart | Step::LineEnd => match &self.caret_rect {
                Some(rect) => engine.line_end(&caret, rect, matches!(step, Step::LineEnd)),
                None => Ok(caret.clone()),
            },
            Step::DocumentStart | Step::DocumentEnd => {
                engine.bounds(&caret).map(|(first, last)| {
                    if matches!(step, Step::DocumentStart) {
                        first
                    } else {
                        last
                    }
                })
            }
        };
        let target = match target {
            Ok(target) => target,
            Err(error) => return self.fail(error, cx),
        };
        if !keep_preferred {
            self.preferred_x = None;
        }
        if extend {
            let anchor = self.anchor.clone().unwrap_or_else(|| caret.clone());
            // 다른 칸으로는 선택을 넓히지 않는다.
            if !target.same_container(&anchor) {
                return;
            }
            self.anchor = Some(anchor);
        } else {
            self.anchor = None;
        }
        self.caret = Some(target);
        self.marked = None;
        self.typing = None;
        self.moved(window, cx);
    }

    fn select_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(caret) = self.caret.clone() else {
            return;
        };
        let Some(engine) = &self.engine else {
            return;
        };
        match engine.bounds(&caret) {
            Ok((first, last)) => {
                self.anchor = Some(first);
                self.caret = Some(last);
                self.marked = None;
                self.typing = None;
                self.moved(window, cx);
            }
            Err(error) => self.fail(error, cx),
        }
    }

    fn scroll_page(&mut self, down: bool, cx: &mut Context<Self>) {
        let view = self.scroll.bounds().size.height;
        let mut offset = self.scroll.offset();
        offset.y += if down { -view * 0.9 } else { view * 0.9 };
        offset.y = offset.y.min(px(0.));
        self.scroll.set_offset(offset);
        cx.notify();
    }

    // ---- 배치 ----

    fn arrange(&self, width: f32) -> (Vec<Bounds<Pixels>>, (f32, f32)) {
        let mut places = Vec::with_capacity(self.sizes.len());
        let mut widest: f32 = 0.;
        let mut y = PADDING;
        for &(w, h) in &self.sizes {
            let (w, h) = (w * self.zoom, h * self.zoom);
            places.push(Bounds::new(
                point(px(((width - w) / 2.).max(0.)), px(y)),
                size(px(w), px(h)),
            ));
            widest = widest.max(w);
            y += h + GAP;
        }
        (places, (widest + PADDING * 2., y - GAP + PADDING))
    }

    fn places(&self) -> Vec<Bounds<Pixels>> {
        self.arrange(self.content.size.width.into()).0
    }

    /// 화면 가운데에 걸친 쪽.
    fn current_page(&self) -> usize {
        let places = self.places();
        let middle = -self.scroll.offset().y + self.scroll.bounds().size.height / 2.;
        places
            .iter()
            .position(|p| middle < p.bottom() + px(GAP))
            .unwrap_or(places.len().saturating_sub(1))
    }

    fn go_to(&mut self, page: usize, cx: &mut Context<Self>) {
        let places = self.places();
        let Some(place) = places.get(page.min(places.len().saturating_sub(1))) else {
            return;
        };
        let mut offset = self.scroll.offset();
        offset.y = -(place.top() - px(GAP / 2.));
        self.scroll.set_offset(offset);
        cx.notify();
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let zoom = zoom.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]);
        let ratio = zoom / self.zoom;
        let offset = self.scroll.offset();
        self.scroll
            .set_offset(point(offset.x * ratio, offset.y * ratio));
        self.zoom = zoom;
        cx.notify();
    }

    fn zoom_step(&mut self, larger: bool, cx: &mut Context<Self>) {
        let current = self.zoom;
        let next = if larger {
            ZOOMS.into_iter().find(|&z| z > current + 0.001)
        } else {
            ZOOMS.into_iter().rev().find(|&z| z < current - 0.001)
        };
        if let Some(next) = next {
            self.set_zoom(next, cx);
        }
    }

    fn fit_width(&mut self, cx: &mut Context<Self>) {
        let Some(&(width, _)) = self.sizes.get(self.current_page()) else {
            return;
        };
        let view = f32::from(self.scroll.bounds().size.width);
        self.set_zoom((view - PADDING * 2.) / width, cx);
    }

    /// 쪽 안의 좌표(96 DPI 픽셀)를 내용 영역 안의 위치로.
    fn to_content(
        &self,
        places: &[Bounds<Pixels>],
        page: u32,
        x: f64,
        y: f64,
    ) -> Option<Point<Pixels>> {
        let place = places.get(page as usize)?;
        Some(place.origin + point(px(x as f32 * self.zoom), px(y as f32 * self.zoom)))
    }

    /// 커서가 보이도록 스크롤한다.
    fn reveal_caret(&mut self) {
        let Some(rect) = self.caret_rect else {
            return;
        };
        let places = self.places();
        let Some(top) = self.to_content(&places, rect.page, rect.x, rect.y) else {
            return;
        };
        let (top, bottom) = (top.y, top.y + px(rect.height as f32 * self.zoom));
        let view = self.scroll.bounds().size.height;
        if view <= px(0.) {
            return;
        }
        let margin = px(PADDING);
        let mut offset = self.scroll.offset();
        if top < -offset.y {
            offset.y = -(top - margin).max(px(0.));
        } else if bottom > -offset.y + view {
            offset.y = view - bottom - margin;
        }
        self.scroll.set_offset(offset);
    }

    // ---- 마우스 ----

    /// 마우스 위치의 (쪽 번호, 쪽 안 좌표). `nearest`이면 쪽 밖에서도 가까운 쪽을 고른다.
    fn page_at(&self, position: Point<Pixels>, nearest: bool) -> Option<(usize, f64, f64)> {
        let local = position - self.content.origin;
        let places = self.places();
        let index = places.iter().position(|p| p.contains(&local)).or_else(|| {
            nearest.then(|| {
                places
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, p)| {
                        let center = p.center().y;
                        (f32::from((center - local.y).abs()) * 100.) as i64
                    })
                    .map(|(i, _)| i)
            })?
        })?;
        let place = places[index];
        let inside = local - place.origin;
        Some((
            index,
            f64::from(f32::from(inside.x) / self.zoom),
            f64::from(f32::from(inside.y) / self.zoom),
        ))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let Some(engine) = &self.engine else {
            return;
        };
        let Some((page, x, y)) = self.page_at(event.position, false) else {
            return;
        };
        match engine.hit(page, x, y) {
            Ok((position, _)) => {
                if event.modifiers.shift
                    && let Some(caret) = self.caret.clone()
                    && position.same_container(&caret)
                {
                    self.anchor.get_or_insert(caret);
                } else {
                    self.anchor = Some(position.clone());
                }
                self.caret = Some(position);
                self.dragging = true;
                self.marked = None;
                self.typing = None;
                self.preferred_x = None;
                self.status = None;
                // 두 번 누르면(두 번 탭도) 그 낱말을 고른다.
                if event.click_count == 2 {
                    self.select_word();
                }
                self.moved(window, cx);
            }
            Err(error) => self.fail(error, cx),
        }
    }

    /// 커서가 있는 낱말을 고른다. 낱말 위가 아니면 아무것도 하지 않는다. 골랐으면 참.
    fn select_word(&mut self) -> bool {
        let Some(caret) = self.caret.clone() else {
            return false;
        };
        let Some(text) = self.engine.as_ref().and_then(|e| e.text(&caret).ok()) else {
            return false;
        };
        let Some((start, end)) = word_range(&text, caret.scalar_offset as usize) else {
            return false;
        };
        let at = |offset: usize| Pos {
            scalar_offset: offset as u32,
            ..caret.clone()
        };
        self.anchor = Some(at(start));
        self.caret = Some(at(end));
        true
    }

    /// 길게 누른 자리의 낱말을 고른다. 낱말이 없으면 거짓.
    fn touch_select(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        window.focus(&self.focus_handle, cx);
        let Some(engine) = &self.engine else {
            return false;
        };
        let Some((page, x, y)) = self.page_at(position, false) else {
            return false;
        };
        let Ok((hit, _)) = engine.hit(page, x, y) else {
            return false;
        };
        self.caret = Some(hit.clone());
        self.anchor = Some(hit);
        self.marked = None;
        self.typing = None;
        self.preferred_x = None;
        self.touch_selecting = self.select_word();
        self.moved(window, cx);
        self.touch_selecting
    }

    /// 길게 누른 채 끌면 선택을 넓힌다.
    fn touch_extend(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.touch_selecting {
            return;
        }
        let (Some(engine), Some(anchor)) = (&self.engine, self.anchor.clone()) else {
            return;
        };
        let Some((page, x, y)) = self.page_at(position, true) else {
            return;
        };
        if let Ok((hit, _)) = engine.hit(page, x, y)
            && hit.same_container(&anchor)
            && self.caret.as_ref() != Some(&hit)
        {
            self.caret = Some(hit);
            self.moved(window, cx);
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            return;
        }
        let (Some(engine), Some(anchor)) = (&self.engine, self.anchor.clone()) else {
            return;
        };
        let Some((page, x, y)) = self.page_at(event.position, true) else {
            return;
        };
        if let Ok((position, _)) = engine.hit(page, x, y)
            && position.same_container(&anchor)
            && self.caret.as_ref() != Some(&position)
        {
            self.caret = Some(position);
            self.moved(window, cx);
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.dragging = false;
    }

    // ---- 파일 ----

    fn open(&mut self, _: &Open, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = paths.await
                && let Some(path) = paths.into_iter().next()
            {
                this.update_in(cx, |this, window, cx| this.open_chosen(path, window, cx))
                    .ok();
            }
        })
        .detach();
    }

    fn open_chosen(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !super::is_hwp(&path) {
            return cx.defer(move |cx| {
                if crate::is_pdf(&path) {
                    crate::open_pdf_window(path, cx)
                } else {
                    crate::open_editor_window(Some(path), cx)
                }
            });
        }
        if self.saving {
            return self.fail("저장이 끝난 뒤에 열어 주세요", cx);
        }
        if !self.dirty() {
            return self.load(path, Some(window), cx);
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "저장하지 않은 변경 사항이 있습니다",
            Some("변경 사항을 버리고 다른 파일을 열까요?"),
            &["버리고 열기", "취소"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                this.update_in(cx, |this, window, cx| this.load(path, Some(window), cx))
                    .ok();
            }
        })
        .detach();
    }

    /// 창을 닫아도 되는지. 저장하지 않은 내용이 있으면 먼저 묻는다.
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.saving {
            self.fail("저장이 끝난 뒤에 닫아 주세요", cx);
            return false;
        }
        if self.discard || !self.dirty() {
            return true;
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "저장하지 않은 변경 사항이 있습니다",
            Some("저장하지 않고 닫을까요?"),
            &["저장하지 않고 닫기", "취소"],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                this.update_in(cx, |this, window, _| {
                    this.discard = true;
                    window.remove_window();
                })
                .ok();
            }
        })
        .detach();
        false
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        match self.saved_as.clone() {
            Some(path) => self.write(path, cx),
            None => self.save_as(&SaveAs, window, cx),
        }
    }

    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        let Some(engine) = &self.engine else {
            return;
        };
        let extension = if engine.format == Format::Hwpx {
            "hwpx"
        } else {
            "hwp"
        };
        let stem = self
            .source
            .as_deref()
            .and_then(Path::file_stem)
            .map_or_else(|| "문서".into(), |s| s.to_string_lossy().into_owned());
        // 원본은 그대로 두고 새 이름을 권한다.
        let suggested = format!("{stem}-수정.{extension}");
        let directory = self
            .source
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&directory, Some(&suggested));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut path))) = chosen.await {
                if !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case(extension))
                {
                    path.as_mut_os_string().push(format!(".{extension}"));
                }
                this.update(cx, |this, cx| this.write(path, cx)).ok();
            }
        })
        .detach();
    }

    fn write(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.commit_composition();
        let Some(engine) = &self.engine else {
            return;
        };
        let (bytes, lost) = match engine.export() {
            Ok(saved) => saved,
            Err(error) => return self.fail(format!("저장하지 못했습니다: {error}"), cx),
        };
        // 처음 원본을 덮어쓸 때만 백업한다.
        let mut note = String::new();
        if self.needs_backup && self.source.as_ref() == Some(&path) {
            match files::backup(&path) {
                Ok(true) => note = " (원본은 .bak으로 보관)".into(),
                Ok(false) => {}
                Err(error) => {
                    return self.fail(format!("백업하지 못해 저장을 멈췄습니다: {error}"), cx);
                }
            }
            self.needs_backup = false;
        }
        match files::write_atomic(&path, &bytes) {
            Ok(()) => {
                self.saved_revision = self.revision;
                self.saved_as = Some(path);
                let warning = if lost > 0 {
                    format!(" · 일부 내용 {lost}건은 저장되지 않았을 수 있습니다")
                } else {
                    String::new()
                };
                self.status = Some(format!("저장했습니다{note}{warning}").into());
            }
            Err(error) => self.status = Some(format!("저장하지 못했습니다: {error}").into()),
        }
        cx.notify();
    }

    /// 지금 내용을 한글 파일 형식으로 만든다.
    fn snapshot_bytes(&mut self, cx: &mut Context<Self>) -> Option<Arc<Vec<u8>>> {
        self.commit_composition();
        match self.engine.as_ref()?.export() {
            Ok((bytes, _)) => Some(Arc::new(bytes)),
            Err(error) => {
                self.fail(error, cx);
                None
            }
        }
    }

    fn print(&mut self, _: &Print, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bytes) = self.snapshot_bytes(cx) else {
            return;
        };
        print::open_dialog(
            self.name(),
            print::Content::Pdf(Input::Hwp(bytes)),
            window,
            cx,
            |this, message, cx| {
                this.status = message.map(Into::into);
                cx.notify();
            },
        );
    }

    fn export_pdf(&mut self, _: &ExportPdf, window: &mut Window, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        let Some(bytes) = self.snapshot_bytes(cx) else {
            return;
        };
        let stem = Path::new(&self.name())
            .file_stem()
            .map_or_else(|| "문서".into(), |s| s.to_string_lossy().into_owned());
        let directory = self
            .source
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&directory, Some(&format!("{stem}.pdf")));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut path))) = chosen.await else {
                return;
            };
            if !crate::is_pdf(&path) {
                path.as_mut_os_string().push(".pdf");
            }
            let Ok(done) = this.update(cx, |this, cx| {
                this.saving = true;
                this.status = Some("PDF로 저장 중… 쪽이 많으면 몇 분 걸립니다".into());
                cx.notify();
                super::export(bytes, path)
            }) else {
                return;
            };
            let result = done.await;
            this.update(cx, |this, cx| {
                this.saving = false;
                this.status = Some(match result {
                    Ok(Ok(())) => "PDF로 저장했습니다".into(),
                    Ok(Err(error)) => format!("저장하지 못했습니다: {error}").into(),
                    Err(_) => "저장이 중단되었습니다".into(),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 조합 중인 글자를 확정한 것으로 친다.
    fn commit_composition(&mut self) {
        self.marked = None;
    }

    // ---- 그리기 ----

    /// 쪽의 그림을 뒤에서 만든다.
    fn request(&mut self, page: usize, scale: f32, cx: &mut Context<Self>) {
        if self.pending.get(&page) == Some(&(self.revision, scale)) {
            return;
        }
        let Some(engine) = &self.engine else {
            return;
        };
        let svg = match engine.svg(page) {
            Ok(svg) => svg,
            Err(error) => {
                self.status = Some(format!("{}쪽을 그리지 못했습니다: {error}", page + 1).into());
                return;
            }
        };
        let revision = self.revision;
        self.pending.insert(page, (revision, scale));
        let fonts = self.fonts.clone();
        let task = cx.background_spawn(async move { raster::draw(&svg, scale, &fonts) });
        cx.spawn(async move |this, cx| {
            let image = task.await;
            this.update(cx, |this, cx| {
                if this.pending.get(&page) == Some(&(revision, scale)) {
                    this.pending.remove(&page);
                }
                // 그리는 사이 문서가 또 바뀌었으면 버리고, 다음에 다시 요청한다.
                if revision == this.revision {
                    let old = this.rendered.insert(
                        page,
                        Rendered {
                            revision,
                            scale,
                            image,
                        },
                    );
                    if let Some(image) = old.and_then(|r| r.image) {
                        cx.drop_image(image, None);
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        if self.content.size.width != bounds.size.width {
            cx.notify();
        }
        self.content = bounds;
        window.handle_input(
            &self.focus_handle,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        if std::mem::take(&mut self.reveal) {
            self.reveal_caret();
        }

        let visible = window.content_mask().bounds;
        let factor = window.scale_factor();
        let places = self.places();
        let shown: Vec<usize> = places
            .iter()
            .enumerate()
            .filter(|(_, place)| {
                Bounds::new(bounds.origin + place.origin, place.size)
                    .dilate(px(GAP))
                    .intersects(&visible)
            })
            .map(|(index, _)| index)
            .collect();
        let area =
            |index: usize| Bounds::new(bounds.origin + places[index].origin, places[index].size);

        for &index in &shown {
            let page = area(index);
            window.paint_quad(quad(
                page.dilate(px(1.)),
                px(0.),
                rgb(ui::SURFACE),
                px(1.),
                rgb(ui::LINE),
                BorderStyle::default(),
            ));
            // 새 그림이 올 때까지 이전 그림을 늘려 보여준다.
            if let Some(image) = self.rendered.get(&index).and_then(|r| r.image.clone())
                && let Err(error) =
                    window.paint_image(page, page, Corners::default(), image, 0, false)
            {
                eprintln!("쪽을 그리지 못했습니다: {error}");
            }
        }

        let screen = |page: u32, x: f64, y: f64| {
            self.to_content(&places, page, x, y)
                .map(|p| bounds.origin + p)
        };
        for rect in &self.selection_rects {
            if let Some(origin) = screen(rect.page, rect.bounds.x, rect.bounds.y) {
                window.paint_quad(fill(
                    Bounds::new(
                        origin,
                        size(
                            px(rect.bounds.width as f32 * self.zoom),
                            px(rect.bounds.height as f32 * self.zoom),
                        ),
                    ),
                    rgba(0x3b82f650),
                ));
            }
        }
        // 조합 중인 글자에는 밑줄을 긋는다.
        for rect in &self.marked_rects {
            if let Some(origin) =
                screen(rect.page, rect.bounds.x, rect.bounds.y + rect.bounds.height)
            {
                window.paint_quad(fill(
                    Bounds::new(
                        origin - point(px(0.), px(1.)),
                        size(px(rect.bounds.width as f32 * self.zoom), px(1.)),
                    ),
                    rgb(ui::ACCENT),
                ));
            }
        }
        if self.focus_handle.is_focused(window)
            && self.selection_range().is_none()
            && let Some(rect) = &self.caret_rect
            && let Some(origin) = screen(rect.page, rect.x, rect.y)
        {
            window.paint_quad(fill(
                Bounds::new(origin, size(px(1.5), px(rect.height as f32 * self.zoom))),
                rgb(ui::ACCENT),
            ));
        }

        // 보이는 쪽과 앞뒤 한 쪽의 그림을 준비한다.
        let wanted: HashSet<usize> = shown
            .iter()
            .flat_map(|&i| [i.saturating_sub(1), i, i + 1])
            .filter(|&i| i < places.len())
            .collect();
        for &index in &shown {
            let (w, h) = self.sizes[index];
            let scale = (self.zoom * factor).min(4096. / w.max(h));
            let current = self
                .rendered
                .get(&index)
                .is_some_and(|r| r.revision == self.revision && (r.scale - scale).abs() < 0.01);
            if !current {
                self.request(index, scale, cx);
            }
        }
        let far: Vec<usize> = self
            .rendered
            .keys()
            .copied()
            .filter(|i| !wanted.contains(i))
            .collect();
        for key in far {
            if let Some(image) = self.rendered.remove(&key).and_then(|r| r.image) {
                cx.drop_image(image, Some(&mut *window));
            }
        }
    }
}

impl Focusable for HwpView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for HwpView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let text = &self.paragraph_text;
        let (start, end) = (from_utf16(text, range.start), from_utf16(text, range.end));
        adjusted.replace(to_utf16(text, start)..to_utf16(text, end));
        Some(text[byte_at(text, start)..byte_at(text, end.max(start))].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let caret = self.caret.as_ref()?;
        let text = &self.paragraph_text;
        let head = caret.scalar_offset as usize;
        let tail = self
            .anchor
            .as_ref()
            .filter(|a| a.same_container(caret) && a.leaf() == caret.leaf())
            .map_or(head, |a| a.scalar_offset as usize);
        let (start, end) = (head.min(tail), head.max(tail));
        Some(UTF16Selection {
            range: to_utf16(text, start)..to_utf16(text, end),
            reversed: head < tail,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        let marked = self.marked.as_ref()?;
        Some(
            to_utf16(&self.paragraph_text, marked.start)
                ..to_utf16(&self.paragraph_text, marked.end),
        )
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        self.refresh();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.replace_range(range, text, None, window, cx);
        self.marked = None;
        self.refresh();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let start = self.replace_range(range, text, Some(selected), window, cx);
        self.marked = start
            .map(|start| start..start + length(text))
            .filter(|m| !m.is_empty());
        self.refresh();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // 후보창을 커서 가까이에 띄운다.
        let rect = self.caret_rect?;
        let places = self.places();
        let origin = self.to_content(&places, rect.page, rect.x, rect.y)?;
        Some(Bounds::new(
            self.content.origin + origin,
            size(px(1.), px(rect.height as f32 * self.zoom)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let (page, x, y) = self.page_at(position, false)?;
        let (hit, _) = self.engine.as_ref()?.hit(page, x, y).ok()?;
        Some(to_utf16(&self.paragraph_text, hit.scalar_offset as usize))
    }
}

impl HwpView {
    /// IME가 요청한 범위(UTF-16)를 `text`로 바꾼다. 바꾼 글이 시작하는 글자 번호를 돌려준다.
    /// `selected`가 있으면 그 범위(바꾼 글 안, UTF-16)에 커서를 둔다.
    fn replace_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Option<Range<usize>>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let caret = self.caret.clone()?;
        let paragraph = self.paragraph_text.clone();
        let selection = self.selection_range();
        // 바꿀 글자 범위: 요청한 곳, 조합 중인 곳, 선택한 곳, 커서 순서.
        let region = match (&range, &self.marked, &selection) {
            (Some(range), ..) => Some((
                from_utf16(&paragraph, range.start),
                from_utf16(&paragraph, range.end),
            )),
            (None, Some(marked), _) => Some((marked.start, marked.end)),
            _ => None,
        };
        let start = match (&region, &selection) {
            (Some((start, _)), _) => *start,
            (None, Some((first, _))) if first.leaf() == caret.leaf() => {
                first.scalar_offset as usize
            }
            _ => caret.scalar_offset as usize,
        };
        let text = text.to_string();
        let caret_in_text = selected
            .flatten()
            .map(|s| from_utf16(&text, s.end))
            .unwrap_or(length(&text));
        self.edit(true, window, cx, move |engine, caret, selecting| {
            let at = |offset: usize| Pos {
                scalar_offset: offset as u32,
                ..caret.clone()
            };
            let place = match (region, selecting) {
                (Some((from, to)), _) => engine.delete_range(&at(from), &at(to))?,
                (None, Some(anchor)) => engine.delete_range(anchor, caret)?,
                (None, None) => caret.clone(),
            };
            let end = engine.insert(&place, &text)?;
            // 커서는 바꾼 글 안의 요청한 자리에 둔다. 문단이 나뉘면 끝에 둔다.
            if end.leaf() == place.leaf() {
                Ok(Pos {
                    scalar_offset: place.scalar_offset + caret_in_text as u32,
                    ..end
                })
            } else {
                Ok(end)
            }
        });
        Some(start)
    }
}

impl Render for HwpView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::touch::update(window);
        let dirty = if self.dirty() { " •" } else { "" };
        let title = format!("{}{dirty} - OneDocs", self.name());
        if self.title != title {
            window.set_window_title(&title);
            self.title = title;
        }
        let (_, (width, height)) = self.arrange(self.content.size.width.into());
        let entity = cx.entity();
        macro_rules! tool {
            ($id:literal, $label:literal, $this:ident, $window:ident, $cx:ident, $body:expr) => {
                ui::button($id, $label).on_click(cx.listener(|$this, _, $window, $cx| $body))
            };
        }
        macro_rules! actions {
            ($element:expr, $($action:ident => |$this:ident, $window:ident, $cx:ident| $body:expr);* $(;)?) => {
                $element$(.on_action(cx.listener(|$this, _: &$action, $window, $cx| $body)))*
            };
        }

        let file_actions = vec![
            tool!(
                "open",
                "열기",
                this,
                window,
                cx,
                this.open(&Open, window, cx)
            ),
            tool!(
                "save",
                "저장",
                this,
                window,
                cx,
                this.save(&Save, window, cx)
            ),
            tool!(
                "save-as",
                "다른 이름 저장",
                this,
                window,
                cx,
                this.save_as(&SaveAs, window, cx)
            ),
            tool!(
                "print",
                "인쇄",
                this,
                window,
                cx,
                this.print(&Print, window, cx)
            ),
            tool!(
                "export",
                "PDF로 저장",
                this,
                window,
                cx,
                this.export_pdf(&ExportPdf, window, cx)
            ),
        ];
        // 터치 키보드를 보이거나 숨긴다. 마지막 입력이 터치일 때만 둔다.
        let touching = crate::touch::active();
        let file_actions: Vec<_> = file_actions
            .into_iter()
            .chain(touching.then(ui::keyboard_button))
            .collect();
        let page = if self.sizes.is_empty() {
            String::new()
        } else {
            format!("{} / {}쪽", self.current_page() + 1, self.sizes.len())
        };
        let (can_undo, can_redo) = self
            .engine
            .as_ref()
            .map_or((false, false), |e| (e.can_undo(), e.can_redo()));
        let toolbar = ui::toolbar()
            .child(
                ui::button("undo", "되돌리기")
                    .when(!can_undo, |b| b.opacity(0.4))
                    .on_click(cx.listener(|this, _, window, cx| this.history(true, window, cx))),
            )
            .child(
                ui::button("redo", "다시 실행")
                    .when(!can_redo, |b| b.opacity(0.4))
                    .on_click(cx.listener(|this, _, window, cx| this.history(false, window, cx))),
            )
            .child(ui::status(self.status.clone()))
            // 키보드가 없으면 Ctrl+C, Ctrl+V를 못 누르므로 단추를 둔다.
            .when(touching, |bar| {
                bar.child(tool!("copy", "복사", this, _w, cx, this.copy(cx)))
                    .child(tool!(
                        "paste",
                        "붙여넣기",
                        this,
                        window,
                        cx,
                        this.paste(window, cx)
                    ))
            })
            .child(tool!(
                "zoom-out",
                "−",
                this,
                _w,
                cx,
                this.zoom_step(false, cx)
            ))
            .child(ui::caption(format!("{:.0}%", self.zoom * 100.)))
            .child(tool!(
                "zoom-in",
                "+",
                this,
                _w,
                cx,
                this.zoom_step(true, cx)
            ))
            .child(tool!("fit", "폭 맞춤", this, _w, cx, this.fit_width(cx)))
            .child(ui::separator())
            .child(tool!("previous", "‹", this, _w, cx, {
                this.go_to(this.current_page().saturating_sub(1), cx)
            }))
            .child(ui::caption(page))
            .child(tool!("next", "›", this, _w, cx, {
                this.go_to(this.current_page() + 1, cx)
            }));

        let root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(ui::CANVAS))
            .text_color(rgb(ui::TEXT))
            .key_context("Hwp")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::print))
            .on_action(cx.listener(Self::export_pdf));
        let root = actions!(root,
            Left => |this, window, cx| this.step(Step::Left, false, window, cx);
            Right => |this, window, cx| this.step(Step::Right, false, window, cx);
            Up => |this, window, cx| this.step(Step::Up, false, window, cx);
            Down => |this, window, cx| this.step(Step::Down, false, window, cx);
            Home => |this, window, cx| this.step(Step::LineStart, false, window, cx);
            End => |this, window, cx| this.step(Step::LineEnd, false, window, cx);
            DocumentStart => |this, window, cx| this.step(Step::DocumentStart, false, window, cx);
            DocumentEnd => |this, window, cx| this.step(Step::DocumentEnd, false, window, cx);
            SelectLeft => |this, window, cx| this.step(Step::Left, true, window, cx);
            SelectRight => |this, window, cx| this.step(Step::Right, true, window, cx);
            SelectUp => |this, window, cx| this.step(Step::Up, true, window, cx);
            SelectDown => |this, window, cx| this.step(Step::Down, true, window, cx);
            SelectHome => |this, window, cx| this.step(Step::LineStart, true, window, cx);
            SelectEnd => |this, window, cx| this.step(Step::LineEnd, true, window, cx);
            PageUp => |this, _w, cx| this.scroll_page(false, cx);
            PageDown => |this, _w, cx| this.scroll_page(true, cx);
            Backspace => |this, window, cx| this.erase(false, window, cx);
            Delete => |this, window, cx| this.erase(true, window, cx);
            Enter => |this, window, cx| this.enter(window, cx);
            SelectAll => |this, window, cx| this.select_all(window, cx);
            Copy => |this, _w, cx| this.copy(cx);
            Cut => |this, window, cx| this.cut(window, cx);
            Paste => |this, window, cx| this.paste(window, cx);
            Undo => |this, window, cx| this.history(true, window, cx);
            Redo => |this, window, cx| this.history(false, window, cx);
            ZoomIn => |this, _w, cx| this.zoom_step(true, cx);
            ZoomOut => |this, _w, cx| this.zoom_step(false, cx);
            ActualSize => |this, _w, cx| this.set_zoom(1., cx);
            FitWidth => |this, _w, cx| this.fit_width(cx);
        );

        root.child(ui::title_bar(
            window,
            format!("{}{dirty}", self.name()),
            file_actions,
        ))
        .child(toolbar)
        .child(
            div()
                .id("hwp-scroll")
                .flex_1()
                .min_h_0()
                .overflow_scroll()
                .track_scroll(&self.scroll)
                .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                // 두 손가락(또는 터치패드)으로 모으거나 벌려 확대·축소한다.
                .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                    this.set_zoom(this.zoom * (1. + event.delta), cx)
                }))
                .child(
                    div()
                        .flex_none()
                        .w_full()
                        .min_w(px(width))
                        .h(px(height))
                        .cursor(gpui::CursorStyle::IBeam)
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                        .child(
                            canvas(
                                |_, _, _| (),
                                move |bounds, _, window, cx| {
                                    zoom_with_wheel(&entity, window);
                                    select_with_long_press(&entity, window);
                                    entity.update(cx, |view, cx| view.paint(bounds, window, cx))
                                },
                            )
                            .size_full(),
                        ),
                ),
        )
        .on_mouse_move(cx.listener(Self::mouse_move))
        .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
        .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
    }
}

/// Ctrl+휠은 스크롤 대신 확대와 축소를 한다.
fn zoom_with_wheel(entity: &gpui::Entity<HwpView>, window: &mut Window) {
    let entity = entity.clone();
    let area = window.content_mask().bounds;
    window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture
            || !event.modifiers.control
            || !area.contains(&event.position)
        {
            return;
        }
        let delta = event.delta.pixel_delta(window.line_height()).y;
        if delta != px(0.) {
            entity.update(cx, |view, cx| view.zoom_step(delta > px(0.), cx));
        }
        cx.stop_propagation();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_word_around_a_position() {
        let text = "한글 문서, abc_1 시험";
        assert_eq!(word_range(text, 0), Some((0, 2)));
        // 글자 사이 위치가 낱말 끝이면 그 낱말이다.
        assert_eq!(word_range(text, 2), Some((0, 2)));
        assert_eq!(word_range(text, 4), Some((3, 5)));
        assert_eq!(word_range(text, 8), Some((7, 12)));
        // 낱말 사이의 빈 곳과 문장 부호는 낱말이 아니다.
        assert_eq!(word_range(text, 3).map(|r| r.0), Some(3));
        assert_eq!(word_range(" ", 0), None);
        assert_eq!(word_range("", 0), None);
        assert_eq!(word_range("가", 5), None);
    }
}
