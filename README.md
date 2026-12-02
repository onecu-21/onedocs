# onedocs

Windows용 문서 편집기이자 PDF·한글 문서 뷰어입니다. Rust와 [GPUI](https://github.com/zed-industries/zed)로 만들었습니다.

A document editor and PDF tool for Windows, built with Rust and GPUI. The interface is in Korean.

> ⚠️ **개발 초기 단계입니다.** 저장한 `.docx`를 Microsoft Word에서 여는 호환성은 아직 확인하지 못했습니다. 중요한 파일은 사본으로 사용하세요.

## 기능

### 문서 (docx)

- 열기, 편집, 저장. 한글 입력(IME) 지원
- `Ctrl`+클릭으로 링크와 책갈피로 이동
- 서식 리본: 글꼴, 크기, 굵게·기울임·밑줄·취소선·형광펜, 글자색, 정렬, 들여쓰기, 줄 간격
- 표(칸 안 편집), 그림, 머리글·바닥글, 쪽 번호, 구역과 다단 표시
- 수정하지 않은 문단은 원본 XML 그대로 저장해, 지원하지 않는 요소도 보존
- 원본을 처음 덮어쓸 때 `.bak` 백업

### PDF

- 열람: 확대·축소, 폭 맞춤, 쪽 이동
- 글자 선택·복사, 웹 링크와 문서 안 링크
- 페이지 편집: 삭제, 회전, 순서 변경, 합치기, 추출
- 주석: 형광펜(글자 선택), 펜(색 5가지·굵기 3단계, 손가락으로도 그리기), 메모, 글상자, 서명(그리기·그림)
- 양식 채우기: 글자 칸, 체크박스, 라디오 단추, 선택 목록

### 한글 (hwp, hwpx)

- 열람: 확대·축소, 폭 맞춤, 쪽 이동
- 글 고치기: 본문과 표 칸 안의 입력(한글 IME), 지우기, 문단 나누기·합치기, 선택, 복사·잘라내기·붙여넣기, 되돌리기
- 저장은 **다른 이름 저장**이 기본입니다(`이름-수정.hwp`). 원본을 덮어쓸 때는 `.bak`으로 백업합니다.
- 인쇄, PDF로 저장
- 읽기, 쪽 배치, 고치기는 [rhwp](https://github.com/edwardkim/rhwp)를 사용합니다. 한글(한컴오피스) 화면과 글꼴·줄바꿈이 다를 수 있고, **저장한 파일을 한컴오피스에서 여는 것은 아직 확인하지 못했습니다.**
- 아직 안 되는 것: 서식(글꼴·굵게 등) 바꾸기, 그림·각주가 글자처럼 들어 있는 문단의 글 고치기, 표의 행·열 추가, 머리글·바닥글 편집

### 터치스크린

- 한 손가락: 탭은 클릭, 끌기는 스크롤(관성 포함), 두 번 탭은 낱말 선택(hwp·표 칸 편집)
- 길게 누르기: 그 자리의 낱말을 고르고, 누른 채 끌면 선택을 넓힙니다(PDF 글자, hwp 본문)
- 두 손가락 모으기·벌리기: 확대·축소(PDF, hwp)
- 마지막 입력이 터치면 단추가 커지고, 복사·붙여넣기(PDF, hwp)와 "키보드"(Windows 터치 키보드) 단추가 나타납니다.
- GPUI의 Windows 부분에 터치 입력을 더한 `patches/gpui_windows`로 동작합니다. 터치스크린은 Windows 11에서 시험했습니다.
- 아직 없는 것: 선택 영역을 끄는 손잡이, 길게 눌러 나오는 메뉴, docx 편집기의 핀치 확대(쪽 확대 기능이 없음)

### 인쇄

- 미리보기가 있는 Windows 인쇄 창
- 명령줄에서 PDF로 저장

## 아직 안 되는 것

- 차트와 수식의 실제 모양, 각주·메모 내용, 변경 내용 추적 표시
- 머리글·바닥글과 텍스트 상자 안의 편집, 표의 행·열 추가와 삭제
- 문단 스타일 선택, 글머리 기호·번호 설정, 양쪽 맞춤
- 암호가 걸린 문서(PDF, 한글), 검색
- 한컴 수식 글꼴(HyhwpEQ)이 없는 PC에서 그 글꼴을 쓴 글자(□나 다른 모양으로 보임)
- hwp 문서 안의 링크로 이동, 글자 선택(화면에서 복사는 고칠 때와 같은 선택을 씁니다)
- 인증서 전자서명. PDF를 편집하면 기존 전자서명은 유효하지 않게 됩니다.

자세한 내용과 앞으로의 계획은 [PLAN.md](PLAN.md)에 있습니다.

## 내려받기

[Nightly 빌드](https://github.com/onecu-21/onedocs/releases/tag/nightly)에서 받습니다. 매일 밤 최신 코드로 만드는 개발 중 버전입니다.

| 파일 | 용도 |
|---|---|
| `onedocs-nightly-windows-x64.msi` | 설치. 현재 사용자에게만 설치하며 관리자 권한이 필요 없습니다. 시작 메뉴·바탕화면 바로가기를 만들고 `.docx`, `.pdf`, `.hwp`, `.hwpx`를 "기본 앱" 목록에 등록합니다. 설치 화면의 "기본 앱으로 사용" 체크박스(기본은 켜짐)를 켜 두면 다른 프로그램이 차지하지 않은 확장자는 onedocs가 기본이 되며, 이미 기본 앱을 고르셨다면 Windows 설정에서 바꿔야 합니다(처음 설치하면 그 화면을 열어 줍니다). 이미 설치되어 있으면 실행 중인 앱을 닫고 새 버전으로 업데이트합니다. |
| `onedocs-nightly-windows-x64.exe` | 설치 없이 바로 실행 |
| `onedocs-nightly-windows-x64.zip` | 실행 파일과 라이선스 묶음 |
| `onedocs-nightly-android.apk` | Android 앱(PDF·한글·docx 보기, PDF 주석과 저장, docx 쓰기). 코드는 [onedocs-tauri](https://github.com/onecu-21/onedocs-tauri). 설치할 때 "출처를 알 수 없는 앱" 허용이 필요합니다. |

코드 서명이 없어 SmartScreen 경고가 나올 수 있고, 스마트 앱 컨트롤이 켜진 PC에서는 차단될 수 있습니다. 외부 라이브러리의 라이선스는 `THIRD-PARTY-LICENSES.txt`에 있습니다.

## 빌드

### 필요한 것

- Windows 11 (개발과 시험에 사용한 환경)
- [Rust](https://rustup.rs) — 버전은 `rust-toolchain.toml`이 지정합니다.
- Visual Studio Build Tools의 **C++ 빌드 도구**와 Windows SDK
- Git

### 실행

PowerShell에서 실행합니다.

```powershell
git clone https://github.com/onecu-21/onedocs
cd onedocs
cargo run --release                      # 빈 문서
cargo run --release -- 파일.docx         # 문서 열기
cargo run --release -- 파일.pdf          # PDF 열기
cargo run --release -- 파일.hwp          # 한글 문서 열기 (.hwpx 포함)
cargo run --release -- --print-to-pdf 입력.docx 출력.pdf
```

첫 빌드는 GPUI(Zed 저장소)를 내려받으므로 시간이 걸립니다.

> Git Bash에서 링크 오류가 나면 Git에 포함된 `link.exe`가 먼저 잡힌 것일 수 있습니다. PowerShell에서 빌드하세요.

### 검사

```powershell
cargo test
cargo clippy --all-targets -- -D warnings
```

`DOCX_Feature_Lab.docx`는 합성 데이터로 만든 시험 문서입니다.

## 주요 단축키

| 동작 | 단축키 |
|---|---|
| 열기, 저장, 다른 이름 저장, 인쇄 | `Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S`, `Ctrl+P` |
| 실행 취소, 다시 실행 | `Ctrl+Z`, `Ctrl+Y` |
| 굵게, 기울임, 밑줄 | `Ctrl+B`, `Ctrl+I`, `Ctrl+U` |
| 왼쪽, 가운데, 오른쪽 정렬 | `Ctrl+L`, `Ctrl+E`, `Ctrl+R` |
| PDF 페이지 편집, 주석 | `Ctrl+E`, `Ctrl+M` |

## 코드 구조

| 경로 | 내용 |
|---|---|
| `src/editor.rs` | 문서 편집 화면 |
| `src/document*`, `src/model.rs` | 문서 모델, 편집, 서식 |
| `src/docx/` | docx 읽기·쓰기 |
| `src/layout/` | 문단, 표, 쪽 배치 |
| `src/pdf/` | PDF 열람, 페이지 편집, 주석, 양식 |
| `src/hwp/` | hwp·hwpx 편집 화면(`view`), rhwp 편집 엔진(`engine`), 쪽 그리기(`raster`), 인쇄·PDF 변환 |
| `src/print/` | 인쇄와 미리보기 |
| `src/ui.rs`, `src/input.rs`, `src/files.rs` | 공통 UI, 입력 칸, 안전한 저장 |

## 사용한 라이브러리

[GPUI](https://github.com/zed-industries/zed) (화면) · [hayro](https://github.com/LaurenzV/hayro) (PDF 그리기) · [lopdf](https://github.com/J-F-Liu/lopdf) (PDF 편집) · [roxmltree](https://github.com/RazrFalcon/roxmltree), [zip](https://github.com/zip-rs/zip2) (docx) · [rhwp](https://github.com/edwardkim/rhwp) (한글 문서) · [windows-rs](https://github.com/microsoft/windows-rs) (인쇄)

각 라이브러리는 해당 라이선스를 따릅니다.

## 라이선스

[Apache License 2.0](LICENSE)
