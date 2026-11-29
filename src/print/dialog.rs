//! 미리보기가 있는 Windows 인쇄 창.
//!
//! 창은 인쇄 작업을 요청하면서 쪽 공급자(`PageSource`)를 받아 간다. 공급자는 창이 달라는
//! 쪽을 미리보기 표면에 그리고, 인쇄를 누르면 같은 쪽들을 프린터로 보낸다.

use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, Mutex},
};

use futures::channel::oneshot;
use windows::{
    Foundation::TypedEventHandler,
    Graphics::Printing::{
        IPrintDocumentSource, IPrintDocumentSource_Impl, PrintManager, PrintOrientation, PrintTask,
        PrintTaskCompletedEventArgs, PrintTaskCompletion, PrintTaskOptions,
        PrintTaskRequestedEventArgs, PrintTaskSourceRequestedHandler, StandardPrintTaskOptions,
    },
    Win32::{
        Foundation::{E_FAIL, E_UNEXPECTED, HWND},
        Graphics::Printing::{FinalPageCount, IPrintPreviewDxgiPackageTarget},
        Storage::Xps::Printing::IPrintDocumentPackageTarget,
        System::WinRT::Printing::{
            IPrintDocumentPageSource, IPrintDocumentPageSource_Impl, IPrintManagerInterop,
            IPrintPreviewPageCollection, IPrintPreviewPageCollection_Impl,
        },
    },
    core::{HSTRING, IInspectable, Interface, Ref, Result, factory},
};
use windows_core::{IUnknownImpl, implement};
use windows_future::IAsyncOperation;

use super::{Job, Outcome, d2d::Devices};

/// 미리보기 표면의 해상도.
const PREVIEW_DPI: f32 = 144.;
/// 창이 특정 쪽을 지정하지 않을 때의 값.
const ANY_PAGE: u32 = u32::MAX;

type Reply = Arc<Mutex<Option<oneshot::Sender<std::result::Result<Outcome, String>>>>>;

fn answer(reply: &Reply, result: std::result::Result<Outcome, String>) {
    if let Ok(mut slot) = reply.lock()
        && let Some(sender) = slot.take()
    {
        let _ = sender.send(result);
    }
}

fn failure(message: String) -> windows::core::Error {
    windows::core::Error::new(E_FAIL, message)
}

/// 인쇄 설정의 용지 크기 (DIP).
fn paper_size(options: &IInspectable) -> Result<(f32, f32)> {
    let size = options
        .cast::<PrintTaskOptions>()?
        .GetPageDescription(1)?
        .PageSize;
    Ok((size.Width, size.Height))
}

/// 사용자가 고른 쪽 (0부터). 고르지 않았으면 전부.
fn chosen_pages(options: &IInspectable, count: usize) -> Vec<usize> {
    let ranges = options
        .cast::<PrintTaskOptions>()
        .and_then(|options| options.CustomPageRanges())
        .and_then(|ranges| {
            (0..ranges.Size()?)
                .map(|i| {
                    let range = ranges.GetAt(i)?;
                    Ok((range.FirstPageNumber()?, range.LastPageNumber()?))
                })
                .collect::<Result<Vec<_>>>()
        })
        .unwrap_or_default();
    if ranges.is_empty() {
        return (0..count).collect();
    }
    ranges
        .into_iter()
        .flat_map(|(first, last)| {
            let first = usize::try_from(first.max(1)).unwrap_or(1) - 1;
            let last = usize::try_from(last.max(0)).unwrap_or(0).min(count);
            first..last
        })
        .collect()
}

struct Preview {
    devices: Option<Devices>,
    target: Option<IPrintPreviewDxgiPackageTarget>,
    /// 용지 크기 (DIP).
    paper: (f32, f32),
}

#[implement(
    IPrintDocumentSource,
    IPrintDocumentPageSource,
    IPrintPreviewPageCollection
)]
struct PageSource {
    job: Arc<Job>,
    state: Mutex<Preview>,
}

impl PageSource {
    fn state(&self) -> Result<std::sync::MutexGuard<'_, Preview>> {
        self.state.lock().map_err(|_| E_UNEXPECTED.into())
    }
}

impl Preview {
    /// 처음 쓸 때 만든다. COM 객체는 잠금을 쥔 동안에만 사용한다.
    fn devices(&mut self) -> Result<&Devices> {
        if self.devices.is_none() {
            self.devices = Some(Devices::new()?);
        }
        self.devices.as_ref().ok_or_else(|| E_UNEXPECTED.into())
    }
}

impl IPrintDocumentSource_Impl for PageSource_Impl {}

impl IPrintDocumentPageSource_Impl for PageSource_Impl {
    fn GetPreviewPageCollection(
        &self,
        package: Ref<IPrintDocumentPackageTarget>,
    ) -> Result<IPrintPreviewPageCollection> {
        // SAFETY: 요청하는 인터페이스의 식별자를 그대로 넘긴다.
        let target: IPrintPreviewDxgiPackageTarget = unsafe {
            package
                .ok()?
                .GetPackageTarget(&IPrintPreviewDxgiPackageTarget::IID)?
        };
        self.state()?.target = Some(target);
        Ok(self.to_interface())
    }

    fn MakeDocument(
        &self,
        options: Ref<IInspectable>,
        package: Ref<IPrintDocumentPackageTarget>,
    ) -> Result<()> {
        let options = options.ok()?;
        let paper = paper_size(options)?;
        let pages = chosen_pages(options, self.job.count());
        let mut state = self.state()?;
        let devices = state.devices()?;
        self.job
            .send(devices, package.ok()?, &pages, |_| paper)
            .map_err(failure)
    }
}

impl IPrintPreviewPageCollection_Impl for PageSource_Impl {
    fn Paginate(&self, _: u32, options: Ref<IInspectable>) -> Result<()> {
        let paper = paper_size(options.ok()?)?;
        let target = {
            let mut state = self.state()?;
            state.paper = paper;
            state.target.clone()
        };
        let target = target.ok_or_else(|| windows::core::Error::from(E_UNEXPECTED))?;
        // SAFETY: 미리보기 대상은 창이 준 것이다.
        unsafe {
            target.SetJobPageCount(FinalPageCount, self.job.count() as u32)?;
        }
        Ok(())
    }

    fn MakePage(&self, desired: u32, width: f32, height: f32) -> Result<()> {
        let number = if desired == ANY_PAGE { 1 } else { desired };
        let (target, paper) = {
            let state = self.state()?;
            (state.target.clone(), state.paper)
        };
        let target = target.ok_or_else(|| windows::core::Error::from(E_UNEXPECTED))?;
        if !(width >= 1. && height >= 1. && paper.0 >= 1.) {
            return Ok(());
        }
        let zoom = width / paper.0;
        // 표면을 넘기기 전에 잠금을 푼다.
        let surface = self
            .job
            .preview(
                self.state()?.devices()?,
                number as usize - 1,
                paper,
                zoom,
                (width, height),
                PREVIEW_DPI,
            )
            .map_err(failure)?;
        // SAFETY: 다 그린 표면을 넘긴다.
        unsafe { target.DrawPage(number, &surface, PREVIEW_DPI, PREVIEW_DPI) }
    }
}

thread_local! {
    /// 창마다 등록해 둔 인쇄 요청 처리기. 창에는 하나만 등록할 수 있다.
    static HANDLERS: RefCell<HashMap<isize, i64>> = RefCell::new(HashMap::new());
}

/// (창이 열렸는지, 인쇄 작업의 결과)
pub type Shown = (
    IAsyncOperation<bool>,
    oneshot::Receiver<std::result::Result<Outcome, String>>,
);

/// 인쇄 창을 연다. UI 스레드에서, 화면 상태를 빌리지 않은 상태로 호출해야 한다.
pub fn show(owner: isize, name: String, job: Arc<Job>) -> Result<Shown> {
    let window = HWND(owner as *mut std::ffi::c_void);
    let (sender, receiver) = oneshot::channel();
    let reply: Reply = Arc::new(Mutex::new(Some(sender)));
    let interop = factory::<PrintManager, IPrintManagerInterop>()?;
    // SAFETY: `window`는 이 프로세스의 창 핸들이다.
    let manager: PrintManager = unsafe { interop.GetForWindow(window)? };
    if let Some(previous) = HANDLERS.with_borrow_mut(|handlers| handlers.remove(&owner)) {
        manager.RemovePrintTaskRequested(previous)?;
    }

    let title = HSTRING::from(name);
    let landscape = job.landscape();
    let requested =
        TypedEventHandler::<PrintManager, PrintTaskRequestedEventArgs>::new(move |_, arguments| {
            let request = arguments.ok()?.Request()?;
            let job = job.clone();
            let source = PrintTaskSourceRequestedHandler::new(move |arguments| {
                let source: IPrintDocumentSource = PageSource {
                    job: job.clone(),
                    state: Mutex::new(Preview {
                        devices: None,
                        target: None,
                        paper: (0., 0.),
                    }),
                }
                .into();
                arguments.ok()?.SetSource(&source)
            });
            let task = request.CreatePrintTask(&title, &source)?;
            // 일부 프린터가 지원하지 않는 설정은 없어도 인쇄할 수 있다.
            if let Ok(options) = task.Options() {
                if landscape {
                    let _ = options.SetOrientation(PrintOrientation::Landscape);
                }
                let _ = options
                    .PageRangeOptions()
                    .and_then(|ranges| ranges.SetAllowCustomSetOfPages(true));
                let _ = options.DisplayedOptions().and_then(|displayed| {
                    displayed.Append(&StandardPrintTaskOptions::CustomPageRanges()?)
                });
            }
            let reply = reply.clone();
            task.Completed(
                &TypedEventHandler::<PrintTask, PrintTaskCompletedEventArgs>::new(
                    move |_, arguments| {
                        let completion = arguments.ok()?.Completion()?;
                        answer(
                            &reply,
                            match completion {
                                PrintTaskCompletion::Submitted => Ok(Outcome::Printed),
                                PrintTaskCompletion::Failed => {
                                    Err("프린터가 작업을 처리하지 못했습니다".into())
                                }
                                _ => Ok(Outcome::Cancelled),
                            },
                        );
                        Ok(())
                    },
                ),
            )?;
            Ok(())
        });
    let token = manager.PrintTaskRequested(&requested)?;
    HANDLERS.with_borrow_mut(|handlers| handlers.insert(owner, token));
    // SAFETY: 위와 같은 창 핸들이다.
    let shown = unsafe { interop.ShowPrintUIForWindowAsync(window)? };
    Ok((shown, receiver))
}
