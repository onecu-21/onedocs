//! 새로 단 주석과, 이를 표준 PDF 주석으로 만드는 일.
//!
//! 좌표는 원본 쪽을 원래 방향으로 보았을 때의 왼쪽 위 기준 포인트(보기 좌표)다.
//! 쪽을 옮기거나 돌려도 주석은 쪽에 붙어 있다.

use std::sync::Arc;

use image::RgbaImage;
use lopdf::{Dictionary, Document, Object, ObjectId, Stream, StringFormat, dictionary};

use super::glyphs::Fonts;

/// 글상자의 글자 크기.
pub const TEXT_SIZE: f32 = 12.;
/// 글상자의 줄 간격 배율과 안쪽 여백.
pub const LINE: f32 = 1.4;
const INSET: f32 = 2.;
/// 서명의 잉크 색.
pub const SIGNATURE_COLOR: u32 = 0x12175a;

/// 왼쪽 위 (x, y)와 너비, 높이.
pub type Area = [f32; 4];

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Highlight(Area),
    /// 메모지. `opacity`는 종이의 불투명도(0.2~1)다. 글은 늘 또렷하게 보인다.
    Note {
        area: Area,
        text: String,
        opacity: f32,
    },
    /// `turn`은 만들 때 쪽이 돌아가 있던 횟수다. 그 방향에서 바로 보인다.
    Text {
        area: Area,
        text: String,
        turn: u8,
    },
    Ink {
        strokes: Vec<Vec<(f32, f32)>>,
        width: f32,
        /// 0xRRGGBB
        color: u32,
    },
    Image {
        area: Area,
        image: Arc<RgbaImage>,
        turn: u8,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    pub id: u64,
    /// 원본 파일 번호와 그 안의 쪽.
    pub source: usize,
    pub page: usize,
    pub kind: Kind,
}

impl Mark {
    /// 선택과 클릭에 쓰는 범위.
    pub fn area(&self) -> Area {
        match &self.kind {
            Kind::Highlight(area)
            | Kind::Note { area, .. }
            | Kind::Text { area, .. }
            | Kind::Image { area, .. } => *area,
            Kind::Ink { strokes, width, .. } => bounding(strokes, *width),
        }
    }
}

pub fn contains([x, y, w, h]: Area, (px, py): (f32, f32)) -> bool {
    px >= x && px <= x + w && py >= y && py <= y + h
}

fn bounding(strokes: &[Vec<(f32, f32)>], margin: f32) -> Area {
    let mut low = (f32::MAX, f32::MAX);
    let mut high = (f32::MIN, f32::MIN);
    for &(x, y) in strokes.iter().flatten() {
        low = (low.0.min(x), low.1.min(y));
        high = (high.0.max(x), high.1.max(y));
    }
    if low.0 > high.0 {
        return [0.; 4];
    }
    [
        low.0 - margin,
        low.1 - margin,
        high.0 - low.0 + margin * 2.,
        high.1 - low.1 + margin * 2.,
    ]
}

/// 메모지의 처음 크기와 줄일 수 있는 가장 작은 크기, 글자 크기, 안쪽 여백 (포인트).
pub const NOTE_WIDTH: f32 = 150.;
pub const NOTE_MIN_HEIGHT: f32 = 90.;
pub const NOTE_SMALLEST: (f32, f32) = (60., 30.);
pub const NOTE_TEXT: f32 = 11.;
pub const NOTE_INSET: f32 = 8.;
/// 메모지 오른쪽 아래의 접힌 귀퉁이.
pub const NOTE_FOLD: f32 = 12.;

/// 메모지 너비에 맞춰 줄을 나눈다. 빈칸에서 먼저 나누고, 긴 낱말은 글자 단위로 나눈다.
pub fn note_lines(fonts: &Fonts, text: &str, width: f32) -> Vec<String> {
    let room = (width - NOTE_INSET * 2.).max(NOTE_TEXT);
    let fits = |line: &str| fonts.width(line, NOTE_TEXT) <= room;
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split_inclusive(' ') {
            let joined = format!("{line}{word}");
            if fits(joined.trim_end()) {
                line = joined;
                continue;
            }
            if !line.is_empty() {
                lines.push(line.trim_end().to_string());
                line.clear();
            }
            // 한 줄에 들어가지 않는 낱말(띄어쓰기 없는 한글 등)은 글자 단위로 나눈다.
            for ch in word.chars() {
                let mut next = line.clone();
                next.push(ch);
                if !line.is_empty() && !fits(next.trim_end()) {
                    lines.push(line.trim_end().to_string());
                    line = ch.to_string();
                } else {
                    line = next;
                }
            }
        }
        lines.push(line.trim_end().to_string());
    }
    lines
}

/// 너비가 `width`인 메모지에 글이 다 들어가는 높이.
pub fn note_height(fonts: &Fonts, text: &str, width: f32) -> f32 {
    let lines = note_lines(fonts, text, width).len() as f32;
    lines * NOTE_TEXT * LINE + NOTE_INSET * 2. + NOTE_FOLD / 2.
}

/// 글상자 글자에 맞는 (너비, 높이).
pub fn text_size(fonts: &Fonts, text: &str) -> (f32, f32) {
    let lines: Vec<&str> = text.split('\n').collect();
    let width = lines
        .iter()
        .map(|line| fonts.width(line, TEXT_SIZE))
        .fold(TEXT_SIZE, f32::max);
    (
        width + INSET * 2.,
        lines.len() as f32 * TEXT_SIZE * LINE + INSET * 2.,
    )
}

/// 보기 좌표를 PDF 사용자 좌표로 바꾸는 변환.
#[derive(Clone, Copy)]
pub struct Space {
    /// 잘라낸 상자: 왼쪽, 아래, 오른쪽, 위.
    pub crop: [f32; 4],
    /// 원본의 `/Rotate` (0, 90, 180, 270).
    pub rotate: i64,
}

impl Space {
    pub fn user(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let [left, bottom, right, top] = self.crop;
        match self.rotate.rem_euclid(360) {
            90 => (left + y, bottom + x),
            180 => (right - x, bottom + y),
            270 => (right - y, top - x),
            _ => (left + x, top - y),
        }
    }

    /// `user`의 반대.
    pub fn view(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let [left, bottom, right, top] = self.crop;
        match self.rotate.rem_euclid(360) {
            90 => (y - bottom, x - left),
            180 => (right - x, y - bottom),
            270 => (top - y, right - x),
            _ => (x - left, top - y),
        }
    }

    /// 사용자 좌표의 상자(왼쪽, 아래, 오른쪽, 위)가 놓이는 보기 영역.
    pub fn view_area(&self, [left, bottom, right, top]: [f32; 4]) -> Area {
        let a = self.view((left, bottom));
        let b = self.view((right, top));
        [
            a.0.min(b.0),
            a.1.min(b.1),
            (a.0 - b.0).abs(),
            (a.1 - b.1).abs(),
        ]
    }

    /// 사용자 좌표의 상자: 왼쪽, 아래, 오른쪽, 위.
    fn user_box(&self, [x, y, w, h]: Area) -> [f32; 4] {
        let a = self.user((x, y));
        let b = self.user((x + w, y + h));
        [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)]
    }

    /// 바로 선 상자의 좌표(왼쪽 위 원점)를 사용자 좌표로 보내는 행렬과 그 상자의 크기.
    fn upright(&self, [x, y, w, h]: Area, turn: u8) -> ([f32; 6], (f32, f32)) {
        let size = if turn % 2 == 1 { (h, w) } else { (w, h) };
        let view = |lx: f32, ly: f32| match turn % 4 {
            1 => (x + ly, y + h - lx),
            2 => (x + w - lx, y + h - ly),
            3 => (x + w - ly, y + lx),
            _ => (x + lx, y + ly),
        };
        let origin = self.user(view(0., 0.));
        let right = self.user(view(1., 0.));
        let down = self.user(view(0., 1.));
        (
            [
                right.0 - origin.0,
                right.1 - origin.1,
                down.0 - origin.0,
                down.1 - origin.1,
                origin.0,
                origin.1,
            ],
            size,
        )
    }
}

/// PDF 글자열. UTF-16BE로 적는다.
pub fn text_string(text: &str) -> Object {
    let mut bytes = vec![0xfe, 0xff];
    bytes.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
    Object::String(bytes, StringFormat::Hexadecimal)
}

/// 0xRRGGBB를 0..1의 (빨강, 초록, 파랑)으로.
pub fn channels(color: u32) -> [f32; 3] {
    [16, 8, 0].map(|shift| ((color >> shift) & 0xff) as f32 / 255.)
}

pub fn reals(values: &[f32]) -> Object {
    Object::Array(values.iter().map(|&v| Object::Real(v)).collect())
}

/// 주석의 모양. 좌표는 사용자 좌표다.
pub fn appearance(
    document: &mut Document,
    bbox: [f32; 4],
    content: String,
    resources: Dictionary,
) -> ObjectId {
    let mut stream = Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => reals(&bbox),
            "Resources" => resources,
        },
        content.into_bytes(),
    );
    // 압축에 실패해도 그대로 쓸 수 있다.
    let _ = stream.compress();
    document.add_object(stream)
}

fn matrix([a, b, c, d, e, f]: [f32; 6]) -> String {
    format!("{a} {b} {c} {d} {e:.3} {f:.3} cm\n")
}

fn image_object(document: &mut Document, image: &RgbaImage) -> ObjectId {
    let (width, height) = image.dimensions();
    let mut channel = |color: &str, data: Vec<u8>, mask: Option<ObjectId>| {
        let mut dictionary = dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => i64::from(width),
            "Height" => i64::from(height),
            "ColorSpace" => color,
            "BitsPerComponent" => 8,
        };
        if let Some(mask) = mask {
            dictionary.set("SMask", mask);
        }
        let mut stream = Stream::new(dictionary, data);
        let _ = stream.compress();
        document.add_object(stream)
    };
    let alpha: Vec<u8> = image.pixels().map(|p| p.0[3]).collect();
    let mask = alpha
        .iter()
        .any(|&a| a != 255)
        .then(|| channel("DeviceGray", alpha, None));
    let color = image
        .pixels()
        .flat_map(|p| [p.0[0], p.0[1], p.0[2]])
        .collect();
    channel("DeviceRGB", color, mask)
}

/// 주석 객체를 만든다.
pub fn build(
    document: &mut Document,
    space: Space,
    mark: &Mark,
    fonts: &mut Option<Fonts>,
) -> Result<ObjectId, String> {
    let bbox = space.user_box(mark.area());
    let [left, bottom, right, top] = bbox;
    let mut entry = dictionary! {
        "Type" => "Annot",
        "Rect" => reals(&bbox),
        // 인쇄에도 나오게 한다.
        "F" => 4,
        "NM" => text_string(&format!("onedocs-{}", mark.id)),
    };
    let mut resources = Dictionary::new();
    let content = match &mark.kind {
        Kind::Highlight(_) => {
            entry.set("Subtype", "Highlight");
            entry.set("C", reals(&[1., 0.87, 0.2]));
            entry.set(
                "QuadPoints",
                reals(&[left, top, right, top, left, bottom, right, bottom]),
            );
            resources.set(
                "ExtGState",
                dictionary! { "Mark" => dictionary! { "BM" => "Multiply" } },
            );
            format!(
                "/Mark gs 1 0.87 0.2 rg {left} {bottom} {} {} re f\n",
                right - left,
                top - bottom
            )
        }
        // 메모지: 노란 종이에 글을 바로 보여 준다. 어느 뷰어에서나 같게 보이도록
        // 글상자(FreeText)로 저장하고, 모양은 직접 그린다.
        Kind::Note {
            area,
            text,
            opacity,
        } => {
            entry.set("Subtype", "FreeText");
            entry.set("Contents", text_string(text));
            entry.set(
                "DA",
                Object::string_literal(format!("/Helv {NOTE_TEXT} Tf 0 g")),
            );
            entry.set("C", reals(&[1., 0.93, 0.55]));
            entry.set("BS", dictionary! { "W" => 0 });
            let opacity = opacity.clamp(0.2, 1.);
            resources.set(
                "ExtGState",
                dictionary! { "Paper" => dictionary! { "ca" => opacity, "CA" => opacity } },
            );
            if fonts.is_none() {
                *fonts = Some(Fonts::system()?);
            }
            let fonts = fonts.as_ref().ok_or("글꼴이 없습니다")?;
            let (transform, (w, h)) = space.upright(*area, 0);
            let fold = NOTE_FOLD.min(w / 3.).min(h / 3.);
            let mut content = format!("q\n{}", matrix(transform));
            // 종이 (오른쪽 아래 귀퉁이는 접혀 있다). 투명도는 종이에만 준다.
            content.push_str(&format!(
                "q /Paper gs 1 0.93 0.55 rg 0.85 0.72 0.25 RG 0.75 w\n\
                 0 0 m {w} 0 l {w} {} l {} {h} l 0 {h} l h B\n",
                h - fold,
                w - fold
            ));
            // 접힌 부분
            content.push_str(&format!(
                "0.95 0.8 0.35 rg {} {h} m {w} {} l {} {} l h B\n",
                w - fold,
                h - fold,
                w - fold,
                h - fold
            ));
            content.push_str("Q\n0.15 g\n");
            for (index, line) in note_lines(fonts, text, w).iter().enumerate() {
                let baseline = NOTE_INSET + NOTE_TEXT * (index as f32 * LINE + 1.05);
                if baseline > h - NOTE_INSET / 2. {
                    break;
                }
                fonts.line(&mut content, line, NOTE_TEXT, NOTE_INSET, baseline);
            }
            content + "f\nQ\n"
        }
        Kind::Text { area, text, turn } => {
            entry.set("Subtype", "FreeText");
            entry.set("Contents", text_string(text));
            entry.set(
                "DA",
                Object::string_literal(format!("/Helv {TEXT_SIZE} Tf 0 g")),
            );
            // 우리가 그린 모양에는 테두리가 없다.
            entry.set("BS", dictionary! { "W" => 0 });
            if fonts.is_none() {
                *fonts = Some(Fonts::system()?);
            }
            let fonts = fonts.as_ref().ok_or("글꼴이 없습니다")?;
            let (transform, _) = space.upright(*area, *turn);
            let mut content = format!("q\n{}0 g\n", matrix(transform));
            for (index, line) in text.split('\n').enumerate() {
                let baseline = INSET + TEXT_SIZE * (index as f32 * LINE + 1.05);
                fonts.line(&mut content, line, TEXT_SIZE, INSET, baseline);
            }
            content + "f\nQ\n"
        }
        Kind::Ink {
            strokes,
            width,
            color,
        } => {
            let rgb = channels(*color);
            entry.set("Subtype", "Ink");
            entry.set("C", reals(&rgb));
            entry.set("BS", dictionary! { "W" => Object::Real(*width) });
            let mut lists = Vec::new();
            let [r, g, b] = rgb;
            let mut content = format!("{r} {g} {b} RG {width} w 1 J 1 j\n");
            for stroke in strokes {
                let points: Vec<(f32, f32)> = stroke.iter().map(|&p| space.user(p)).collect();
                for (index, (x, y)) in points.iter().enumerate() {
                    let operator = if index == 0 { "m" } else { "l" };
                    content.push_str(&format!("{x:.2} {y:.2} {operator}\n"));
                }
                // 점 하나는 둥근 끝 모양으로 찍는다.
                if let [(x, y)] = points[..] {
                    content.push_str(&format!("{x:.2} {y:.2} l\n"));
                }
                content.push_str("S\n");
                let flat: Vec<f32> = points.iter().flat_map(|&(x, y)| [x, y]).collect();
                lists.push(reals(&flat));
            }
            entry.set("InkList", lists);
            content
        }
        Kind::Image { area, image, turn } => {
            entry.set("Subtype", "Stamp");
            let object = image_object(document, image);
            resources.set("XObject", dictionary! { "Picture" => object });
            let (transform, (w, h)) = space.upright(*area, *turn);
            // 그림 좌표는 아래에서 위로 늘어난다.
            format!(
                "q\n{}{w} 0 0 {} 0 {h} cm\n/Picture Do\nQ\n",
                matrix(transform),
                -h
            )
        }
    };
    let normal = appearance(document, bbox, content, resources);
    entry.set("AP", dictionary! { "N" => normal });
    Ok(document.add_object(entry))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_colors_into_channels() {
        assert_eq!(channels(0xff8000), [1., 128. / 255., 0.]);
        assert_eq!(channels(0x000000), [0., 0., 0.]);
        let [r, g, b] = channels(SIGNATURE_COLOR);
        assert!(r < 0.1 && g < 0.1 && b > 0.3);
    }

    #[test]
    fn view_coordinates_follow_page_rotation() {
        let space = |rotate| Space {
            crop: [10., 20., 210., 320.],
            rotate,
        };
        // 보기의 왼쪽 위는 회전에 따라 상자의 다른 모서리다.
        assert_eq!(space(0).user((0., 0.)), (10., 320.));
        assert_eq!(space(90).user((0., 0.)), (10., 20.));
        assert_eq!(space(180).user((0., 0.)), (210., 20.));
        assert_eq!(space(270).user((0., 0.)), (210., 320.));
        assert_eq!(space(90).user((5., 7.)), (17., 25.));
        for rotate in [0, 90, 180, 270] {
            let space = space(rotate);
            assert_eq!(space.view(space.user((5., 7.))), (5., 7.));
        }
    }
}
