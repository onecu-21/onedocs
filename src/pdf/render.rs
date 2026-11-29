//! PDF를 별도 스레드에서 읽고 쪽을 그림으로 만든다.
//! PDF 객체와 글꼴 캐시는 그 스레드를 벗어나지 않는다.

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use gpui::RenderImage;
use hayro::{
    PixmapSettings, RenderCache, RenderSettings,
    hayro_interpret::{InterpreterSettings, font::FontQuery, hayro_cmap::CidFamily},
    hayro_syntax::{LoadPdfError, Pdf},
    vello_cpu::color::palette::css::WHITE,
};
use image::{Frame, RgbaImage};

/// 한 파일의 최대 크기.
const FILE_LIMIT: u64 = 512 * 1024 * 1024;
/// 렌더링한 그림 한 변의 최대 픽셀.
const MAX_SIDE: f32 = 4096.;

/// 그려 달라는 요청: 쪽 번호와 PDF 포인트당 픽셀 수.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Request {
    pub page: usize,
    pub scale: f32,
}

pub enum Event {
    /// 쪽마다의 (너비, 높이). PDF 포인트 단위.
    Opened(Vec<(f32, f32)>),
    Failed(String),
    /// 그리지 못한 쪽은 `None`.
    Page(Request, Option<Arc<RenderImage>>),
}

/// 렌더링 스레드에 연결한다. 반환한 송신자를 버리면 스레드가 끝난다.
///
/// 요청은 목록 전체가 한 번에 오며, 새 목록은 아직 못 그린 이전 목록을 대신한다.
pub fn spawn(input: Input) -> (mpsc::Sender<Vec<Request>>, UnboundedReceiver<Event>) {
    let (requests, incoming) = mpsc::channel();
    let (events, outgoing) = unbounded();
    thread::spawn(move || {
        if let Err(message) = serve(input, &incoming, &events) {
            let _ = events.unbounded_send(Event::Failed(message));
        }
    });
    (requests, outgoing)
}

/// 렌더링할 PDF.
#[derive(Clone)]
pub enum Input {
    File(PathBuf),
    Memory(Arc<Vec<u8>>),
}

/// 크기 제한 안에서 파일을 읽는다.
pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > FILE_LIMIT {
        return Err("파일이 너무 큽니다".into());
    }
    std::fs::read(path).map_err(|e| e.to_string())
}

/// 읽어 들인 PDF.
struct Source {
    pdf: Pdf,
}

impl Source {
    fn open(path: &Path) -> Result<Self, String> {
        Self::parse(read(path)?)
    }

    fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        let pdf = catch_unwind(|| Pdf::new(bytes))
            .map_err(|_| "PDF를 해석하지 못했습니다".to_string())?
            .map_err(|error| match error {
                LoadPdfError::Decryption(_) => "암호가 걸린 PDF는 아직 열 수 없습니다".to_string(),
                LoadPdfError::Invalid => "올바른 PDF 파일이 아닙니다".to_string(),
            })?;
        Ok(Self { pdf })
    }

    /// 쪽마다의 (너비, 높이). PDF 포인트 단위.
    fn sizes(&self) -> Result<Vec<(f32, f32)>, String> {
        let sizes: Vec<(f32, f32)> = catch_unwind(AssertUnwindSafe(|| {
            self.pdf
                .pages()
                .iter()
                .map(|p| p.render_dimensions())
                .collect()
        }))
        .map_err(|_| "PDF의 쪽 정보를 읽지 못했습니다".to_string())?;
        if sizes.is_empty() {
            return Err("쪽이 없는 PDF입니다".into());
        }
        Ok(sizes)
    }

    fn renderer(&self) -> Renderer<'_> {
        Renderer {
            pdf: &self.pdf,
            cache: RenderCache::new(),
            settings: settings(),
        }
    }
}

/// 위에서 아래 순서의 BGRA 그림.
struct Bitmap {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

struct Renderer<'a> {
    pdf: &'a Pdf,
    cache: RenderCache<'a>,
    settings: InterpreterSettings,
}

impl Renderer<'_> {
    /// 쪽을 흰 바탕에 그린다. `scale`은 PDF 포인트당 픽셀 수.
    fn render(&mut self, page: usize, scale: f32) -> Option<Bitmap> {
        let result = catch_unwind(AssertUnwindSafe(|| {
            draw(self.pdf, &self.cache, &self.settings, page, scale)
        }));
        result.unwrap_or_else(|_| {
            // 중간에 멈춘 캐시는 믿을 수 없다.
            self.cache = RenderCache::new();
            None
        })
    }
}

/// 파일에 없는 한글 글꼴은 Windows의 맑은 고딕으로 대신한다.
fn settings() -> InterpreterSettings {
    let defaults = InterpreterSettings::default();
    let fallback = defaults.font_resolver.clone();
    let read = |name: &str| {
        let directory = std::env::var_os("WINDIR")?;
        std::fs::read(PathBuf::from(directory).join("Fonts").join(name))
            .ok()
            .map(Arc::new)
    };
    let regular = read("malgun.ttf");
    let bold = read("malgunbd.ttf");
    InterpreterSettings {
        font_resolver: Arc::new(move |query| {
            if let FontQuery::Fallback(font) = query
                && font
                    .character_collection
                    .as_ref()
                    .is_some_and(|c| c.family == CidFamily::AdobeKorea1)
                && let Some(data) = if font.is_bold { &bold } else { &regular }
            {
                return Some((data.clone(), 0));
            }
            fallback(query)
        }),
        ..defaults
    }
}

fn serve(
    input: Input,
    requests: &mpsc::Receiver<Vec<Request>>,
    events: &UnboundedSender<Event>,
) -> Result<(), String> {
    let source = match input {
        Input::File(path) => Source::open(&path)?,
        Input::Memory(bytes) => Source::parse(bytes.as_ref().clone())?,
    };
    if events
        .unbounded_send(Event::Opened(source.sizes()?))
        .is_err()
    {
        return Ok(());
    }

    let mut renderer = source.renderer();
    let mut queue = Vec::new();
    loop {
        // 할 일이 없으면 기다리고, 있으면 새 목록만 확인한다.
        if queue.is_empty() {
            match requests.recv() {
                Ok(list) => queue = list,
                Err(_) => return Ok(()),
            }
        }
        while let Ok(list) = requests.try_recv() {
            queue = list;
        }
        if queue.is_empty() {
            continue;
        }
        let request: Request = queue.remove(0);
        let image = renderer
            .render(request.page, request.scale)
            .and_then(render_image);
        if events.unbounded_send(Event::Page(request, image)).is_err() {
            return Ok(());
        }
        // 그리는 동안 온 목록은 이 결과를 받기 전에 만든 것이므로 방금 그린 쪽을 뺀다.
        // 그 뒤에 오는 같은 요청은 다시 필요해진 것이므로 그대로 그린다.
        let mut arrived = false;
        while let Ok(list) = requests.try_recv() {
            queue = list;
            arrived = true;
        }
        if arrived {
            queue.retain(|&next| next != request);
        }
    }
}

/// 메모리에 있는 PDF의 첫 쪽을 그린다. 호출한 스레드에서 실행한다.
pub fn render_first(bytes: Vec<u8>, scale: f32) -> Option<Arc<RenderImage>> {
    let source = Source::parse(bytes).ok()?;
    let bitmap = source.renderer().render(0, scale);
    bitmap.and_then(render_image)
}

fn render_image(bitmap: Bitmap) -> Option<Arc<RenderImage>> {
    let buffer = RgbaImage::from_raw(bitmap.width, bitmap.height, bitmap.pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

fn draw<'a>(
    pdf: &'a Pdf,
    cache: &RenderCache<'a>,
    settings: &InterpreterSettings,
    page: usize,
    scale: f32,
) -> Option<Bitmap> {
    let page = pdf.pages().get(page)?;
    let (width, height) = page.render_dimensions();
    let scale = scale.min(MAX_SIDE / width.max(height).max(1.));
    if width * scale < 1. || height * scale < 1. {
        return None;
    }
    let pixmap = hayro::render(
        page,
        cache,
        settings,
        &RenderSettings::default(),
        &PixmapSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
        },
    );
    let (width, height) = (u32::from(pixmap.width()), u32::from(pixmap.height()));
    let mut pixels = pixmap.data_as_u8_slice().to_vec();
    // GPUI는 BGRA 순서를 쓴다. 배경이 불투명하므로 알파 곱은 영향이 없다.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Bitmap {
        width,
        height,
        pixels,
    })
}

/// 시험용 PDF: 쪽마다 글자 한 줄과 검은 사각형이 있다.
#[cfg(test)]
pub fn test_pdf(pages: usize) -> Vec<u8> {
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        String::new(),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    let mut kids = Vec::new();
    for page in 0..pages {
        let content = format!(
            "0 0 0 rg 20 20 60 60 re f BT /F1 18 Tf 20 150 Td (Page {}) Tj ET",
            page + 1
        );
        let id = objects.len() + 1;
        kids.push(format!("{id} 0 R"));
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 {}] /Contents {} 0 R \
             /Resources << /Font << /F1 3 0 R >> >> >>",
            200 + page * 100,
            id + 1
        ));
        objects.push(format!(
            "<< /Length {} >>\nstream\n{content}\nendstream",
            content.len()
        ));
    }
    objects[1] = format!(
        "<< /Type /Pages /Count {pages} /Kids [{}] >>",
        kids.join(" ")
    );

    let mut pdf = b"%PDF-1.7\n".to_vec();
    let mut offsets = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        offsets.push(pdf.len());
        pdf.extend(format!("{} 0 obj\n{object}\nendobj\n", index + 1).bytes());
    }
    let table = pdf.len();
    pdf.extend(format!("xref\n0 {}\n0000000000 65535 f \n", objects.len() + 1).bytes());
    for offset in offsets {
        pdf.extend(format!("{offset:010} 00000 n \n").bytes());
    }
    pdf.extend(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
            objects.len() + 1
        )
        .bytes(),
    );
    pdf
}

#[cfg(test)]
mod tests {
    use futures::{StreamExt, executor::block_on};

    use super::*;

    fn temporary(name: &str, bytes: &[u8]) -> PathBuf {
        let path = std::env::temp_dir().join(format!("onedocs-{}-{name}.pdf", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    #[test]
    fn opens_and_renders_pages() {
        let path = temporary("render", &test_pdf(2));
        let (requests, mut events) = spawn(Input::File(path.clone()));
        block_on(async {
            let Some(Event::Opened(sizes)) = events.next().await else {
                panic!("열기 실패");
            };
            assert_eq!(sizes, [(200., 200.), (200., 300.)]);
            let request = Request { page: 1, scale: 2. };
            requests.send(vec![request]).unwrap();
            let Some(Event::Page(done, Some(image))) = events.next().await else {
                panic!("그리기 실패");
            };
            assert_eq!(done, request);
            let size = image.size(0);
            assert_eq!((size.width.0, size.height.0), (400, 600));
            // 왼쪽 아래 사각형은 검고, 오른쪽 아래는 희다.
            let pixels = image.as_bytes(0).unwrap();
            let at = |x: usize, y: usize| pixels[(y * 400 + x) * 4];
            assert_eq!(at(100, 500), 0);
            assert_eq!(at(350, 550), 255);
        });
        drop(requests);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn reports_invalid_files() {
        let path = temporary("invalid", b"not a pdf");
        let (_requests, mut events) = spawn(Input::File(path.clone()));
        assert!(matches!(block_on(events.next()), Some(Event::Failed(_))));
        std::fs::remove_file(path).unwrap();
    }
}
