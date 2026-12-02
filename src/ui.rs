//! 여러 화면에서 쓰는 색과 UI 부품. 테두리와 장식을 줄인 단색 디자인.

use gpui::{Div, SharedString, Stateful, Window, WindowControlArea, div, prelude::*, px, rgb};

/// 문서 뒤의 바탕.
pub const CANVAS: u32 = 0xf4f4f5;
pub const SURFACE: u32 = 0xffffff;
/// 얇은 구분선과 쪽 테두리.
pub const LINE: u32 = 0xe9e9ec;
pub const TEXT: u32 = 0x27272a;
pub const MUTED: u32 = 0x8e8e96;
/// 강조 단추와 커서.
pub const ACCENT: u32 = 0x18181b;
const HOVER: u32 = 0xf4f4f5;
const ACTIVE: u32 = 0xe9e9ec;

/// 로고의 파란색.
const BRAND: u32 = 0x2563eb;
/// 창을 닫는 단추에 마우스를 올렸을 때의 색.
const CLOSE_HOVER: u32 = 0xe81123;

/// 로고: 모서리가 둥근 파란 네모에 흰 가로줄 셋. 앱 아이콘(`assets/onedocs.ico`)과 같다.
pub fn logo() -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(2.5))
        .size(px(22.))
        .rounded(px(5.))
        .bg(rgb(BRAND))
        .children((0..3).map(|_| div().w(px(12.)).h(px(2.)).rounded_full().bg(rgb(SURFACE))))
}

/// 최소화, 최대화, 닫기 단추. 누르면 Windows가 처리한다.
fn window_control(id: &'static str, glyph: &'static str, area: WindowControlArea) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w(px(46.))
        .h_full()
        .occlude()
        .window_control_area(area)
        .font_family("Segoe Fluent Icons")
        .text_size(px(10.))
        .hover(move |s| {
            if area == WindowControlArea::Close {
                s.bg(rgb(CLOSE_HOVER)).text_color(rgb(SURFACE))
            } else {
                s.bg(rgb(ACTIVE))
            }
        })
        .child(glyph)
}

/// Windows 제목 표시줄을 대신하는 상단 바: 로고, 파일 동작, 문서 이름, 창 단추.
/// 빈 곳을 끌면 창이 움직인다.
pub fn title_bar(window: &Window, name: String, actions: Vec<Stateful<Div>>) -> Div {
    let maximize = if window.is_maximized() {
        "\u{e923}"
    } else {
        "\u{e922}"
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(if crate::touch::active() { 52. } else { 40. }))
        .bg(rgb(SURFACE))
        .border_b_1()
        .border_color(rgb(LINE))
        .text_sm()
        .window_control_area(WindowControlArea::Drag)
        .child(div().flex().flex_none().pl_3().pr_2().child(logo()))
        .child(
            div()
                .flex()
                .flex_none()
                .gap_0p5()
                // 끌기 영역보다 위에 있어야 클릭을 받는다.
                .occlude()
                .children(actions),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px_3()
                .truncate()
                .text_center()
                .text_color(rgb(MUTED))
                .child(name),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .h_full()
                .child(window_control(
                    "minimize",
                    "\u{e921}",
                    WindowControlArea::Min,
                ))
                .child(window_control("maximize", maximize, WindowControlArea::Max))
                .child(window_control(
                    "close",
                    "\u{e8bb}",
                    WindowControlArea::Close,
                )),
        )
}

/// 문서 편집기의 서식 도구 모음. 창이 좁으면 가로로 스크롤한다.
pub fn ribbon() -> Stateful<Div> {
    div()
        .id("ribbon")
        .flex()
        .flex_none()
        .overflow_x_scroll()
        .h(px(88.))
        .px_1()
        .bg(rgb(SURFACE))
        .border_b_1()
        .border_color(rgb(LINE))
        .text_sm()
}

/// 도구 모음의 한 줄.
pub fn row() -> Div {
    div().flex().items_center().gap_0p5().h(px(30.))
}

/// 두 줄의 도구와 아래의 이름으로 이루어진 묶음.
pub fn group(name: &'static str, first: Div, second: Div) -> Div {
    div()
        .flex()
        .flex_col()
        .flex_none()
        .justify_center()
        .px_2()
        .border_r_1()
        .border_color(rgb(LINE))
        .child(first)
        .child(second)
        .child(
            div()
                .flex()
                .justify_center()
                .text_size(px(10.))
                .text_color(rgb(MUTED))
                .child(name),
        )
}

/// 화면 아래의 상태 표시줄.
pub fn status_bar() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(26.))
        .px_2()
        .bg(rgb(SURFACE))
        .border_t_1()
        .border_color(rgb(LINE))
        .text_xs()
}

/// 화면 위쪽의 한 줄 도구 모음.
pub fn toolbar() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .h(px(if crate::touch::active() { 54. } else { 44. }))
        .px_3()
        .overflow_hidden()
        .bg(rgb(SURFACE))
        .border_b_1()
        .border_color(rgb(LINE))
        .text_sm()
}

fn base(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(crate::touch::target()))
        .min_w(px(crate::touch::target()))
        .px_2()
        .rounded_md()
        .cursor_pointer()
}

/// 테두리 없는 단추.
pub fn button(id: &'static str, label: impl IntoElement) -> Stateful<Div> {
    base(id).hover(|s| s.bg(rgb(HOVER))).child(label)
}

/// 켜짐 상태를 옅은 바탕으로 보여 주는 단추.
pub fn toggle(id: &'static str, label: impl IntoElement, active: bool) -> Stateful<Div> {
    button(id, label).when(active, |b| b.bg(rgb(ACTIVE)))
}

pub fn separator() -> Div {
    div().flex_none().w(px(1.)).h(px(16.)).mx_2().bg(rgb(LINE))
}

/// 남는 공간을 차지하며 안내를 오른쪽에 보여 준다.
pub fn status(message: Option<SharedString>) -> Div {
    div()
        .flex_1()
        .min_w_0()
        .px_3()
        .truncate()
        .text_right()
        .text_color(rgb(MUTED))
        .children(message)
}

/// 숫자나 쪽 번호 같은 보조 정보.
pub fn caption(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px_1()
        .text_color(rgb(MUTED))
        .child(text.into())
}

/// 터치 키보드를 보이거나 숨기는 단추. 마지막 입력이 터치일 때만 보여 준다.
pub fn keyboard_button() -> Stateful<Div> {
    button("keyboard", "키보드").on_click(|_, _, _| {
        if let Err(error) = crate::touch::toggle_keyboard() {
            eprintln!("{error}");
        }
    })
}
