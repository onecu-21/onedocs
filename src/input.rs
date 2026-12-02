//! 짧은 글을 입력하는 칸. 한글 IME를 지원하며, 편집 규칙은 문서 모델을 그대로 쓴다.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, Focusable, KeyBinding, MouseButton, MouseDownEvent, Pixels, Point, ShapedLine,
    SharedString, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, actions, canvas, div,
    fill, font, point, prelude::*, px, rgb, rgba, size,
};

use crate::{document::Document, ui};

const LINE_HEIGHT: f32 = 20.;

actions!(
    input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        Home,
        End,
        Newline,
        Confirm,
        Cancel,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
    ]
);

pub fn bind_keys(cx: &mut App) {
    macro_rules! bind {
        ($($key:literal => $action:ident),* $(,)?) => {
            cx.bind_keys([$(KeyBinding::new($key, $action, Some("Input"))),*])
        };
    }
    bind!(
        "backspace" => Backspace,
        "delete" => Delete,
        "left" => Left,
        "right" => Right,
        "shift-left" => SelectLeft,
        "shift-right" => SelectRight,
        "home" => Home,
        "end" => End,
        "shift-enter" => Newline,
        "enter" => Confirm,
        "escape" => Cancel,
        "ctrl-a" => SelectAll,
        "ctrl-c" => Copy,
        "ctrl-x" => Cut,
        "ctrl-v" => Paste,
        "ctrl-z" => Undo,
        "ctrl-y" => Redo,
    );
}

pub enum InputEvent {
    Confirm,
    Cancel,
}

pub struct TextInput {
    document: Document,
    /// 여러 줄을 받는지.
    multiline: bool,
    focus_handle: FocusHandle,
    /// 마지막으로 그린 줄들: (문서에서의 시작 위치, 글자).
    lines: Vec<(usize, ShapedLine)>,
    origin: Point<Pixels>,
    /// 테두리와 바탕 없이 그린다 (메모지처럼 놓인 곳의 모양을 그대로 쓴다).
    bare: bool,
}

impl EventEmitter<InputEvent> for TextInput {}

impl TextInput {
    pub fn new(text: &str, multiline: bool, cx: &mut Context<Self>) -> Self {
        let mut document = Document::default();
        document.replace(0..0, text);
        Self {
            document,
            multiline,
            focus_handle: cx.focus_handle(),
            lines: Vec::new(),
            origin: Point::default(),
            bare: false,
        }
    }

    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn text(&self) -> String {
        self.document.text().to_string()
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_selection(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.document.selection().range();
        if self.multiline {
            self.document.replace(range, text);
        } else {
            self.document
                .replace(range, &text.replace(['\r', '\n'], " "));
        }
        self.changed(window, cx);
    }

    fn move_to(&mut self, head: usize, extend: bool, cx: &mut Context<Self>) {
        let anchor = if extend {
            self.document.selection().anchor
        } else {
            head
        };
        self.document.select(anchor, head);
        cx.notify();
    }

    fn step(&mut self, forward: bool, extend: bool, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let target = if !extend && !selection.is_empty() {
            if forward {
                selection.range().end
            } else {
                selection.range().start
            }
        } else if forward {
            self.document.next_grapheme(selection.head)
        } else {
            self.document.previous_grapheme(selection.head)
        };
        self.move_to(target, extend, cx);
    }

    fn erase(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document.selection();
        let mut range = selection.range();
        if range.is_empty() {
            range = if forward {
                range.start..self.document.next_grapheme(range.start)
            } else {
                self.document.previous_grapheme(range.start)..range.start
            };
        }
        self.document.replace(range, "");
        self.changed(window, cx);
    }

    /// 오프셋이 있는 줄과 줄 안의 가로 위치.
    fn locate(&self, offset: usize) -> Option<(usize, Pixels)> {
        let index = self.lines.iter().rposition(|(start, _)| *start <= offset)?;
        let (start, line) = &self.lines[index];
        Some((index, line.x_for_index(offset - start)))
    }

    fn offset_at(&self, position: Point<Pixels>) -> usize {
        let local = position - self.origin;
        let row = (f32::from(local.y) / LINE_HEIGHT).max(0.) as usize;
        self.lines
            .get(row.min(self.lines.len().saturating_sub(1)))
            .map_or(0, |(start, line)| start + line.closest_index_for_x(local.x))
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let offset = self.offset_at(event.position);
        self.move_to(offset, event.modifiers.shift, cx);
        cx.stop_propagation();
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.origin = bounds.origin;
        window.handle_input(
            &self.focus_handle,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );
        let marked = self.document.marked().unwrap_or(0..0);
        let selected = self.document.selection().range();
        let color = rgb(ui::TEXT).into();
        let mut start = 0;
        self.lines.clear();
        for text in self.document.text().split('\n') {
            let end = start + text.len();
            // 조합 중인 부분에는 밑줄을 긋는다.
            let from = marked.start.clamp(start, end) - start;
            let to = marked.end.clamp(start, end) - start;
            let runs: Vec<TextRun> = [(from, false), (to - from, true), (text.len() - to, false)]
                .into_iter()
                .filter(|(len, _)| *len > 0)
                .map(|(len, underlined)| TextRun {
                    len,
                    font: font("Malgun Gothic"),
                    color,
                    background_color: None,
                    underline: underlined.then(|| UnderlineStyle {
                        color: Some(color),
                        thickness: px(1.),
                        wavy: false,
                    }),
                    strikethrough: None,
                })
                .collect();
            let line = window.text_system().shape_line(
                SharedString::from(text.to_string()),
                px(14.),
                &runs,
                None,
            );
            self.lines.push((start, line));
            start = end + 1;
        }

        let height = px(LINE_HEIGHT);
        for (index, (start, line)) in self.lines.iter().enumerate() {
            let origin = bounds.origin + point(px(0.), height * index as f32);
            let end = start + line.text.len();
            if !selected.is_empty() && selected.start <= end && selected.end >= *start {
                let left = line.x_for_index(selected.start.clamp(*start, end) - start);
                let right = line.x_for_index(selected.end.clamp(*start, end) - start);
                window.paint_quad(fill(
                    Bounds::new(origin + point(left, px(0.)), size(right - left, height)),
                    rgba(0x3b82f650),
                ));
            }
            if let Err(error) = line.paint(origin, height, TextAlign::Left, None, window, cx) {
                eprintln!("글자를 그리지 못했습니다: {error}");
            }
        }
        if self.focus_handle.is_focused(window)
            && let Some((row, x)) = self.locate(self.document.selection().head)
        {
            window.paint_quad(fill(
                Bounds::new(
                    bounds.origin + point(x, height * row as f32),
                    size(px(1.5), height),
                ),
                rgb(ui::ACCENT),
            ));
        }
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.document.range_from_utf16(&range);
        adjusted.replace(self.document.range_to_utf16(&range));
        Some(self.document.text()[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.document.selection();
        Some(UTF16Selection {
            range: self.document.range_to_utf16(&selection.range()),
            reversed: selection.head < selection.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.document
            .marked()
            .map(|range| self.document.range_to_utf16(&range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.document.unmark();
        self.changed(window, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.document.range_from_utf16(&range));
        self.document.type_text(range, text);
        self.changed(window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.document.range_from_utf16(&range));
        self.document.compose(range, text, selected);
        self.changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.document.range_from_utf16(&range);
        let (row, x) = self.locate(range.start)?;
        Some(Bounds::new(
            bounds.origin + point(x, px(LINE_HEIGHT * row as f32)),
            size(px(1.), px(LINE_HEIGHT)),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.document.offset_to_utf16(self.offset_at(position)))
    }
}

impl Render for TextInput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.document.text().split('\n').count();
        let entity = cx.entity();
        macro_rules! actions {
            ($element:expr, $($action:ident => |$this:ident, $window:ident, $cx:ident| $body:expr);* $(;)?) => {
                $element$(.on_action(cx.listener(|$this, _: &$action, $window, $cx| $body)))*
            };
        }
        let root = div()
            .key_context("Input")
            .track_focus(&self.focus_handle)
            .flex_1()
            .min_w_0()
            .overflow_hidden()
            .when(!self.bare, |root| {
                root.px_2()
                    .py_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(ui::LINE))
                    .bg(rgb(ui::SURFACE))
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down));
        let root = actions!(root,
            Backspace => |this, window, cx| this.erase(false, window, cx);
            Delete => |this, window, cx| this.erase(true, window, cx);
            Left => |this, _w, cx| this.step(false, false, cx);
            Right => |this, _w, cx| this.step(true, false, cx);
            SelectLeft => |this, _w, cx| this.step(false, true, cx);
            SelectRight => |this, _w, cx| this.step(true, true, cx);
            Home => |this, _w, cx| {
                let start = this.document.paragraph_at(this.document.selection().head).start;
                this.move_to(start, false, cx)
            };
            End => |this, _w, cx| {
                let end = this.document.paragraph_at(this.document.selection().head).end;
                this.move_to(end, false, cx)
            };
            Newline => |this, window, cx| if this.multiline {
                this.replace_selection("\n", window, cx)
            };
            Confirm => |_this, _w, cx| cx.emit(InputEvent::Confirm);
            Cancel => |_this, _w, cx| cx.emit(InputEvent::Cancel);
            SelectAll => |this, _w, cx| {
                this.document.select(0, this.document.text().len());
                cx.notify()
            };
            Copy => |this, _w, cx| {
                let text = this.document.selected_text();
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            };
            Cut => |this, window, cx| {
                let text = this.document.selected_text();
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                    this.replace_selection("", window, cx);
                }
            };
            Paste => |this, window, cx| {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    this.replace_selection(&text, window, cx);
                }
            };
            Undo => |this, window, cx| {
                this.document.undo();
                this.changed(window, cx)
            };
            Redo => |this, window, cx| {
                this.document.redo();
                this.changed(window, cx)
            };
        );
        root.child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    entity.update(cx, |input, cx| input.paint(bounds, window, cx))
                },
            )
            .w_full()
            .h(px(LINE_HEIGHT * rows as f32)),
        )
    }
}
