//! 입력 양식(AcroForm)의 칸을 읽고 값을 채운다.

use std::collections::BTreeMap;

use lopdf::{Dictionary, Document, Object, ObjectId, dictionary};

use super::{
    annot::{self, Area, Space},
    glyphs::Fonts,
};

/// 채운 값: 필드 객체 번호 → 글. 단추는 상태 이름이며 꺼짐은 `Off`.
pub type Values = BTreeMap<ObjectId, String>;

/// 단추를 끈 상태의 이름.
pub const OFF: &str = "Off";

const READ_ONLY: i64 = 1;
const MULTILINE: i64 = 1 << 12;
const RADIO: i64 = 1 << 15;
const PUSH_BUTTON: i64 = 1 << 16;
/// 부모를 따라 올라갈 최대 깊이.
const DEPTH_LIMIT: usize = 32;
/// 크기를 정하지 않은 칸의 최대 글자 크기.
const AUTO_SIZE: f32 = 12.;

#[derive(Clone, Debug, PartialEq)]
pub enum FieldKind {
    Text {
        multiline: bool,
    },
    /// 켰을 때의 상태 이름.
    Check {
        on: String,
    },
    Radio {
        on: String,
    },
    /// (저장하는 값, 보여 주는 글)
    Choice {
        options: Vec<(String, String)>,
    },
}

/// 화면에 보이는 입력 칸 하나.
#[derive(Clone, Debug)]
pub struct Widget {
    pub page: usize,
    pub field: ObjectId,
    /// 보기 좌표의 위치.
    pub area: Area,
    pub kind: FieldKind,
    /// 파일에 저장돼 있던 값.
    pub value: String,
}

fn resolve<'a>(document: &'a Document, object: &'a Object) -> &'a Object {
    document.dereference(object).map_or(object, |(_, o)| o)
}

fn dictionary_at<'a>(
    document: &'a Document,
    parent: &'a Dictionary,
    key: &[u8],
) -> Option<&'a Dictionary> {
    resolve(document, parent.get(key).ok()?).as_dict().ok()
}

/// 자신이나 부모에게서 속성을 찾는다.
fn inherited<'a>(document: &'a Document, id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut current = id;
    for _ in 0..DEPTH_LIMIT {
        let node = document.get_dictionary(current).ok()?;
        if let Ok(value) = node.get(key) {
            return Some(resolve(document, value));
        }
        current = node.get(b"Parent").and_then(Object::as_reference).ok()?;
    }
    None
}

/// PDF 글자열이나 이름을 읽는다.
fn text(object: &Object) -> String {
    match object {
        Object::Name(name) => String::from_utf8_lossy(name).into_owned(),
        Object::String(bytes, _) => match bytes.strip_prefix(&[0xfe, 0xff]) {
            Some(utf16) => {
                let units: Vec<u16> = utf16
                    .chunks(2)
                    .filter_map(|c| Some(u16::from_be_bytes([c[0], *c.get(1)?])))
                    .collect();
                String::from_utf16_lossy(&units)
            }
            // PDFDocEncoding의 흔한 범위는 Latin-1과 같다.
            None => bytes.iter().map(|&b| char::from(b)).collect(),
        },
        _ => String::new(),
    }
}

/// 칸을 대표하는 필드. 이름이 없는 위젯은 부모가 필드다.
fn field_of(document: &Document, widget: ObjectId) -> ObjectId {
    let mut current = widget;
    for _ in 0..DEPTH_LIMIT {
        let Ok(node) = document.get_dictionary(current) else {
            break;
        };
        if node.has(b"T") {
            break;
        }
        match node.get(b"Parent").and_then(Object::as_reference) {
            Ok(parent) => current = parent,
            Err(_) => break,
        }
    }
    current
}

/// 단추 위젯의 켜짐 상태 이름.
fn on_state(document: &Document, widget: &Dictionary) -> Option<String> {
    let appearances = dictionary_at(document, widget, b"AP")?;
    dictionary_at(document, appearances, b"N")?
        .iter()
        .map(|(name, _)| String::from_utf8_lossy(name).into_owned())
        .find(|name| name != OFF)
}

/// 한 쪽의 입력 칸들. 읽기 전용과 누름 단추는 뺀다.
pub fn widgets(document: &Document, page: usize, id: ObjectId, space: Space) -> Vec<Widget> {
    let Some(annotations) = document
        .get_dictionary(id)
        .ok()
        .and_then(|p| p.get(b"Annots").ok())
        .and_then(|a| resolve(document, a).as_array().ok())
    else {
        return Vec::new();
    };
    annotations
        .iter()
        .filter_map(|reference| {
            let widget_id = reference.as_reference().ok()?;
            let widget = document.get_dictionary(widget_id).ok()?;
            if widget.get(b"Subtype").ok()?.as_name().ok()? != b"Widget" {
                return None;
            }
            let field = field_of(document, widget_id);
            let flags = inherited(document, widget_id, b"Ff")
                .and_then(|f| f.as_i64().ok())
                .unwrap_or(0);
            if flags & READ_ONLY != 0 {
                return None;
            }
            let rect: Vec<f32> = resolve(document, widget.get(b"Rect").ok()?)
                .as_array()
                .ok()?
                .iter()
                .filter_map(|v| resolve(document, v).as_float().ok())
                .collect();
            let [a, b, c, d] = rect[..] else {
                return None;
            };
            let kind = match inherited(document, widget_id, b"FT")?.as_name().ok()? {
                b"Tx" => FieldKind::Text {
                    multiline: flags & MULTILINE != 0,
                },
                b"Btn" if flags & PUSH_BUTTON == 0 => {
                    let on = on_state(document, widget)?;
                    if flags & RADIO != 0 {
                        FieldKind::Radio { on }
                    } else {
                        FieldKind::Check { on }
                    }
                }
                b"Ch" => {
                    let options = inherited(document, widget_id, b"Opt")?
                        .as_array()
                        .ok()?
                        .iter()
                        .map(|option| match resolve(document, option) {
                            Object::Array(pair) if pair.len() == 2 => (
                                text(resolve(document, &pair[0])),
                                text(resolve(document, &pair[1])),
                            ),
                            single => (text(single), text(single)),
                        })
                        .collect();
                    FieldKind::Choice { options }
                }
                _ => return None,
            };
            let value = inherited(document, widget_id, b"V")
                .map(|v| match v {
                    Object::Array(list) => list
                        .first()
                        .map_or_else(String::new, |v| text(resolve(document, v))),
                    single => text(single),
                })
                .unwrap_or_default();
            Some(Widget {
                page,
                field,
                area: space.view_area([a.min(c), b.min(d), a.max(c), b.max(d)]),
                kind,
                value,
            })
        })
        .collect()
}

/// 필드에 딸린 위젯들. 필드가 곧 위젯일 수 있다.
fn field_widgets(document: &Document, field: ObjectId, depth: usize) -> Vec<ObjectId> {
    let Ok(node) = document.get_dictionary(field) else {
        return Vec::new();
    };
    let kids = node
        .get(b"Kids")
        .ok()
        .and_then(|k| resolve(document, k).as_array().ok());
    match kids {
        Some(kids) if depth < DEPTH_LIMIT => kids
            .iter()
            .filter_map(|k| k.as_reference().ok())
            .flat_map(|k| field_widgets(document, k, depth + 1))
            .collect(),
        _ => vec![field],
    }
}

/// 값을 필드에 넣고, 어느 뷰어에서나 보이도록 칸의 모양을 다시 만든다.
pub fn fill(
    document: &mut Document,
    values: &Values,
    fonts: &mut Option<Fonts>,
) -> Result<(), String> {
    for (&field, value) in values {
        let Some(kind) = inherited(document, field, b"FT").and_then(|t| t.as_name().ok()) else {
            continue;
        };
        let button = kind == b"Btn";
        let stored = if button {
            Object::Name(value.clone().into_bytes())
        } else {
            annot::text_string(value)
        };
        // 선택 목록은 저장값 대신 보여 주는 글을 그린다.
        let shown = inherited(document, field, b"Opt")
            .and_then(|o| o.as_array().ok())
            .and_then(|options| {
                options
                    .iter()
                    .find_map(|option| match resolve(document, option) {
                        Object::Array(pair) if pair.len() == 2 => {
                            (text(resolve(document, &pair[0])) == *value)
                                .then(|| text(resolve(document, &pair[1])))
                        }
                        _ => None,
                    })
            })
            .unwrap_or_else(|| value.clone());
        let widgets = field_widgets(document, field, 0);
        {
            let node = document
                .get_dictionary_mut(field)
                .map_err(|e| e.to_string())?;
            node.set("V", stored);
            // 선택 번호와 서식 있는 값은 새 값과 어긋나므로 지운다.
            node.remove(b"I");
            node.remove(b"RV");
        }
        for widget in widgets {
            if button {
                let state = document
                    .get_dictionary(widget)
                    .ok()
                    .and_then(|w| on_state(document, w))
                    .filter(|on| on == value)
                    .unwrap_or_else(|| OFF.into());
                if let Ok(node) = document.get_dictionary_mut(widget) {
                    node.set("AS", Object::Name(state.into_bytes()));
                }
            } else {
                draw_text(document, widget, &shown, fonts)?;
            }
        }
    }
    Ok(())
}

/// 글자 칸의 모양: 칸의 배경과 테두리 위에 글자를 그린다.
fn draw_text(
    document: &mut Document,
    widget: ObjectId,
    value: &str,
    fonts: &mut Option<Fonts>,
) -> Result<(), String> {
    if fonts.is_none() {
        *fonts = Some(Fonts::system()?);
    }
    let fonts = fonts.as_ref().ok_or("글꼴이 없습니다")?;
    let node = document.get_dictionary(widget).map_err(|e| e.to_string())?;
    let rect: Vec<f32> = node
        .get(b"Rect")
        .ok()
        .and_then(|r| resolve(document, r).as_array().ok())
        .map(|r| {
            r.iter()
                .filter_map(|v| resolve(document, v).as_float().ok())
                .collect()
        })
        .unwrap_or_default();
    let [a, b, c, d] = rect[..] else {
        return Ok(());
    };
    let (width, height) = ((c - a).abs(), (d - b).abs());
    let flags = inherited(document, widget, b"Ff")
        .and_then(|f| f.as_i64().ok())
        .unwrap_or(0);
    let multiline = flags & MULTILINE != 0;
    // 기본 모양 문자열 "/Font 크기 Tf"에서 크기를 읽는다. 0은 자동이다.
    let requested = inherited(document, widget, b"DA")
        .map(text)
        .and_then(|da| {
            let parts: Vec<&str> = da.split_whitespace().collect();
            let at = parts.iter().position(|&p| p == "Tf")?;
            parts.get(at.checked_sub(1)?)?.parse::<f32>().ok()
        })
        .filter(|&s| s > 0.);

    let color = |key: &[u8]| -> Option<String> {
        let characteristics = dictionary_at(document, node, b"MK")?;
        let values: Vec<f32> = resolve(document, characteristics.get(key).ok()?)
            .as_array()
            .ok()?
            .iter()
            .filter_map(|v| v.as_float().ok())
            .collect();
        match values[..] {
            [gray] => Some(format!("{gray} {gray} {gray}")),
            [r, g, b] => Some(format!("{r} {g} {b}")),
            _ => None,
        }
    };
    let mut content = String::new();
    if let Some(background) = color(b"BG") {
        content.push_str(&format!("{background} rg 0 0 {width} {height} re f\n"));
    }
    if let Some(border) = color(b"BC") {
        content.push_str(&format!(
            "{border} RG 1 w 0.5 0.5 {} {} re S\n",
            width - 1.,
            height - 1.
        ));
    }

    let inner = (width - 4.).max(1.);
    let mut size = requested.unwrap_or_else(|| {
        if multiline {
            AUTO_SIZE
        } else {
            (height * 0.66).min(AUTO_SIZE)
        }
    });
    // 자동 크기의 한 줄 칸은 넘치면 글자를 줄인다.
    if requested.is_none() && !multiline {
        let needed = fonts.width(value, size);
        if needed > inner {
            size = (size * inner / needed).max(4.);
        }
    }
    let lines = if multiline {
        wrap(fonts, value, size, inner)
    } else {
        vec![value.replace(['\r', '\n'], " ")]
    };
    // 칸 밖으로 나가는 글자는 자른다. y가 아래로 늘어나도록 뒤집는다.
    content.push_str(&format!(
        "/Tx BMC\nq 1 1 {} {} re W n\n1 0 0 -1 0 {height} cm 0 g\n",
        width - 2.,
        height - 2.
    ));
    for (index, line) in lines.iter().enumerate() {
        let baseline = if multiline {
            2. + size * (index as f32 * 1.3 + 1.)
        } else {
            height / 2. + size * 0.36
        };
        let mut path = String::new();
        fonts.line(&mut path, line, size, 2., baseline);
        if !path.is_empty() {
            content.push_str(&path);
            content.push_str("f\n");
        }
    }
    content.push_str("Q\nEMC\n");

    let appearance = annot::appearance(
        document,
        [0., 0., width, height],
        content,
        Dictionary::new(),
    );
    document
        .get_dictionary_mut(widget)
        .map_err(|e| e.to_string())?
        .set("AP", dictionary! { "N" => appearance });
    Ok(())
}

/// 너비에 맞춰 줄을 나눈다. 빈칸이 있으면 빈칸에서 나눈다.
fn wrap(fonts: &Fonts, value: &str, size: f32, width: f32) -> Vec<String> {
    let mut lines = Vec::new();
    for paragraph in value.replace('\r', "").split('\n') {
        let mut line = String::new();
        for ch in paragraph.chars() {
            line.push(ch);
            if fonts.width(&line, size) > width && line.chars().count() > 1 {
                let split = line
                    .rfind(' ')
                    .filter(|&i| i > 0)
                    .map_or(line.len() - ch.len_utf8(), |i| i + 1);
                let rest = line.split_off(split);
                lines.push(std::mem::replace(&mut line, rest));
            }
        }
        lines.push(line);
    }
    lines
}

/// 시험용 양식: 200×200 쪽에 글자 칸, 체크박스, 라디오 두 개, 선택 목록이 있다.
#[cfg(test)]
pub fn test_form() -> Vec<u8> {
    use super::annot::reals;
    use lopdf::Stream;

    let mut document = Document::load_mem(&super::render::test_pdf(1)).unwrap();
    let page = document.get_pages()[&1];
    // 단추 모양: 켜면 칸을 검게 채운다.
    let mut states = |on: &str| {
        let mark = |document: &mut Document, content: &str| {
            document.add_object(Stream::new(
                dictionary! { "Type" => "XObject", "Subtype" => "Form",
                "BBox" => reals(&[0., 0., 20., 20.]) },
                content.as_bytes().to_vec(),
            ))
        };
        let checked = mark(&mut document, "0 g 0 0 20 20 re f");
        let empty = mark(&mut document, "0 0 20 20 re S");
        let mut normal = Dictionary::new();
        normal.set(on, checked);
        normal.set(OFF, empty);
        dictionary! { "N" => normal }
    };
    let (check, first, second) = (states("Yes"), states("A"), states("B"));
    let widget = |rect: [f32; 4]| {
        dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Rect" => reals(&rect), "P" => page }
    };
    let mut text_field = widget([85., 160., 195., 180.]);
    text_field.set("FT", "Tx");
    text_field.set("T", Object::string_literal("name"));
    text_field.set("DA", Object::string_literal("/Helv 0 Tf 0 g"));
    let mut box_field = widget([90., 120., 110., 140.]);
    box_field.set("FT", "Btn");
    box_field.set("T", Object::string_literal("agree"));
    box_field.set("AP", check);
    box_field.set("AS", OFF);
    let mut choice = widget([85., 20., 195., 40.]);
    choice.set("FT", "Ch");
    choice.set("T", Object::string_literal("city"));
    choice.set(
        "Opt",
        vec![
            Object::Array(vec![
                Object::string_literal("seoul"),
                annot::text_string("서울"),
            ]),
            Object::string_literal("Busan"),
        ],
    );
    let ids = [
        document.add_object(text_field),
        document.add_object(box_field),
        document.add_object(choice),
    ];
    let radio = document.new_object_id();
    let buttons: Vec<ObjectId> = [(first, 90.), (second, 120.)]
        .into_iter()
        .map(|(appearance, x)| {
            let mut button = widget([x, 80., x + 20., 100.]);
            button.set("Parent", radio);
            button.set("AP", appearance);
            button.set("AS", OFF);
            document.add_object(button)
        })
        .collect();
    let kids: Vec<Object> = buttons.iter().map(|&b| b.into()).collect();
    document.objects.insert(
        radio,
        Object::Dictionary(dictionary! { "FT" => "Btn", "Ff" => RADIO,
        "T" => Object::string_literal("size"), "Kids" => kids }),
    );
    let annotations: Vec<Object> = ids.iter().chain(&buttons).map(|&i| i.into()).collect();
    document
        .get_dictionary_mut(page)
        .unwrap()
        .set("Annots", annotations);
    let fields: Vec<Object> = ids.iter().chain([&radio]).map(|&i| i.into()).collect();
    let root = document
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .unwrap();
    document
        .get_dictionary_mut(root)
        .unwrap()
        .set("AcroForm", dictionary! { "Fields" => fields });
    let mut bytes = Vec::new();
    document.save_to(&mut bytes).unwrap();
    bytes
}
