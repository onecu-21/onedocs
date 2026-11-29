//! 여러 화면에서 쓰는 색과 UI 부품. 테두리와 장식을 줄인 단색 디자인.

use gpui::{Div, SharedString, Stateful, div, prelude::*, px, rgb};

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

/// 화면 위쪽의 한 줄 도구 모음.
pub fn toolbar() -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .h(px(44.))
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
        .h(px(28.))
        .min_w(px(28.))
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
