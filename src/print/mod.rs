//! 인쇄. 화면에서는 미리보기가 있는 Windows 인쇄 창을 열고,
//! 명령줄에서는 "Microsoft Print to PDF"로 파일에 저장한다.

mod d2d;
mod dialog;
pub mod page;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, mpsc},
    thread,
    time::{Duration, Instant},
};

use futures::{StreamExt, channel::mpsc::UnboundedReceiver, channel::oneshot, executor::block_on};
use gpui::{Context, Window};
use windows::{
    Win32::{
        Graphics::{Direct2D::Common::D2D_SIZE_F, Dxgi::IDXGISurface},
        Storage::Xps::Printing::{
            IPrintDocumentPackageTarget, IPrintDocumentPackageTargetFactory,
            PrintDocumentPackageTargetFactory,
        },
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
            STGM_CREATE, STGM_SHARE_DENY_NONE, STGM_WRITE,
        },
        UI::Shell::SHCreateStreamOnFileEx,
    },
    core::HSTRING,
};

use crate::pdf::render::{self, Event, Input, Request};
use d2d::{Canvas, Devices, placement};
use page::Page;

/// 인쇄할 때 PDF를 그리는 해상도.
const PRINT_DPI: f32 = 300.;
const PDF_PRINTER: &str = "Microsoft Print to PDF";

pub enum Content {
    /// 배치를 마친 문서 쪽들.
    Document(Arc<Vec<Page>>),
    Pdf(Input),
}

#[derive(Debug, PartialEq)]
pub enum Outcome {
    Printed,
    Cancelled,
}

/// PDF 렌더링 스레드와의 연결.
struct PdfPages {
    /// 쪽 크기 (96 DPI 픽셀).
    sizes: Vec<(f32, f32)>,
    renderer: Mutex<(mpsc::Sender<Vec<Request>>, UnboundedReceiver<Event>)>,
}

enum Pages {
    Document(Arc<Vec<Page>>),
    Pdf(PdfPages),
}

/// 인쇄할 준비가 된 쪽들. 여러 스레드에서 그릴 수 있다.
pub struct Job {
    pages: Pages,
}

fn text(error: windows::core::Error) -> String {
    error.message()
}

impl Job {
    /// PDF는 여기서 읽으므로 UI 스레드 밖에서 부르는 편이 좋다.
    async fn prepare(content: Content) -> Result<Self, String> {
        let pages = match content {
            Content::Document(pages) => Pages::Document(pages),
            Content::Pdf(input) => {
                let (requests, mut events) = render::spawn(input);
                let sizes = match events.next().await {
                    Some(Event::Opened(sizes)) => sizes,
                    Some(Event::Failed(message)) => return Err(message),
                    _ => return Err("PDF를 읽지 못했습니다".into()),
                };
                Pages::Pdf(PdfPages {
                    sizes: sizes
                        .into_iter()
                        .map(|(w, h)| (w * 96. / 72., h * 96. / 72.))
                        .collect(),
                    renderer: Mutex::new((requests, events)),
                })
            }
        };
        let job = Self { pages };
        if job.count() == 0 {
            return Err("인쇄할 쪽이 없습니다".into());
        }
        Ok(job)
    }

    fn count(&self) -> usize {
        match &self.pages {
            Pages::Document(pages) => pages.len(),
            Pages::Pdf(pdf) => pdf.sizes.len(),
        }
    }

    /// 쪽 크기 (96 DPI 픽셀).
    fn size(&self, index: usize) -> Option<(f32, f32)> {
        match &self.pages {
            Pages::Document(pages) => pages.get(index).map(|p| (p.width, p.height)),
            Pages::Pdf(pdf) => pdf.sizes.get(index).copied(),
        }
    }

    /// 첫 쪽이 가로 방향인지.
    fn landscape(&self) -> bool {
        self.size(0).is_some_and(|(w, h)| w > h)
    }

    /// 쪽 내용을 그린다. `pixels`는 쪽의 96 DPI 픽셀 하나에 대응하는 출력 픽셀 수.
    fn draw(&self, canvas: &mut Canvas, index: usize, pixels: f32) -> Result<(), String> {
        let size = self.size(index).ok_or("없는 쪽입니다")?;
        match &self.pages {
            Pages::Document(pages) => {
                for op in &pages[index].ops {
                    canvas.draw(op).map_err(text)?;
                }
            }
            Pages::Pdf(pdf) => {
                let request = Request {
                    page: index,
                    scale: pixels * 96. / 72.,
                };
                let image = {
                    let mut renderer =
                        pdf.renderer.lock().map_err(|_| "렌더링이 중단되었습니다")?;
                    renderer
                        .0
                        .send(vec![request])
                        .map_err(|_| "렌더링이 중단되었습니다")?;
                    loop {
                        match block_on(renderer.1.next()) {
                            Some(Event::Page(done, image)) if done == request => break image,
                            Some(Event::Page(..)) => {}
                            _ => return Err("렌더링이 중단되었습니다".into()),
                        }
                    }
                };
                let image = image.ok_or_else(|| format!("{}쪽을 그리지 못했습니다", index + 1))?;
                let bytes = image.as_bytes(0).ok_or("빈 그림입니다")?;
                let pixels = image.size(0);
                canvas
                    .bitmap(
                        [0., 0., size.0, size.1],
                        pixels.width.0 as u32,
                        pixels.height.0 as u32,
                        bytes,
                    )
                    .map_err(text)?;
            }
        }
        Ok(())
    }

    /// 쪽을 용지에 놓아 현재 대상에 그린다.
    fn paint(
        &self,
        canvas: &mut Canvas,
        index: usize,
        paper: (f32, f32),
        zoom: f32,
        pixels: f32,
    ) -> Result<(), String> {
        let size = self.size(index).ok_or("없는 쪽입니다")?;
        let transform = placement(size, paper, zoom);
        // 변환의 크기 부분이 쪽 픽셀 하나의 크기다.
        let scale = transform.M11.abs().max(transform.M12.abs());
        // SAFETY: BeginDraw 뒤에 호출되며 클립은 아래에서 해제한다.
        unsafe {
            canvas.context.SetTransform(&transform);
            canvas.context.PushAxisAlignedClip(
                &windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                    left: 0.,
                    top: 0.,
                    right: size.0,
                    bottom: size.1,
                },
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_ALIASED,
            );
        }
        let result = self.draw(canvas, index, scale * pixels);
        // SAFETY: 위에서 넣은 클립을 꺼낸다.
        unsafe {
            canvas.context.PopAxisAlignedClip();
        }
        result
    }

    /// 미리보기 한 장. `area`는 표면의 크기(DIP), `zoom`은 용지에 대한 배율.
    fn preview(
        &self,
        devices: &Devices,
        index: usize,
        paper: (f32, f32),
        zoom: f32,
        area: (f32, f32),
        dpi: f32,
    ) -> Result<IDXGISurface, String> {
        let context = devices.context().map_err(text)?;
        let pixel = |length: f32| (length * dpi / 96.).ceil().clamp(1., 8192.) as u32;
        let (surface, target) = devices
            .surface(&context, pixel(area.0), pixel(area.1), dpi)
            .map_err(text)?;
        let mut canvas = Canvas::new(devices, &context);
        // SAFETY: 대상 설정, 그리기, 끝내기를 순서대로 한다.
        unsafe {
            context.SetTarget(&target);
            context.SetDpi(dpi, dpi);
            context.BeginDraw();
            context.Clear(Some(&d2d::color(0xffffff)));
        }
        let drawn = self.paint(&mut canvas, index, paper, zoom, dpi / 96.);
        // SAFETY: 위의 BeginDraw를 끝낸다.
        unsafe {
            context.EndDraw(None, None).map_err(text)?;
            context.SetTarget(None);
        }
        drawn.map(|()| surface)
    }

    /// 고른 쪽들을 인쇄 대상에 보낸다.
    fn send(
        &self,
        devices: &Devices,
        target: &IPrintDocumentPackageTarget,
        pages: &[usize],
        paper: impl Fn(usize) -> (f32, f32),
    ) -> Result<(), String> {
        // SAFETY: 장치와 대상은 유효하다.
        let control = unsafe {
            devices
                .d2d
                .CreatePrintControl(&devices.imaging, target, None)
        }
        .map_err(text)?;
        let added = pages.iter().try_for_each(|&index| {
            let paper = paper(index);
            let context = devices.context().map_err(text)?;
            let mut canvas = Canvas::new(devices, &context);
            // SAFETY: 명령 목록에 한 쪽을 기록한다.
            let list = unsafe {
                let list = context.CreateCommandList().map_err(text)?;
                context.SetTarget(&list);
                context.BeginDraw();
                list
            };
            let drawn = self.paint(&mut canvas, index, paper, 1., PRINT_DPI / 96.);
            // SAFETY: 기록을 끝내고 인쇄 작업에 넣는다.
            unsafe {
                context.EndDraw(None, None).map_err(text)?;
                drawn?;
                list.Close().map_err(text)?;
                control
                    .AddPage(
                        &list,
                        D2D_SIZE_F {
                            width: paper.0,
                            height: paper.1,
                        },
                        None,
                        None,
                        None,
                    )
                    .map_err(text)
            }
        });
        // 실패해도 작업은 닫아야 한다.
        // SAFETY: 위에서 만든 인쇄 제어 객체다.
        let closed = unsafe { control.Close() }.map_err(text);
        added.and(closed)
    }

    /// "Microsoft Print to PDF"로 파일에 저장하고, 다 쓰일 때까지 기다린다.
    fn save(&self, name: &str, path: &Path) -> Result<(), String> {
        let _ = std::fs::remove_file(path);
        let devices = Devices::new().map_err(text)?;
        // 스트림 참조는 이 블록에서 모두 놓는다. 그래야 인쇄가 끝날 때 파일이 닫힌다.
        // SAFETY: 문자열은 호출 동안 유효하다.
        unsafe {
            let stream = SHCreateStreamOnFileEx(
                &HSTRING::from(path),
                (STGM_CREATE | STGM_WRITE | STGM_SHARE_DENY_NONE).0,
                0,
                true,
                None,
            )
            .map_err(text)?;
            let factory: IPrintDocumentPackageTargetFactory = CoCreateInstance(
                &PrintDocumentPackageTargetFactory,
                None,
                CLSCTX_INPROC_SERVER,
            )
            .map_err(text)?;
            let target = factory
                .CreateDocumentPackageTargetForPrintJob(
                    &HSTRING::from(PDF_PRINTER),
                    &HSTRING::from(name),
                    &stream,
                    None,
                )
                .map_err(text)?;
            let pages: Vec<usize> = (0..self.count()).collect();
            // 파일에는 쪽 크기 그대로의 용지를 쓴다.
            self.send(&devices, &target, &pages, |i| {
                self.size(i).unwrap_or((794., 1123.))
            })?;
        }
        // 스풀러가 비동기로 쓰므로 PDF의 끝 표시가 나타날 때까지 기다린다.
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(120) {
            thread::sleep(Duration::from_millis(250));
            if let Ok(bytes) = std::fs::read(path)
                && bytes.trim_ascii_end().ends_with(b"%%EOF")
            {
                return Ok(());
            }
        }
        Err("PDF 저장이 끝나지 않았습니다".into())
    }
}

/// 파일로 인쇄하는 스레드를 시작한다.
pub fn save_pdf(
    name: String,
    content: Content,
    path: PathBuf,
) -> oneshot::Receiver<Result<(), String>> {
    let (sender, receiver) = oneshot::channel();
    thread::spawn(move || {
        // SAFETY: 새 스레드에서 한 번 COM을 초기화한다.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let result = block_on(Job::prepare(content)).and_then(|job| job.save(&name, &path));
        let _ = sender.send(result);
    });
    receiver
}

/// 미리보기가 있는 인쇄 창을 열고, 안내할 말을 `report`로 알려 준다.
pub fn open_dialog<V: 'static>(
    name: String,
    content: Content,
    window: &mut Window,
    cx: &mut Context<V>,
    report: fn(&mut V, Option<String>, &mut Context<V>),
) {
    let owner = crate::window_handle(window);
    // 창을 여는 호출은 화면 상태를 빌리지 않은 비동기 작업에서 한다.
    cx.spawn(async move |this, cx| {
        let opened = async {
            let job = Arc::new(Job::prepare(content).await?);
            let (shown, done) = dialog::show(owner, name, job).map_err(text)?;
            if !shown.await.map_err(text)? {
                return Err("인쇄 창을 열 수 없습니다".to_string());
            }
            Ok(done)
        }
        .await;
        let message = match opened {
            Ok(done) => match done.await {
                Ok(Ok(Outcome::Printed)) => Some("인쇄를 보냈습니다".into()),
                // 창을 닫았거나 새 인쇄 요청이 이전 것을 대신한 경우.
                Ok(Ok(Outcome::Cancelled)) | Err(_) => None,
                Ok(Err(error)) => Some(format!("인쇄하지 못했습니다: {error}")),
            },
            Err(error) => Some(format!("인쇄하지 못했습니다: {error}")),
        };
        this.update(cx, |this, cx| report(this, message, cx)).ok();
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::{page::Op, *};

    /// 인쇄 창이 미리보기를 요청할 때와 같은 경로로 표면에 그린다.
    #[test]
    fn draws_a_preview_surface() {
        // SAFETY: 시험 스레드에서 COM을 초기화한다.
        let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let page = Page {
            width: 794.,
            height: 1123.,
            ops: vec![Op::Fill {
                area: [10., 10., 100., 50.],
                color: 0x2563eb,
            }],
        };
        let job = block_on(Job::prepare(Content::Document(Arc::new(vec![page])))).unwrap();
        let devices = Devices::new().unwrap();
        let surface = job
            .preview(&devices, 0, (816., 1056.), 0.5, (408., 528.), 144.)
            .unwrap();
        // SAFETY: 방금 만든 표면의 설명을 읽는다.
        let description = unsafe { surface.GetDesc() }.unwrap();
        assert_eq!((description.Width, description.Height), (612, 792));
        assert!(
            job.preview(&devices, 1, (816., 1056.), 0.5, (408., 528.), 144.)
                .is_err()
        );
    }

    #[test]
    fn rotates_pages_to_fit_the_paper() {
        let turned = placement((1123., 794.), (794., 1123.), 1.);
        // 가로 쪽의 왼쪽 위는 세로 용지의 오른쪽 위로 간다.
        assert_eq!((turned.M31, turned.M32, turned.M12), (794., 0., 1.));
        let shrunk = placement((1000., 2000.), (500., 1000.), 2.);
        assert_eq!((shrunk.M11, shrunk.M31, shrunk.M32), (1., 0., 0.));
    }
}
