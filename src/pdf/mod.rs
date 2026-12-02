//! PDF 열람과 페이지 편집 화면.

mod annot;
mod annotate;
mod edit;
mod forms;
mod glyphs;
mod links;
mod organize;
mod reading;
pub mod render;
mod text;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

use futures::StreamExt;
use gpui::{
    App, BorderStyle, Bounds, Context, Corners, DispatchPhase, FocusHandle, Focusable, KeyBinding,
    LongPressEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions,
    PinchEvent, Pixels, Point, PromptLevel, RenderImage, ScrollEvent, ScrollHandle, SharedString,
    Task, TextAlign, TextRun, TouchDragEvent, TouchPhase, Window, actions, canvas, div, fill, font,
    point, prelude::*, px, quad, rgb, size,
};
use image::{Frame, RgbaImage, imageops};

use crate::{files, print, ui};
use annot::Mark;
use annotate::{Annotating, Tool};
use edit::PageRef;
use forms::{FieldKind, Values, Widget};
use organize::Pages;
use reading::Reading;
use render::{Event, Input, Request};

const GAP: f32 = 16.;
const PADDING: f32 = 24.;
/// PDF 포인트(72 DPI)를 화면 픽셀(96 DPI)로.
const POINT: f32 = 96. / 72.;
const ZOOMS: [f32; 12] = [0.25, 0.33, 0.5, 0.67, 0.75, 1., 1.25, 1.5, 2., 2.5, 3., 4.];
/// 편집 화면에서 쪽 하나가 차지하는 칸과, 그중 번호가 들어갈 높이.
const CELL: (f32, f32) = (168., 216.);
const LABEL: f32 = 24.;
/// 이만큼 움직여야 끌기로 본다.
const DRAG_START: f32 = 6.;

actions!(
    pdf,
    [
        Open,
        Save,
        SaveAs,
        Print,
        ZoomIn,
        ZoomOut,
        ActualSize,
        FitWidth,
        PreviousPage,
        NextPage,
        FirstPage,
        LastPage,
        Organize,
        SelectAll,
        Delete,
        RotateRight,
        RotateLeft,
        MoveBackward,
        MoveForward,
        AddFiles,
        Extract,
        Annotate,
        Escape,
        Copy,
        Undo,
        Redo,
    ]
);

pub fn bind_keys(cx: &mut App) {
    macro_rules! bind {
        ($($key:literal => $action:ident),* $(,)?) => {
            cx.bind_keys([$(KeyBinding::new($key, $action, Some("Pdf"))),*])
        };
    }
    bind!(
        "ctrl-o" => Open,
        "ctrl-s" => Save,
        "ctrl-shift-s" => SaveAs,
        "ctrl-p" => Print,
        "ctrl-=" => ZoomIn,
        "ctrl-+" => ZoomIn,
        "ctrl--" => ZoomOut,
        "ctrl-0" => ActualSize,
        "ctrl-9" => FitWidth,
        "pageup" => PreviousPage,
        "left" => PreviousPage,
        "pagedown" => NextPage,
        "right" => NextPage,
        "home" => FirstPage,
        "end" => LastPage,
        "ctrl-e" => Organize,
        "ctrl-m" => Annotate,
        "escape" => Escape,
        "ctrl-a" => SelectAll,
        "ctrl-c" => Copy,
        "delete" => Delete,
        "ctrl-r" => RotateRight,
        "ctrl-shift-r" => RotateLeft,
        "alt-left" => MoveBackward,
        "alt-right" => MoveForward,
        "ctrl-z" => Undo,
        "ctrl-y" => Redo,
        "ctrl-shift-z" => Redo,
    );
}

/// 열었거나 합치려고 더한 파일.
struct Source {
    bytes: Arc<Vec<u8>>,
    /// 쪽 크기 (PDF 포인트). 읽기 전에는 비어 있다.
    sizes: Vec<(f32, f32)>,
    requests: mpsc::Sender<Vec<Request>>,
    /// 마지막으로 보낸 요청.
    wanted: Vec<Request>,
    /// 렌더링 결과를 받는 작업.
    _events: Task<()>,
    /// 양식의 입력 칸. 주석 모드에 들어갈 때 읽는다.
    widgets: Vec<Widget>,
    /// 쪽마다의 글자와 링크. 연 뒤에 뒤에서 읽는다.
    text: Vec<Vec<text::Glyph>>,
    links: Vec<Vec<links::Link>>,
}

struct Rendered {
    scale: f32,
    turn: u8,
    image: Option<Arc<RenderImage>>,
    /// 그림에 반영된 주석과 양식 값.
    overlay: Overlay,
}

/// 원본 쪽 위에 더하는 것들.
#[derive(Clone, Default, PartialEq)]
struct Overlay {
    marks: Vec<Mark>,
    values: Values,
}

impl Overlay {
    fn is_empty(&self) -> bool {
        self.marks.is_empty() && self.values.is_empty()
    }
}

/// 끌어서 옮기는 중인 상태.
struct Drag {
    from: Point<Pixels>,
    /// 누른 쪽의 위치.
    index: usize,
    /// 놓으면 들어갈 위치.
    target: Option<usize>,
}

pub struct PdfView {
    path: PathBuf,
    sources: Vec<Source>,
    pages: Pages,
    /// 파일을 새로 열 때마다 바뀐다. 이전 파일의 늦은 결과를 버린다.
    generation: u64,
    /// 페이지 편집 화면인지.
    organizing: bool,
    /// 주석 모드인지.
    annotating: bool,
    annotation: Annotating,
    reading: Reading,
    /// 주석을 넣어 그리는 중인 (원본, 쪽).
    composing: HashSet<(usize, usize)>,
    drag: Option<Drag>,
    status: Option<SharedString>,
    zoom: f32,
    /// (원본, 쪽)별 그림.
    rendered: HashMap<(usize, usize), Rendered>,
    /// 덮어쓰기 전에 백업해야 하는 파일.
    needs_backup: Option<PathBuf>,
    saving: bool,
    /// 저장하지 않고 닫기로 확인했는지.
    discard: bool,
    /// 길게 눌러 글을 고르는 중인지.
    touch_selecting: bool,
    /// 마지막으로 그린 내용 영역.
    content: Bounds<Pixels>,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
}

/// 렌더링 스레드를 시작하고 결과를 받는다.
fn connect(
    bytes: Arc<Vec<u8>>,
    source: usize,
    generation: u64,
    cx: &mut Context<PdfView>,
) -> Source {
    let (requests, mut events) = render::spawn(Input::Memory(bytes.clone()));
    let task = cx.spawn(async move |this, cx| {
        while let Some(event) = events.next().await {
            let received = this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.receive(source, event, cx);
                }
            });
            if received.is_err() {
                break;
            }
        }
    });
    Source {
        bytes,
        sizes: Vec::new(),
        requests,
        wanted: Vec::new(),
        _events: task,
        widgets: Vec::new(),
        text: Vec::new(),
        links: Vec::new(),
    }
}

/// 시계 방향으로 `turn`번 돌린 그림.
fn rotated(image: Arc<RenderImage>, turn: u8) -> Option<Arc<RenderImage>> {
    if turn == 0 {
        return Some(image);
    }
    let size = image.size(0);
    let buffer = RgbaImage::from_raw(
        size.width.0 as u32,
        size.height.0 as u32,
        image.as_bytes(0)?.to_vec(),
    )?;
    let turned = match turn {
        1 => imageops::rotate90(&buffer),
        2 => imageops::rotate180(&buffer),
        _ => imageops::rotate270(&buffer),
    };
    Some(Arc::new(RenderImage::new(vec![Frame::new(turned)])))
}

impl PdfView {
    pub fn new(path: PathBuf, cx: &mut Context<Self>) -> Self {
        // 창을 닫으면 그림이 차지한 GPU 메모리를 돌려준다.
        cx.on_release(|this, cx| {
            for rendered in std::mem::take(&mut this.rendered).into_values() {
                if let Some(image) = rendered.image {
                    cx.drop_image(image, None);
                }
            }
        })
        .detach();
        let mut view = Self {
            path: path.clone(),
            sources: Vec::new(),
            pages: Pages::default(),
            generation: 0,
            organizing: false,
            annotating: false,
            annotation: Annotating::default(),
            reading: Reading::default(),
            composing: HashSet::new(),
            drag: None,
            status: None,
            zoom: 1.,
            rendered: HashMap::new(),
            needs_backup: None,
            saving: false,
            discard: false,
            touch_selecting: false,
            content: Bounds::default(),
            focus_handle: cx.focus_handle(),
            scroll: ScrollHandle::new(),
        };
        view.load(path, None, cx);
        view
    }

    /// 지금 파일을 버리고 `path`를 연다.
    fn load(&mut self, path: PathBuf, mut window: Option<&mut Window>, cx: &mut Context<Self>) {
        let bytes = match render::read(&path) {
            Ok(bytes) => Arc::new(bytes),
            Err(error) => {
                self.status = Some(format!("열지 못했습니다: {error}").into());
                cx.notify();
                return;
            }
        };
        for rendered in std::mem::take(&mut self.rendered).into_values() {
            if let Some(image) = rendered.image {
                cx.drop_image(image, window.as_deref_mut());
            }
        }
        self.generation += 1;
        self.sources = vec![connect(bytes, 0, self.generation, cx)];
        self.pages = Pages::default();
        self.needs_backup = Some(path.clone());
        self.path = path;
        self.organizing = false;
        self.annotating = false;
        self.annotation = Annotating::default();
        self.reading = Reading::default();
        self.composing.clear();
        self.drag = None;
        self.status = Some("여는 중…".into());
        self.scroll.set_offset(Point::default());
        cx.notify();
    }

    fn receive(&mut self, source: usize, event: Event, cx: &mut Context<Self>) {
        match event {
            Event::Opened(sizes) => {
                let count = sizes.len();
                let Some(entry) = self.sources.get_mut(source) else {
                    return;
                };
                entry.sizes = sizes;
                let bytes = entry.bytes.clone();
                self.read_contents(source, bytes, cx);
                // 합치려고 더한 파일의 쪽은 이미 목록에 있다.
                if source == 0 {
                    self.pages = Pages::new(
                        (0..count)
                            .map(|page| PageRef {
                                source,
                                page,
                                turn: 0,
                            })
                            .collect(),
                    );
                    self.status = None;
                }
            }
            Event::Failed(message) => self.status = Some(message.into()),
            Event::Page(request, image) => {
                if image.is_none() {
                    self.status = Some("그리지 못한 쪽이 있습니다".into());
                }
                let key = (source, request.page);
                if !self.overlay(key).is_empty() {
                    return;
                }
                self.store_image(key, request.scale, image, Overlay::default(), cx);
            }
        }
        cx.notify();
    }

    /// 글자 선택과 링크에 필요한 내용을 뒤에서 읽는다.
    fn read_contents(&mut self, source: usize, bytes: Arc<Vec<u8>>, cx: &mut Context<Self>) {
        let generation = self.generation;
        let task = cx.background_spawn(async move { (text::extract(&bytes), links::read(&bytes)) });
        cx.spawn(async move |this, cx| {
            let (text, links) = task.await;
            this.update(cx, |this, cx| {
                if this.generation == generation
                    && let Some(entry) = this.sources.get_mut(source)
                {
                    entry.text = text;
                    entry.links = links;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn overlay(&self, (source, page): (usize, usize)) -> Overlay {
        // 끄는 중인 메모지는 쪽 그림에서 빼고 화면에 바로 그린다 (돌린 쪽은 그대로 둔다).
        let hidden = self.hidden_note().filter(|_| {
            self.pages
                .list
                .iter()
                .any(|p| (p.source, p.page) == (source, page) && p.turn == 0)
        });
        let marks = self
            .pages
            .marks
            .iter()
            .filter(|m| (m.source, m.page) == (source, page) && Some(m.id) != hidden)
            .cloned()
            .collect();
        // 같은 필드의 칸이 이 쪽에 있으면 그 값을 반영한다.
        let values = match (self.pages.values.get(&source), self.sources.get(source)) {
            (Some(values), Some(entry)) => entry
                .widgets
                .iter()
                .filter(|w| w.page == page)
                .filter_map(|w| Some((w.field, values.get(&w.field)?.clone())))
                .collect(),
            _ => Values::new(),
        };
        Overlay { marks, values }
    }

    /// 돌리지 않은 그림을 현재 회전에 맞춰 보관한다.
    fn store_image(
        &mut self,
        key: (usize, usize),
        scale: f32,
        image: Option<Arc<RenderImage>>,
        overlay: Overlay,
        cx: &mut Context<Self>,
    ) {
        let Some(turn) = self
            .pages
            .list
            .iter()
            .find(|p| (p.source, p.page) == key)
            .map(|p| p.turn)
        else {
            return;
        };
        let old = self.rendered.insert(
            key,
            Rendered {
                scale,
                turn,
                image: image.and_then(|image| rotated(image, turn)),
                overlay,
            },
        );
        if let Some(image) = old.and_then(|r| r.image) {
            cx.drop_image(image, None);
        }
    }

    /// 주석과 양식 값을 넣은 쪽을 뒤에서 그린다.
    fn compose(
        &mut self,
        key: (usize, usize),
        scale: f32,
        overlay: Overlay,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = self.sources.get(key.0) else {
            return;
        };
        if !self.composing.insert(key) {
            return;
        }
        let bytes = source.bytes.clone();
        let generation = self.generation;
        let task = cx.background_spawn({
            // 쪽 하나만 담은 문서를 만들어 그린다.
            let values = [(0, overlay.values.clone())];
            let marks: Vec<Mark> = overlay
                .marks
                .iter()
                .map(|m| Mark {
                    source: 0,
                    ..m.clone()
                })
                .collect();
            async move {
                let page = PageRef {
                    source: 0,
                    page: key.1,
                    turn: 0,
                };
                let bytes = edit::assemble(&[bytes], &[page], &marks, &values)?;
                render::render_first(bytes, scale)
                    .ok_or_else(|| "바뀐 쪽을 그리지 못했습니다".to_string())
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                this.composing.remove(&key);
                let image = result.map_err(|e| this.status = Some(e.into())).ok();
                // 실패해도 보관해, 같은 요청을 되풀이하지 않는다.
                this.store_image(key, scale, image, overlay, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 돌리기 전의 쪽 크기 (PDF 포인트).
    fn original_size(&self, page: PageRef) -> (f32, f32) {
        self.sources
            .get(page.source)
            .and_then(|s| s.sizes.get(page.page))
            .copied()
            .unwrap_or((612., 792.))
    }

    /// 회전을 반영한 쪽 크기 (PDF 포인트).
    fn point_size(&self, page: PageRef) -> (f32, f32) {
        let (width, height) = self.original_size(page);
        if page.turn % 2 == 1 {
            (height, width)
        } else {
            (width, height)
        }
    }

    /// 내용 영역 너비 `width`에서의 쪽 위치와, 내용 전체 크기.
    fn arrange(&self, width: f32) -> (Vec<Bounds<Pixels>>, (f32, f32)) {
        let area =
            |x: f32, y: f32, w: f32, h: f32| Bounds::new(point(px(x), px(y)), size(px(w), px(h)));
        let mut places = Vec::with_capacity(self.pages.list.len());
        if self.organizing {
            let columns = (((width - PADDING * 2. + GAP) / (CELL.0 + GAP)) as usize).max(1);
            let used = columns as f32 * (CELL.0 + GAP) - GAP;
            let left = ((width - used) / 2.).max(PADDING);
            for (index, &page) in self.pages.list.iter().enumerate() {
                let (w, h) = self.point_size(page);
                let scale = (CELL.0 / w).min((CELL.1 - LABEL) / h);
                let (w, h) = (w * scale, h * scale);
                let x = left + (index % columns) as f32 * (CELL.0 + GAP);
                let y = PADDING + (index / columns) as f32 * (CELL.1 + GAP);
                places.push(area(
                    x + (CELL.0 - w) / 2.,
                    y + (CELL.1 - LABEL - h) / 2.,
                    w,
                    h,
                ));
            }
            let rows = self.pages.list.len().div_ceil(columns) as f32;
            let height = PADDING * 2. + rows * (CELL.1 + GAP) - GAP;
            return (places, (CELL.0 + PADDING * 2., height));
        }
        let mut widest: f32 = 0.;
        let mut y = PADDING;
        for &page in &self.pages.list {
            let (w, h) = self.point_size(page);
            let (w, h) = (w * POINT * self.zoom, h * POINT * self.zoom);
            places.push(area(((width - w) / 2.).max(0.), y, w, h));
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
        if self.organizing {
            return;
        }
        let zoom = zoom.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]);
        // 보던 위치가 유지되도록 스크롤을 비례해서 옮긴다.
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
        let Some(&page) = self.pages.list.get(self.current_page()) else {
            return;
        };
        let width = self.point_size(page).0 * POINT;
        let view = f32::from(self.scroll.bounds().size.width);
        self.set_zoom((view - PADDING * 2.) / width, cx);
    }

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
        if !crate::is_pdf(&path) {
            return cx.defer(move |cx| crate::open_in_window(path, cx));
        }
        if self.saving {
            self.status = Some("저장이 끝난 뒤에 열어 주세요".into());
            return cx.notify();
        }
        self.commit_text(cx);
        if !self.pages.is_modified() {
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
        self.commit_text(cx);
        if self.saving {
            self.status = Some("저장이 끝난 뒤에 닫아 주세요".into());
            cx.notify();
            return false;
        }
        if self.discard || !self.pages.is_modified() {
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

    fn source_bytes(&self) -> Vec<Arc<Vec<u8>>> {
        self.sources.iter().map(|s| s.bytes.clone()).collect()
    }

    /// 연 파일을 편집할 수 있는지 확인하고, 아니면 이유를 보여 준다.
    fn editable(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(first) = self.sources.first() else {
            return false;
        };
        match edit::check(&first.bytes, first.sizes.len()) {
            Ok(()) => true,
            Err(error) => {
                self.status = Some(error.into());
                cx.notify();
                false
            }
        }
    }

    fn leave_annotation(&mut self, cx: &mut Context<Self>) {
        self.commit_text(cx);
        self.annotating = false;
        self.annotation.selected = None;
        self.annotation.draft = None;
        self.annotation.picking = None;
    }

    fn toggle_annotate(&mut self, cx: &mut Context<Self>) {
        if self.pages.list.is_empty() {
            return;
        }
        if self.annotating {
            self.leave_annotation(cx);
            self.status = None;
        } else {
            if !self.editable(cx) {
                return;
            }
            if self.organizing {
                self.toggle_organize(cx);
            }
            self.annotating = true;
            self.reading = Reading::default();
            self.set_tool(Tool::Select, cx);
            self.load_widgets();
        }
        cx.notify();
    }

    fn load_widgets(&mut self) {
        for source in &mut self.sources {
            match edit::widgets(&source.bytes) {
                Ok(widgets) => source.widgets = widgets,
                Err(error) => self.status = Some(error.into()),
            }
        }
        if self.sources.iter().any(|s| !s.widgets.is_empty()) {
            self.status = Some("파란 칸을 클릭해 양식을 채울 수 있습니다".into());
        }
    }

    /// 편집 화면이나 주석 모드에서의 실행 취소.
    fn history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if !(self.organizing || self.annotating) {
            return;
        }
        self.commit_text(cx);
        if redo {
            self.pages.redo();
        } else {
            self.pages.undo();
        }
        self.annotation.selected = None;
        self.annotation.picking = None;
        self.status = None;
        cx.notify();
    }

    fn escape(&mut self, cx: &mut Context<Self>) {
        if self.annotating {
            if self.annotation.tool == Tool::Select {
                self.annotation.selected = None;
                cx.notify();
            } else {
                self.set_tool(Tool::Select, cx);
            }
        }
    }

    /// 페이지 편집 화면을 켜거나 끈다.
    fn toggle_organize(&mut self, cx: &mut Context<Self>) {
        if self.pages.list.is_empty() {
            return;
        }
        if !self.organizing {
            if !self.editable(cx) {
                return;
            }
            self.leave_annotation(cx);
            let current = self.current_page();
            self.pages.click(current, false, false);
        }
        let target = self.pages.selected.first().copied();
        self.organizing = !self.organizing;
        self.reading = Reading::default();
        self.drag = None;
        self.status = None;
        self.scroll.set_offset(Point::default());
        if !self.organizing
            && let Some(target) = target
        {
            self.go_to(target, cx);
        }
        cx.notify();
    }

    /// 편집 화면에서만 쓰는 명령.
    fn change(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Pages)) {
        if self.organizing {
            self.status = None;
            change(&mut self.pages);
            cx.notify();
        }
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        if self.organizing && !self.pages.selected.is_empty() && !self.pages.delete() {
            self.status = Some("모든 쪽을 지울 수는 없습니다".into());
        }
        cx.notify();
    }

    /// 다른 PDF의 쪽을 선택한 쪽 뒤에(선택이 없으면 끝에) 넣는다.
    fn add_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.organizing {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: None,
        });
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let at = this
                    .pages
                    .selected
                    .last()
                    .map_or(this.pages.list.len(), |&i| i + 1);
                // 여러 파일은 고른 순서대로 한 번에 넣어, 한 번에 되돌릴 수 있게 한다.
                let mut added = Vec::new();
                this.status = None;
                for path in paths {
                    let read = render::read(&path).and_then(|bytes| {
                        let count = edit::page_count(&bytes)?;
                        Ok((Arc::new(bytes), count))
                    });
                    match read {
                        Ok((bytes, count)) => {
                            let source = this.sources.len();
                            this.sources.push(connect(bytes, source, generation, cx));
                            added.extend((0..count).map(|page| PageRef {
                                source,
                                page,
                                turn: 0,
                            }));
                        }
                        Err(error) => {
                            this.status =
                                Some(format!("{}: {error}", crate::file_name(&path)).into());
                        }
                    }
                }
                if !added.is_empty() {
                    this.pages.insert(at, added);
                }
                if this.annotating {
                    this.load_widgets();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 저장할 곳을 묻고 `then`을 실행한다.
    fn choose_path(
        &mut self,
        suggested: String,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, PathBuf, &mut Context<Self>) + 'static,
    ) {
        let directory = self
            .path
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&directory, Some(&suggested));
        let generation = self.generation;
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut path))) = chosen.await {
                if !crate::is_pdf(&path) {
                    path.as_mut_os_string().push(".pdf");
                }
                this.update(cx, |this, cx| {
                    if this.generation == generation {
                        then(this, path, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(cx);
        if self.pages.is_modified() {
            self.write(self.path.clone(), self.pages.list.clone(), true, cx);
        } else {
            self.status = Some("바뀐 내용이 없습니다".into());
            cx.notify();
        }
    }

    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(cx);
        if self.pages.list.is_empty() {
            return;
        }
        let name = crate::file_name(&self.path);
        self.choose_path(name, window, cx, |this, path, cx| {
            this.write(path, this.pages.list.clone(), true, cx)
        });
    }

    /// 선택한 쪽만 새 파일로 저장한다.
    fn extract(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.organizing {
            return;
        }
        let pages = self.pages.chosen();
        if pages.is_empty() {
            self.status = Some("추출할 쪽을 선택하세요".into());
            cx.notify();
            return;
        }
        let stem = self
            .path
            .file_stem()
            .map_or_else(|| "문서".into(), |s| s.to_string_lossy().into_owned());
        let name = format!("{stem}-추출.pdf");
        self.choose_path(name, window, cx, move |this, path, cx| {
            if path == this.path {
                this.status = Some("원본에는 추출해 저장할 수 없습니다".into());
                cx.notify();
                return;
            }
            this.write(path, pages, false, cx)
        });
    }

    /// `pages`로 만든 PDF를 뒤에서 저장한다. `whole`이면 문서 전체를 저장하는 것이다.
    fn write(&mut self, path: PathBuf, pages: Vec<PageRef>, whole: bool, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.status = Some("저장 중…".into());
        let sources = self.source_bytes();
        // 연 파일을 처음 덮어쓸 때만 백업한다.
        let backup = self.needs_backup.as_ref() == Some(&path);
        let marks = self.pages.marks.clone();
        let filled = self.pages.values.clone();
        let task = cx.background_spawn({
            let (path, pages, marks) = (path.clone(), pages.clone(), marks.clone());
            let values: Vec<(usize, Values)> = filled.clone().into_iter().collect();
            async move {
                let bytes = edit::assemble(&sources, &pages, &marks, &values)?;
                let backed_up = backup
                    && files::backup(&path)
                        .map_err(|e| format!("백업하지 못해 저장을 멈췄습니다: {e}"))?;
                files::write_atomic(&path, &bytes).map_err(|e| e.to_string())?;
                Ok::<_, String>(backed_up)
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.saving = false;
                this.status = Some(match result {
                    Ok(backed_up) => {
                        if backup {
                            this.needs_backup = None;
                        }
                        if whole {
                            this.pages.mark_saved(pages, marks, filled);
                            this.path = path;
                        }
                        if backed_up {
                            "저장했습니다 (원본은 .bak으로 보관)".into()
                        } else {
                            "저장했습니다".into()
                        }
                    }
                    Err(error) => format!("저장하지 못했습니다: {error}").into(),
                });
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// 미리보기가 있는 인쇄 창을 연다.
    fn print(&mut self, _: &Print, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_text(cx);
        let Some(first) = self.sources.first() else {
            return;
        };
        if self.pages.list.is_empty() {
            return;
        }
        // 편집하지 않았다면 원본 그대로, 편집했다면 지금 구성으로 만든 것을 인쇄한다.
        let values: Vec<(usize, Values)> = self.pages.values.clone().into_iter().collect();
        let untouched = self.pages.marks.is_empty()
            && values.is_empty()
            && self.pages.list.len() == first.sizes.len()
            && self
                .pages
                .list
                .iter()
                .enumerate()
                .all(|(i, p)| (p.source, p.page, p.turn) == (0, i, 0));
        let bytes = if untouched {
            first.bytes.clone()
        } else {
            match edit::assemble(
                &self.source_bytes(),
                &self.pages.list,
                &self.pages.marks,
                &values,
            ) {
                Ok(bytes) => Arc::new(bytes),
                Err(error) => {
                    self.status = Some(error.into());
                    cx.notify();
                    return;
                }
            }
        };
        let name = crate::file_name(&self.path);
        let content = print::Content::Pdf(Input::Memory(bytes));
        print::open_dialog(name, content, window, cx, |this, message, cx| {
            this.status = message.map(Into::into);
            cx.notify();
        });
    }

    /// 마우스 위치에 있는 쪽.
    fn page_at(&self, position: Point<Pixels>) -> Option<usize> {
        let local = position - self.content.origin;
        self.places().iter().position(|p| p.contains(&local))
    }

    /// 끌어 놓으면 들어갈 위치: 가장 가까운 쪽의 앞이나 뒤.
    fn drop_target(&self, position: Point<Pixels>) -> Option<usize> {
        let local = position - self.content.origin;
        let distance = |bounds: &Bounds<Pixels>| {
            let center = bounds.center();
            let (dx, dy) = (f32::from(center.x - local.x), f32::from(center.y - local.y));
            // 같은 줄을 우선한다.
            dx.abs() + dy.abs() * 4.
        };
        self.places()
            .iter()
            .enumerate()
            .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))
            .map(|(index, p)| index + usize::from(local.x > p.center().x))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        if self.annotating {
            return self.annotate_down(event, window, cx);
        }
        if !self.organizing {
            return self.reading_down(event, cx);
        }
        let Some(index) = self.page_at(event.position) else {
            self.pages.selected.clear();
            cx.notify();
            return;
        };
        if event.click_count == 2 {
            self.pages.click(index, false, false);
            return self.toggle_organize(cx);
        }
        let modified = event.modifiers.control || event.modifiers.shift;
        // 이미 고른 쪽을 누르면, 함께 끌 수 있도록 선택을 유지한다.
        if modified || !self.pages.selected.contains(&index) {
            self.pages
                .click(index, event.modifiers.control, event.modifiers.shift);
        }
        self.drag = (!modified).then_some(Drag {
            from: event.position,
            index,
            target: None,
        });
        cx.notify();
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.organizing && !self.annotating {
            let pressed = event.pressed_button == Some(MouseButton::Left);
            return self.reading_move(event.position, pressed, cx);
        }
        if self.annotating {
            if event.pressed_button == Some(MouseButton::Left) {
                self.annotate_move(event.position, cx);
            }
            return;
        }
        let Some(drag) = &self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            cx.notify();
            return;
        }
        let moved = event.position - drag.from;
        let far = f32::from(moved.x).hypot(f32::from(moved.y)) > DRAG_START;
        if far || drag.target.is_some() {
            let target = self.drop_target(event.position);
            if let Some(drag) = &mut self.drag {
                drag.target = target;
            }
            cx.notify();
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.organizing && !self.annotating {
            return self.reading_up(window, cx);
        }
        if self.annotating {
            return self.annotate_up(cx);
        }
        match self.drag.take() {
            Some(Drag {
                target: Some(target),
                ..
            }) => self.pages.move_to(target),
            // 끌지 않고 놓으면 그 쪽만 고른다.
            Some(Drag { index, .. }) => self.pages.click(index, false, false),
            None => return,
        }
        cx.notify();
    }

    /// 보이는 쪽을 그리고, 필요한 쪽을 요청한다.
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        // 편집 화면의 열 수는 너비에 따라 달라지므로 바뀌면 다시 배치한다.
        if self.content.size.width != bounds.size.width {
            cx.notify();
        }
        self.content = bounds;
        let visible = window.content_mask().bounds;
        let factor = window.scale_factor();
        let places = self.places();
        let shown: Vec<(usize, Bounds<Pixels>)> = places
            .iter()
            .enumerate()
            .map(|(index, place)| {
                let area = Bounds::new(bounds.origin + place.origin, place.size);
                (index, area)
            })
            .filter(|(_, area)| area.dilate(px(LABEL)).intersects(&visible))
            .collect();

        // 회전은 다시 그리지 않고 가진 그림을 돌린다.
        for &page in &self.pages.list {
            if let Some(rendered) = self.rendered.get_mut(&(page.source, page.page))
                && rendered.turn != page.turn
                && let Some(old) = rendered.image.take()
            {
                rendered.image = rotated(old.clone(), (page.turn + 4 - rendered.turn) % 4);
                rendered.turn = page.turn;
                cx.drop_image(old, Some(&mut *window));
            }
        }

        for &(index, area) in &shown {
            let selected = self.organizing && self.pages.selected.contains(&index);
            window.paint_quad(quad(
                area.dilate(px(if selected { 3. } else { 1. })),
                px(0.),
                rgb(ui::SURFACE),
                px(if selected { 2. } else { 1. }),
                rgb(if selected { ui::ACCENT } else { ui::LINE }),
                BorderStyle::default(),
            ));
            let page = self.pages.list[index];
            // 새 그림이 올 때까지 이전 배율의 그림을 늘려 보여준다.
            if let Some(image) = self
                .rendered
                .get(&(page.source, page.page))
                .and_then(|r| r.image.clone())
                && let Err(error) =
                    window.paint_image(area, area, Corners::default(), image, 0, false)
            {
                eprintln!("쪽을 그리지 못했습니다: {error}");
            }
            let drawn = self
                .rendered
                .get(&(page.source, page.page))
                .map(|r| r.overlay.marks.clone())
                .unwrap_or_default();
            self.paint_live_notes(index, area, &drawn, window, cx);
            if self.organizing {
                paint_number(index + 1, area, window, cx);
            }
            if self.annotating {
                self.paint_annotation(index, area, window);
                if self.annotation.tool == Tool::Highlight {
                    self.paint_selection(index, area, window);
                }
            } else if !self.organizing {
                self.paint_selection(index, area, window);
            }
        }

        // 보이는 쪽을 먼저, 앞뒤 한 쪽을 다음에 그린다.
        let neighbors = match (shown.first(), shown.last()) {
            (Some(first), Some(last)) => [Some(last.0 + 1), first.0.checked_sub(1)],
            _ => [None, None],
        };
        let mut keep: Vec<(usize, usize)> = Vec::new();
        let mut needed: Vec<(usize, Request)> = Vec::new();
        let mut composed = Vec::new();
        for index in shown
            .iter()
            .map(|s| s.0)
            .chain(neighbors.into_iter().flatten())
            .filter(|&i| i < places.len())
        {
            let page = self.pages.list[index];
            // 화면에 보이는(돌린 뒤의) 너비로 배율을 구한다.
            let scale = f32::from(places[index].size.width) / self.point_size(page).0 * factor;
            let key = (page.source, page.page);
            keep.push(key);
            let overlay = self.overlay(key);
            let current = self
                .rendered
                .get(&key)
                .is_some_and(|r| r.scale == scale && r.overlay == overlay);
            if current {
                continue;
            }
            if overlay.is_empty() {
                needed.push((
                    page.source,
                    Request {
                        page: page.page,
                        scale,
                    },
                ));
            } else {
                composed.push((key, scale, overlay));
            }
        }
        for (key, scale, overlay) in composed {
            self.compose(key, scale, overlay, cx);
        }

        if let Some(target) = self.drag.as_ref().and_then(|d| d.target) {
            // 들어갈 자리에 세로선을 긋는다.
            let place = places
                .get(target)
                .map(|p| (p, p.left() - px(GAP / 2.)))
                .or_else(|| places.last().map(|p| (p, p.right() + px(GAP / 2.))));
            if let Some((place, x)) = place {
                window.paint_quad(fill(
                    Bounds::new(
                        bounds.origin + point(x - px(1.5), place.top()),
                        size(px(3.), place.size.height),
                    ),
                    rgb(ui::ACCENT),
                ));
            }
        }

        for (index, source) in self.sources.iter_mut().enumerate() {
            let wanted: Vec<Request> = needed
                .iter()
                .filter(|n| n.0 == index)
                .map(|n| n.1)
                .collect();
            if wanted != source.wanted {
                if source.requests.send(wanted.clone()).is_err() && !wanted.is_empty() {
                    self.status = Some("렌더링이 중단되었습니다".into());
                }
                source.wanted = wanted;
            }
        }
        // 멀어진 쪽의 그림은 버린다.
        let far: Vec<(usize, usize)> = self
            .rendered
            .keys()
            .copied()
            .filter(|key| !keep.contains(key))
            .collect();
        for key in far {
            if let Some(image) = self.rendered.remove(&key).and_then(|r| r.image) {
                cx.drop_image(image, Some(&mut *window));
            }
        }
    }
}

/// 쪽 아래의 번호.
fn paint_number(number: usize, page: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let text = number.to_string();
    let run = TextRun {
        len: text.len(),
        font: font("Segoe UI"),
        color: rgb(ui::MUTED).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(text.into(), px(12.), &[run], None);
    let origin = point(page.center().x - line.width / 2., page.bottom() + px(5.));
    if let Err(error) = line.paint(origin, px(16.), TextAlign::Left, None, window, cx) {
        eprintln!("번호를 그리지 못했습니다: {error}");
    }
}

impl Focusable for PdfView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::touch::update(window);
        let modified = if self.pages.is_modified() { " •" } else { "" };
        window.set_window_title(&format!(
            "{}{modified} - OneDocs",
            crate::file_name(&self.path)
        ));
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

        let touching = crate::touch::active();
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
                "print",
                "인쇄",
                this,
                window,
                cx,
                this.print(&Print, window, cx)
            ),
        ];
        // 글상자 같은 글을 넣을 때 쓰는 터치 키보드.
        let file_actions: Vec<_> = file_actions
            .into_iter()
            .chain(touching.then(ui::keyboard_button))
            .collect();
        let toolbar = ui::toolbar()
            .child(
                ui::toggle("organize", "페이지 편집", self.organizing)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_organize(cx))),
            )
            .child(
                ui::toggle("annotate", "주석", self.annotating)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_annotate(cx))),
            );
        let toolbar = if self.annotating {
            let tools = [
                ("tool-select", "선택", Tool::Select),
                ("tool-highlight", "형광펜", Tool::Highlight),
                ("tool-note", "메모", Tool::Note),
                ("tool-text", "글상자", Tool::Text),
                ("tool-pen", "펜", Tool::Pen),
                ("tool-sign", "서명", Tool::Sign),
            ]
            .map(|(id, label, tool)| {
                ui::toggle(id, label, self.annotation.tool == tool)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_tool(tool, cx)))
            });
            // 펜을 고르면 색과 굵기를 보여 준다.
            let pen = (self.annotation.tool == Tool::Pen).then(|| {
                let current = self.annotation.pen;
                let colors = annotate::PEN_COLORS.map(|(color, _)| {
                    let chosen = current.color == color;
                    div()
                        .id(("pen-color", color as usize))
                        .flex_none()
                        .size(px(crate::touch::target() - 6.))
                        .rounded_full()
                        .cursor_pointer()
                        .bg(rgb(color))
                        .border_2()
                        .border_color(rgb(if chosen { ui::ACCENT } else { ui::SURFACE }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.annotation.pen.color = color;
                            cx.notify();
                        }))
                });
                let widths = annotate::PEN_WIDTHS.map(|(width, name)| {
                    ui::toggle(
                        match name {
                            "가늘게" => "pen-thin",
                            "보통" => "pen-normal",
                            _ => "pen-thick",
                        },
                        name,
                        current.width == width,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.annotation.pen.width = width;
                        cx.notify();
                    }))
                });
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .child(ui::separator())
                    .children(colors)
                    .child(ui::separator())
                    .children(widths)
            });
            toolbar
                .child(ui::separator())
                .children(tools)
                .children(pen)
                .child(tool!(
                    "tool-image",
                    "그림",
                    this,
                    window,
                    cx,
                    this.add_image(window, cx)
                ))
                .when(self.resizable().is_some(), |bar| {
                    bar.child(ui::separator())
                        .child(tool!(
                            "smaller",
                            "−",
                            this,
                            _w,
                            cx,
                            this.resize_mark(1. / 1.15, cx)
                        ))
                        .child(tool!(
                            "larger",
                            "+",
                            this,
                            _w,
                            cx,
                            this.resize_mark(1.15, cx)
                        ))
                })
                // 메모지 종이의 불투명도. 누를 때마다 100 → 75 → 50 → 25%.
                .when(
                    self.annotation.tool == Tool::Note || self.selected_note().is_some(),
                    |bar| {
                        let label = format!("불투명도 {}%", (self.note_opacity() * 100.).round());
                        bar.child(ui::separator()).child(
                            ui::button("note-opacity", label)
                                .on_click(cx.listener(|this, _, _, cx| this.next_note_opacity(cx))),
                        )
                    },
                )
                .when(self.annotation.selected.is_some(), |bar| {
                    bar.child(tool!(
                        "delete-mark",
                        "삭제",
                        this,
                        _w,
                        cx,
                        this.delete_mark(cx)
                    ))
                })
                .child(ui::status(self.status.clone()))
                .child(tool!(
                    "save-as",
                    "다른 이름 저장",
                    this,
                    window,
                    cx,
                    this.save_as(&SaveAs, window, cx)
                ))
        } else if self.organizing {
            toolbar
                .child(ui::separator())
                .child(tool!(
                    "rotate-left",
                    "↺",
                    this,
                    _w,
                    cx,
                    this.change(cx, |p| p.rotate(3))
                ))
                .child(tool!(
                    "rotate-right",
                    "↻",
                    this,
                    _w,
                    cx,
                    this.change(cx, |p| p.rotate(1))
                ))
                .child(tool!(
                    "backward",
                    "‹ 앞으로",
                    this,
                    _w,
                    cx,
                    this.change(cx, |p| p.nudge(false))
                ))
                .child(tool!(
                    "forward",
                    "뒤로 ›",
                    this,
                    _w,
                    cx,
                    this.change(cx, |p| p.nudge(true))
                ))
                .child(tool!("delete", "삭제", this, _w, cx, this.delete(cx)))
                .child(ui::separator())
                .child(tool!(
                    "add",
                    "PDF 추가",
                    this,
                    window,
                    cx,
                    this.add_files(window, cx)
                ))
                .child(tool!(
                    "extract",
                    "추출",
                    this,
                    window,
                    cx,
                    this.extract(window, cx)
                ))
                .child(tool!(
                    "save-as",
                    "다른 이름 저장",
                    this,
                    window,
                    cx,
                    this.save_as(&SaveAs, window, cx)
                ))
                .child(ui::status(self.status.clone()))
                .child(ui::caption(format!(
                    "{}개 선택 · {}쪽",
                    self.pages.selected.len(),
                    self.pages.list.len()
                )))
        } else {
            let page = if self.pages.list.is_empty() {
                String::new()
            } else {
                format!("{} / {}쪽", self.current_page() + 1, self.pages.list.len())
            };
            toolbar
                .child(ui::status(self.status.clone()))
                // 키보드가 없으면 Ctrl+C를 못 누르므로, 고른 글이 있으면 복사 단추를 둔다.
                .when(touching && self.has_selection(), |bar| {
                    bar.child(tool!("copy", "복사", this, _w, cx, this.copy_selection(cx)))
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
                }))
        };

        let root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(ui::CANVAS))
            .text_color(rgb(ui::TEXT))
            .key_context("Pdf")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::print));
        let root = actions!(root,
            ZoomIn => |this, _w, cx| this.zoom_step(true, cx);
            ZoomOut => |this, _w, cx| this.zoom_step(false, cx);
            ActualSize => |this, _w, cx| this.set_zoom(1., cx);
            FitWidth => |this, _w, cx| this.fit_width(cx);
            PreviousPage => |this, _w, cx| {
                this.go_to(this.current_page().saturating_sub(1), cx)
            };
            NextPage => |this, _w, cx| this.go_to(this.current_page() + 1, cx);
            FirstPage => |this, _w, cx| this.go_to(0, cx);
            LastPage => |this, _w, cx| this.go_to(usize::MAX, cx);
            Organize => |this, _w, cx| this.toggle_organize(cx);
            SelectAll => |this, _w, cx| if this.organizing {
                this.change(cx, Pages::select_all)
            } else if !this.annotating {
                this.select_all_text(cx)
            };
            Copy => |this, _w, cx| if !this.organizing && !this.annotating {
                this.copy_selection(cx)
            };
            Delete => |this, _w, cx| if this.annotating {
                this.delete_mark(cx)
            } else {
                this.delete(cx)
            };
            Annotate => |this, _w, cx| this.toggle_annotate(cx);
            Escape => |this, _w, cx| this.escape(cx);
            RotateRight => |this, _w, cx| this.change(cx, |p| p.rotate(1));
            RotateLeft => |this, _w, cx| this.change(cx, |p| p.rotate(3));
            MoveBackward => |this, _w, cx| this.change(cx, |p| p.nudge(false));
            MoveForward => |this, _w, cx| this.change(cx, |p| p.nudge(true));
            AddFiles => |this, window, cx| this.add_files(window, cx);
            Extract => |this, window, cx| this.extract(window, cx);
            Undo => |this, _w, cx| this.history(false, cx);
            Redo => |this, _w, cx| this.history(true, cx);
        );

        // 메모지는 쪽 위의 그 자리에서 바로 쓴다.
        let note_editor = self
            .note_editor()
            .zip(self.annotation.editing.as_ref())
            .map(|(place, editing)| {
                div()
                    .absolute()
                    .left(place.origin.x)
                    .top(place.origin.y)
                    .w(place.size.width)
                    .min_h(place.size.height)
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(0xffed8c))
                    .border_1()
                    .border_color(rgb(0xd9b740))
                    .shadow_md()
                    .text_sm()
                    .text_color(rgb(0x262626))
                    // 메모지 안을 눌러도 쪽 위의 클릭(붙이기)으로 넘어가지 않게 한다.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(editing.input.clone())
                    .child(ui::caption("Enter 붙이기 · Shift+Enter 줄바꿈 · Esc 취소"))
            });

        // 주석의 글을 입력하는 줄. 메모지는 위에서 따로 쓴다.
        let editing = self
            .annotation
            .editing
            .as_ref()
            .filter(|editing| editing.note().is_none())
            .map(|editing| {
                div()
                    .flex()
                    .flex_none()
                    .items_start()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .bg(rgb(ui::SURFACE))
                    .border_b_1()
                    .border_color(rgb(ui::LINE))
                    .text_sm()
                    .child(editing.input.clone())
                    .child(ui::caption("Shift+Enter 줄바꿈"))
                    .child(ui::button("text-cancel", "취소").on_click(cx.listener(
                        |this, _, _, cx| {
                            this.annotation.editing = None;
                            cx.notify();
                        },
                    )))
                    .child(
                        ui::button("text-confirm", "확인")
                            .on_click(cx.listener(|this, _, _, cx| this.commit_text(cx))),
                    )
            });

        let picking = self.annotation.picking.as_ref().and_then(|picking| {
            let FieldKind::Choice { options } = &picking.widget.kind else {
                return None;
            };
            let buttons = options.iter().enumerate().map(|(index, (value, label))| {
                let (value, source) = (value.clone(), picking.source);
                let widget = picking.widget.clone();
                div()
                    .id(("option", index))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(ui::CANVAS)))
                    .child(label.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_field(source, &widget, value.clone());
                        this.annotation.picking = None;
                        cx.notify();
                    }))
            });
            Some(
                div()
                    .id("options")
                    .flex()
                    .flex_none()
                    .flex_wrap()
                    .gap_1()
                    .max_h(px(120.))
                    .overflow_y_scroll()
                    .px_3()
                    .py_2()
                    .bg(rgb(ui::SURFACE))
                    .border_b_1()
                    .border_color(rgb(ui::LINE))
                    .text_sm()
                    .children(buttons),
            )
        });

        let name = format!("{}{modified}", crate::file_name(&self.path));
        root.child(ui::title_bar(window, name, file_actions))
            .child(toolbar)
            .children(editing)
            .children(picking)
            .child(
                div()
                    .id("pdf-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    // 스크롤하면 쪽 번호를 갱신한다.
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
                            .relative()
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                            .when_some(
                                self.reading
                                    .cursor
                                    .filter(|_| !self.organizing && !self.annotating),
                                |content, cursor| content.cursor(cursor),
                            )
                            .child(
                                canvas(
                                    |_, _, _| (),
                                    move |bounds, _, window, cx| {
                                        zoom_with_wheel(&entity, window);
                                        select_with_long_press(&entity, window);
                                        draw_with_touch(&entity, window);
                                        entity.update(cx, |view, cx| view.paint(bounds, window, cx))
                                    },
                                )
                                .size_full(),
                            )
                            .children(note_editor),
                    ),
            )
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
    }
}

/// 주석의 펜과 서명은 손가락으로 끌어도 스크롤하지 않고 그린다.
fn draw_with_touch(entity: &gpui::Entity<PdfView>, window: &mut Window) {
    let entity = entity.clone();
    let area = window.content_mask().bounds;
    window.on_mouse_event(move |event: &TouchDragEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        match event.phase {
            TouchPhase::Started if area.contains(&event.start_position) => {
                let drawing = entity.read(cx).annotating
                    && matches!(entity.read(cx).annotation.tool, Tool::Pen | Tool::Sign);
                if drawing {
                    // 가져가야 이어지는 끌기가 스크롤이 되지 않는다.
                    window.prevent_default();
                    let press = MouseDownEvent {
                        button: MouseButton::Left,
                        position: event.start_position,
                        modifiers: gpui::Modifiers::default(),
                        click_count: 1,
                        first_mouse: false,
                    };
                    entity.update(cx, |view, cx| {
                        view.annotate_down(&press, window, cx);
                        view.annotate_move(event.position, cx);
                    });
                }
            }
            TouchPhase::Moved => entity.update(cx, |view, cx| {
                if matches!(view.annotation.draft, Some(annotate::Draft::Stroke { .. })) {
                    view.annotate_move(event.position, cx);
                }
            }),
            TouchPhase::Ended | TouchPhase::Cancelled => entity.update(cx, |view, cx| {
                if matches!(view.annotation.draft, Some(annotate::Draft::Stroke { .. })) {
                    view.annotate_up(cx);
                }
            }),
            TouchPhase::Started => {}
        }
    });
}

/// 길게 누르면 그 자리의 낱말을 고르고, 누른 채 끌면 선택을 넓힌다.
fn select_with_long_press(entity: &gpui::Entity<PdfView>, window: &mut Window) {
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
                entity.update(cx, |view, cx| view.touch_extend(event.position, cx));
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                entity.update(cx, |view, _| view.touch_selecting = false);
            }
            TouchPhase::Started => {}
        }
    });
}

/// Ctrl+휠은 스크롤 대신 확대와 축소를 한다.
fn zoom_with_wheel(entity: &gpui::Entity<PdfView>, window: &mut Window) {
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
