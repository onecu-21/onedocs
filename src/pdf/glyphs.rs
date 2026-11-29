//! 글자를 PDF 경로로 바꾼다. 글꼴을 파일에 넣지 않아도 어느 뷰어에서나 같게 보인다.

use std::{fmt::Write, path::PathBuf};

use skrifa::{
    FontRef, MetadataProvider,
    instance::{LocationRef, Size},
    outline::{DrawSettings, OutlinePen},
};

/// 앞의 글꼴에 글자가 없으면 다음 것을 쓴다.
const FONTS: [&str; 2] = ["malgun.ttf", "seguisym.ttf"];

pub struct Fonts {
    data: Vec<Vec<u8>>,
}

/// PDF 경로 연산자를 만든다. 원점은 글자 기준선이며, y는 아래로 늘어난다.
struct Pen<'a> {
    path: &'a mut String,
    x: f32,
    y: f32,
    /// 마지막 점 (글꼴 좌표).
    last: (f32, f32),
}

impl Pen<'_> {
    fn point(&mut self, x: f32, y: f32) {
        let _ = write!(self.path, "{:.2} {:.2} ", self.x + x, self.y - y);
    }
}

impl OutlinePen for Pen<'_> {
    fn move_to(&mut self, x: f32, y: f32) {
        self.point(x, y);
        self.path.push_str("m\n");
        self.last = (x, y);
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.point(x, y);
        self.path.push_str("l\n");
        self.last = (x, y);
    }

    fn quad_to(&mut self, cx: f32, cy: f32, x: f32, y: f32) {
        // PDF에는 3차 곡선만 있다.
        let (px, py) = self.last;
        let third = 2. / 3.;
        self.curve_to(
            px + (cx - px) * third,
            py + (cy - py) * third,
            x + (cx - x) * third,
            y + (cy - y) * third,
            x,
            y,
        );
    }

    fn curve_to(&mut self, ax: f32, ay: f32, bx: f32, by: f32, x: f32, y: f32) {
        self.point(ax, ay);
        self.point(bx, by);
        self.point(x, y);
        self.path.push_str("c\n");
        self.last = (x, y);
    }

    fn close(&mut self) {
        self.path.push_str("h\n");
    }
}

impl Fonts {
    /// Windows 글꼴을 읽는다.
    pub fn system() -> Result<Self, String> {
        let windows = std::env::var_os("WINDIR").ok_or("Windows 폴더를 찾지 못했습니다")?;
        let directory = PathBuf::from(windows).join("Fonts");
        let data: Vec<Vec<u8>> = FONTS
            .iter()
            .filter_map(|name| std::fs::read(directory.join(name)).ok())
            .collect();
        if data.is_empty() {
            return Err("글상자에 쓸 글꼴(맑은 고딕)이 없습니다".into());
        }
        Ok(Self { data })
    }

    fn faces(&self) -> Vec<FontRef<'_>> {
        self.data
            .iter()
            .filter_map(|d| FontRef::new(d).ok())
            .collect()
    }

    /// 한 줄을 `(x, baseline)`부터 그리는 경로를 덧붙이고 너비를 돌려준다.
    pub fn line(&self, path: &mut String, text: &str, size: f32, x: f32, baseline: f32) -> f32 {
        let faces = self.faces();
        let mut at = x;
        for ch in text.chars().filter(|c| !c.is_control()) {
            let found = faces
                .iter()
                .find_map(|face| Some((face, face.charmap().map(ch)?)));
            let Some((face, glyph)) = found.or_else(|| faces.first().map(|f| (f, 0u32.into())))
            else {
                break;
            };
            if let Some(outline) = face.outline_glyphs().get(glyph) {
                let settings = DrawSettings::unhinted(Size::new(size), LocationRef::default());
                let mut pen = Pen {
                    path,
                    x: at,
                    y: baseline,
                    last: (0., 0.),
                };
                // 그리지 못한 글자는 폭만 차지한다.
                let _ = outline.draw(settings, &mut pen);
            }
            at += face
                .glyph_metrics(Size::new(size), LocationRef::default())
                .advance_width(glyph)
                .unwrap_or(size / 2.);
        }
        at - x
    }

    pub fn width(&self, text: &str, size: f32) -> f32 {
        self.line(&mut String::new(), text, size, 0., 0.)
    }
}
