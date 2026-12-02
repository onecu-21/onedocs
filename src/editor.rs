//! 편집기 뷰: 파일 열기·저장, 키보드, 마우스, 클립보드, IME 입력과 화면 그리기.

use std::{
    collections::HashSet,
    ops::Range,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
};

use futures::channel::oneshot;
use gpui::{
    App, BorderStyle, Bounds, ClipboardItem, ContentMask, Context, Corners, CursorStyle,
    ElementInputHandler, EntityInputHandler, FocusHandle, Focusable, FontWeight, KeyBinding,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point,
    PromptLevel, ScrollHandle, ShapedLine, SharedString, TextAlign, UTF16Selection, Window,
    actions, anchored, canvas, deferred, div, fill, point, prelude::*, px, quad, rgb, rgba, size,
};

use crate::{
    document::{CharFormat, Document, Link},
    docx::{self, Loaded},
    files,
    layout::{Layout, Row},
    model::{Align, LINE_BREAK},
    print, ui,
};

/// 스크롤 영역에서 첫 페이지 위의 여백.
const VIEW_PADDING: f32 = 24.0;
const READ_ONLY: &str = "표 칸을 넘는 삭제, 구역 나누기, 일부 개체 블록은 아직 편집할 수 없습니다";

actions!(
    editor,
    [
        Open,
        Save,
        SaveAs,
        Print,
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Newline,
        LineBreak,
        Tab,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        Home,
        End,
        DocumentStart,
        DocumentEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectHome,
        SelectEnd,
        SelectDocumentStart,
        SelectDocumentEnd,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Bold,
        Italic,
        Underline,
        Strikethrough,
        Larger,
        Smaller,
        AlignLeft,
        AlignCenter,
        AlignRight,
    ]
);

pub fn bind_keys(cx: &mut App) {
    macro_rules! bind {
        ($($key:literal => $action:ident),* $(,)?) => {
            cx.bind_keys([$(KeyBinding::new($key, $action, Some("Editor"))),*])
        };
    }
    bind!(
        "ctrl-o" => Open,
        "ctrl-s" => Save,
        "ctrl-p" => Print,
        "ctrl-shift-s" => SaveAs,
        "backspace" => Backspace,
        "shift-backspace" => Backspace,
        "delete" => Delete,
        "ctrl-backspace" => DeleteWordLeft,
        "ctrl-delete" => DeleteWordRight,
        "enter" => Newline,
        "shift-enter" => LineBreak,
        "tab" => Tab,
        "left" => Left,
        "right" => Right,
        "up" => Up,
        "down" => Down,
        "ctrl-left" => WordLeft,
        "ctrl-right" => WordRight,
        "home" => Home,
        "end" => End,
        "ctrl-home" => DocumentStart,
        "ctrl-end" => DocumentEnd,
        "shift-left" => SelectLeft,
        "shift-right" => SelectRight,
        "shift-up" => SelectUp,
        "shift-down" => SelectDown,
        "ctrl-shift-left" => SelectWordLeft,
        "ctrl-shift-right" => SelectWordRight,
        "shift-home" => SelectHome,
        "shift-end" => SelectEnd,
        "ctrl-shift-home" => SelectDocumentStart,
        "ctrl-shift-end" => SelectDocumentEnd,
        "ctrl-a" => SelectAll,
        "ctrl-c" => Copy,
        "ctrl-x" => Cut,
        "ctrl-v" => Paste,
        "ctrl-z" => Undo,
        "ctrl-y" => Redo,
        "ctrl-shift-z" => Redo,
        "ctrl-b" => Bold,
        "ctrl-i" => Italic,
        "ctrl-u" => Underline,
        "ctrl-shift-x" => Strikethrough,
        "ctrl-]" => Larger,
        "ctrl-[" => Smaller,
        "ctrl-l" => AlignLeft,
        "ctrl-e" => AlignCenter,
        "ctrl-r" => AlignRight,
    );
}

/// 크게, 작게에서 거치는 포인트 크기.
const SIZES: [f32; 17] = [
    8., 9., 10., 10.5, 11., 12., 14., 16., 18., 20., 22., 24., 28., 32., 36., 48., 72.,
];
const COLORS: [u32; 7] = [
    0x202020, 0x6b7280, 0xdc2626, 0xea580c, 0x16a34a, 0x2563eb, 0x7c3aed,
];

/// 서식 명령.
#[derive(Clone, Copy)]
enum Style {
    Bold,
    Italic,
    Underline,
    Strike,
    Highlight,
    Larger,
    Smaller,
    Color(u32),
    Align(Align),
    LineSpacing(f32),
    Indent(bool),
}

#[derive(Clone, Copy)]
enum Motion {
    Left,
    Right,
    Up,
    Down,
    WordLeft,
    WordRight,
    Home,
    End,
    DocumentStart,
    DocumentEnd,
}

pub struct Editor {
    file: Loaded,
    path: Option<PathBuf>,
    /// 원본을 덮어쓰기 전에 백업해야 하는 파일.
    needs_backup: Option<PathBuf>,
    /// 상단에 보여줄 안내나 오류.
    status: Option<SharedString>,
    /// 저장하지 않고 닫기로 확인했는지.
    discard: bool,
    title: String,
    fonts: HashSet<String>,
    focus_handle: FocusHandle,
    scroll: ScrollHandle,
    /// 문서 revision과 함께 보관하는 배치 결과.
    layout: Option<(u64, Rc<Layout>)>,
    /// 마지막으로 그린 첫 페이지의 창 좌표.
    origin: Point<Pixels>,
    /// 위아래 이동 중 유지할 가로 위치.
    goal_x: Option<Pixels>,
    /// 자동 줄바꿈 지점에서 커서를 앞 줄 끝에 둘지.
    at_row_end: bool,
    selecting: bool,
    reveal_cursor: bool,
    /// 글꼴 목록을 펼쳤는지.
    font_menu: bool,
    /// 다음에 그릴 때 화면 위로 올릴 위치.
    jump: Option<usize>,
}

impl Editor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            file: Loaded::blank(),
            path: None,
            needs_backup: None,
            status: None,
            discard: false,
            title: String::new(),
            fonts: cx.text_system().all_font_names().into_iter().collect(),
            focus_handle: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            layout: None,
            origin: Point::default(),
            goal_x: None,
            at_row_end: false,
            selecting: false,
            reveal_cursor: false,
            font_menu: false,
            jump: None,
        }
    }

    fn document(&self) -> &Document {
        &self.file.document
    }

    pub fn load_path(&mut self, path: &Path, cx: &mut Context<Self>) {
        match docx::open(path) {
            Ok(file) => {
                self.file = file;
                self.path = Some(path.to_path_buf());
                self.needs_backup = Some(path.to_path_buf());
                self.status = None;
                self.layout = None;
                self.goal_x = None;
                self.at_row_end = false;
                self.selecting = false;
                self.scroll.set_offset(Point::default());
            }
            Err(error) => self.status = Some(format!("열지 못했습니다: {error}").into()),
        }
        cx.notify();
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
        if crate::opens_in_viewer(&path) {
            return cx.defer(move |cx| crate::open_in_window(path, cx));
        }
        if !self.document().is_modified() {
            return self.load_path(&path, cx);
        }
        let answer = window.prompt(
            PromptLevel::Warning,
            "저장하지 않은 변경 사항이 있습니다",
            Some("변경 사항을 버리고 다른 파일을 열까요?"),
            &["버리고 열기", "취소"],
            cx,
        );
        cx.spawn(async move |this, cx| {
            if matches!(answer.await, Ok(0)) {
                this.update(cx, |this, cx| this.load_path(&path, cx)).ok();
            }
        })
        .detach();
    }

    fn save(&mut self, _: &Save, window: &mut Window, cx: &mut Context<Self>) {
        match self.path.clone() {
            Some(path) => self.save_to(path, cx),
            None => self.save_as(&SaveAs, window, cx),
        }
    }

    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        let directory = self
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| std::env::current_dir().ok())
            .unwrap_or_default();
        let name = self.file_name();
        let chosen = cx.prompt_for_new_path(&directory, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(mut path))) = chosen.await {
                if !path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("docx"))
                {
                    path.as_mut_os_string().push(".docx");
                }
                this.update(cx, |this, cx| this.save_to(path, cx)).ok();
            }
        })
        .detach();
    }

    fn save_to(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        // 처음 덮어쓰기 전의 원본은 .bak으로 남긴다.
        let mut backup_note = "";
        if self.needs_backup.as_ref() == Some(&path) {
            match files::backup(&path) {
                Ok(true) => backup_note = " (원본은 .bak으로 보관)",
                Ok(false) => {}
                Err(error) => {
                    self.status = Some(format!("백업하지 못해 저장을 멈췄습니다: {error}").into());
                    cx.notify();
                    return;
                }
            }
            self.needs_backup = None;
        }
        let document = &self.file.document;
        match self
            .file
            .package
            .save(document.text(), document.paragraphs(), &path)
        {
            Ok(()) => {
                self.file.document.mark_saved();
                self.status = Some(format!("저장했습니다{backup_note}").into());
                self.path = Some(path);
            }
            Err(error) => self.status = Some(format!("저장하지 못했습니다: {error}").into()),
        }
        cx.notify();
    }

    /// 미리보기가 있는 인쇄 창을 연다.
    fn print(&mut self, _: &Print, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.file_name();
        let content = self.print_content(window);
        print::open_dialog(name, content, window, cx, |this, message, cx| {
            this.status = message.map(Into::into);
            cx.notify();
        });
    }

    /// 지금 내용을 인쇄할 쪽들로 배치한다.
    fn print_content(&mut self, window: &mut Window) -> print::Content {
        // 조합 중인 글자의 밑줄은 인쇄하지 않는다.
        self.file.document.unmark();
        let layout = self.layout(window);
        print::Content::Document(Arc::new(print::page::pages(&layout)))
    }

    /// 지금 내용을 PDF 파일로 인쇄한다.
    pub fn save_pdf(
        &mut self,
        path: PathBuf,
        window: &mut Window,
    ) -> oneshot::Receiver<Result<(), String>> {
        let content = self.print_content(window);
        print::save_pdf(self.file_name(), content, path)
    }

    /// 파일을 열지 못했다면 그 이유.
    pub fn load_error(&self) -> Option<SharedString> {
        self.path.is_none().then(|| self.status.clone()).flatten()
    }

    /// 창을 닫아도 되는지. 저장하지 않은 내용이 있으면 먼저 묻는다.
    pub fn should_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.discard || !self.document().is_modified() {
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

    fn file_name(&self) -> String {
        self.path.as_deref().and_then(Path::file_name).map_or_else(
            || "제목 없는 문서.docx".into(),
            |name| name.to_string_lossy().into_owned(),
        )
    }

    fn layout(&mut self, window: &Window) -> Rc<Layout> {
        let revision = self.file.document.revision();
        match &self.layout {
            Some((cached, layout)) if *cached == revision => layout.clone(),
            _ => {
                let layout = Rc::new(Layout::new(
                    &self.file.document,
                    &self.file.sections,
                    &self.file.numbering,
                    &self.fonts,
                    window,
                ));
                self.layout = Some((revision, layout.clone()));
                layout
            }
        }
    }

    /// 편집을 시도한 뒤의 처리. `done`이 거짓이면 거절된 것이다.
    fn changed(&mut self, done: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.status = (!done).then(|| READ_ONLY.into());
        self.goal_x = None;
        self.at_row_end = false;
        self.reveal_cursor = true;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn select(&mut self, anchor: usize, head: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.file.document.select(anchor, head);
        self.reveal_cursor = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn motion(
        &mut self,
        motion: Motion,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let layout = self.layout(window);
        let document = &self.file.document;
        let selection = document.selection();
        let head = selection.head;
        let row = layout.row_for_offset(head, self.at_row_end);
        let mut goal_x = None;
        let mut at_row_end = false;

        let target = match motion {
            // 선택 영역이 있으면 좌우 이동은 그 끝으로 접는다.
            Motion::Left if !extend && !selection.is_empty() => selection.range().start,
            Motion::Right if !extend && !selection.is_empty() => selection.range().end,
            Motion::Left => document.previous_grapheme(head),
            Motion::Right => document.next_grapheme(head),
            Motion::WordLeft => document.previous_word(head),
            Motion::WordRight => document.next_word(head),
            Motion::Home => layout.rows[row].range.start,
            Motion::End => {
                at_row_end = true;
                layout.rows[row].range.end
            }
            Motion::DocumentStart => 0,
            Motion::DocumentEnd => document.text().len(),
            Motion::Up | Motion::Down => {
                let x = self.goal_x.unwrap_or(layout.rows[row].x_for_offset(head));
                goal_x = Some(x);
                let next = layout.vertical(row, matches!(motion, Motion::Down), x);
                match next {
                    Some(next) => {
                        let next = &layout.rows[next];
                        let offset = next.offset_for_x(x);
                        at_row_end = next.soft_wrapped && offset == next.range.end;
                        offset
                    }
                    None if matches!(motion, Motion::Up) => 0,
                    None => document.text().len(),
                }
            }
        };

        let anchor = if extend { selection.anchor } else { target };
        self.select(anchor, target, window, cx);
        self.goal_x = goal_x;
        self.at_row_end = at_row_end;
    }

    /// 선택 영역이 있으면 지우고, 없으면 커서에서 `to`까지 지운다.
    fn delete_to(
        &mut self,
        to: fn(&Document, usize) -> usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let selection = self.document().selection();
        let mut range = selection.range();
        if selection.is_empty() {
            let other = to(self.document(), selection.head);
            range = other.min(selection.head)..other.max(selection.head);
        }
        if !range.is_empty() {
            let done = self.file.document.replace(range, "");
            self.changed(done, window, cx);
        }
    }

    fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.document().selection().range();
        let done = self.file.document.replace(range, text);
        self.changed(done, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        let end = self.document().text().len();
        self.select(0, end, window, cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.document().selected_text();
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.document().selection();
        if !selection.is_empty() {
            let text = self.document().selected_text();
            let done = self.file.document.replace(selection.range(), "");
            if done {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
            self.changed(done, window, cx);
        }
    }

    fn paste_clipboard(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.insert(&text, window, cx);
        }
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        self.file.document.undo();
        self.changed(true, window, cx);
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        self.file.document.redo();
        self.changed(true, window, cx);
    }

    fn style(&mut self, style: Style, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.document().char_state();
        let points = state.size * 72. / 96.;
        let format = match style {
            Style::Bold => CharFormat::Bold(!state.bold),
            Style::Italic => CharFormat::Italic(!state.italic),
            Style::Underline => CharFormat::Underline(!state.underline),
            Style::Strike => CharFormat::Strike(!state.strike),
            Style::Highlight => CharFormat::Highlight(state.background.is_none()),
            Style::Larger => CharFormat::Size(
                SIZES
                    .into_iter()
                    .find(|&size| size > points + 0.1)
                    .unwrap_or(points),
            ),
            Style::Smaller => CharFormat::Size(
                SIZES
                    .into_iter()
                    .rev()
                    .find(|&size| size < points - 0.1)
                    .unwrap_or(points),
            ),
            Style::Color(color) => CharFormat::Color(color),
            Style::LineSpacing(factor) => {
                let done = self.file.document.apply_line_spacing(factor);
                return self.changed(done, window, cx);
            }
            Style::Indent(deeper) => {
                let done = self.file.document.apply_indent(deeper);
                return self.changed(done, window, cx);
            }
            Style::Align(align) => {
                let done = self.file.document.apply_alignment(align);
                return self.changed(done, window, cx);
            }
        };
        let done = self.file.document.apply_char(format);
        self.changed(done, window, cx);
    }

    /// 상단 바의 파일 동작.
    fn file_actions(&self, cx: &mut Context<Self>) -> Vec<gpui::Stateful<gpui::Div>> {
        macro_rules! file {
            ($id:literal, $label:literal, $method:ident, $action:ident) => {
                ui::button($id, $label)
                    .on_click(cx.listener(|this, _, window, cx| this.$method(&$action, window, cx)))
            };
        }
        let mut actions = vec![
            file!("open", "열기", open, Open),
            file!("save", "저장", save, Save),
            file!("print", "인쇄", print, Print),
        ];
        // 터치 키보드를 보이거나 숨긴다. 마지막 입력이 터치일 때만 둔다.
        if crate::touch::active() {
            actions.push(ui::keyboard_button());
        }
        actions
    }

    /// 고른 글꼴을 적용한다.
    fn set_font(&mut self, name: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.font_menu = false;
        let done = self
            .file
            .document
            .apply_char(CharFormat::Font(name.as_ref().into()));
        self.changed(done, window, cx);
    }

    /// 설치된 글꼴을 고르는 단추와 목록.
    fn font_picker(&self, current: SharedString, cx: &mut Context<Self>) -> gpui::Div {
        let trigger = ui::button(
            "font",
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .child(div().min_w_0().truncate().child(current))
                .child(div().text_color(rgb(ui::MUTED)).child("▾")),
        )
        .w(px(168.))
        .border_1()
        .border_color(rgb(ui::LINE))
        .on_click(cx.listener(|this, _, _, cx| {
            this.font_menu = !this.font_menu;
            cx.notify();
        }));
        let menu = self.font_menu.then(|| {
            // 이름이 @로 시작하는 것은 세로쓰기용 글꼴이다.
            let mut names: Vec<&String> = self
                .fonts
                .iter()
                .filter(|name| !name.starts_with(['@', '.']))
                .collect();
            names.sort_by_key(|name| name.to_lowercase());
            let items = names.into_iter().enumerate().map(|(index, name)| {
                let name = SharedString::from(name.clone());
                div()
                    .id(("font", index))
                    .flex_none()
                    .px_3()
                    .py_1()
                    .truncate()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(ui::CANVAS)))
                    .child(name.clone())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.set_font(name.clone(), window, cx)
                    }))
            });
            deferred(
                anchored().snap_to_window().child(
                    div()
                        .id("font-menu")
                        .occlude()
                        .flex()
                        .flex_col()
                        .w(px(240.))
                        .max_h(px(360.))
                        .overflow_y_scroll()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(ui::LINE))
                        .bg(rgb(ui::SURFACE))
                        .shadow_lg()
                        .text_sm()
                        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                            this.font_menu = false;
                            cx.notify();
                        }))
                        .children(items),
                ),
            )
        });
        div().flex().flex_col().child(trigger).children(menu)
    }

    /// 묶음으로 나눈 서식 도구 모음.
    fn ribbon(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let state = self.document().char_state();
        let align = self.document().alignment();
        let spacing = self.document().line_spacing();
        let font = SharedString::from(state.font.as_deref().unwrap_or("Malgun Gothic").to_string());
        let font_picker = self.font_picker(font, cx);
        macro_rules! command {
            ($id:literal, $label:literal, $method:ident, $action:ident) => {
                ui::button($id, $label)
                    .on_click(cx.listener(|this, _, window, cx| this.$method(&$action, window, cx)))
            };
        }
        let undo = command!("undo", "↶ 실행 취소", undo, Undo);
        let redo = command!("redo", "↷ 다시 실행", redo, Redo);
        let paste = command!("paste", "붙여넣기", paste_clipboard, Paste);
        let cut = command!("cut", "잘라내기", cut, Cut);
        let copy = command!("copy", "복사", copy, Copy);
        let tool = |button: gpui::Stateful<gpui::Div>, style: Style| {
            button.on_click(cx.listener(move |this, _, window, cx| this.style(style, window, cx)))
        };
        // 반 포인트 단위까지 표시한다.
        let points = (state.size * 72. / 96. * 2.).round() / 2.;
        let letter = |text: &'static str| div().child(text);

        let size = [
            tool(ui::button("smaller", "−"), Style::Smaller).into_any_element(),
            div()
                .flex_none()
                .w(px(32.))
                .flex()
                .justify_center()
                .child(format!("{points}"))
                .into_any_element(),
            tool(ui::button("larger", "+"), Style::Larger).into_any_element(),
        ];
        let letters = [
            tool(
                ui::toggle(
                    "bold",
                    letter("B").font_weight(FontWeight::BOLD),
                    state.bold,
                ),
                Style::Bold,
            ),
            tool(
                ui::toggle("italic", letter("I").italic(), state.italic),
                Style::Italic,
            ),
            tool(
                ui::toggle("underline", letter("U").underline(), state.underline),
                Style::Underline,
            ),
            tool(
                ui::toggle("strike", letter("S").line_through(), state.strike),
                Style::Strike,
            ),
            tool(
                ui::toggle(
                    "highlight",
                    letter("가").px_0p5().bg(rgb(0xfef08a)),
                    state.background.is_some(),
                ),
                Style::Highlight,
            ),
        ];
        let colors = COLORS.into_iter().enumerate().map(|(index, color)| {
            // 고른 색은 둘레의 고리로 표시한다.
            let swatch = div()
                .id(("color", index))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(22.))
                .rounded_full()
                .border_1()
                .border_color(rgb(if state.color == color {
                    ui::ACCENT
                } else {
                    ui::SURFACE
                }))
                .cursor_pointer()
                .child(div().size(px(12.)).rounded_full().bg(rgb(color)));
            tool(swatch, Style::Color(color))
        });
        let alignments = [
            ("align-left", Align::Left),
            ("align-center", Align::Center),
            ("align-right", Align::Right),
        ]
        .map(|(id, value)| {
            tool(
                ui::toggle(id, align_icon(value), align == value),
                Style::Align(value),
            )
        });
        let indents = [
            tool(ui::button("outdent", "← 내어쓰기"), Style::Indent(false)),
            tool(ui::button("indent", "들여쓰기 →"), Style::Indent(true)),
        ];
        let spacings = [
            ("spacing-1", "1.0", 1.),
            ("spacing-115", "1.15", 1.15),
            ("spacing-15", "1.5", 1.5),
            ("spacing-2", "2.0", 2.),
        ]
        .map(|(id, label, factor)| {
            let active = spacing.is_some_and(|s| (s - factor).abs() < 0.01);
            tool(ui::toggle(id, label, active), Style::LineSpacing(factor))
        });

        ui::ribbon()
            .child(ui::group(
                "기록",
                ui::row().child(undo),
                ui::row().child(redo),
            ))
            .child(ui::group(
                "클립보드",
                ui::row().child(paste),
                ui::row().child(cut).child(copy),
            ))
            .child(ui::group(
                "글꼴",
                ui::row()
                    .child(font_picker)
                    .child(ui::separator())
                    .children(size),
                ui::row()
                    .children(letters)
                    .child(ui::separator())
                    .children(colors),
            ))
            .child(ui::group(
                "단락",
                ui::row()
                    .children(alignments)
                    .child(ui::separator())
                    .children(indents),
                ui::row().child(ui::caption("줄 간격")).children(spacings),
            ))
    }

    /// 창 좌표에 해당하는 문서 위치와, 그 위치가 줄 끝인지 여부.
    fn hit_test(&mut self, position: Point<Pixels>, window: &Window) -> (usize, bool) {
        let layout = self.layout(window);
        let local = position - self.origin;
        let row = &layout.rows[layout.row_for_point(local)];
        let offset = row.offset_for_x(local.x);
        (offset, row.soft_wrapped && offset == row.range.end)
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        let (offset, at_row_end) = self.hit_test(event.position, window);
        let link = self.link_under(event.position, offset, window);
        // Word처럼 Ctrl+클릭으로 링크를 따라간다.
        if event.modifiers.control
            && let Some(link) = link
        {
            return self.follow(link, window, cx);
        }
        let (anchor, head) = match event.click_count {
            1 if event.modifiers.shift => (self.document().selection().anchor, offset),
            1 => (offset, offset),
            2 => {
                let word = self.document().word_at(offset);
                (word.start, word.end)
            }
            _ => {
                let paragraph = self.document().paragraph_at(offset);
                (paragraph.start, paragraph.end)
            }
        };
        self.selecting = event.click_count == 1;
        self.select(anchor, head, window, cx);
        self.goal_x = None;
        self.at_row_end = at_row_end;
        self.status = link.map(|_| "Ctrl+클릭하면 링크로 이동합니다".into());
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        let (offset, at_row_end) = self.hit_test(event.position, window);
        let selection = self.document().selection();
        if offset != selection.head {
            self.select(selection.anchor, offset, window, cx);
            self.at_row_end = at_row_end;
        }
    }

    fn mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.selecting = false;
    }

    /// 마우스 바로 아래 글자의 링크. `caret`은 가장 가까운 글자 사이 위치다.
    fn link_under(
        &mut self,
        position: Point<Pixels>,
        caret: usize,
        window: &Window,
    ) -> Option<Link> {
        let layout = self.layout(window);
        let local = position - self.origin;
        let row = &layout.rows[layout.row_for_point(local)];
        // 글자의 오른쪽 절반을 누르면 가장 가까운 위치는 그 글자 뒤다.
        let at = if row.x_for_offset(caret) > local.x && caret > row.range.start {
            self.document().previous_grapheme(caret)
        } else {
            caret
        };
        let on_text = local.y >= row.origin.y
            && local.y < row.origin.y + row.height
            && local.x >= row.origin.x
            && local.x <= row.x_for_offset(row.range.end);
        on_text.then(|| self.document().link_at(at)).flatten()
    }

    fn follow(&mut self, link: Link, window: &mut Window, cx: &mut Context<Self>) {
        let url = match link {
            Link::Anchor(name) => match self.document().bookmark(&name) {
                Some(target) => {
                    self.select(target, target, window, cx);
                    self.status = None;
                    // 커서를 겨우 보이게 하는 대신, 대상을 화면 위에 놓는다.
                    self.reveal_cursor = false;
                    self.jump = Some(target);
                    return;
                }
                None => {
                    self.status = Some(format!("책갈피를 찾지 못했습니다: {name}").into());
                    return cx.notify();
                }
            },
            Link::Relation(id) => self.file.links.get(&id).cloned(),
            Link::Url(url) => Some(url),
        };
        match url {
            Some(url) if crate::is_web_link(&url) => cx.open_url(&url),
            Some(url) => self.status = Some(format!("열지 않는 주소입니다: {url}").into()),
            None => self.status = Some("링크 주소를 찾지 못했습니다".into()),
        }
        cx.notify();
    }

    /// 커서가 화면 밖이면 보이도록 스크롤한다.
    fn scroll_to_cursor(&mut self, layout: &Layout) {
        let view = self.scroll.bounds().size.height;
        if view <= px(0.) {
            return;
        }
        let head = self.document().selection().head;
        let row = &layout.rows[layout.row_for_offset(head, self.at_row_end)];
        let top = row.origin.y + px(VIEW_PADDING);
        let bottom = top + row.height;
        let mut offset = self.scroll.offset();
        if top < -offset.y {
            offset.y = -(top - px(VIEW_PADDING));
        } else if bottom > -offset.y + view {
            offset.y = view - bottom - px(VIEW_PADDING);
        }
        self.scroll.set_offset(offset);
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.origin = bounds.origin;
        window.handle_input(
            &self.focus_handle,
            ElementInputHandler::new(bounds, cx.entity()),
            cx,
        );

        let layout = self.layout(window);
        let visible = window.content_mask().bounds;
        let place = |area: Bounds<Pixels>| Bounds::new(bounds.origin + area.origin, area.size);

        for &page in &layout.pages {
            let sheet = place(page);
            if sheet.intersects(&visible) {
                window.paint_quad(quad(
                    sheet.dilate(px(1.)),
                    px(0.),
                    rgb(ui::SURFACE),
                    px(1.),
                    rgb(ui::LINE),
                    BorderStyle::default(),
                ));
            }
        }
        for rect in &layout.rects {
            let area = place(rect.bounds);
            if area.intersects(&visible) {
                window.paint_quad(fill(area, rgb(rect.color)));
            }
        }
        let shown = |row: &Row| {
            let top = bounds.origin.y + row.origin.y;
            top + row.height >= visible.top() && top <= visible.bottom()
        };
        for row in layout.margin_rows.iter().filter(|row| shown(row)) {
            paint_row(row, bounds.origin, window, cx);
        }

        let selection = self.document().selection();
        let selected = selection.range();
        let focused = self.focus_handle.is_focused(window);
        let cursor_row = layout.row_for_offset(selection.head, self.at_row_end);

        for (index, row) in layout.rows.iter().enumerate() {
            if !shown(row) {
                continue;
            }
            paint_row(row, bounds.origin, window, cx);
            let origin = bounds.origin + row.origin;

            if !selected.is_empty()
                && selected.start <= row.range.end
                && selected.end >= row.range.start
            {
                let left = row.x_for_offset(selected.start);
                let mut right = row.x_for_offset(selected.end);
                // 선택에 포함된 줄바꿈 문자는 짧은 띠로 표시한다.
                if !row.soft_wrapped && selected.end > row.range.end {
                    right += px(6.);
                }
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left() + left, origin.y),
                        size(right - left, row.height),
                    ),
                    rgba(0x3b82f650),
                ));
            }

            if focused && selected.is_empty() && index == cursor_row {
                window.paint_quad(fill(
                    Bounds::new(
                        point(bounds.left() + row.x_for_offset(selection.head), origin.y),
                        size(px(2.), row.height),
                    ),
                    rgb(ui::ACCENT),
                ));
            }
        }
    }
}

/// 정렬 방향을 보여 주는 세 줄 모양.
fn align_icon(align: Align) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(3.))
        .w(px(14.))
        .map(|icon| match align {
            Align::Left => icon.items_start(),
            Align::Center => icon.items_center(),
            Align::Right => icon.items_end(),
        })
        .children([14., 8., 11.].map(|width| div().h(px(1.5)).w(px(width)).bg(rgb(ui::TEXT))))
}

/// 줄 하나의 배경, 테두리, 글자, 개체를 그린다.
fn paint_row(row: &Row, base: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let origin = base + row.origin;
    let band = |left: Pixels, top: Pixels, width: Pixels, height: Pixels| {
        Bounds::new(point(base.x + left, top), size(width, height))
    };
    if let Some((color, left, width)) = row.background {
        window.paint_quad(fill(band(left, origin.y, width, row.height), rgb(color)));
    }
    for (border, top) in [
        (row.border_top, origin.y),
        (row.border_bottom, origin.y + row.height),
    ] {
        if let Some((color, left, width)) = border {
            window.paint_quad(fill(band(left, top, width, px(1.)), rgb(color)));
        }
    }

    if let Some((line, x)) = &row.label {
        // 번호는 개체 때문에 늘어난 높이만큼 내려 글자와 맞춘다.
        let y = origin.y + row.height - row.text_height;
        paint_text(line, point(base.x + *x, y), row.text_height, window, cx);
    }
    for segment in &row.segments {
        let at = point(origin.x + segment.x, origin.y + segment.rise);
        let Some((object, height)) = &segment.object else {
            paint_text(&segment.line, at, row.text_height, window, cx);
            continue;
        };
        let area = Bounds::new(at, size(segment.width, *height));
        match &object.image {
            Some(image) => {
                if let Err(error) =
                    window.paint_image(area, area, Corners::default(), image.clone(), 0, false)
                {
                    eprintln!("그림을 그리지 못했습니다: {error}");
                }
            }
            None => {
                window.paint_quad(quad(
                    area,
                    px(2.),
                    rgb(object.fill),
                    px(1.),
                    rgb(object.stroke),
                    BorderStyle::default(),
                ));
                // 설명은 상자 가운데에 놓고 넘치는 부분은 자른다.
                let x = ((area.size.width - segment.line.width) / 2.).max(px(6.));
                window.with_content_mask(Some(ContentMask { bounds: area }), |window| {
                    paint_text(&segment.line, point(at.x + x, at.y), *height, window, cx);
                });
            }
        }
    }
}

fn paint_text(
    line: &ShapedLine,
    at: Point<Pixels>,
    height: Pixels,
    window: &mut Window,
    cx: &mut App,
) {
    let result = line
        .paint_background(at, height, TextAlign::Left, None, window, cx)
        .and_then(|()| line.paint(at, height, TextAlign::Left, None, window, cx));
    if let Err(error) = result {
        eprintln!("글자를 그리지 못했습니다: {error}");
    }
}

impl Focusable for Editor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for Editor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.document().range_from_utf16(&range);
        adjusted.replace(self.document().range_to_utf16(&range));
        Some(self.document().text()[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.document().selection();
        Some(UTF16Selection {
            range: self.document().range_to_utf16(&selection.range()),
            reversed: selection.head < selection.anchor,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = self.document().range_from_utf16(&range);
        self.select(range.start, range.end, window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(
            self.document()
                .offset_to_utf16(self.document().text().len()),
        )
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.document()
            .marked()
            .map(|range| self.document().range_to_utf16(&range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.file.document.unmark();
        self.changed(true, window, cx);
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.document().range_from_utf16(&range));
        let done = self.file.document.type_text(range, text);
        self.changed(done, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range.map(|range| self.document().range_from_utf16(&range));
        let done = self.file.document.compose(range, text, selected);
        self.changed(done, window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        element_bounds: Bounds<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.document().range_from_utf16(&range);
        let layout = self.layout(window);
        let row = &layout.rows[layout.row_for_offset(range.start, false)];
        let left = row.x_for_offset(range.start);
        let right = row.x_for_offset(range.end);
        Some(Bounds::new(
            element_bounds.origin + point(left, row.origin.y),
            size(right - left, row.height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let (offset, _) = self.hit_test(position, window);
        Some(self.document().offset_to_utf16(offset))
    }
}

impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::touch::update(window);
        let layout = self.layout(window);
        if std::mem::take(&mut self.reveal_cursor) {
            self.scroll_to_cursor(&layout);
        }
        if let Some(target) = self.jump.take() {
            let row = &layout.rows[layout.row_for_offset(target, false)];
            let mut offset = self.scroll.offset();
            offset.y = -row.origin.y;
            self.scroll.set_offset(offset);
        }
        let entity = cx.entity();
        let name = format!(
            "{}{}",
            self.file_name(),
            if self.document().is_modified() {
                " •"
            } else {
                ""
            }
        );
        let title = format!("{name} - OneDocs");
        if self.title != title {
            window.set_window_title(&title);
            self.title = title;
        }
        let page_width = layout.width;

        macro_rules! motions {
            ($element:expr, $($action:ident => $motion:ident, $extend:literal);* $(;)?) => {
                $element$(.on_action(cx.listener(|this, _: &$action, window, cx| {
                    this.motion(Motion::$motion, $extend, window, cx)
                })))*
            };
        }
        macro_rules! deletions {
            ($element:expr, $($action:ident => $to:ident);* $(;)?) => {
                $element$(.on_action(cx.listener(|this, _: &$action, window, cx| {
                    this.delete_to(Document::$to, window, cx)
                })))*
            };
        }
        macro_rules! insertions {
            ($element:expr, $($action:ident => $text:expr);* $(;)?) => {
                $element$(.on_action(cx.listener(|this, _: &$action, window, cx| {
                    this.insert($text, window, cx)
                })))*
            };
        }

        macro_rules! styles {
            ($element:expr, $($action:ident => $style:expr);* $(;)?) => {
                $element$(.on_action(cx.listener(|this, _: &$action, window, cx| {
                    this.style($style, window, cx)
                })))*
            };
        }

        let root = div()
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(ui::CANVAS))
            .text_color(rgb(ui::TEXT))
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::print))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste_clipboard))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo));
        let mut line_break = [0; 4];
        let line_break: SharedString = LINE_BREAK.encode_utf8(&mut line_break).to_string().into();
        let root = insertions!(root, Newline => "\n"; Tab => "\t");
        let root =
            root.on_action(cx.listener(move |this, _: &LineBreak, window, cx| {
                this.insert(&line_break, window, cx)
            }));
        let root = styles!(root,
            Bold => Style::Bold;
            Italic => Style::Italic;
            Underline => Style::Underline;
            Strikethrough => Style::Strike;
            Larger => Style::Larger;
            Smaller => Style::Smaller;
            AlignLeft => Style::Align(Align::Left);
            AlignCenter => Style::Align(Align::Center);
            AlignRight => Style::Align(Align::Right);
        );
        let root = motions!(root,
            Left => Left, false; SelectLeft => Left, true;
            Right => Right, false; SelectRight => Right, true;
            Up => Up, false; SelectUp => Up, true;
            Down => Down, false; SelectDown => Down, true;
            WordLeft => WordLeft, false; SelectWordLeft => WordLeft, true;
            WordRight => WordRight, false; SelectWordRight => WordRight, true;
            Home => Home, false; SelectHome => Home, true;
            End => End, false; SelectEnd => End, true;
            DocumentStart => DocumentStart, false; SelectDocumentStart => DocumentStart, true;
            DocumentEnd => DocumentEnd, false; SelectDocumentEnd => DocumentEnd, true;
        );
        let root = deletions!(root,
            Backspace => previous_grapheme;
            Delete => next_grapheme;
            DeleteWordLeft => previous_word;
            DeleteWordRight => next_word;
        );

        root.child(ui::title_bar(window, name, self.file_actions(cx)))
            .child(self.ribbon(cx))
            .child(
                div()
                    .id("document-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_scroll()
                    .track_scroll(&self.scroll)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .min_w(px(page_width + VIEW_PADDING * 2.))
                            .py(px(VIEW_PADDING))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(page_width))
                                    .h(layout.height())
                                    .cursor(CursorStyle::IBeam)
                                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                                    .child(
                                        canvas(
                                            |_, _, _| (),
                                            move |bounds, _, window, cx| {
                                                entity.update(cx, |editor, cx| {
                                                    editor.paint(bounds, window, cx)
                                                })
                                            },
                                        )
                                        .size_full(),
                                    ),
                            ),
                    ),
            )
            .child(
                ui::status_bar()
                    .child(ui::caption(format!("{}쪽", layout.pages.len())))
                    .child(ui::status(self.status.clone())),
            )
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::mouse_up))
    }
}
