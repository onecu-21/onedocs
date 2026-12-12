# onedocs

English · [한국어](README.ko-KR.md)

A document editor, and a PDF and Hangul document viewer, for Windows. Built with Rust and [GPUI](https://github.com/zed-industries/zed). The interface is in Korean.

> ⚠️ **Early development.** Compatibility of saved `.docx` files with Microsoft Word has not been verified yet. Use copies of important files.

## Features

### Documents (docx)

- Open, edit, save. Korean (IME) input
- `Ctrl`+click to follow links and bookmarks
- Formatting ribbon: font, size, bold, italic, underline, strikethrough, highlight, text color, alignment, indent, line spacing
- Tables (editing inside cells), images, headers and footers, page numbers, display of sections and columns
- Unmodified paragraphs are saved as their original XML, so unsupported elements are preserved
- A `.bak` backup the first time the original is overwritten

### PDF

- Viewing: zoom, fit width, page navigation
- Text selection and copy, web links and in-document links
- Page editing: delete, rotate, reorder, merge, extract
- Annotations: highlighter (on selected text), pen (5 colors, 3 widths, finger drawing too), notes, text boxes, signatures (drawn or image)
- Form filling: text fields, checkboxes, radio buttons, choice lists

### Hangul (hwp, hwpx)

- Viewing: zoom, fit width, page navigation
- Text editing: input in the body and in table cells (Korean IME), delete, split and join paragraphs, select, copy, cut, paste, undo
- Saving defaults to **Save As** (`name-수정.hwp`). Overwriting the original makes a `.bak` backup.
- Print, save as PDF
- Reading, page layout and editing use [rhwp](https://github.com/edwardkim/rhwp). Fonts and line breaks may differ from Hangul (Hancom Office), and **opening saved files in Hancom Office has not been verified yet.**
- Not yet supported: changing formatting (font, bold and so on), editing text in paragraphs with inline images or footnotes, adding table rows or columns, editing headers and footers

### Touchscreen

- One finger: tap clicks, drag scrolls (with inertia), double tap selects a word (hwp and table cell editing)
- Long press: selects the word there; keep holding and drag to extend the selection (PDF text, hwp body)
- Pinch and spread: zoom (PDF, hwp)
- When the last input was touch, buttons grow, and copy/paste (PDF, hwp) and a "Keyboard" (Windows touch keyboard) button appear.
- Works through `patches/gpui_windows`, which adds touch input to GPUI's Windows layer. Touchscreen support was tested on Windows 11.
- Not there yet: handles for dragging the selection, a long-press menu, pinch zoom in the docx editor (it has no page zoom)

### Printing

- Windows print dialog with preview
- Save as PDF from the command line

## Not yet supported

- The real appearance of charts and equations, footnote and comment contents, tracked changes
- Editing inside headers, footers and text boxes; adding and removing table rows and columns
- Choosing paragraph styles, setting bullets and numbering, justified alignment
- Password-protected documents (PDF, Hangul), search
- On PCs without the Hancom equation font (HyhwpEQ), characters in that font (shown as □ or another shape)
- Following links inside hwp documents and selecting text (copying on screen uses the same selection as editing)
- Certificate-based digital signatures. Editing a PDF invalidates its existing digital signatures.

Details and future plans are in [PLAN.md](PLAN.md) (in Korean).

## Download

Get it from the [Nightly build](https://github.com/onecu-21/onedocs/releases/tag/nightly), a development version built from the latest code every night.

| File | Purpose |
|---|---|
| `onedocs-nightly-windows-x64.msi` | Installer. Installs for the current user only; no administrator rights needed. Creates Start menu and desktop shortcuts and registers `.docx`, `.pdf`, `.hwp` and `.hwpx` in the "Default apps" list. If the "Use as default app" checkbox on the install screen (on by default) stays checked, onedocs becomes the default for extensions no other program has claimed; if you have already chosen a default app, change it in Windows Settings (on first install, that screen is opened for you). If already installed, it closes the running app and updates to the new version. |
| `onedocs-nightly-windows-x64.exe` | Run without installing |
| `onedocs-nightly-windows-x64.zip` | Executable and licenses |
| `onedocs-nightly-android.apk` | Android app (view PDF, Hangul and docx; annotate and save PDFs; write docx). Source: [onedocs-tauri](https://github.com/onecu-21/onedocs-tauri). Installing requires allowing "apps from unknown sources". |

The builds are not code-signed, so SmartScreen may warn, and PCs with Smart App Control on may block them. Licenses of external libraries are in `THIRD-PARTY-LICENSES.txt`.

## Build

### Requirements

- Windows 11 (the environment used for development and testing)
- [Rust](https://rustup.rs) — `rust-toolchain.toml` sets the version.
- The **C++ build tools** from Visual Studio Build Tools and the Windows SDK
- Git

### Run

Run in PowerShell.

```powershell
git clone https://github.com/onecu-21/onedocs
cd onedocs
cargo run --release                      # empty document
cargo run --release -- file.docx         # open a document
cargo run --release -- file.pdf          # open a PDF
cargo run --release -- file.hwp          # open a Hangul document (.hwpx too)
cargo run --release -- --print-to-pdf input.docx output.pdf
```

The first build takes a while because it downloads GPUI (the Zed repository).

> If Git Bash gives link errors, the `link.exe` that ships with Git may be found first. Build from PowerShell.

### Checks

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
```

`DOCX_Feature_Lab.docx` is a test document made with synthetic data.

## Main shortcuts

| Action | Shortcut |
|---|---|
| Open, save, save as, print | `Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`, `Ctrl+P` |
| Undo, redo | `Ctrl+Z`, `Ctrl+Y` |
| Bold, italic, underline | `Ctrl+B`, `Ctrl+I`, `Ctrl+U` |
| Align left, center, right | `Ctrl+L`, `Ctrl+E`, `Ctrl+R` |
| PDF page editing, annotation | `Ctrl+E`, `Ctrl+M` |

## Code structure

| Path | Contents |
|---|---|
| `src/editor.rs` | Document editing screen |
| `src/document*`, `src/model.rs` | Document model, editing, formatting |
| `src/docx/` | docx reading and writing |
| `src/layout/` | Paragraph, table and page layout |
| `src/pdf/` | PDF viewing, page editing, annotations, forms |
| `src/hwp/` | hwp/hwpx editing screen (`view`), rhwp editing engine (`engine`), page drawing (`raster`), printing and PDF conversion |
| `src/print/` | Printing and preview |
| `src/ui.rs`, `src/input.rs`, `src/files.rs` | Shared UI, input fields, safe saving |

## Libraries used

[GPUI](https://github.com/zed-industries/zed) (UI) · [hayro](https://github.com/LaurenzV/hayro) (PDF rendering) · [lopdf](https://github.com/J-F-Liu/lopdf) (PDF editing) · [roxmltree](https://github.com/RazrFalcon/roxmltree), [zip](https://github.com/zip-rs/zip2) (docx) · [rhwp](https://github.com/edwardkim/rhwp) (Hangul documents) · [windows-rs](https://github.com/microsoft/windows-rs) (printing)

Each library is under its own license.

## License

[Apache License 2.0](LICENSE)
