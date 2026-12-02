//! 읽기 모드: 글자 선택과 복사, 링크 따라가기.

use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, MouseDownEvent, Pixels, Point, Window, fill, px,
    rgba,
};

use super::{
    PdfView,
    annot::Area,
    links::{self, Target},
    text,
};

/// 이만큼 움직이면 링크 클릭이 아니라 선택으로 본다.
const DRAG_START: f32 = 4.;

/// (목록에서의 쪽 위치, 그 쪽의 글자 사이 위치)
pub type Caret = (usize, usize);

#[derive(Default)]
pub struct Reading {
    /// 선택의 (시작한 곳, 지금 끝).
    pub selection: Option<(Caret, Caret)>,
    selecting: bool,
    /// 눌렀을 때의 (원본 번호, 링크)와 마우스 위치.
    pressed: Option<((usize, Target), Point<Pixels>)>,
    /// 마우스 아래에 무엇이 있는지에 따른 커서.
    pub cursor: Option<CursorStyle>,
}

impl PdfView {
    /// 화면 위치의 (쪽 위치, 보기 좌표). 쪽 밖이면 `None`.
    fn spot(&self, position: Point<Pixels>) -> Option<(usize, (f32, f32))> {
        let index = self.page_at(position)?;
        Some((index, self.view_point(index, position)?))
    }

    pub(super) fn glyphs(&self, index: usize) -> &[text::Glyph] {
        self.pages
            .list
            .get(index)
            .and_then(|p| self.sources.get(p.source)?.text.get(p.page))
            .map_or(&[], Vec::as_slice)
    }

    /// 위치에 있는 링크와, 그 링크가 있는 원본 번호.
    fn link_at(&self, position: Point<Pixels>) -> Option<(usize, Target)> {
        let (index, at) = self.spot(position)?;
        let page = self.pages.list.get(index)?;
        let found = self.sources.get(page.source)?.links.get(page.page)?;
        Some((page.source, links::at(found, at)?.target.clone()))
    }

    pub(super) fn reading_down(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let link = self.link_at(event.position);
        self.reading.pressed = link.map(|target| (target, event.position));
        self.begin_selection(event, cx);
    }

    /// 글자 선택을 시작한다 (두 번 누르면 낱말, 세 번이면 쪽). 글자가 없는 곳이면 거짓.
    pub(super) fn begin_selection(
        &mut self,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        let spot = self.spot(event.position);
        let caret =
            spot.and_then(|(index, at)| Some((index, text::caret_at(self.glyphs(index), at)?)));
        let Some(caret) = caret else {
            self.reading.selection = None;
            cx.notify();
            return false;
        };
        if event.click_count >= 2 {
            // 두 번 누르면 낱말, 세 번 누르면 쪽 전체를 고른다.
            let glyphs = self.glyphs(caret.0);
            let range = if event.click_count == 2 {
                let at = spot.map_or((0., 0.), |s| s.1);
                // 글자의 오른쪽 절반을 눌러도 그 글자의 낱말이다.
                let hit = glyphs
                    .iter()
                    .position(|g| super::annot::contains(g.area, at))
                    .unwrap_or(caret.1);
                text::word_at(glyphs, hit)
            } else {
                0..glyphs.len()
            };
            self.reading.selection = Some(((caret.0, range.start), (caret.0, range.end)));
            self.reading.selecting = false;
        } else {
            let anchor = match self.reading.selection {
                Some((anchor, _)) if event.modifiers.shift => anchor,
                _ => caret,
            };
            self.reading.selection = Some((anchor, caret));
            self.reading.selecting = true;
        }
        cx.notify();
        true
    }

    /// 고른 글자가 있는지.
    pub(super) fn has_selection(&self) -> bool {
        self.ordered().is_some()
    }

    /// 길게 누른 자리의 낱말을 고른다. 글자가 없는 곳이면 거짓.
    pub(super) fn touch_select(
        &mut self,
        position: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        // 읽기 모드에서만 글을 고른다. 편집, 주석 모드는 각자의 터치 동작을 쓴다.
        if self.organizing || self.annotating {
            return false;
        }
        let press = MouseDownEvent {
            button: gpui::MouseButton::Left,
            position,
            modifiers: gpui::Modifiers::default(),
            // 두 번 누른 것으로 보아 낱말을 고른다.
            click_count: 2,
            first_mouse: false,
        };
        window.focus(&self.focus_handle, cx);
        self.reading.pressed = None;
        self.touch_selecting = self.begin_selection(&press, cx);
        self.touch_selecting
    }

    /// 길게 누른 채 끌면 선택을 넓힌다.
    pub(super) fn touch_extend(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.touch_selecting {
            self.extend_selection(position, cx);
        }
    }

    /// 끌어서 선택을 넓힌다.
    pub(super) fn extend_selection(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some((index, at)) = self.spot(position)
            && let Some(offset) = text::caret_at(self.glyphs(index), at)
            && let Some((_, head)) = &mut self.reading.selection
            && *head != (index, offset)
        {
            *head = (index, offset);
            cx.notify();
        }
    }

    /// 선택을 풀고 끌기를 끝낸다.
    pub(super) fn clear_selection(&mut self) {
        self.reading.selection = None;
        self.reading.selecting = false;
        self.reading.pressed = None;
    }

    /// 글자를 끌어 선택하는 중인지.
    pub(super) fn is_selecting(&self) -> bool {
        self.reading.selecting
    }

    /// 선택한 글자를 줄마다 하나씩 덮는 영역들: (목록에서의 쪽 위치, 영역).
    pub(super) fn selected_bands(&self) -> Vec<(usize, Area)> {
        let Some(((first, _), (last, _))) = self.ordered() else {
            return Vec::new();
        };
        (first..=last)
            .filter_map(|index| Some((index, self.selected_on(index)?)))
            .flat_map(|(index, range)| {
                bands(&self.glyphs(index)[range])
                    .into_iter()
                    .map(move |band| (index, band))
            })
            .collect()
    }

    pub(super) fn reading_move(
        &mut self,
        position: Point<Pixels>,
        pressed: bool,
        cx: &mut Context<Self>,
    ) {
        if pressed && self.reading.selecting {
            if let Some((_, from)) = &self.reading.pressed {
                let moved = position - *from;
                if f32::from(moved.x).hypot(f32::from(moved.y)) <= DRAG_START {
                    return;
                }
                self.reading.pressed = None;
            }
            self.extend_selection(position, cx);
            return;
        }
        // 커서 모양과 링크 주소 안내를 갱신한다.
        let link = self.link_at(position);
        let over_text = self.spot(position).is_some_and(|(index, at)| {
            self.glyphs(index)
                .iter()
                .any(|g| super::annot::contains(g.area, at))
        });
        let cursor = if link.is_some() {
            Some(CursorStyle::PointingHand)
        } else {
            over_text.then_some(CursorStyle::IBeam)
        };
        if cursor != self.reading.cursor {
            self.reading.cursor = cursor;
            self.status = match link.map(|l| l.1) {
                Some(Target::Url(url)) => Some(url.into()),
                Some(Target::Page { page, .. }) => Some(format!("{}쪽으로 이동", page + 1).into()),
                None => None,
            };
            cx.notify();
        }
    }

    pub(super) fn reading_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.reading.selecting = false;
        if let Some(((source, target), _)) = self.reading.pressed.take() {
            self.reading.selection = None;
            self.follow(source, target, window, cx);
        }
        cx.notify();
    }

    fn follow(&mut self, source: usize, target: Target, _: &mut Window, cx: &mut Context<Self>) {
        match target {
            Target::Url(url) => {
                if crate::is_web_link(&url) {
                    cx.open_url(&url);
                } else {
                    self.status = Some(format!("열지 않는 주소입니다: {url}").into());
                }
            }
            Target::Page { page, top } => {
                // 링크가 있는 원본의 쪽이 지금 목록의 어디에 있는지 찾는다.
                let found = self
                    .pages
                    .list
                    .iter()
                    .position(|p| (p.source, p.page) == (source, page));
                match found {
                    Some(index) => {
                        self.go_to(index, cx);
                        // 쪽 안의 높이를 알면 거기까지 내린다.
                        let reference = self.pages.list[index];
                        if let Some(top) = top.filter(|_| reference.turn == 0) {
                            let height = self.original_size(reference).1.max(1.);
                            if let Some(place) = self.places().get(index) {
                                let mut offset = self.scroll.offset();
                                offset.y -= place.size.height * (top / height).min(1.);
                                self.scroll.set_offset(offset);
                            }
                        }
                    }
                    None => self.status = Some("이동할 쪽이 삭제되었습니다".into()),
                }
            }
        }
    }

    /// 선택을 앞에서 뒤 순서로.
    fn ordered(&self) -> Option<(Caret, Caret)> {
        let (a, b) = self.reading.selection?;
        (a != b).then_some((a.min(b), a.max(b)))
    }

    /// 쪽에서 선택된 글자 범위.
    fn selected_on(&self, index: usize) -> Option<std::ops::Range<usize>> {
        let ((first, from), (last, to)) = self.ordered()?;
        if index < first || index > last {
            return None;
        }
        let count = self.glyphs(index).len();
        let start = if index == first { from.min(count) } else { 0 };
        let end = if index == last { to.min(count) } else { count };
        (start < end).then_some(start..end)
    }

    pub(super) fn copy_selection(&mut self, cx: &mut Context<Self>) {
        let Some(((first, _), (last, _))) = self.ordered() else {
            return;
        };
        let pages: Vec<String> = (first..=last)
            .filter_map(|index| {
                let range = self.selected_on(index)?;
                Some(text::join(&self.glyphs(index)[range]))
            })
            .collect();
        if !pages.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(pages.join("\n")));
            self.status = Some("복사했습니다".into());
            cx.notify();
        }
    }

    /// 문서 전체의 글자를 고른다.
    pub(super) fn select_all_text(&mut self, cx: &mut Context<Self>) {
        let Some(last) = self.pages.list.len().checked_sub(1) else {
            return;
        };
        self.reading.selection = Some(((0, 0), (last, self.glyphs(last).len())));
        cx.notify();
    }

    pub(super) fn paint_selection(&self, index: usize, area: Bounds<Pixels>, window: &mut Window) {
        let Some(range) = self.selected_on(index) else {
            return;
        };
        for band in bands(&self.glyphs(index)[range]) {
            let mut bounds = self.screen_area(index, area, band);
            bounds.size.width = bounds.size.width.max(px(1.));
            window.paint_quad(fill(bounds, rgba(0x3b82f650)));
        }
    }
}

/// 같은 줄의 이웃한 글자는 하나의 띠로 합친다.
fn bands(glyphs: &[text::Glyph]) -> Vec<Area> {
    let mut bands: Vec<Area> = Vec::new();
    for glyph in glyphs {
        let [x, y, w, h] = glyph.area;
        match bands.last_mut() {
            Some(band)
                if (band[1] - y).abs() < 1. && x >= band[0] - 1. && x - (band[0] + band[2]) < h =>
            {
                band[2] = (x + w - band[0]).max(band[2]);
                band[3] = band[3].max(h);
            }
            _ => bands.push(glyph.area),
        }
    }
    bands
}

#[cfg(test)]
mod tests {
    use super::*;

    fn glyph(x: f32, y: f32) -> text::Glyph {
        text::Glyph {
            text: "가".into(),
            area: [x, y, 10., 12.],
        }
    }

    #[test]
    fn merges_glyphs_into_one_band_per_line() {
        let glyphs = [
            glyph(10., 20.),
            glyph(20., 20.),
            glyph(30., 20.),
            glyph(10., 40.),
            glyph(20., 40.),
        ];
        assert_eq!(bands(&glyphs), [[10., 20., 30., 12.], [10., 40., 20., 12.]]);
        assert!(bands(&[]).is_empty());
    }
}
