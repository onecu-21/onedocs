//! HWP·HWPX 문서. 열람과 편집은 `view`, 인쇄와 PDF 변환은 이 파일이 맡는다.
//!
//! 읽기와 쪽 배치, 글 고치기는 rhwp가 한다. 인쇄와 PDF 저장은 쪽을 PDF로 바꿔 기존 PDF 경로를 쓴다.

mod engine;
mod raster;
mod view;

pub use view::{HwpView, bind_keys};

use std::{
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
    sync::Arc,
    thread,
};

use futures::channel::oneshot;
use rhwp::{DocumentCore, renderer::pdf::PdfExportOptions};

/// 읽기와 배치는 깊게 재귀할 수 있어, 이 모듈을 부르는 스레드에 주는 스택 크기.
pub const STACK_SIZE: usize = 32 * 1024 * 1024;

pub fn is_hwp(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("hwp") || extension.eq_ignore_ascii_case("hwpx")
    })
}

pub struct Hwp {
    core: DocumentCore,
    options: PdfExportOptions,
}

impl Hwp {
    pub fn open(bytes: &[u8]) -> Result<Self, String> {
        let core = catch_unwind(|| DocumentCore::from_bytes(bytes))
            .map_err(|_| "한글 문서를 해석하지 못했습니다".to_string())?
            .map_err(|error| format!("한글 문서를 읽지 못했습니다: {error}"))?;
        let options = PdfExportOptions {
            // 기본값인 D2Coding은 Windows에 없는 글꼴이다.
            fallback_mono: "GulimChe".into(),
            ..Default::default()
        };
        Ok(Self { core, options })
    }

    /// 쪽마다의 (너비, 높이). PDF 포인트 단위.
    pub fn sizes(&self) -> Result<Vec<(f32, f32)>, String> {
        let sizes = catch_unwind(AssertUnwindSafe(|| {
            (0..self.core.page_count())
                .map(|page| {
                    let info = self.core.get_page_info_native(page).ok()?;
                    let info: serde_json::Value = serde_json::from_str(&info).ok()?;
                    // 96 DPI 픽셀을 포인트로.
                    let side = |name: &str| Some(info.get(name)?.as_f64()? as f32 * 0.75);
                    Some((side("width")?, side("height")?))
                })
                .collect::<Option<Vec<_>>>()
        }))
        .ok()
        .flatten()
        .ok_or("한글 문서의 쪽 정보를 읽지 못했습니다")?;
        if sizes.is_empty() {
            return Err("쪽이 없는 문서입니다".into());
        }
        Ok(sizes)
    }

    /// 고른 쪽들(0부터)을 담은 PDF.
    pub fn pdf(&self, pages: &[u32]) -> Result<Vec<u8>, String> {
        catch_unwind(AssertUnwindSafe(|| {
            self.core
                .render_pages_pdf_native_with_options(pages, &self.options)
        }))
        .map_err(|_| "쪽을 PDF로 바꾸지 못했습니다".to_string())?
        .map_err(|error| format!("쪽을 PDF로 바꾸지 못했습니다: {error}"))
    }

    /// 문서 전체를 담은 PDF.
    pub fn whole_pdf(&self) -> Result<Vec<u8>, String> {
        let pages: Vec<u32> = (0..self.core.page_count()).collect();
        self.pdf(&pages)
    }
}

/// 문서 전체를 PDF 파일로 저장하는 스레드를 시작한다.
pub fn export(bytes: Arc<Vec<u8>>, path: PathBuf) -> oneshot::Receiver<Result<(), String>> {
    let (sender, receiver) = oneshot::channel();
    let started = thread::Builder::new()
        .stack_size(STACK_SIZE)
        .spawn(move || {
            let result = Hwp::open(&bytes)
                .and_then(|document| document.whole_pdf())
                .and_then(|pdf| crate::files::write_atomic(&path, &pdf).map_err(|e| e.to_string()));
            let _ = sender.send(result);
        });
    // 스레드를 만들지 못하면 보내는 쪽이 버려져, 받는 쪽이 중단으로 안다.
    if let Err(error) = started {
        eprintln!("저장 스레드를 만들 수 없습니다: {error}");
    }
    receiver
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_extensions() {
        assert!(is_hwp(Path::new("가.HWP")));
        assert!(is_hwp(Path::new("가.hwpx")));
        assert!(!is_hwp(Path::new("가.docx")));
    }

    #[test]
    fn rejects_invalid_files() {
        assert!(Hwp::open(b"not a document").is_err());
        assert!(Hwp::open(b"").is_err());
    }
}
