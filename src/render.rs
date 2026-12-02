// Hardware-accelerated Direct2D + DirectWrite renderer backed by a 32-bit premultiplied ARGB DIB
// and presented with Win32 UpdateLayeredWindow (zero WebView2, zero WPF overhead).

use std::collections::HashMap;
use std::ffi::c_void;

use windows::core::{w, Interface, PCWSTR};
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Foundation::{BOOL, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_BEZIER_SEGMENT, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED,
    D2D1_FIGURE_BEGIN_HOLLOW, D2D1_FIGURE_END_CLOSED, D2D1_FIGURE_END_OPEN, D2D1_GRADIENT_STOP,
    D2D1_PIXEL_FORMAT, D2D_POINT_2F, D2D_RECT_F, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1GeometrySink, ID2D1PathGeometry,
    ID2D1SolidColorBrush, ID2D1StrokeStyle, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE, D2D1_ARC_SEGMENT,
    D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_CAP_STYLE_ROUND, D2D1_ELLIPSE,
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_GAMMA_2_2, D2D1_LAYER_PARAMETERS,
    D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES, D2D1_LINE_JOIN_ROUND, D2D1_PRESENT_OPTIONS_NONE,
    D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
    D2D1_STROKE_STYLE_PROPERTIES, D2D1_SWEEP_DIRECTION_CLOCKWISE,
    D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING,
    DWRITE_TEXT_METRICS, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION,
    DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

use crate::hearts::PixelRect;
use crate::theme::Color;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontWeightKind {
    Regular,
    SemiBold,
    Bold,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Clone, Debug)]
pub struct HitRegion {
    pub rect: RectF,
    pub id: String,
    pub tooltip: String,
    pub hand_cursor: bool,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct FormatKey {
    mono: bool,
    size_tenths: u32,
    weight: FontWeightKind,
    align: TextAlign,
    vcenter: bool,
    wrap: bool,
}

pub struct D2DEngine {
    pub d2d_factory: ID2D1Factory,
    pub dwrite_factory: IDWriteFactory,
    pub round_stroke: ID2D1StrokeStyle,
    formats: HashMap<FormatKey, IDWriteTextFormat>,
}

impl D2DEngine {
    pub fn new() -> Result<Self, String> {
        unsafe {
            let d2d_factory: ID2D1Factory =
                D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
                    .map_err(|e| format!("D2D1CreateFactory failed: {}", e))?;
            let dwrite_factory: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
                .map_err(|e| format!("DWriteCreateFactory failed: {}", e))?;

            let stroke_props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 2.0,
                ..Default::default()
            };
            let round_stroke = d2d_factory
                .CreateStrokeStyle(&stroke_props, None)
                .map_err(|e| format!("CreateStrokeStyle failed: {}", e))?;

            Ok(Self {
                d2d_factory,
                dwrite_factory,
                round_stroke,
                formats: HashMap::new(),
            })
        }
    }

    pub fn get_format(
        &mut self,
        mono: bool,
        size_px: f32,
        weight: FontWeightKind,
        align: TextAlign,
        vcenter: bool,
        wrap: bool,
    ) -> Option<IDWriteTextFormat> {
        let size_tenths = (size_px.max(4.0) * 10.0).round() as u32;
        let key = FormatKey {
            mono,
            size_tenths,
            weight,
            align,
            vcenter,
            wrap,
        };
        if let Some(f) = self.formats.get(&key) {
            return Some(f.clone());
        }
        unsafe {
            let family: PCWSTR = if mono { w!("Consolas") } else { w!("Segoe UI") };
            let dw_weight = match weight {
                FontWeightKind::Regular => DWRITE_FONT_WEIGHT_NORMAL,
                FontWeightKind::SemiBold => DWRITE_FONT_WEIGHT_SEMI_BOLD,
                FontWeightKind::Bold => DWRITE_FONT_WEIGHT_BOLD,
            };
            let fmt = self
                .dwrite_factory
                .CreateTextFormat(
                    family,
                    None,
                    dw_weight,
                    DWRITE_FONT_STYLE_NORMAL,
                    DWRITE_FONT_STRETCH_NORMAL,
                    size_tenths as f32 / 10.0,
                    w!("en-us"),
                )
                .ok()?;
            let _ = fmt.SetTextAlignment(match align {
                TextAlign::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            let _ = fmt.SetParagraphAlignment(if vcenter {
                DWRITE_PARAGRAPH_ALIGNMENT_CENTER
            } else {
                DWRITE_PARAGRAPH_ALIGNMENT_NEAR
            });
            let _ = fmt.SetWordWrapping(if wrap {
                DWRITE_WORD_WRAPPING_WRAP
            } else {
                DWRITE_WORD_WRAPPING_NO_WRAP
            });
            self.formats.insert(key, fmt.clone());
            Some(fmt)
        }
    }

    pub fn measure_text(
        &mut self,
        text: &str,
        mono: bool,
        size_px: f32,
        weight: FontWeightKind,
        max_w: f32,
        wrap: bool,
    ) -> (f32, f32) {
        if text.is_empty() {
            return (0.0, size_px * 1.3);
        }
        let Some(fmt) = self.get_format(mono, size_px, weight, TextAlign::Left, false, wrap) else {
            return (text.len() as f32 * size_px * 0.55, size_px * 1.3);
        };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(layout): Result<IDWriteTextLayout, _> = self
                .dwrite_factory
                .CreateTextLayout(&utf16, &fmt, max_w.max(1.0), 4000.0)
            else {
                return (text.len() as f32 * size_px * 0.55, size_px * 1.3);
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_ok() {
                (m.widthIncludingTrailingWhitespace.ceil(), m.height.ceil())
            } else {
                (text.len() as f32 * size_px * 0.55, size_px * 1.3)
            }
        }
    }
}

pub struct LayeredSurface {
    rt: ID2D1DCRenderTarget,
    mem_dc: HDC,
    hbmp: HBITMAP,
    old_obj: HGDIOBJ,
    pub px_w: i32,
    pub px_h: i32,
    pub hits: Vec<HitRegion>,
    bits: usize, // the DIB's pixels (BGRA, premultiplied, top-down)
}

impl LayeredSurface {
    pub fn new(engine: &D2DEngine) -> Result<Self, String> {
        unsafe {
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_NONE,
                minLevel: Default::default(),
            };
            let rt = engine
                .d2d_factory
                .CreateDCRenderTarget(&props)
                .map_err(|e| format!("CreateDCRenderTarget failed: {}", e))?;
            // Use grayscale AA on per-pixel alpha layered surfaces so semi-transparent pixels stay crisp
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let mem_dc = CreateCompatibleDC(None);
            Ok(Self {
                rt,
                mem_dc,
                hbmp: HBITMAP::default(),
                old_obj: HGDIOBJ::default(),
                bits: 0,
                px_w: 0,
                px_h: 0,
                hits: Vec::new(),
            })
        }
    }

    fn ensure_size(&mut self, w: i32, h: i32) -> bool {
        let w = w.max(1);
        let h = h.max(1);
        if self.px_w == w && self.px_h == h && !self.hbmp.is_invalid() {
            return true;
        }
        unsafe {
            if !self.hbmp.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
                let _ = DeleteObject(self.hbmp);
                self.hbmp = HBITMAP::default();
            }
            let bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let Ok(hbmp) = CreateDIBSection(self.mem_dc, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) else {
                return false;
            };
            self.old_obj = SelectObject(self.mem_dc, hbmp);
            self.hbmp = hbmp;
            self.bits = bits as usize;
            self.px_w = w;
            self.px_h = h;
            true
        }
    }

    pub fn begin_draw<'a>(
        &'a mut self,
        engine: &'a mut D2DEngine,
        dip_w: f32,
        dip_h: f32,
        scale: f32,
    ) -> Option<Canvas<'a>> {
        let px_w = (dip_w * scale).ceil().max(1.0) as i32;
        let px_h = (dip_h * scale).ceil().max(1.0) as i32;
        if !self.ensure_size(px_w, px_h) {
            #[cfg(test)]
            eprintln!("begin_draw: ensure_size failed");
            return None;
        }
        self.hits.clear();
        unsafe {
            let bind_rect = RECT {
                left: 0,
                top: 0,
                right: self.px_w,
                bottom: self.px_h,
            };
            if let Err(_e) = self.rt.BindDC(self.mem_dc, &bind_rect) {
                #[cfg(test)]
                eprintln!("begin_draw: BindDC failed: {}", _e);
                return None;
            }
            self.rt.BeginDraw();
            self.rt.SetTransform(&Matrix3x2 {
                M11: scale,
                M12: 0.0,
                M21: 0.0,
                M22: scale,
                M31: 0.0,
                M32: 0.0,
            });
            self.rt.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));
            let brush = self
                .rt
                .CreateSolidColorBrush(
                    &D2D1_COLOR_F {
                        r: 1.0,
                        g: 1.0,
                        b: 1.0,
                        a: 1.0,
                    },
                    None,
                )
                .ok()?;

            Some(Canvas {
                engine,
                rt: &self.rt,
                brush,
                hits: &mut self.hits,
                dip_w,
                dip_h,
                scale,
                haywire: 0.0,
                noise: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1,
            })
        }
    }

    /// Finishes a frame without showing it (off-screen drawing, tests).
    #[allow(dead_code)]
    pub fn end_draw(&mut self) -> bool {
        unsafe { self.rt.EndDraw(None, None).is_ok() }
    }

    pub fn end_and_present(&mut self, hwnd: HWND, pos: Option<(i32, i32)>, global_alpha: u8) -> bool {
        unsafe {
            if self.rt.EndDraw(None, None).is_err() {
                return false;
            }
            let screen_dc = GetDC(None);
            let pt_src = POINT { x: 0, y: 0 };
            let sz = SIZE {
                cx: self.px_w,
                cy: self.px_h,
            };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: global_alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let pt_dst = pos.map(|(x, y)| POINT { x, y });
            let dst_ptr = pt_dst.as_ref().map(|p| p as *const POINT);
            let ok = UpdateLayeredWindow(
                hwnd,
                screen_dc,
                dst_ptr,
                Some(&sz),
                self.mem_dc,
                Some(&pt_src),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .is_ok();
            let _ = ReleaseDC(None, screen_dc);
            ok
        }
    }

    /// Writes what was last drawn as a 24-bit BMP over a dark background (smoke-test screenshots).
    pub fn save_bmp(&self, path: &std::path::Path) -> std::io::Result<()> {
        let (w, h) = (self.px_w.max(0) as usize, self.px_h.max(0) as usize);
        if self.bits == 0 || w == 0 || h == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::Other, "nothing drawn"));
        }
        let px = unsafe { std::slice::from_raw_parts(self.bits as *const u8, w * h * 4) };
        let row = (w * 3 + 3) & !3;
        let mut out = Vec::with_capacity(54 + row * h);
        let size = (54 + row * h) as u32;
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0, 54, 0, 0, 0, 40, 0, 0, 0]);
        out.extend_from_slice(&(w as i32).to_le_bytes());
        out.extend_from_slice(&(h as i32).to_le_bytes()); // bottom-up
        out.extend_from_slice(&[1, 0, 24, 0, 0, 0, 0, 0]);
        out.extend_from_slice(&((row * h) as u32).to_le_bytes());
        out.extend_from_slice(&[0u8; 16]);
        let bg = [0x30u32, 0x2A, 0x26]; // B, G, R
        for y in (0..h).rev() {
            let start = out.len();
            for x in 0..w {
                let o = (y * w + x) * 4;
                let a = px[o + 3] as u32;
                for c in 0..3 {
                    out.push((px[o + c] as u32 + bg[c] * (255 - a) / 255).min(255) as u8);
                }
            }
            out.resize(start + row, 0);
        }
        std::fs::write(path, out)
    }

    pub fn hit_test(&self, px_x: i32, px_y: i32, scale: f32) -> Option<&HitRegion> {
        let lx = px_x as f32 / scale.max(0.1);
        let ly = px_y as f32 / scale.max(0.1);
        // Reverse order so topmost interactive controls win over container areas
        self.hits.iter().rev().find(|h| h.rect.contains(lx, ly))
    }
}

impl Drop for LayeredSurface {
    fn drop(&mut self) {
        unsafe {
            if !self.hbmp.is_invalid() {
                SelectObject(self.mem_dc, self.old_obj);
                let _ = DeleteObject(self.hbmp);
            }
            if !self.mem_dc.is_invalid() {
                let _ = DeleteDC(self.mem_dc);
            }
        }
    }
}

fn to_d2d_color(c: Color) -> D2D1_COLOR_F {
    let (r, g, b, a) = c.to_f32_rgba();
    D2D1_COLOR_F { r, g, b, a }
}

#[allow(dead_code)]
pub struct Canvas<'a> {
    pub engine: &'a mut D2DEngine,
    rt: &'a ID2D1DCRenderTarget,
    brush: ID2D1SolidColorBrush,
    hits: &'a mut Vec<HitRegion>,
    pub dip_w: f32,
    pub dip_h: f32,
    pub scale: f32,
    /// 0..1: digits jump and that share of the other characters turn into junk
    pub haywire: f32,
    noise: u64,
}

impl<'a> Canvas<'a> {
    fn set_color(&self, c: Color) {
        unsafe {
            self.brush.SetColor(&to_d2d_color(c));
        }
    }

    pub fn hit(&mut self, rect: RectF, id: impl Into<String>, tooltip: impl Into<String>, hand_cursor: bool) {
        self.hits.push(HitRegion {
            rect,
            id: id.into(),
            tooltip: tooltip.into(),
            hand_cursor,
        });
    }

    pub fn push_clip(&self, r: RectF) {
        unsafe {
            self.rt.PushAxisAlignedClip(
                &D2D_RECT_F {
                    left: r.x,
                    top: r.y,
                    right: r.x + r.w,
                    bottom: r.y + r.h,
                },
                D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }
    }

    pub fn pop_clip(&self) {
        unsafe {
            self.rt.PopAxisAlignedClip();
        }
    }

    pub fn fill_rect(&self, x: f32, y: f32, w: f32, h: f32, c: Color) {
        if w <= 0.0 || h <= 0.0 || c.a == 0 {
            return;
        }
        self.set_color(c);
        unsafe {
            self.rt.FillRectangle(
                &D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                &self.brush,
            );
        }
    }

    pub fn fill_round_rect(&self, r: RectF, radius: f32, c: Color) {
        if r.w <= 0.0 || r.h <= 0.0 || c.a == 0 {
            return;
        }
        self.set_color(c);
        unsafe {
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: r.x,
                    top: r.y,
                    right: r.x + r.w,
                    bottom: r.y + r.h,
                },
                radiusX: radius,
                radiusY: radius,
            };
            self.rt.FillRoundedRectangle(&rr, &self.brush);
        }
    }

    pub fn stroke_round_rect(&self, r: RectF, radius: f32, thickness: f32, c: Color) {
        if r.w <= 0.0 || r.h <= 0.0 || c.a == 0 {
            return;
        }
        self.set_color(c);
        unsafe {
            let half = thickness * 0.5;
            let rr = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: r.x + half,
                    top: r.y + half,
                    right: r.x + r.w - half,
                    bottom: r.y + r.h - half,
                },
                radiusX: (radius - half).max(0.0),
                radiusY: (radius - half).max(0.0),
            };
            self.rt.DrawRoundedRectangle(&rr, &self.brush, thickness, None);
        }
    }

    pub fn fill_vgrad_round_rect(&self, r: RectF, radius: f32, top_c: Color, bot_c: Color) {
        if r.w <= 0.0 || r.h <= 0.0 || (top_c.a == 0 && bot_c.a == 0) {
            return;
        }
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: to_d2d_color(top_c),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: to_d2d_color(bot_c),
                },
            ];
            let Ok(gs) = self
                .rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, Default::default())
            else {
                self.fill_round_rect(r, radius, bot_c);
                return;
            };
            let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES {
                startPoint: D2D_POINT_2F { x: r.x, y: r.y },
                endPoint: D2D_POINT_2F {
                    x: r.x,
                    y: r.y + r.h,
                },
            };
            if let Ok(lg) = self.rt.CreateLinearGradientBrush(&props, None, &gs) {
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: r.x,
                        top: r.y,
                        right: r.x + r.w,
                        bottom: r.y + r.h,
                    },
                    radiusX: radius,
                    radiusY: radius,
                };
                self.rt.FillRoundedRectangle(&rr, &lg);
            }
        }
    }

    pub fn fill_radial_glow(&self, cx: f32, cy: f32, radius: f32, center_c: Color) {
        if radius <= 0.0 || center_c.a == 0 {
            return;
        }
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP {
                    position: 0.0,
                    color: to_d2d_color(center_c),
                },
                D2D1_GRADIENT_STOP {
                    position: 1.0,
                    color: to_d2d_color(center_c.with_alpha(0)),
                },
            ];
            let Ok(gs) = self
                .rt
                .CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, Default::default())
            else {
                return;
            };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F { x: cx, y: cy },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: radius,
                radiusY: radius,
            };
            if let Ok(rg) = self.rt.CreateRadialGradientBrush(&props, None, &gs) {
                self.rt.FillEllipse(
                    &D2D1_ELLIPSE {
                        point: D2D_POINT_2F { x: cx, y: cy },
                        radiusX: radius,
                        radiusY: radius,
                    },
                    &rg,
                );
            }
        }
    }

    pub fn fill_circle(&self, cx: f32, cy: f32, radius: f32, c: Color) {
        if radius <= 0.0 || c.a == 0 {
            return;
        }
        self.set_color(c);
        unsafe {
            self.rt.FillEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
            );
        }
    }

    pub fn stroke_circle(&self, cx: f32, cy: f32, radius: f32, thickness: f32, c: Color) {
        if radius <= 0.0 || c.a == 0 {
            return;
        }
        self.set_color(c);
        unsafe {
            self.rt.DrawEllipse(
                &D2D1_ELLIPSE {
                    point: D2D_POINT_2F { x: cx, y: cy },
                    radiusX: radius,
                    radiusY: radius,
                },
                &self.brush,
                thickness,
                None,
            );
        }
    }

    pub fn stroke_arc(&self, cx: f32, cy: f32, radius: f32, pct: f32, thickness: f32, c: Color) {
        let clamped = pct.clamp(0.0, 99.9);
        if clamped <= 0.4 || radius <= 0.0 || c.a == 0 {
            return;
        }
        let angle = (clamped / 100.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
        let start = D2D_POINT_2F {
            x: cx,
            y: cy - radius,
        };
        let end = D2D_POINT_2F {
            x: cx + radius * angle.cos(),
            y: cy + radius * angle.sin(),
        };
        unsafe {
            let Ok(pg): Result<ID2D1PathGeometry, _> = self.engine.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink): Result<ID2D1GeometrySink, _> = pg.Open() else {
                return;
            };
            sink.BeginFigure(start, D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: end,
                size: D2D_SIZE_F {
                    width: radius,
                    height: radius,
                },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if clamped > 50.0 {
                    D2D1_ARC_SIZE_LARGE
                } else {
                    D2D1_ARC_SIZE_SMALL
                },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.set_color(c);
                self.rt
                    .DrawGeometry(&pg, &self.brush, thickness, &self.engine.round_stroke);
            }
        }
    }

    pub fn draw_line(&self, x1: f32, y1: f32, x2: f32, y2: f32, thickness: f32, c: Color) {
        if c.a == 0 {
            return;
        }
        self.set_color(c);
        unsafe {
            self.rt.DrawLine(
                D2D_POINT_2F { x: x1, y: y1 },
                D2D_POINT_2F { x: x2, y: y2 },
                &self.brush,
                thickness,
                None,
            );
        }
    }

    pub fn stroke_polyline(&self, pts: &[(f32, f32)], ox: f32, oy: f32, thickness: f32, c: Color) {
        if pts.len() < 2 || c.a == 0 {
            return;
        }
        unsafe {
            let Ok(pg): Result<ID2D1PathGeometry, _> = self.engine.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink): Result<ID2D1GeometrySink, _> = pg.Open() else {
                return;
            };
            sink.BeginFigure(
                D2D_POINT_2F {
                    x: ox + pts[0].0,
                    y: oy + pts[0].1,
                },
                D2D1_FIGURE_BEGIN_HOLLOW,
            );
            let d2d_pts: Vec<D2D_POINT_2F> = pts[1..]
                .iter()
                .map(|&(px, py)| D2D_POINT_2F {
                    x: ox + px,
                    y: oy + py,
                })
                .collect();
            sink.AddLines(&d2d_pts);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            if sink.Close().is_ok() {
                self.set_color(c);
                self.rt
                    .DrawGeometry(&pg, &self.brush, thickness, &self.engine.round_stroke);
            }
        }
    }

    pub fn fill_area_under_polyline(&self, pts: &[(f32, f32)], ox: f32, oy: f32, bottom_h: f32, c: Color) {
        if pts.len() < 2 || c.a == 0 {
            return;
        }
        unsafe {
            let Ok(pg): Result<ID2D1PathGeometry, _> = self.engine.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink): Result<ID2D1GeometrySink, _> = pg.Open() else {
                return;
            };
            sink.BeginFigure(
                D2D_POINT_2F {
                    x: ox + pts[0].0,
                    y: oy + bottom_h,
                },
                D2D1_FIGURE_BEGIN_FILLED,
            );
            let mut d2d_pts: Vec<D2D_POINT_2F> = pts
                .iter()
                .map(|&(px, py)| D2D_POINT_2F {
                    x: ox + px,
                    y: oy + py,
                })
                .collect();
            if let Some(&(last_x, _)) = pts.last() {
                d2d_pts.push(D2D_POINT_2F {
                    x: ox + last_x,
                    y: oy + bottom_h,
                });
            }
            sink.AddLines(&d2d_pts);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.set_color(c);
                self.rt.FillGeometry(&pg, &self.brush, None);
            }
        }
    }

    /// A soft elliptical glow: `c` at the centre fading to nothing at the edge.
    pub fn fill_glow_ellipse(&self, cx: f32, cy: f32, rx: f32, ry: f32, c: Color) {
        if rx <= 0.0 || ry <= 0.0 || c.a == 0 {
            return;
        }
        unsafe {
            let stops = [
                D2D1_GRADIENT_STOP { position: 0.0, color: to_d2d_color(c) },
                D2D1_GRADIENT_STOP { position: 1.0, color: to_d2d_color(c.with_alpha(0)) },
            ];
            let Ok(gs) = self.rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, Default::default()) else {
                return;
            };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center: D2D_POINT_2F { x: cx, y: cy },
                gradientOriginOffset: D2D_POINT_2F { x: 0.0, y: 0.0 },
                radiusX: rx,
                radiusY: ry,
            };
            if let Ok(rg) = self.rt.CreateRadialGradientBrush(&props, None, &gs) {
                self.rt.FillEllipse(&D2D1_ELLIPSE { point: D2D_POINT_2F { x: cx, y: cy }, radiusX: rx, radiusY: ry }, &rg);
            }
        }
    }

    /// A filled polygon (searchlight cones, sunbeams).
    pub fn fill_polygon(&self, pts: &[(f32, f32)], ox: f32, oy: f32, c: Color) {
        if pts.len() < 3 || c.a == 0 {
            return;
        }
        unsafe {
            let Ok(pg): Result<ID2D1PathGeometry, _> = self.engine.d2d_factory.CreatePathGeometry() else {
                return;
            };
            let Ok(sink): Result<ID2D1GeometrySink, _> = pg.Open() else {
                return;
            };
            sink.BeginFigure(D2D_POINT_2F { x: ox + pts[0].0, y: oy + pts[0].1 }, D2D1_FIGURE_BEGIN_FILLED);
            let rest: Vec<D2D_POINT_2F> = pts[1..].iter().map(|&(x, y)| D2D_POINT_2F { x: ox + x, y: oy + y }).collect();
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            if sink.Close().is_ok() {
                self.set_color(c);
                self.rt.FillGeometry(&pg, &self.brush, None);
            }
        }
    }

    pub fn rand01(&mut self) -> f32 {
        self.noise = self.noise.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.noise >> 40) as u32) as f32 / (1u32 << 24) as f32
    }

    fn scramble(&mut self, text: &str) -> String {
        const JUNK: &[char] = &['#', '%', '&', '@', '$', '!', '?', '/', '\\', '|', '<', '>', '~', '^', '*', '=', '+',
            '\u{2591}', '\u{2592}', '\u{2593}', '\u{2588}', '\u{A4}', '\u{A7}', '\u{C6}', '\u{D8}'];
        let p = self.haywire;
        text.chars()
            .map(|ch| {
                if ch.is_ascii_digit() {
                    char::from(b'0' + (self.rand01() * 10.0) as u8 % 10)
                } else if !ch.is_whitespace() && self.rand01() < p {
                    JUNK[(self.rand01() * JUNK.len() as f32) as usize % JUNK.len()]
                } else {
                    ch
                }
            })
            .collect()
    }

    pub fn fill_pixel_rects(&self, ox: f32, oy: f32, rects: &[PixelRect], c: Color) {
        if rects.is_empty() || c.a == 0 {
            return;
        }
        self.set_color(c);
        unsafe {
            for r in rects {
                self.rt.FillRectangle(
                    &D2D_RECT_F {
                        left: ox + r.x,
                        top: oy + r.y,
                        right: ox + r.x + r.w,
                        bottom: oy + r.y + r.h,
                    },
                    &self.brush,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &mut self,
        text: &str,
        r: RectF,
        size_px: f32,
        weight: FontWeightKind,
        c: Color,
        align: TextAlign,
        vcenter: bool,
        wrap: bool,
    ) {
        self.draw_text_ex(text, false, r, size_px, weight, c, align, vcenter, wrap);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_text_ex(
        &mut self,
        text: &str,
        mono: bool,
        r: RectF,
        size_px: f32,
        weight: FontWeightKind,
        c: Color,
        align: TextAlign,
        vcenter: bool,
        wrap: bool,
    ) {
        if text.is_empty() || r.w <= 0.0 || r.h <= 0.0 || c.a == 0 {
            return;
        }
        let junked;
        let text = if self.haywire > 0.0 {
            junked = self.scramble(text);
            junked.as_str()
        } else {
            text
        };
        let Some(fmt) = self
            .engine
            .get_format(mono, size_px, weight, align, vcenter, wrap)
        else {
            return;
        };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        self.set_color(c);
        unsafe {
            self.rt.DrawText(
                &utf16,
                &fmt,
                &D2D_RECT_F {
                    left: r.x,
                    top: r.y,
                    right: r.x + r.w,
                    bottom: r.y + r.h,
                },
                &self.brush,
                windows::Win32::Graphics::Direct2D::D2D1_DRAW_TEXT_OPTIONS_CLIP,
                Default::default(),
            );
        }
    }

    pub fn draw_tooltip_overlay(&mut self, text: &str, mouse_x: f32, mouse_y: f32) {
        if text.trim().is_empty() {
            return;
        }
        let max_w = (self.dip_w - 16.0).clamp(120.0, 260.0);
        let (tw, th) = self
            .engine
            .measure_text(text, false, 10.5, FontWeightKind::Regular, max_w, true);
        let box_w = (tw + 14.0).min(self.dip_w - 8.0);
        let box_h = (th + 10.0).min(self.dip_h - 8.0);
        let mut bx = mouse_x + 8.0;
        let mut by = mouse_y + 16.0;
        if bx + box_w > self.dip_w - 4.0 {
            bx = (self.dip_w - box_w - 4.0).max(4.0);
        }
        if by + box_h > self.dip_h - 4.0 {
            by = (mouse_y - box_h - 6.0).max(4.0);
        }
        let rect = RectF::new(bx, by, box_w, box_h);
        self.fill_round_rect(rect, 6.0, Color::argb(0xF5, 0x12, 0x12, 0x17));
        self.stroke_round_rect(rect, 6.0, 1.0, Color::argb(0x45, 0xFF, 0xFF, 0xFF));
        self.draw_text(
            text,
            RectF::new(bx + 7.0, by + 5.0, box_w - 14.0, box_h - 10.0),
            10.5,
            FontWeightKind::Regular,
            Color::rgb(0xE4, 0xE4, 0xE7),
            TextAlign::Left,
            false,
            true,
        );
    }
}

// Keep unused imports clean
const _: Option<D2D1_BEZIER_SEGMENT> = None;
const _: Option<D2D1_LAYER_PARAMETERS> = None;
const _: Option<BOOL> = None;
const _: usize = 0;
fn _assert_interface<T: Interface>() { let _ = D2D1_PRESENT_OPTIONS_NONE; }
