//! 쪽의 글자 위치를 뽑아 선택하고 복사한다.
//!
//! 좌표는 원래 방향으로 본 쪽의 왼쪽 위 기준 포인트(보기 좌표)다.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    sync::Arc,
};

use hayro::{
    hayro_interpret::{
        BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
        InterpreterCache, InterpreterSettings, SoftMask, TransformExt, font, font::GlyphRun,
        hayro_cmap::BfString, interpret_page,
    },
    hayro_syntax::Pdf,
    kurbo::{Affine, BezPath, Point, Rect},
};

use super::annot::Area;

/// 글리프 좌표(글자 크기가 1000)에서 글자 상자의 아래와 위.
const DESCENT: f64 = -220.;
const ASCENT: f64 = 880.;

#[derive(Clone, Debug)]
pub struct Glyph {
    pub text: String,
    pub area: Area,
}

#[derive(Default)]
struct Collector {
    glyphs: Vec<Glyph>,
}

impl<'a> Device<'a> for Collector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    // 보이지 않는 글자(스캔본의 OCR 글자층)도 선택할 수 있게 모두 모은다.
    fn draw_glyph_run(&mut self, run: &GlyphRun<'_, 'a>, props: DrawProps<'a>, _: &DrawMode) {
        for glyph in run.glyphs() {
            let text = match glyph.as_unicode() {
                Some(BfString::Char(ch)) => ch.to_string(),
                Some(BfString::String(text)) => text,
                None => continue,
            };
            let text: String = text.chars().filter(|c| !c.is_control()).collect();
            if text.is_empty() {
                continue;
            }
            let advance = match &**glyph {
                font::Glyph::Outline(g) => g.advance_width(),
                font::Glyph::Type3(g) => g.advance_width(),
            };
            let advance = advance.map(f64::from).filter(|w| *w > 0.).unwrap_or(500.);
            let place: Affine = props.transform * glyph.transform();
            let corners = [
                (0., DESCENT),
                (advance, DESCENT),
                (0., ASCENT),
                (advance, ASCENT),
            ]
            .map(|(x, y)| place * Point::new(x, y));
            let low = corners
                .iter()
                .fold((f64::MAX, f64::MAX), |a, p| (a.0.min(p.x), a.1.min(p.y)));
            let high = corners
                .iter()
                .fold((f64::MIN, f64::MIN), |a, p| (a.0.max(p.x), a.1.max(p.y)));
            if [low.0, low.1, high.0, high.1].iter().all(|v| v.is_finite()) {
                self.glyphs.push(Glyph {
                    text,
                    area: [
                        low.0 as f32,
                        low.1 as f32,
                        (high.0 - low.0) as f32,
                        (high.1 - low.1) as f32,
                    ],
                });
            }
        }
    }
}

/// 쪽마다의 글자. 파일에 적힌 순서를 따른다.
pub fn extract(bytes: &Arc<Vec<u8>>) -> Vec<Vec<Glyph>> {
    let Ok(Ok(pdf)) = catch_unwind(AssertUnwindSafe(|| Pdf::new(bytes.clone()))) else {
        return Vec::new();
    };
    let cache = InterpreterCache::new();
    let settings = InterpreterSettings::default();
    pdf.pages()
        .iter()
        .map(|page| {
            // 한 쪽에서 실패해도 다른 쪽의 글자는 살린다.
            catch_unwind(AssertUnwindSafe(|| {
                let (width, height) = page.render_dimensions();
                let mut context = Context::new(
                    page.initial_transform(true).to_kurbo(),
                    Rect::new(0., 0., f64::from(width), f64::from(height)),
                    &cache,
                    page.xref(),
                    settings.clone(),
                );
                let mut collector = Collector::default();
                interpret_page(page, &mut context, &mut collector);
                collector.glyphs
            }))
            .unwrap_or_default()
        })
        .collect()
}

/// 점에서 가장 가까운 글자 사이 위치 (0..=글자 수).
pub fn caret_at(glyphs: &[Glyph], (x, y): (f32, f32)) -> Option<usize> {
    let distance = |g: &Glyph| {
        let [left, top, width, height] = g.area;
        let dx = (left - x).max(x - left - width).max(0.);
        let dy = (top - y).max(y - top - height).max(0.);
        // 같은 줄의 글자를 먼저 고른다.
        dy * 1000. + dx
    };
    let (index, glyph) = glyphs
        .iter()
        .enumerate()
        .min_by(|a, b| distance(a.1).total_cmp(&distance(b.1)))?;
    Some(index + usize::from(x > glyph.area[0] + glyph.area[2] / 2.))
}

/// 두 글자 사이에 넣을 구분: 줄이 바뀌면 줄바꿈, 띄어져 있으면 빈칸.
fn separator(previous: &Glyph, next: &Glyph) -> &'static str {
    let [px, py, pw, ph] = previous.area;
    let [x, y, w, h] = next.area;
    // 세로로 겹치지 않거나(가로쓰기), 돌아간 글자라면 가로로도 겹치지 않는 경우.
    let center_apart = ((py + ph / 2.) - (y + h / 2.)).abs();
    let sideways = ((px + pw / 2.) - (x + w / 2.)).abs() < pw.max(w) / 2.;
    if center_apart > ph.min(h) * 0.6 && !sideways {
        return "\n";
    }
    let gap = x - (px + pw);
    let spaced = previous.text.ends_with(' ') || next.text.starts_with(' ');
    if !spaced && !sideways && (gap > ph.min(h) * 0.18 || gap < -pw.max(w) * 1.5) {
        " "
    } else {
        ""
    }
}

/// 글자 범위를 읽을 수 있는 글로 잇는다.
pub fn join(glyphs: &[Glyph]) -> String {
    let mut text = String::new();
    for (index, glyph) in glyphs.iter().enumerate() {
        if index > 0 {
            text.push_str(separator(&glyphs[index - 1], glyph));
        }
        text.push_str(&glyph.text);
    }
    text
}

/// `index`의 글자가 속한 낱말의 범위.
pub fn word_at(glyphs: &[Glyph], index: usize) -> std::ops::Range<usize> {
    let index = index.min(glyphs.len().saturating_sub(1));
    let blank = |g: &Glyph| g.text.trim().is_empty();
    if glyphs.is_empty() || blank(&glyphs[index]) {
        return index..index;
    }
    let joined = |a: usize| {
        !blank(&glyphs[a])
            && !blank(&glyphs[a + 1])
            && separator(&glyphs[a], &glyphs[a + 1]).is_empty()
    };
    let mut start = index;
    while start > 0 && joined(start - 1) {
        start -= 1;
    }
    let mut end = index + 1;
    while end < glyphs.len() && joined(end - 1) {
        end += 1;
    }
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pdf::render::test_pdf;

    #[test]
    fn extracts_text_where_it_is_drawn() {
        let pages = extract(&Arc::new(test_pdf(2)));
        assert_eq!(pages.len(), 2);
        assert_eq!(join(&pages[0]), "Page 1");
        assert_eq!(join(&pages[1]), "Page 2");
        // 18pt 글자가 아래에서 150 지점(200 높이 쪽의 위에서 50)에 놓여 있다.
        let [x, y, width, height] = pages[0][0].area;
        assert!((x - 20.).abs() < 0.5, "{x}");
        assert!(
            y > 30. && y < 40. && y + height > 50. && y + height < 58.,
            "{y} {height}"
        );
        assert!(width > 9. && width < 14., "{width}");

        assert_eq!(caret_at(&pages[0], (0., 45.)), Some(0));
        assert_eq!(caret_at(&pages[0], (500., 45.)), Some(6));
        assert_eq!(word_at(&pages[0], 1), 0..4);
        assert_eq!(word_at(&pages[0], 5), 5..6);
    }

    #[test]
    fn joins_lines_and_gaps() {
        let glyph = |text: &str, x: f32, y: f32| Glyph {
            text: text.into(),
            area: [x, y, 10., 12.],
        };
        let glyphs = [
            glyph("가", 0., 0.),
            glyph("나", 10., 0.),
            glyph("다", 30., 0.),
            glyph("라", 0., 20.),
        ];
        assert_eq!(join(&glyphs), "가나 다\n라");
    }
}
