//! 쪽의 SVG를 그림으로 바꾼다. 뒤 스레드에서 부른다.

use std::sync::Arc;

use gpui::RenderImage;
use image::{Frame, RgbaImage};
use resvg::tiny_skia::{Color, Pixmap, Transform};
use rhwp::renderer::pdf::{
    PdfExportOptions, apply_pdf_font_options, parse_svg_with_synthetic_italic,
    pdf_font_fallback_selector_with_limits, prepare_svg_with_synthetic_bold,
};
use usvg::{ImageHrefResolver, ImageKind, Options, Tree, fontdb::Database};

/// 렌더링한 그림 한 변의 최대 픽셀.
const MAX_SIDE: f32 = 4096.;

pub type Fonts = Arc<Database>;

/// 설치된 글꼴. 없는 글꼴을 대신할 가족도 정해 둔다.
pub fn fonts() -> Fonts {
    let mut fonts = Database::new();
    fonts.load_system_fonts();
    fonts.set_serif_family("Batang");
    fonts.set_sans_serif_family("Malgun Gothic");
    fonts.set_monospace_family("GulimChe");
    Arc::new(fonts)
}

pub fn options() -> PdfExportOptions {
    PdfExportOptions {
        // 기본값인 D2Coding은 Windows에 없는 글꼴이다.
        fallback_mono: "GulimChe".into(),
        ..Default::default()
    }
}

/// 쪽 안의 그림이 SVG(WMF·EMF를 바꾼 것)이면 그 안의 그림도 그린다.
fn images() -> ImageHrefResolver<'static> {
    let default = ImageHrefResolver::default_data_resolver();
    ImageHrefResolver {
        resolve_data: Box::new(move |mime, data, options| match mime {
            "image/svg+xml" => Tree::from_data(&data, options).ok().map(ImageKind::SVG),
            _ => default(mime, data, options),
        }),
        // 문서가 가리키는 파일 경로는 읽지 않는다.
        resolve_string: Box::new(|_, _| None),
    }
}

/// 한 쪽의 BGRA 그림. `scale`은 SVG 한 단위(96 DPI 픽셀)당 픽셀 수.
pub fn draw(svg: &str, scale: f32, fonts: &Fonts) -> Option<Arc<RenderImage>> {
    let mut parsing = Options {
        fontdb: fonts.clone(),
        image_href_resolver: images(),
        ..Options::default()
    };
    parsing.font_resolver.select_fallback = pdf_font_fallback_selector_with_limits(4096, 1 << 20);
    // PDF 변환과 같은 순서로, 굵은 면이 없는 글꼴은 굵게, 기울인 면이 없는 글꼴은 기울여 그린다.
    let svg = apply_pdf_font_options(svg, &options());
    let (svg, _) = prepare_svg_with_synthetic_bold(&svg, &parsing).ok()?;
    let (tree, _) = parse_svg_with_synthetic_italic(&svg, &parsing).ok()?;

    let size = tree.size();
    let scale = scale.min(MAX_SIDE / size.width().max(size.height()).max(1.));
    let mut pixmap = Pixmap::new(
        (size.width() * scale).ceil().max(1.) as u32,
        (size.height() * scale).ceil().max(1.) as u32,
    )?;
    pixmap.fill(Color::WHITE);
    resvg::render(
        &tree,
        Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );

    let (width, height) = (pixmap.width(), pixmap.height());
    let mut pixels = pixmap.take();
    // GPUI는 BGRA 순서를 쓴다. 배경이 불투명하므로 알파 곱은 영향이 없다.
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = RgbaImage::from_raw(width, height, pixels)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hwp::engine::{Engine, Format};

    #[test]
    fn draws_a_page_with_text() {
        let mut core = rhwp::DocumentCore::new_empty();
        core.create_blank_document_native().unwrap();
        core.insert_text_native(0, 0, 0, "OneDocs 한글 시험")
            .unwrap();
        let bytes = core.export_hwp_native().unwrap();
        let engine = Engine::open(&bytes, Format::Hwp).unwrap();
        let svg = engine.svg(0).unwrap();
        let image = draw(&svg, 1., &fonts()).unwrap();
        let size = image.size(0);
        // A4를 96 DPI로 그린 크기.
        assert!((size.width.0 - 794).abs() <= 1 && (size.height.0 - 1123).abs() <= 1);
        let pixels = image.as_bytes(0).unwrap();
        assert!(pixels.as_chunks::<4>().0.iter().any(|p| p[0] < 128));
        assert_eq!(pixels[0..3], [255, 255, 255]);
        if let Some(directory) = std::env::var_os("ONEDOCS_DUMP_DIR") {
            let mut rgba = pixels.to_vec();
            for p in rgba.as_chunks_mut::<4>().0 {
                p.swap(0, 2);
            }
            RgbaImage::from_raw(size.width.0 as u32, size.height.0 as u32, rgba)
                .unwrap()
                .save(std::path::Path::new(&directory).join("blank.png"))
                .unwrap();
        }
    }
}
