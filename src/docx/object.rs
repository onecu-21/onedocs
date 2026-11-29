//! 그림, 도형, 차트, 수식을 화면에 놓을 개체로 바꾼다.

use std::{io::Cursor, sync::Arc};

use gpui::RenderImage;
use image::{Frame, ImageReader, Limits};
use roxmltree::Node;

pub use super::read::ImageMap as Images;
use crate::model::Object;

/// 관계를 가리키는 속성의 네임스페이스.
pub const R: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
/// 그림 한 변의 최대 픽셀.
const MAX_PIXELS: u32 = 8192;

/// 그림 파일을 그릴 수 있는 형태로 푼다. 지원하지 않거나 너무 크면 `None`.
pub fn decode(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_PIXELS);
    limits.max_image_height = Some(MAX_PIXELS);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut pixels = reader.decode().ok()?.into_rgba8();
    // GPUI는 BGRA 순서를 쓴다.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    Some(Arc::new(RenderImage::new(vec![Frame::new(pixels)])))
}

fn find<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.descendants().find(|n| n.tag_name().name() == name)
}

/// `<w:t>`나 `<m:t>`의 글자를 이어 붙인다.
fn text_of(node: Node) -> String {
    node.descendants()
        .filter(|n| n.tag_name().name() == "t")
        .filter_map(|n| n.text())
        .collect::<String>()
        .replace(['\n', '\r'], " ")
}

/// VML 스타일 문자열의 길이 값 (pt, px, in).
fn style_length(style: &str, name: &str) -> Option<f32> {
    let value = style.split(';').find_map(|part| {
        let (key, value) = part.split_once(':')?;
        (key.trim() == name).then(|| value.trim())
    })?;
    let (number, scale) = if let Some(v) = value.strip_suffix("pt") {
        (v, 96. / 72.)
    } else if let Some(v) = value.strip_suffix("in") {
        (v, 96.)
    } else {
        (value.strip_suffix("px").unwrap_or(value), 1.)
    };
    number.parse::<f32>().ok().map(|v| v * scale)
}

fn hex_color(value: Option<&str>) -> Option<u32> {
    let value = value?.strip_prefix('#')?.get(..6)?;
    u32::from_str_radix(value, 16).ok()
}

pub fn drawing(node: Node, images: &Images) -> Object {
    let mut object = Object {
        width: 120.,
        height: 40.,
        image: None,
        label: "개체".into(),
        fill: 0xf1f5f9,
        stroke: 0x94a3b8,
    };
    if let Some(extent) = find(node, "extent") {
        // EMU(914400분의 1인치)를 96 DPI 픽셀로.
        let length = |name| {
            extent
                .attribute(name)
                .and_then(|v: &str| v.parse::<f32>().ok())
                .map(|v| v / 9525.)
        };
        object.width = length("cx").unwrap_or(object.width);
        object.height = length("cy").unwrap_or(object.height);
    } else if let Some(shape) = node
        .descendants()
        .find(|n| n.is_element() && n.attribute("style").is_some())
    {
        let style = shape.attribute("style").unwrap_or("");
        object.width = style_length(style, "width").unwrap_or(object.width);
        object.height = style_length(style, "height").unwrap_or(object.height);
        object.fill = hex_color(shape.attribute("fillcolor")).unwrap_or(object.fill);
        object.stroke = hex_color(shape.attribute("strokecolor")).unwrap_or(object.stroke);
    }
    object.width = object.width.clamp(1., 4000.);
    object.height = object.height.clamp(1., 4000.);

    let embedded = find(node, "blip")
        .and_then(|n| n.attribute((R, "embed")))
        .or_else(|| find(node, "imagedata").and_then(|n| n.attribute((R, "id"))));
    if find(node, "chart").is_some() {
        object.label = "차트 (미리보기 미지원)".into();
    } else if let Some(content) = find(node, "txbxContent") {
        object.label = text_of(content);
    } else if let Some(id) = embedded {
        object.image = images.get(id).cloned();
        object.label = "그림 (표시할 수 없는 형식)".into();
    }
    object
}

pub fn math(node: Node) -> Object {
    Object {
        width: 0.,
        height: 28.,
        image: None,
        label: format!("수식  {}", text_of(node)),
        fill: 0xf8fafc,
        stroke: 0xcbd5e1,
    }
}
