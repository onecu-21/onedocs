//! 쪽에 있는 링크(웹 주소, 문서 안 이동)를 읽는다.

use std::collections::HashMap;

use lopdf::{Document, Object, ObjectId};

use super::{
    annot::{self, Area},
    edit,
};

/// 이름 나무를 따라 내려갈 최대 깊이.
const DEPTH_LIMIT: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    Url(String),
    /// 문서 안의 쪽 (0부터)과, 알 수 있다면 그 쪽의 보기 좌표 높이.
    Page {
        page: usize,
        top: Option<f32>,
    },
}

#[derive(Clone, Debug)]
pub struct Link {
    pub area: Area,
    pub target: Target,
}

fn resolve<'a>(document: &'a Document, object: &'a Object) -> &'a Object {
    document.dereference(object).map_or(object, |(_, o)| o)
}

/// 이름 나무에서 `name`의 값을 찾는다.
fn find_name<'a>(
    document: &'a Document,
    node: &'a Object,
    name: &[u8],
    depth: usize,
) -> Option<&'a Object> {
    let node = resolve(document, node).as_dict().ok()?;
    if let Ok(names) = node.get(b"Names") {
        let names = resolve(document, names).as_array().ok()?;
        if let Some(pair) = names.as_chunks::<2>().0.iter().find(
            |pair| matches!(resolve(document, &pair[0]), Object::String(key, _) if key == name),
        ) {
            return Some(&pair[1]);
        }
    }
    if depth >= DEPTH_LIMIT {
        return None;
    }
    resolve(document, node.get(b"Kids").ok()?)
        .as_array()
        .ok()?
        .iter()
        .find_map(|kid| find_name(document, kid, name, depth + 1))
}

/// 이동 대상(배열, 이름, `/D`를 가진 사전)을 쪽과 높이로 바꾼다.
fn destination(
    document: &Document,
    object: &Object,
    pages: &HashMap<ObjectId, usize>,
    depth: usize,
) -> Option<Target> {
    if depth > 4 {
        return None;
    }
    let catalog = document.catalog().ok()?;
    match resolve(document, object) {
        Object::Array(array) => {
            let id = array.first()?.as_reference().ok()?;
            let page = *pages.get(&id)?;
            let number = |index: usize| array.get(index).and_then(|v| v.as_float().ok());
            // /XYZ left top zoom, /FitH top 에서 높이를 읽는다.
            let user_top = match array.get(1).and_then(|v| v.as_name().ok()) {
                Some(b"XYZ") => number(3),
                Some(b"FitH" | b"FitBH") => number(2),
                _ => None,
            };
            let top = user_top.and_then(|top| {
                let space = edit::page_space(document, id)?;
                Some(space.view((space.crop[0], top)).1.max(0.))
            });
            Some(Target::Page { page, top })
        }
        Object::Dictionary(dictionary) => {
            destination(document, dictionary.get(b"D").ok()?, pages, depth + 1)
        }
        Object::Name(name) => {
            let table = resolve(document, catalog.get(b"Dests").ok()?)
                .as_dict()
                .ok()?;
            destination(document, table.get(name).ok()?, pages, depth + 1)
        }
        Object::String(name, _) => {
            let names = resolve(document, catalog.get(b"Names").ok()?)
                .as_dict()
                .ok()?;
            let found = find_name(document, names.get(b"Dests").ok()?, name, 0)?;
            destination(document, found, pages, depth + 1)
        }
        _ => None,
    }
}

/// 쪽마다의 링크. 읽지 못하면 비어 있다.
pub fn read(bytes: &[u8]) -> Vec<Vec<Link>> {
    let Ok(document) = Document::load_mem(bytes) else {
        return Vec::new();
    };
    let ids: Vec<ObjectId> = document.get_pages().into_values().collect();
    let pages: HashMap<ObjectId, usize> = ids.iter().copied().zip(0..).collect();
    ids.iter()
        .map(|&id| {
            let Some(space) = edit::page_space(&document, id) else {
                return Vec::new();
            };
            let Some(annotations) = document
                .get_dictionary(id)
                .ok()
                .and_then(|p| p.get(b"Annots").ok())
                .and_then(|a| resolve(&document, a).as_array().ok())
            else {
                return Vec::new();
            };
            annotations
                .iter()
                .filter_map(|reference| {
                    let link = resolve(&document, reference).as_dict().ok()?;
                    if link.get(b"Subtype").ok()?.as_name().ok()? != b"Link" {
                        return None;
                    }
                    let rect: Vec<f32> = resolve(&document, link.get(b"Rect").ok()?)
                        .as_array()
                        .ok()?
                        .iter()
                        .filter_map(|v| resolve(&document, v).as_float().ok())
                        .collect();
                    let [a, b, c, d] = rect[..] else {
                        return None;
                    };
                    let target = if let Ok(dest) = link.get(b"Dest") {
                        destination(&document, dest, &pages, 0)?
                    } else {
                        let action = resolve(&document, link.get(b"A").ok()?).as_dict().ok()?;
                        match action.get(b"S").ok()?.as_name().ok()? {
                            b"URI" => match resolve(&document, action.get(b"URI").ok()?) {
                                Object::String(uri, _) => {
                                    Target::Url(String::from_utf8_lossy(uri).into_owned())
                                }
                                _ => return None,
                            },
                            b"GoTo" => destination(&document, action.get(b"D").ok()?, &pages, 0)?,
                            // 프로그램 실행이나 다른 파일 열기는 따르지 않는다.
                            _ => return None,
                        }
                    };
                    Some(Link {
                        area: space.view_area([a.min(c), b.min(d), a.max(c), b.max(d)]),
                        target,
                    })
                })
                .collect()
        })
        .collect()
}

/// 점에 있는 링크.
pub fn at(links: &[Link], point: (f32, f32)) -> Option<&Link> {
    links.iter().rev().find(|l| annot::contains(l.area, point))
}

#[cfg(test)]
mod tests {
    use lopdf::dictionary;

    use super::*;
    use crate::pdf::annot::reals;

    #[test]
    fn reads_web_and_internal_links() {
        let mut document = Document::load_mem(&crate::pdf::render::test_pdf(2)).unwrap();
        let ids: Vec<ObjectId> = document.get_pages().into_values().collect();
        let link = |extra: lopdf::Dictionary| {
            let mut link = dictionary! { "Type" => "Annot", "Subtype" => "Link",
            "Rect" => reals(&[10., 160., 60., 180.]) };
            link.extend(&extra);
            Object::Dictionary(link)
        };
        let web = link(dictionary! { "A" => dictionary! { "S" => "URI",
        "URI" => Object::string_literal("https://example.com/") } });
        let direct = link(dictionary! { "Dest" => vec![ids[1].into(), "XYZ".into(),
        0.into(), 250.into(), 0.into()] });
        let named = link(dictionary! { "A" => dictionary! { "S" => "GoTo",
        "D" => Object::string_literal("second") } });
        let run = link(dictionary! { "A" => dictionary! { "S" => "Launch",
        "F" => Object::string_literal("calc.exe") } });
        document
            .get_dictionary_mut(ids[0])
            .unwrap()
            .set("Annots", vec![web, direct, named, run]);
        let root = document
            .trailer
            .get(b"Root")
            .and_then(Object::as_reference)
            .unwrap();
        let tree = dictionary! { "Names" => vec![Object::string_literal("second"),
        Object::Array(vec![ids[1].into(), "Fit".into()])] };
        document
            .get_dictionary_mut(root)
            .unwrap()
            .set("Names", dictionary! { "Dests" => tree });
        let mut bytes = Vec::new();
        document.save_to(&mut bytes).unwrap();

        let links = read(&bytes);
        assert_eq!(links.len(), 2);
        let targets: Vec<&Target> = links[0].iter().map(|l| &l.target).collect();
        assert_eq!(
            targets,
            [
                &Target::Url("https://example.com/".into()),
                // 높이 300인 쪽에서 아래로부터 250은 위에서 50이다.
                &Target::Page {
                    page: 1,
                    top: Some(50.)
                },
                &Target::Page { page: 1, top: None },
            ]
        );
        assert_eq!(links[0][0].area, [10., 20., 50., 20.]);
        assert!(at(&links[0], (20., 30.)).is_some());
        assert!(at(&links[0], (100., 30.)).is_none());
    }
}
