// 릴리스 빌드에서는 콘솔 창을 띄우지 않는다.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod document;
mod docx;
mod editor;
mod files;
mod hwp;
mod input;
mod layout;
mod model;
mod pdf;
mod print;
mod touch;
mod ui;

use std::path::{Path, PathBuf};

use gpui::{
    App, Bounds, Focusable, QuitMode, TitlebarOptions, Window, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use gpui_platform::application;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use editor::Editor;
use hwp::HwpView;
use pdf::PdfView;

pub fn is_pdf(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

/// 편집기가 아니라 PDF 화면에서 여는 파일인지.
pub fn opens_in_viewer(path: &Path) -> bool {
    is_pdf(path) || hwp::is_hwp(path)
}

/// 문서의 링크에서 바로 열어도 되는 주소인지. 파일이나 프로그램을 여는 주소는 막는다.
pub fn is_web_link(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map_or_else(|| "문서".into(), |name| name.to_string_lossy().into_owned())
}

/// 인쇄 대화상자의 부모로 쓸 Win32 창 핸들. 얻지 못하면 0.
pub fn window_handle(window: &Window) -> isize {
    match HasWindowHandle::window_handle(window).map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
        _ => 0,
    }
}

/// `--print-to-pdf 입력 출력`: 창을 거쳐 PDF로 인쇄한 뒤 끝낸다.
fn print_to_pdf(input: PathBuf, output: PathBuf, cx: &mut App) {
    let done = if opens_in_viewer(&input) {
        print::save_pdf(
            file_name(&input),
            print::Content::Pdf(pdf::render::Input::File(input)),
            output,
        )
    } else {
        // 문서는 글자 배치에 창이 필요하다.
        let options = window_options(cx);
        let opened = cx.open_window(options, |_, cx| cx.new(Editor::new));
        let started = opened.and_then(|handle| {
            handle.update(cx, |editor, window, cx| {
                editor.load_path(&input, cx);
                match editor.load_error() {
                    Some(error) => Err(error),
                    None => Ok(editor.save_pdf(output, window)),
                }
            })
        });
        match started {
            Ok(Ok(done)) => done,
            Ok(Err(error)) => fail(&error),
            Err(error) => fail(&error.to_string()),
        }
    };
    cx.spawn(async move |cx| match done.await {
        Ok(Ok(())) => cx.update(|cx| cx.quit()),
        Ok(Err(error)) => fail(&error),
        Err(_) => fail("인쇄가 중단되었습니다"),
    })
    .detach();
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(1)
}

fn window_options(cx: &mut App) -> WindowOptions {
    let bounds = Bounds::centered(None, size(px(1200.), px(850.)), cx);
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("OneDocs".into()),
            // 제목 표시줄은 직접 그린다.
            appears_transparent: true,
            ..Default::default()
        }),
        ..Default::default()
    }
}

/// 문서 편집 창. `path`가 없으면 빈 문서다.
pub fn open_editor_window(path: Option<PathBuf>, cx: &mut App) {
    let options = window_options(cx);
    let opened = cx.open_window(options, |window, cx| {
        let editor = cx.new(Editor::new);
        if let Some(path) = path {
            editor.update(cx, |editor, cx| editor.load_path(&path, cx));
        }
        let closing = editor.clone();
        window.on_window_should_close(cx, move |window, cx| {
            closing.update(cx, |editor, cx| editor.should_close(window, cx))
        });
        window.focus(&editor.focus_handle(cx), cx);
        editor
    });
    if let Err(error) = opened {
        eprintln!("창을 열 수 없습니다: {error}");
    }
}

pub fn open_pdf_window(path: PathBuf, cx: &mut App) {
    let options = window_options(cx);
    let opened = cx.open_window(options, |window, cx| {
        let view = cx.new(|cx| PdfView::new(path, cx));
        let closing = view.clone();
        window.on_window_should_close(cx, move |window, cx| {
            closing.update(cx, |view, cx| view.should_close(window, cx))
        });
        window.focus(&view.focus_handle(cx), cx);
        view
    });
    if let Err(error) = opened {
        eprintln!("창을 열 수 없습니다: {error}");
    }
}

/// 파일 종류에 맞는 창으로 연다.
pub fn open_in_window(path: PathBuf, cx: &mut App) {
    if hwp::is_hwp(&path) {
        open_hwp_window(path, cx)
    } else if is_pdf(&path) {
        open_pdf_window(path, cx)
    } else {
        open_editor_window(Some(path), cx)
    }
}

pub fn open_hwp_window(path: PathBuf, cx: &mut App) {
    let options = window_options(cx);
    let opened = cx.open_window(options, |window, cx| {
        let view = cx.new(|cx| HwpView::new(path, cx));
        let closing = view.clone();
        window.on_window_should_close(cx, move |window, cx| {
            closing.update(cx, |view, cx| view.should_close(window, cx))
        });
        window.focus(&view.focus_handle(cx), cx);
        view
    });
    if let Err(error) = opened {
        eprintln!("창을 열 수 없습니다: {error}");
    }
}

fn main() {
    application()
        .with_quit_mode(QuitMode::LastWindowClosed)
        .run(|cx: &mut App| {
            editor::bind_keys(cx);
            pdf::bind_keys(cx);
            hwp::bind_keys(cx);
            input::bind_keys(cx);
            let mut arguments = std::env::args_os().skip(1).map(PathBuf::from);
            let first = arguments.next();
            if first.as_deref() == Some(Path::new("--print-to-pdf")) {
                match (arguments.next(), arguments.next()) {
                    (Some(input), Some(output)) => {
                        let output = std::path::absolute(&output).unwrap_or(output);
                        return print_to_pdf(input, output, cx);
                    }
                    _ => fail("사용법: onedocs --print-to-pdf 입력 출력.pdf"),
                }
            }
            // 명령줄로 받은 파일을 연다.
            match first {
                Some(path) if opens_in_viewer(&path) => open_in_window(path, cx),
                path => open_editor_window(path, cx),
            }
            cx.activate(true);
        });
}
