//! 쪽 하나를 Direct2D로 그린다. 인쇄 미리보기와 실제 인쇄가 같은 코드를 쓴다.

use std::collections::HashMap;

use gpui::RenderImage;
use windows::{
    Win32::{
        Foundation::HMODULE,
        Graphics::{
            Direct2D::{Common::*, *},
            Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            DirectWrite::*,
            Dxgi::{Common::*, IDXGIDevice, IDXGISurface},
            Imaging::{CLSID_WICImagingFactory, IWICImagingFactory},
        },
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
    },
    core::{HSTRING, Interface, Result, w},
};
use windows_numerics::{Matrix3x2, Vector2};

use super::page::{Area, Op, Text};

/// 그리기에 필요한 장치들.
pub struct Devices {
    d3d: ID3D11Device,
    pub d2d: ID2D1Device,
    write: IDWriteFactory,
    pub imaging: IWICImagingFactory,
}

fn d3d_device(driver: D3D_DRIVER_TYPE) -> Result<ID3D11Device> {
    let mut device = None;
    // SAFETY: 출력 포인터는 호출 동안 유효하다.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            None,
        )?;
    }
    device.ok_or_else(windows::core::Error::empty)
}

impl Devices {
    pub fn new() -> Result<Self> {
        // 그래픽 장치를 쓸 수 없으면 소프트웨어 렌더러를 쓴다.
        let d3d =
            d3d_device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| d3d_device(D3D_DRIVER_TYPE_WARP))?;
        // SAFETY: 모두 새 COM 객체를 만드는 호출이다.
        unsafe {
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)?;
            let d2d = factory.CreateDevice(&d3d.cast::<IDXGIDevice>()?)?;
            Ok(Self {
                d3d,
                d2d,
                write: DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?,
                imaging: CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?,
            })
        }
    }

    pub fn context(&self) -> Result<ID2D1DeviceContext> {
        // SAFETY: 유효한 장치에서 컨텍스트를 만든다.
        unsafe {
            self.d2d
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)
        }
    }

    /// 미리보기 한 장을 담을 표면과, 그 표면에 그리는 대상.
    pub fn surface(
        &self,
        context: &ID2D1DeviceContext,
        width: u32,
        height: u32,
        dpi: f32,
    ) -> Result<(IDXGISurface, ID2D1Bitmap1)> {
        let description = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        // SAFETY: 설명 구조체와 출력 포인터는 호출 동안 유효하다.
        unsafe {
            let mut texture = None;
            self.d3d
                .CreateTexture2D(&description, None, Some(&mut texture))?;
            let surface: IDXGISurface = texture.ok_or_else(windows::core::Error::empty)?.cast()?;
            let properties = D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: pixel_format(),
                dpiX: dpi,
                dpiY: dpi,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                ..Default::default()
            };
            let target = context.CreateBitmapFromDxgiSurface(&surface, Some(&properties))?;
            Ok((surface, target))
        }
    }
}

fn pixel_format() -> D2D1_PIXEL_FORMAT {
    D2D1_PIXEL_FORMAT {
        format: DXGI_FORMAT_B8G8R8A8_UNORM,
        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
    }
}

pub fn color(value: u32) -> D2D1_COLOR_F {
    let [_, r, g, b] = value.to_be_bytes();
    D2D1_COLOR_F {
        r: f32::from(r) / 255.,
        g: f32::from(g) / 255.,
        b: f32::from(b) / 255.,
        a: 1.,
    }
}

fn rectangle([x, y, width, height]: Area) -> D2D_RECT_F {
    D2D_RECT_F {
        left: x,
        top: y,
        right: x + width,
        bottom: y + height,
    }
}

/// 쪽을 용지 가운데에 놓는 변환. 방향이 다르면 돌리고, 용지보다 크면 줄인다.
/// `zoom`은 용지 전체에 곱하는 미리보기 배율.
pub fn placement(page: (f32, f32), paper: (f32, f32), zoom: f32) -> Matrix3x2 {
    let rotate = (page.0 > page.1) != (paper.0 > paper.1);
    let (width, height) = if rotate { (page.1, page.0) } else { page };
    let fit = (paper.0 / width).min(paper.1 / height).min(1.);
    let x = (paper.0 - width * fit) / 2. * zoom;
    let y = (paper.1 - height * fit) / 2. * zoom;
    let s = fit * zoom;
    if rotate {
        // 쪽의 (x, y)를 (높이 - y, x)로 옮긴다.
        Matrix3x2 {
            M11: 0.,
            M12: s,
            M21: -s,
            M22: 0.,
            M31: x + page.1 * s,
            M32: y,
        }
    } else {
        Matrix3x2 {
            M11: s,
            M12: 0.,
            M21: 0.,
            M22: s,
            M31: x,
            M32: y,
        }
    }
}

/// 그리기 중인 컨텍스트. 좌표는 쪽 왼쪽 위 기준의 96 DPI 픽셀(DIP)이다.
pub struct Canvas<'a> {
    pub devices: &'a Devices,
    pub context: &'a ID2D1DeviceContext,
    /// (글꼴, 크기 비트, 굵게, 기울임)별 글자 형식.
    pub formats: HashMap<(String, u32, bool, bool), IDWriteTextFormat>,
}

impl<'a> Canvas<'a> {
    pub fn new(devices: &'a Devices, context: &'a ID2D1DeviceContext) -> Self {
        Self {
            devices,
            context,
            formats: HashMap::new(),
        }
    }

    pub fn draw(&mut self, op: &Op) -> Result<()> {
        match op {
            Op::Fill { area, color } => self.fill(*area, *color),
            Op::Text(text) => self.text(text),
            Op::Image { area, image } => self.image(*area, image),
        }
    }

    pub fn fill(&mut self, area: Area, value: u32) -> Result<()> {
        // SAFETY: BeginDraw와 EndDraw 사이에서 호출된다.
        unsafe {
            let brush = self.context.CreateSolidColorBrush(&color(value), None)?;
            self.context.FillRectangle(&rectangle(area), &brush);
        }
        Ok(())
    }

    fn format(&mut self, text: &Text) -> Result<IDWriteTextFormat> {
        let key = (
            text.family.clone(),
            text.size.to_bits(),
            text.bold,
            text.italic,
        );
        if let Some(format) = self.formats.get(&key) {
            return Ok(format.clone());
        }
        // SAFETY: 글꼴 이름은 호출 동안 유효하다.
        let format = unsafe {
            let format = self.devices.write.CreateTextFormat(
                &HSTRING::from(text.family.as_str()),
                None,
                if text.bold {
                    DWRITE_FONT_WEIGHT_BOLD
                } else {
                    DWRITE_FONT_WEIGHT_NORMAL
                },
                if text.italic {
                    DWRITE_FONT_STYLE_ITALIC
                } else {
                    DWRITE_FONT_STYLE_NORMAL
                },
                DWRITE_FONT_STRETCH_NORMAL,
                text.size.max(1.),
                w!("ko-kr"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format
        };
        self.formats.insert(key, format.clone());
        Ok(format)
    }

    fn text(&mut self, text: &Text) -> Result<()> {
        let format = self.format(text)?;
        let units: Vec<u16> = text.text.encode_utf16().collect();
        let range = DWRITE_TEXT_RANGE {
            startPosition: 0,
            length: units.len() as u32,
        };
        // SAFETY: 버퍼와 출력 구조체는 호출 동안 유효하다.
        unsafe {
            let layout = self
                .devices
                .write
                .CreateTextLayout(&units, &format, 1e6, 1e6)?;
            if text.underline {
                layout.SetUnderline(true, range)?;
            }
            if text.strike {
                layout.SetStrikethrough(true, range)?;
            }
            let mut lines = [DWRITE_LINE_METRICS::default()];
            let mut count = 0;
            layout.GetLineMetrics(Some(&mut lines), &mut count)?;
            let brush = self
                .context
                .CreateSolidColorBrush(&color(text.color), None)?;
            self.context.DrawTextLayout(
                Vector2 {
                    X: text.x,
                    Y: text.baseline - lines[0].baseline,
                },
                &layout,
                &brush,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
        }
        Ok(())
    }

    /// 위에서 아래 순서의 BGRA 그림. `pixels`의 알파는 곱해져 있어야 한다.
    pub fn bitmap(&mut self, area: Area, width: u32, height: u32, pixels: &[u8]) -> Result<()> {
        if pixels.len() < width as usize * height as usize * 4 {
            return Ok(());
        }
        let properties = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: pixel_format(),
            dpiX: 96.,
            dpiY: 96.,
            ..Default::default()
        };
        // SAFETY: 버퍼 길이가 크기 이상임을 확인했다.
        unsafe {
            let bitmap = self.context.CreateBitmap(
                D2D_SIZE_U { width, height },
                Some(pixels.as_ptr().cast()),
                width * 4,
                &properties,
            )?;
            self.context.DrawBitmap(
                &bitmap,
                Some(&rectangle(area)),
                1.,
                D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
                None,
                None,
            );
        }
        Ok(())
    }

    fn image(&mut self, area: Area, image: &RenderImage) -> Result<()> {
        let Some(bytes) = image.as_bytes(0) else {
            return Ok(());
        };
        let size = image.size(0);
        let mut pixels = bytes.to_vec();
        for pixel in pixels.as_chunks_mut::<4>().0 {
            let alpha = u16::from(pixel[3]);
            for channel in &mut pixel[..3] {
                *channel = (u16::from(*channel) * alpha / 255) as u8;
            }
        }
        self.bitmap(area, size.width.0 as u32, size.height.0 as u32, &pixels)
    }
}
