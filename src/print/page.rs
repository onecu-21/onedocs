//! 화면 배치 결과를 쪽별 그리기 명령으로 바꾼다. 좌표는 쪽 왼쪽 위 기준의 96 DPI 픽셀.

use std::sync::Arc;

use gpui::{Pixels, RenderImage, ShapedLine};

use crate::{
    layout::{Layout, Row, TextStyle},
    model::Flow,
};

/// [x, y, 너비, 높이]
pub type Area = [f32; 4];

pub struct Text {
    pub text: String,
    /// 첫 글자의 왼쪽과 기준선.
    pub x: f32,
    pub baseline: f32,
    pub family: String,
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub color: u32,
}

pub enum Op {
    Fill { area: Area, color: u32 },
    Text(Text),
    Image { area: Area, image: Arc<RenderImage> },
}

pub struct Page {
    pub width: f32,
    pub height: f32,
    pub ops: Vec<Op>,
}

pub fn pages(layout: &Layout) -> Vec<Page> {
    let mut pages: Vec<Page> = layout
        .pages
        .iter()
        .map(|bounds| Page {
            width: bounds.size.width.into(),
            height: bounds.size.height.into(),
            ops: Vec::new(),
        })
        .collect();
    // 위치가 속한 쪽과 그 쪽의 원점.
    let locate = |y: Pixels| {
        let index = layout
            .pages
            .partition_point(|page| page.bottom() <= y)
            .min(layout.pages.len() - 1);
        let origin = layout.pages[index].origin;
        (index, f32::from(origin.x), f32::from(origin.y))
    };

    for rect in &layout.rects {
        let (index, left, top) = locate(rect.bounds.origin.y);
        pages[index].ops.push(Op::Fill {
            area: [
                f32::from(rect.bounds.origin.x) - left,
                f32::from(rect.bounds.origin.y) - top,
                rect.bounds.size.width.into(),
                rect.bounds.size.height.into(),
            ],
            color: rect.color,
        });
    }
    for row in layout.margin_rows.iter().chain(&layout.rows) {
        let (index, left, top) = locate(row.origin.y);
        add_row(&mut pages[index].ops, row, left, top);
    }
    pages
}

fn add_row(ops: &mut Vec<Op>, row: &Row, left: f32, top: f32) {
    let x = f32::from(row.origin.x) - left;
    let y = f32::from(row.origin.y) - top;
    let height = f32::from(row.height);
    let text_height = f32::from(row.text_height);

    if let Some((color, band_x, width)) = row.background {
        ops.push(Op::Fill {
            area: [f32::from(band_x) - left, y, width.into(), height],
            color,
        });
    }
    for (band, band_y) in [(row.border_top, y), (row.border_bottom, y + height)] {
        if let Some((color, band_x, width)) = band {
            ops.push(Op::Fill {
                area: [f32::from(band_x) - left, band_y, width.into(), 1.],
                color,
            });
        }
    }
    if let (Some((line, label_x)), Some(style)) = (&row.label, &row.label_style) {
        add_text(
            ops,
            line,
            std::slice::from_ref(style),
            f32::from(*label_x) - left,
            y + height - text_height,
            text_height,
        );
    }
    for segment in &row.segments {
        let at_x = x + f32::from(segment.x);
        let at_y = y + f32::from(segment.rise);
        let Some((object, object_height)) = &segment.object else {
            add_text(ops, &segment.line, &segment.styles, at_x, at_y, text_height);
            continue;
        };
        let area = [at_x, at_y, segment.width.into(), f32::from(*object_height)];
        if let Some(image) = &object.image {
            ops.push(Op::Image {
                area,
                image: image.clone(),
            });
            continue;
        }
        let [bx, by, width, box_height] = area;
        ops.push(Op::Fill {
            area,
            color: object.stroke,
        });
        ops.push(Op::Fill {
            area: [bx + 1., by + 1., width - 2., box_height - 2.],
            color: object.fill,
        });
        let inset = ((width - f32::from(segment.line.width)) / 2.).max(6.);
        add_text(
            ops,
            &segment.line,
            &segment.styles,
            bx + inset,
            by,
            box_height,
        );
    }
}

/// `top`에서 높이 `height`인 줄에 GPUI가 그리는 것과 같은 위치로 글자를 놓는다.
fn add_text(
    ops: &mut Vec<Op>,
    line: &ShapedLine,
    styles: &[TextStyle],
    x: f32,
    top: f32,
    height: f32,
) {
    let ascent = f32::from(line.ascent);
    let descent = f32::from(line.descent);
    let baseline = top + (height - ascent - descent) / 2. + ascent;
    let mut start = 0;
    for style in styles {
        let end = (start + style.len).min(line.text.len());
        let Some(part) = line.text.get(start..end) else {
            break;
        };
        let left = f32::from(line.x_for_index(start));
        // 쪽과 단을 나누는 기호는 인쇄하지 않는다.
        let hidden = style.flow != Flow::Continue;
        if let Some(color) = style.style.background.filter(|_| !style.atom) {
            ops.push(Op::Fill {
                area: [
                    x + left,
                    top,
                    f32::from(line.x_for_index(end)) - left,
                    height,
                ],
                color,
            });
        }
        if !part.is_empty() && !hidden {
            ops.push(Op::Text(Text {
                text: part.to_string(),
                x: x + left,
                baseline,
                family: style.family.clone(),
                size: style.size,
                bold: style.style.bold,
                italic: style.style.italic,
                underline: style.style.underline,
                strike: style.style.strike,
                color: style.style.color,
            }));
        }
        start = end;
    }
}
