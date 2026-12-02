//! 고른 쪽들로 새 PDF를 만든다: 삭제, 순서 변경, 회전, 합치기, 나누기.

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

use lopdf::{Dictionary, Document, Object, ObjectId};

use super::{
    annot::{self, Mark, Space},
    forms::{self, Values, Widget},
    glyphs::Fonts,
};

/// 결과 문서의 쪽 하나.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageRef {
    /// 원본 파일 번호.
    pub source: usize,
    /// 원본 안의 쪽 번호 (0부터).
    pub page: usize,
    /// 원래 방향에서 시계 방향으로 돌린 횟수 (0..4).
    pub turn: u8,
}

/// 쪽 나무에서 물려받는 속성.
const INHERITED: [&[u8]; 4] = [b"Resources", b"MediaBox", b"CropBox", b"Rotate"];
/// 물려받기를 따라 올라갈 최대 깊이.
const DEPTH_LIMIT: usize = 64;

fn message(error: lopdf::Error) -> String {
    format!("PDF를 처리하지 못했습니다: {error}")
}

fn load(bytes: &[u8]) -> Result<Document, String> {
    let document = Document::load_mem(bytes).map_err(message)?;
    if document.is_encrypted() || document.was_encrypted() {
        return Err("암호화된 PDF는 편집할 수 없습니다".into());
    }
    Ok(document)
}

/// 편집할 수 있는 파일이라면 쪽 수를 돌려준다.
pub fn page_count(bytes: &[u8]) -> Result<usize, String> {
    Ok(load(bytes)?.get_pages().len())
}

/// 편집할 수 있는 파일인지 확인한다. 쪽 수가 `pages`와 같아야 한다.
pub fn check(bytes: &[u8], pages: usize) -> Result<(), String> {
    if page_count(bytes)? != pages {
        return Err("쪽 구성을 정확히 읽지 못해 편집할 수 없습니다".into());
    }
    Ok(())
}

/// 파일을 고치지 않고 쪽의 좌표계를 구한다.
pub fn page_space(document: &Document, page: ObjectId) -> Option<Space> {
    // 물려받는 속성을 모으려면 사본이 필요하지 않도록, 부모를 따라 직접 찾는다.
    let inherited = |key: &[u8]| {
        let mut current = page;
        for _ in 0..DEPTH_LIMIT {
            let node = document.get_dictionary(current).ok()?;
            if let Ok(value) = node.get(key) {
                return Some(resolve(document, value));
            }
            current = node.get(b"Parent").and_then(Object::as_reference).ok()?;
        }
        None
    };
    let rectangle = |key: &[u8]| -> Option<[f32; 4]> {
        let values: Vec<f32> = inherited(key)?
            .as_array()
            .ok()?
            .iter()
            .filter_map(|v| resolve(document, v).as_float().ok())
            .collect();
        let [a, b, c, d] = values[..] else {
            return None;
        };
        Some([a.min(c), b.min(d), a.max(c), b.max(d)])
    };
    // 상자가 없는 쪽은 뷰어들처럼 레터 용지로 본다.
    let media = rectangle(b"MediaBox").unwrap_or([0., 0., 612., 792.]);
    let crop = rectangle(b"CropBox").map_or(media, |c| {
        [
            c[0].max(media[0]),
            c[1].max(media[1]),
            c[2].min(media[2]),
            c[3].min(media[3]),
        ]
    });
    let rotate = inherited(b"Rotate")
        .and_then(|r| r.as_i64().ok())
        .unwrap_or(0);
    Some(Space { crop, rotate })
}

/// 파일의 모든 입력 칸.
pub fn widgets(bytes: &[u8]) -> Result<Vec<Widget>, String> {
    let mut document = load(bytes)?;
    let ids: Vec<ObjectId> = document.get_pages().into_values().collect();
    let mut found = Vec::new();
    for (index, id) in ids.into_iter().enumerate() {
        flatten(&mut document, id)?;
        let space = space(&document, id)?;
        found.extend(forms::widgets(&document, index, id, space));
    }
    Ok(found)
}

fn resolve<'a>(document: &'a Document, object: &'a Object) -> &'a Object {
    document.dereference(object).map_or(object, |(_, o)| o)
}

fn dictionary<'a>(document: &'a Document, object: &'a Object) -> Option<&'a Dictionary> {
    resolve(document, object).as_dict().ok()
}

/// 부모에게서 물려받던 속성을 쪽에 직접 넣는다.
fn flatten(document: &mut Document, page: ObjectId) -> Result<(), String> {
    for key in INHERITED {
        let mut current = page;
        let mut found = None;
        for _ in 0..DEPTH_LIMIT {
            let node = document.get_dictionary(current).map_err(message)?;
            if let Ok(value) = node.get(key) {
                found = Some(value.clone());
                break;
            }
            match node.get(b"Parent").and_then(Object::as_reference) {
                Ok(parent) => current = parent,
                Err(_) => break,
            }
        }
        if let Some(value) = found {
            document
                .get_dictionary_mut(page)
                .map_err(message)?
                .set(key.to_vec(), value);
        }
    }
    Ok(())
}

/// 지운 쪽의 입력 칸을 뺀 양식 필드. 남는 것이 없으면 `None`.
fn keep_field(
    document: &mut Document,
    field: ObjectId,
    removed: &HashSet<ObjectId>,
    depth: usize,
) -> Option<Object> {
    if removed.contains(&field) || depth > DEPTH_LIMIT {
        return None;
    }
    let node = document.get_dictionary(field).ok()?;
    let Some(kids) = node
        .get(b"Kids")
        .ok()
        .and_then(|kids| resolve(document, kids).as_array().ok())
        .cloned()
    else {
        return Some(Object::Reference(field));
    };
    let kept: Vec<Object> = kids
        .iter()
        .filter_map(|kid| kid.as_reference().ok())
        .filter_map(|kid| keep_field(document, kid, removed, depth + 1))
        .collect();
    if kept.is_empty() {
        return None;
    }
    document.get_dictionary_mut(field).ok()?.set("Kids", kept);
    Some(Object::Reference(field))
}

/// 쪽의 보기 좌표를 정하는 상자와 회전.
fn space(document: &Document, page: ObjectId) -> Result<Space, String> {
    page_space(document, page).ok_or_else(|| "쪽의 크기를 읽지 못했습니다".into())
}

/// 쪽의 주석 목록에 새 주석들을 더한다. `turn`은 이미 `/Rotate`에 더한 회전이다.
fn annotate(
    document: &mut Document,
    page: ObjectId,
    marks: &[&Mark],
    turn: u8,
    fonts: &mut Option<Fonts>,
) -> Result<(), String> {
    if marks.is_empty() {
        return Ok(());
    }
    let mut space = space(document, page)?;
    // 주석의 좌표는 돌리기 전의 방향을 기준으로 한다.
    space.rotate -= i64::from(turn) * 90;
    let mut list = document
        .get_dictionary(page)
        .map_err(message)?
        .get(b"Annots")
        .ok()
        .and_then(|a| resolve(document, a).as_array().ok())
        .cloned()
        .unwrap_or_default();
    for mark in marks {
        let id = annot::build(document, space, mark, fonts)?;
        document
            .get_dictionary_mut(id)
            .map_err(message)?
            .set("P", page);
        list.push(Object::Reference(id));
    }
    document
        .get_dictionary_mut(page)
        .map_err(message)?
        .set("Annots", list);
    Ok(())
}

pub fn assemble(
    sources: &[Arc<Vec<u8>>],
    pages: &[PageRef],
    marks: &[Mark],
    values: &[(usize, Values)],
) -> Result<Vec<u8>, String> {
    if pages.is_empty() {
        return Err("남은 쪽이 없습니다".into());
    }
    // 첫 원본은 문서 정보와 목차의 바탕이므로 쪽이 남지 않아도 읽는다.
    let mut used: Vec<usize> = pages.iter().map(|p| p.source).chain([0]).collect();
    used.sort_unstable();
    used.dedup();

    let mut output = Document::with_version("1.7");
    let mut next = 1;
    let mut chosen: BTreeMap<(usize, usize), ObjectId> = BTreeMap::new();
    // 지운 쪽과 그 주석. 다른 곳에서 가리켜도 내용이 남지 않게 비운다.
    let mut removed: HashSet<ObjectId> = HashSet::new();
    let mut base: Option<(Dictionary, Option<Object>)> = None;
    let mut forms: Vec<Dictionary> = Vec::new();
    let mut fonts = None;
    let mut filled = false;

    for source in used {
        let bytes = sources.get(source).ok_or("원본이 없습니다")?;
        let mut document = load(bytes)?;
        for (_, values) in values.iter().filter(|v| v.0 == source) {
            forms::fill(&mut document, values, &mut fonts)?;
            filled |= !values.is_empty();
        }
        document.renumber_objects_with(next);
        next = document.max_id + 1;
        let ids: Vec<ObjectId> = document.get_pages().into_values().collect();
        for (index, &id) in ids.iter().enumerate() {
            if pages.iter().any(|p| p.source == source && p.page == index) {
                flatten(&mut document, id)?;
                chosen.insert((source, index), id);
                continue;
            }
            removed.insert(id);
            if let Ok(page) = document.get_dictionary(id)
                && let Ok(annotations) = page.get(b"Annots")
                && let Ok(annotations) = resolve(&document, annotations).as_array()
            {
                removed.extend(annotations.iter().filter_map(|a| a.as_reference().ok()));
            }
        }
        let catalog = document.catalog().map_err(message)?.clone();
        if let Some(form) = catalog
            .get(b"AcroForm")
            .ok()
            .and_then(|form| dictionary(&document, form))
        {
            let mut form = form.clone();
            let fields = form
                .get(b"Fields")
                .ok()
                .and_then(|f| resolve(&document, f).as_array().ok())
                .cloned()
                .unwrap_or_default();
            form.set("Fields", fields);
            forms.push(form);
        }
        if source == 0 {
            base = Some((catalog, document.trailer.get(b"Info").ok().cloned()));
        }
        output.objects.extend(std::mem::take(&mut document.objects));
    }
    output.max_id = next - 1;
    for id in &removed {
        if let Some(object) = output.objects.get_mut(id) {
            *object = Object::Null;
        }
    }

    let (mut catalog, info) = base.ok_or("원본이 없습니다")?;
    let tree = output.new_object_id();
    let mut kids = Vec::with_capacity(pages.len());
    for reference in pages {
        let id = *chosen
            .get(&(reference.source, reference.page))
            .ok_or("없는 쪽입니다")?;
        let original = output
            .get_dictionary(id)
            .map_err(message)?
            .get(b"Rotate")
            .ok()
            .and_then(|r| resolve(&output, r).as_i64().ok())
            .unwrap_or(0);
        let rotate = (original + i64::from(reference.turn) * 90).rem_euclid(360);
        let page = output.get_dictionary_mut(id).map_err(message)?;
        page.set("Parent", tree);
        page.set("Rotate", rotate);
        kids.push(Object::Reference(id));
    }
    let count = kids.len() as i64;
    output.objects.insert(
        tree,
        Object::Dictionary(Dictionary::from_iter([
            ("Type", Object::Name(b"Pages".to_vec())),
            ("Count", Object::Integer(count)),
            ("Kids", Object::Array(kids)),
        ])),
    );
    catalog.set("Pages", tree);
    // 쪽 구성에 매인 정보와 서명 권한은 더는 맞지 않는다.
    for key in [
        b"StructTreeRoot".as_slice(),
        b"MarkInfo",
        b"PageLabels",
        b"Perms",
        b"AcroForm",
    ] {
        catalog.remove(key);
    }
    if !forms.is_empty() {
        let mut fields = Vec::new();
        for form in &forms {
            if let Ok(list) = form.get(b"Fields").and_then(Object::as_array) {
                let ids: Vec<ObjectId> =
                    list.iter().filter_map(|f| f.as_reference().ok()).collect();
                for id in ids {
                    fields.extend(keep_field(&mut output, id, &removed, 0));
                }
            }
        }
        let mut form = forms.swap_remove(0);
        form.remove(b"XFA");
        form.set("Fields", fields);
        // 채운 칸은 모양을 직접 만들었으므로 뷰어가 다시 만들지 않게 한다.
        if filled {
            form.set("NeedAppearances", false);
        }
        catalog.set("AcroForm", form);
    }
    for reference in pages {
        let key = (reference.source, reference.page);
        let own: Vec<&Mark> = marks.iter().filter(|m| (m.source, m.page) == key).collect();
        if let Some(&page) = chosen.get(&key) {
            annotate(&mut output, page, &own, reference.turn, &mut fonts)?;
        }
    }
    let root = output.add_object(catalog);
    output.trailer.set("Root", root);
    if let Some(info) = info {
        output.trailer.set("Info", info);
    }
    output.prune_objects();
    output.renumber_objects();

    let mut bytes = Vec::new();
    output
        .save_to(&mut bytes)
        .map_err(|error| format!("PDF를 만들지 못했습니다: {error}"))?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use hayro::hayro_syntax::Pdf;

    use super::*;
    use crate::pdf::{annot::Kind, render::test_pdf};

    fn page(source: usize, page: usize, turn: u8) -> PageRef {
        PageRef { source, page, turn }
    }

    /// 시험 문서의 쪽은 높이(200, 300, …)로 구별한다.
    fn sizes(bytes: &[u8]) -> Vec<(f32, f32)> {
        let pdf = Pdf::new(bytes.to_vec()).unwrap();
        pdf.pages().iter().map(|p| p.render_dimensions()).collect()
    }

    fn contains(bytes: &[u8], text: &str) -> bool {
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    }

    #[test]
    fn deletes_reorders_and_rotates() {
        let source = Arc::new(test_pdf(3));
        check(&source, 3).unwrap();
        let result = assemble(&[source], &[page(0, 2, 0), page(0, 0, 1)], &[], &[]).unwrap();
        assert_eq!(sizes(&result), [(200., 400.), (200., 200.)]);
        // 지운 쪽의 내용은 파일에 남지 않는다.
        assert!(contains(&result, "(Page 1)") && contains(&result, "(Page 3)"));
        assert!(!contains(&result, "(Page 2)"));

        let turned = assemble(&[Arc::new(result)], &[page(0, 0, 1)], &[], &[]).unwrap();
        assert_eq!(sizes(&turned), [(400., 200.)]);
    }

    #[test]
    fn merges_files_and_keeps_turning_from_existing_rotation() {
        let sources = [Arc::new(test_pdf(2)), Arc::new(test_pdf(3))];
        let merged = assemble(
            &sources,
            &[page(1, 2, 0), page(0, 1, 0), page(1, 0, 0), page(0, 0, 0)],
            &[],
            &[],
        )
        .unwrap();
        assert_eq!(
            sizes(&merged),
            [(200., 400.), (200., 300.), (200., 200.), (200., 200.)]
        );
        let once = assemble(&[Arc::new(merged)], &[page(0, 0, 1)], &[], &[]).unwrap();
        let twice = assemble(&[Arc::new(once)], &[page(0, 0, 3)], &[], &[]).unwrap();
        assert_eq!(sizes(&twice), [(200., 400.)]);
    }

    #[test]
    fn first_file_may_contribute_no_pages() {
        let sources = [Arc::new(test_pdf(1)), Arc::new(test_pdf(2))];
        let result = assemble(&sources, &[page(1, 1, 0)], &[], &[]).unwrap();
        assert_eq!(sizes(&result), [(200., 300.)]);
        assert!(assemble(&sources, &[], &[], &[]).is_err());
        assert!(check(b"not a pdf", 1).is_err());
    }

    /// 첫 쪽을 두 배 크기로 그려, 보기 좌표의 점 색을 읽는 함수를 돌려준다.
    fn pixels(bytes: &[u8]) -> impl Fn(f32, f32) -> [u8; 3] {
        let pdf = Pdf::new(bytes.to_vec()).unwrap();
        let map = hayro::render(
            &pdf.pages()[0],
            &hayro::RenderCache::new(),
            &Default::default(),
            &Default::default(),
            &hayro::PixmapSettings {
                x_scale: 2.,
                y_scale: 2.,
                bg_color: hayro::vello_cpu::color::palette::css::WHITE,
            },
        );
        let width = usize::from(map.width());
        let data = map.data_as_u8_slice().to_vec();
        move |x, y| {
            let at = ((y * 2.) as usize * width + (x * 2.) as usize) * 4;
            [data[at], data[at + 1], data[at + 2]]
        }
    }

    fn mark(id: u64, kind: Kind) -> Mark {
        Mark {
            id,
            source: 0,
            page: 0,
            kind,
        }
    }

    #[test]
    fn marks_appear_where_placed_on_every_rotation() {
        let red = Arc::new(image::RgbaImage::from_pixel(
            4,
            4,
            image::Rgba([255, 0, 0, 255]),
        ));
        for rotation in 0..4 {
            // 원본 자체가 돌아가 있는 쪽을 만든다.
            let source = Arc::new(test_pdf(1));
            let turned = Arc::new(assemble(&[source], &[page(0, 0, rotation)], &[], &[]).unwrap());
            let marks = [
                mark(1, Kind::Highlight([85., 20., 30., 15.])),
                mark(
                    2,
                    Kind::Image {
                        area: [85., 45., 30., 30.],
                        image: red.clone(),
                        turn: rotation,
                    },
                ),
                mark(
                    3,
                    Kind::Ink {
                        strokes: vec![vec![(85., 100.), (115., 100.)]],
                        width: 4.,
                        // 펜의 파란색. 아래에서 그려진 선이 파란지 본다.
                        color: 0x1d4ed8,
                    },
                ),
                mark(
                    4,
                    Kind::Note {
                        area: [90., 120., 18., 18.],
                        text: "메모".into(),
                        opacity: 1.,
                    },
                ),
            ];
            let result = assemble(&[turned], &[page(0, 0, 0)], &marks, &[]).unwrap();
            let at = pixels(&result);
            let yellow = at(100., 27.);
            assert!(yellow[0] > 230 && yellow[2] < 100, "{rotation} {yellow:?}");
            assert_eq!(at(100., 60.), [255, 0, 0], "{rotation}");
            assert!(
                at(100., 100.)[0] < 60 && at(100., 100.)[2] > 60,
                "{rotation}"
            );
            // 메모지의 노란 종이
            let note = at(93., 123.);
            assert!(note[0] > 230 && note[2] < 170, "{rotation} {note:?}");
            assert_eq!(at(100., 185.), [255, 255, 255], "{rotation}");
            assert!(contains(&result, "/Highlight") && contains(&result, "/Ink"));
        }
    }

    #[test]
    fn text_box_draws_korean_outlines_upright() {
        let fonts = Fonts::system().unwrap();
        let (width, height) = annot::text_size(&fonts, "한글 상자");
        assert!(width > 40. && height > 15. && height < 30.);
        let marks = [mark(
            1,
            Kind::Text {
                area: [90., 20., width, height],
                text: "한글 상자".into(),
                turn: 0,
            },
        )];
        let result = assemble(&[Arc::new(test_pdf(1))], &[page(0, 0, 0)], &marks, &[]).unwrap();
        let at = pixels(&result);
        let dark = (0..(width as usize * 2))
            .flat_map(|x| (0..(height as usize * 2)).map(move |y| (x, y)))
            .filter(|&(x, y)| at(90. + x as f32 / 2., 20. + y as f32 / 2.)[0] < 128)
            .count();
        assert!(dark > 100, "{dark}");
        // 지운 쪽의 주석은 남지 않는다.
        let other = assemble(&[Arc::new(test_pdf(2))], &[page(0, 1, 0)], &marks, &[]).unwrap();
        assert!(!contains(&other, "/FreeText"));
    }

    #[test]
    fn sticky_note_wraps_and_shows_its_text_on_the_paper() {
        let fonts = Fonts::system().unwrap();
        let text =
            "띄어쓰기없이아주길게이어지는한글메모도메모지너비에맞춰여러줄로나뉜다\n둘째 문단";
        let lines = annot::note_lines(&fonts, text, annot::NOTE_WIDTH);
        assert!(lines.len() >= 4, "{lines:?}");
        assert_eq!(lines.last().map(String::as_str), Some("둘째 문단"));
        let width = annot::NOTE_WIDTH;
        let height = annot::note_height(&fonts, text, width).max(annot::NOTE_MIN_HEIGHT);
        // 좁은 메모지는 줄이 더 많아 더 높아야 한다.
        assert!(annot::note_height(&fonts, text, 80.) > annot::note_height(&fonts, text, width));

        let marks = [mark(
            1,
            Kind::Note {
                area: [20., 20., width, height],
                text: text.into(),
                opacity: 1.,
            },
        )];
        let result = assemble(&[Arc::new(test_pdf(1))], &[page(0, 0, 0)], &marks, &[]).unwrap();
        let at = pixels(&result);
        // 종이는 노랗고, 그 위에 글자(어두운 점)가 있다.
        let paper = at(20. + width - 30., 20. + height - 3.);
        assert!(paper[0] > 230 && paper[2] < 170, "{paper:?}");
        let dark = (0..(width as usize))
            .flat_map(|x| (0..(height as usize)).map(move |y| (x, y)))
            .filter(|&(x, y)| at(20. + x as f32, 20. + y as f32)[0] < 128)
            .count();
        assert!(dark > 50, "{dark}");
        assert!(contains(&result, "/FreeText"));

        // 옅은 메모지는 종이 밑의 흰 쪽이 비쳐 더 밝다.
        let faint = [mark(
            1,
            Kind::Note {
                area: [20., 20., width, height],
                text: text.into(),
                opacity: 0.25,
            },
        )];
        let result = assemble(&[Arc::new(test_pdf(1))], &[page(0, 0, 0)], &faint, &[]).unwrap();
        let paper = pixels(&result)(20. + width - 30., 20. + height - 3.);
        assert!(paper[2] > 200, "{paper:?}");
    }

    #[test]
    fn sticky_note_is_resized_from_its_corner_and_never_vanishes() {
        let mut kind = Kind::Note {
            area: [10., 10., 150., 90.],
            text: String::new(),
            opacity: 1.,
        };
        super::super::annotate::stretch_for_test(&mut kind, (50., 20.));
        assert!(matches!(
            kind,
            Kind::Note {
                area: [10., 10., 200., 110.],
                ..
            }
        ));
        super::super::annotate::stretch_for_test(&mut kind, (-500., -500.));
        let (w, h) = annot::NOTE_SMALLEST;
        assert!(matches!(kind, Kind::Note { area, .. } if area == [10., 10., w, h]));
    }

    #[test]
    fn marks_stay_on_the_page_when_it_is_turned_while_saving() {
        let source = Arc::new(test_pdf(1));
        let marks = [mark(1, Kind::Highlight([85., 20., 30., 15.]))];
        // 200×200 쪽의 (100, 27)은 시계 방향으로 돌릴 때마다 옮겨 간다.
        let expected = [(100., 27.), (173., 100.), (100., 173.), (27., 100.)];
        for (turn, (x, y)) in (0u8..).zip(expected) {
            let result = assemble(
                std::slice::from_ref(&source),
                &[page(0, 0, turn)],
                &marks,
                &[],
            )
            .unwrap();
            let color = pixels(&result)(x, y);
            assert!(color[0] > 230 && color[2] < 100, "{turn} {color:?}");
        }
    }

    #[test]
    fn fills_form_fields_and_draws_them() {
        let source = Arc::new(crate::pdf::forms::test_form());
        let found = widgets(&source).unwrap();
        assert_eq!(found.len(), 5);
        let field = |index: usize| found[index].field;
        // 보기 좌표는 위에서 아래다.
        assert_eq!(found[0].area, [85., 20., 110., 20.]);
        assert_eq!(found[3].field, found[4].field);
        let values = Values::from([
            (field(0), "홍길동 (Hong)".to_string()),
            (field(1), "Yes".to_string()),
            (field(2), "seoul".to_string()),
            (field(3), "B".to_string()),
        ]);
        let result = assemble(
            std::slice::from_ref(&source),
            &[page(0, 0, 0)],
            &[],
            &[(0, values.clone())],
        )
        .unwrap();

        let at = pixels(&result);
        let dark = |left: usize, top: usize| {
            (0..200)
                .flat_map(|x| (0..36).map(move |y| (x, y)))
                .filter(|&(x, y)| {
                    at(
                        (left + 1) as f32 + x as f32 / 2.,
                        (top + 1) as f32 + y as f32 / 2.,
                    )[0] < 128
                })
                .count()
        };
        assert!(dark(85, 20) > 60, "글자 칸");
        assert!(dark(85, 160) > 20, "선택 목록");
        assert_eq!(at(100., 70.), [0, 0, 0], "체크박스");
        assert_eq!(at(130., 110.), [0, 0, 0], "고른 라디오");
        assert_eq!(at(100., 110.), [255, 255, 255], "고르지 않은 라디오");

        // 저장한 파일을 다시 읽으면 값이 남아 있다.
        let again = widgets(&result).unwrap();
        let stored: Vec<&str> = again.iter().map(|w| w.value.as_str()).collect();
        assert_eq!(stored, ["홍길동 (Hong)", "Yes", "seoul", "B", "B"]);
    }
}
