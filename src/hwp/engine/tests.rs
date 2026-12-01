use super::*;

fn body(paragraph: u32, offset: u32) -> Pos {
    Pos {
        section: 0,
        paragraph,
        scalar_offset: offset,
        cell_path: Vec::new(),
    }
}

/// 글이 한 줄 든 빈 문서의 (HWP, HWPX) 바이트. `with_table`이면 둘째 문단에 표를 둔다.
fn documents(with_table: bool) -> [(Format, Vec<u8>); 2] {
    let mut core = DocumentCore::new_empty();
    core.create_blank_document_native().unwrap();
    core.insert_text_native(0, 0, 0, "가나다").unwrap();
    if with_table {
        core.split_paragraph_native(0, 0, 3, None).unwrap();
        core.create_table_native(0, 1, 0, 2, 2).unwrap();
    }
    [
        (Format::Hwp, core.export_hwp_native().unwrap()),
        (Format::Hwpx, core.export_hwpx_native().unwrap()),
    ]
}

fn cell(cell: u32) -> Pos {
    Pos {
        section: 0,
        paragraph: 1,
        scalar_offset: 0,
        cell_path: vec![NativeCellPathEntry {
            control: 0,
            cell,
            paragraph: 0,
        }],
    }
}

#[test]
fn edits_body_text_and_undoes() {
    for (format, bytes) in documents(false) {
        let mut engine = Engine::open(&bytes, format).unwrap();
        let start = engine.first_position().unwrap();
        assert_eq!((start.paragraph, start.scalar_offset), (0, 0));
        assert_eq!(engine.text(&start).unwrap(), "가나다");

        engine.checkpoint(&body(0, 3), false).unwrap();
        let end = engine.insert(&body(0, 3), "라\n마바").unwrap();
        // 줄바꿈이 문단을 나눴다.
        assert_eq!((end.paragraph, end.scalar_offset), (1, 2));
        assert_eq!(engine.text(&body(0, 0)).unwrap(), "가나다라");
        assert_eq!(engine.text(&body(1, 0)).unwrap(), "마바");

        // 문단 처음에서 Backspace는 앞 문단과 합친다.
        engine.checkpoint(&body(1, 0), false).unwrap();
        let joined = engine.erase(&body(1, 0), false).unwrap();
        assert_eq!((joined.paragraph, joined.scalar_offset), (0, 4));
        assert_eq!(engine.text(&body(0, 0)).unwrap(), "가나다라마바");
        // 글자 지우기.
        let at = engine.erase(&body(0, 6), false).unwrap();
        assert_eq!(at.scalar_offset, 5);
        assert_eq!(engine.text(&body(0, 0)).unwrap(), "가나다라마");
        let at = engine.erase(&body(0, 0), true).unwrap();
        assert_eq!(at.scalar_offset, 0);
        assert_eq!(engine.text(&body(0, 0)).unwrap(), "나다라마");

        // 되돌리기와 다시 실행. 처음 고친 것까지 되돌아간다.
        assert!(engine.travel(&body(0, 0), true).unwrap().is_some());
        assert_eq!(engine.text(&body(0, 0)).unwrap(), "가나다라");
        assert!(engine.travel(&body(0, 0), true).unwrap().is_some());
        assert_eq!(engine.text(&body(0, 0)).unwrap(), "가나다");
        assert!(engine.travel(&body(0, 0), true).unwrap().is_none());
        assert!(engine.travel(&body(0, 0), false).unwrap().is_some());
        assert_eq!(engine.text(&body(0, 0)).unwrap(), "가나다라");

        // 저장한 파일을 다시 열면 같은 글이다.
        let (saved, _) = engine.export().unwrap();
        let again = Engine::open(&saved, format).unwrap();
        assert_eq!(again.text(&body(0, 0)).unwrap(), "가나다라");
        assert_eq!(again.text(&body(1, 0)).unwrap(), "마바");
    }
}

#[test]
fn moves_the_caret() {
    for (format, bytes) in documents(false) {
        let mut engine = Engine::open(&bytes, format).unwrap();
        engine.checkpoint(&body(0, 3), false).unwrap();
        engine.insert(&body(0, 3), "\n라마").unwrap();
        assert_eq!(engine.step(&body(0, 3), true).unwrap(), body(1, 0));
        assert_eq!(engine.step(&body(1, 0), false).unwrap(), body(0, 3));
        assert_eq!(engine.step(&body(0, 0), false).unwrap(), body(0, 0));
        assert_eq!(engine.step(&body(1, 2), true).unwrap(), body(1, 2));
        assert_eq!(engine.step(&body(0, 1), true).unwrap(), body(0, 2));
        let (first, last) = engine.bounds(&body(0, 1)).unwrap();
        assert_eq!((first, last), (body(0, 0), body(1, 2)));
        assert_eq!(
            engine.selected_text(&body(0, 1), &body(1, 1)).unwrap(),
            "나다\n라"
        );

        // 위치와 좌표가 서로 맞는다.
        let caret = engine.caret(&body(0, 0)).unwrap();
        let (hit, _) = engine
            .hit(0, caret.x + 1., caret.y + caret.height / 2.)
            .unwrap();
        assert_eq!((hit.paragraph, hit.scalar_offset), (0, 0));
        let (down, _) = engine.vertical(&body(0, 1), false, None).unwrap();
        assert_eq!(down.paragraph, 1);
        let rects = engine.selection(&body(0, 0), &body(0, 3)).unwrap();
        assert!(!rects.is_empty());
        // 쪽의 SVG가 그려진다.
        assert!(engine.svg(0).unwrap().contains("<svg"));
    }
}

#[test]
fn deletes_a_selection_across_paragraphs() {
    for (format, bytes) in documents(false) {
        let mut engine = Engine::open(&bytes, format).unwrap();
        engine.checkpoint(&body(0, 3), false).unwrap();
        engine.insert(&body(0, 3), "\n라마\n바사").unwrap();
        let at = engine.delete_range(&body(0, 1), &body(2, 1)).unwrap();
        assert_eq!(at, body(0, 1));
        assert_eq!(engine.text(&body(0, 0)).unwrap(), "가사");
        assert!(engine.text(&body(1, 0)).is_err());
    }
}

#[test]
fn edits_table_cells_and_protects_objects() {
    for (format, bytes) in documents(true) {
        let mut engine = Engine::open(&bytes, format).unwrap();
        engine.checkpoint(&cell(1), false).unwrap();
        let end = engine.insert(&cell(1), "표 안").unwrap();
        assert_eq!(end.scalar_offset, 3);
        assert_eq!(engine.text(&cell(1)).unwrap(), "표 안");
        assert_eq!(engine.text(&cell(0)).unwrap(), "");
        // 칸 안에서도 문단을 나누고 합친다.
        let next = engine.split(&cell(1).with_leaf(0, 1)).unwrap();
        assert_eq!((next.leaf(), next.scalar_offset), (1, 0));
        let joined = engine.erase(&next, false).unwrap();
        assert_eq!((joined.leaf(), joined.scalar_offset), (0, 1));
        assert_eq!(engine.text(&cell(1)).unwrap(), "표 안");
        let (first, last) = engine.bounds(&cell(1)).unwrap();
        assert_eq!(first.cell_path, cell(1).cell_path);
        assert_eq!(last.scalar_offset, 3);
        assert!(!engine.selection(&first, &last).unwrap().is_empty());
        // 서로 다른 칸을 잇는 범위는 지우지 않는다.
        assert!(engine.delete_range(&cell(0), &cell(1)).is_err());

        // 표가 든 문단은 앞 문단과 합쳐지지 않는다.
        assert!(engine.erase(&body(1, 0), false).is_err());

        let (saved, _) = engine.export().unwrap();
        let again = Engine::open(&saved, format).unwrap();
        assert_eq!(again.text(&cell(1)).unwrap(), "표 안");
    }
}

/// `ONEDOCS_HWP_SAMPLES` 폴더의 실제 문서로 편집, 저장, 다시 열기를 확인한다.
/// 폴더가 없으면 건너뛴다.
#[test]
fn edits_real_documents() {
    let Some(directory) = std::env::var_os("ONEDOCS_HWP_SAMPLES") else {
        return;
    };
    let mut checked = 0;
    for entry in std::fs::read_dir(directory).unwrap().flatten() {
        let path = entry.path();
        if !crate::hwp::is_hwp(&path) || entry.metadata().unwrap().len() > 3_000_000 {
            continue;
        }
        let format = if path.extension().is_some_and(|e| e == "hwpx") {
            Format::Hwpx
        } else {
            Format::Hwp
        };
        let mut engine = Engine::open(&std::fs::read(&path).unwrap(), format).unwrap();
        let pages = engine.page_count();
        let Some(start) = engine.first_position() else {
            continue;
        };
        let before = engine.text(&start).unwrap();
        engine.checkpoint(&start, false).unwrap();
        let end = engine.insert(&start, "시험").unwrap();
        assert_eq!(end.scalar_offset, 2, "{path:?}");
        let (saved, _) = engine.export().unwrap();
        let again = Engine::open(&saved, format).unwrap();
        assert_eq!(
            again.text(&start).unwrap(),
            format!("시험{before}"),
            "{path:?}"
        );
        assert!(again.page_count().abs_diff(pages) <= 1, "{path:?}");
        assert!(engine.travel(&end, true).unwrap().is_some());
        assert_eq!(engine.text(&start).unwrap(), before, "{path:?}");
        checked += 1;
    }
    println!("실제 문서 {checked}개 확인");
}
