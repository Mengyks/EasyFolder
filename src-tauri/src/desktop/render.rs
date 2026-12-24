//! Desktop icon-level rendering into a 32-bit premultiplied BGRA buffer
//! (docs/05 §4, S-B6). Icons are composited in Rust at their exact desktop
//! pixel size with an EasyFolder badge; labels are drawn with GDI+ using the
//! system icon-title font (`SPI_GETICONTITLELOGFONT`), at most two lines with a
//! centered ellipsis. Pure with respect to Win32 windows — `render_overlay` can
//! be unit-tested.

use crate::desktop::layout::{cell_height_px, label_gap_px, LABEL_LINE_HEIGHT_DIP};
use std::collections::HashMap;
use std::fs;
use std::rc::Rc;
use windows::core::HSTRING;
use windows::Win32::Graphics::Gdi::LOGFONTW;
use windows::Win32::Graphics::GdiPlus::{
    FlushIntentionSync, FontStyleBold, FontStyleRegular, GdiplusShutdown, GdiplusStartup,
    GdiplusStartupInput, GdiplusStartupOutput, GdipCreateBitmapFromScan0, GdipCreateFont,
    GdipCreateFontFamilyFromName, GdipCreateSolidFill, GdipCreateStringFormat, GdipDeleteBrush,
    GdipDeleteFont, GdipDeleteFontFamily, GdipDeleteGraphics, GdipDeleteStringFormat,
    GdipDisposeImage, GdipDrawString, GdipFlush, GdipGetImageGraphicsContext, GdipMeasureString,
    GdipSetSmoothingMode, GdipSetStringFormatAlign, GdipSetStringFormatFlags,
    GdipSetStringFormatLineAlign, GdipSetTextRenderingHint, GpBitmap, GpBrush, GpFont,
    GpFontFamily, GpGraphics, GpImage, GpSolidFill, GpStringFormat, RectF, SmoothingModeAntiAlias,
    StringAlignmentCenter, StringAlignmentNear, StringFormatFlagsNoWrap,
    TextRenderingHintAntiAliasGridFit, UnitPixel,
};
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETICONTITLELOGFONT, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};

const PLACEHOLDER_APP: &[u8] = include_bytes!("../../../tests/fixtures/icons/app.png");
const PLACEHOLDER_FILE: &[u8] = include_bytes!("../../../tests/fixtures/icons/file.png");
const PLACEHOLDER_FOLDER: &[u8] = include_bytes!("../../../tests/fixtures/icons/folder.png");
const PLACEHOLDER_MISSING: &[u8] = include_bytes!("../../../tests/fixtures/icons/missing.png");

pub const PH_APP: &str = "ph:app";
pub const PH_FILE: &str = "ph:file";
pub const PH_FOLDER: &str = "ph:folder";
pub const PH_MISSING: &str = "ph:missing";

/// GDI+ `PixelFormat32bppPARGB` (premultiplied ARGB, BGRA byte order in memory).
const PIXEL_FORMAT_32BPP_PARGB: i32 = 0x000E_200B;

pub struct GdiPlusGuard {
    token: usize,
}

impl GdiPlusGuard {
    pub fn new() -> Option<Self> {
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: false.into(),
            SuppressExternalCodecs: false.into(),
        };
        let mut token: usize = 0;
        let mut output = GdiplusStartupOutput::default();
        // SAFETY: standard GDI+ initialisation; token is released in Drop.
        let status = unsafe { GdiplusStartup(&mut token, &input, &mut output) };
        if status.0 == 0 {
            Some(Self { token })
        } else {
            None
        }
    }
}

impl Drop for GdiPlusGuard {
    fn drop(&mut self) {
        // SAFETY: token was returned by GdiplusStartup.
        unsafe { GdiplusShutdown(self.token) };
    }
}

// ---------- icon resource cache ----------

struct DecodedIcon {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Default)]
pub struct IconStore {
    decoded: HashMap<String, Rc<DecodedIcon>>,
    scaled: HashMap<(String, u32), Rc<Vec<u8>>>,
}

impl IconStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn load_decoded(&mut self, key: &str) -> Option<Rc<DecodedIcon>> {
        if let Some(d) = self.decoded.get(key) {
            return Some(Rc::clone(d));
        }
        let bytes: Vec<u8> = match key {
            PH_APP => PLACEHOLDER_APP.to_vec(),
            PH_FILE => PLACEHOLDER_FILE.to_vec(),
            PH_FOLDER => PLACEHOLDER_FOLDER.to_vec(),
            PH_MISSING => PLACEHOLDER_MISSING.to_vec(),
            path => fs::read(path).ok()?,
        };
        let img = image::load_from_memory(&bytes).ok()?.to_rgba8();
        let decoded = Rc::new(DecodedIcon {
            width: img.width(),
            height: img.height(),
            rgba: img.into_raw(),
        });
        self.decoded.insert(key.to_string(), Rc::clone(&decoded));
        Some(decoded)
    }

    /// Returns an RGBA buffer scaled to `size`×`size` (cached per key+size).
    pub fn get_scaled(&mut self, key: &str, size: u32) -> Option<Rc<Vec<u8>>> {
        let cache_key = (key.to_string(), size);
        if let Some(buf) = self.scaled.get(&cache_key) {
            return Some(Rc::clone(buf));
        }
        let decoded = self.load_decoded(key)?;
        let resized = if decoded.width == size && decoded.height == size {
            decoded.rgba.clone()
        } else {
            let img = image::RgbaImage::from_raw(decoded.width, decoded.height, decoded.rgba.clone())?;
            image::imageops::resize(&img, size, size, image::imageops::FilterType::Lanczos3).into_raw()
        };
        let rc = Rc::new(resized);
        self.scaled.insert(cache_key, Rc::clone(&rc));
        Some(rc)
    }

    /// `true` when an RGBA buffer is already cached for `(key, size)`.
    pub fn has(&self, key: &str, size: u32) -> bool {
        self.scaled.contains_key(&(key.to_string(), size))
    }

    /// Inserts a pre-extracted straight-alpha RGBA icon (e.g. from
    /// `IShellItemImageFactory` on the STA pool) into the cache.
    pub fn insert_rgba(&mut self, key: &str, size: u32, rgba: Vec<u8>) -> bool {
        if size == 0 || rgba.len() != (size as usize) * (size as usize) * 4 {
            return false;
        }
        self.scaled
            .insert((key.to_string(), size), Rc::new(rgba));
        true
    }
}

// ---------- draw model ----------

#[derive(Debug, Clone, PartialEq)]
pub struct TileDraw {
    pub folder_id: String,
    pub name: String,
    /// Icon bitmap top-left in DIP, relative to the monitor work area.
    pub x: f64,
    pub y: f64,
    /// Icon size in DIP (`GetViewModeAndIconSize().imageSize`).
    pub size_dip: f64,
    /// Grid pitch in DIP (for cell width / label width).
    pub pitch_x_dip: f64,
    pub pitch_y_dip: f64,
    /// Cache key in `IconStore` for this folder icon at the current pixel size.
    pub icon_key: String,
    pub hovered: bool,
    pub pressed: bool,
    pub drop_target: bool,
    /// 0..1 accent pulse strength (new-tile highlight / animation).
    pub highlight: f32,
    pub rename_highlight: bool,
    /// Floating drag ghost: drawn at the cursor with slight translucency.
    pub floating: bool,
    /// Degraded `ShowSuperHidden=1` mode: the real icon is visible, so the
    /// overlay draws nothing here (the hit region still receives input).
    pub hit_only: bool,
}

// ---------- system label font ----------

struct LabelFont {
    face: String,
    size_dip: f32,
    weight: i32,
}

fn load_label_font() -> LabelFont {
    let mut lf = LOGFONTW::default();
    // SAFETY: read-only SystemParametersInfo query into a LOGFONTW buffer.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETICONTITLELOGFONT,
            0,
            Some(&mut lf as *mut LOGFONTW as *mut std::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    // In a Per-Monitor-V2-aware process, SPI_GETICONTITLELOGFONT already returns
    // lfHeight scaled to the system DPI (e.g. -24 at 200%). Normalize it back to
    // DIP against the system DPI so `render_overlay` can multiply by the target
    // monitor scale exactly once.
    // SAFETY: plain DPI query; DPI-unaware processes see the virtualized 96 DPI.
    let sys_dpi = unsafe { GetDpiForSystem() } as f32;
    let sys_scale = if sys_dpi >= 48.0 { sys_dpi / 96.0 } else { 1.0 };
    if ok.is_ok() {
        let face_len = lf
            .lfFaceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(lf.lfFaceName.len());
        let face = String::from_utf16_lossy(&lf.lfFaceName[..face_len]);
        let size_dip = if lf.lfHeight < 0 {
            (-lf.lfHeight) as f32 / sys_scale
        } else if lf.lfHeight > 0 {
            (lf.lfHeight as f32 * 0.75) / sys_scale
        } else {
            12.0
        };
        LabelFont {
            face: if face.is_empty() {
                "Microsoft YaHei UI".to_string()
            } else {
                face
            },
            size_dip: size_dip.clamp(6.0, 48.0),
            weight: if lf.lfWeight == 0 { 400 } else { lf.lfWeight },
        }
    } else {
        LabelFont {
            face: "Microsoft YaHei UI".to_string(),
            size_dip: 12.0,
            weight: 400,
        }
    }
}

const TILE_SPRITE_CACHE_LIMIT: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SpriteKey {
    icon_key: String,
    name: String,
    scale_bits: u64,
    size_dip_bits: u64,
    pitch_x_bits: u64,
    pitch_y_bits: u64,
    flags: u8,
    theme_light: bool,
}

struct TileSprite {
    width: u32,
    height: u32,
    /// Premultiplied BGRA cell bitmap (icon + badge + label + state background).
    data: Vec<u8>,
}

pub struct RenderResources {
    pub gdiplus: Option<GdiPlusGuard>,
    pub icons: IconStore,
    label_font: LabelFont,
    /// Cached wrapped/ellipsized label lines per (name, width px, font px) so
    /// hover/drag repaints do not re-measure every character through GDI+.
    wrapped_labels: HashMap<(String, u32, u32), Vec<String>>,
    /// Pre-rendered icon cell sprites per visual state (name/geometry/flags).
    tile_sprites: HashMap<SpriteKey, Rc<TileSprite>>,
}

impl RenderResources {
    pub fn new() -> Self {
        Self {
            gdiplus: GdiPlusGuard::new(),
            icons: IconStore::new(),
            label_font: load_label_font(),
            wrapped_labels: HashMap::new(),
            tile_sprites: HashMap::new(),
        }
    }
}

// ---------- pixel canvas (premultiplied BGRA) ----------

pub struct Canvas<'a> {
    pub buf: &'a mut [u8],
    pub width: i32,
    pub height: i32,
}

type Rgba = [u8; 4]; // straight (non-premultiplied) r,g,b,a

impl<'a> Canvas<'a> {
    fn blend(&mut self, x: i32, y: i32, color: Rgba, coverage: f32) {
        if x < 0 || y < 0 || x >= self.width || y >= self.height {
            return;
        }
        let cov = coverage.clamp(0.0, 1.0);
        if cov <= 0.0 {
            return;
        }
        let src_a = (color[3] as f32 / 255.0) * cov;
        if src_a <= 0.0 {
            return;
        }
        let idx = ((y * self.width + x) * 4) as usize;
        let inv = 1.0 - src_a;
        // Premultiplied BGRA destination.
        let sr = color[0] as f32 * src_a;
        let sg = color[1] as f32 * src_a;
        let sb = color[2] as f32 * src_a;
        self.buf[idx] = (sb + self.buf[idx] as f32 * inv).min(255.0) as u8;
        self.buf[idx + 1] = (sg + self.buf[idx + 1] as f32 * inv).min(255.0) as u8;
        self.buf[idx + 2] = (sr + self.buf[idx + 2] as f32 * inv).min(255.0) as u8;
        self.buf[idx + 3] =
            ((src_a * 255.0) + self.buf[idx + 3] as f32 * inv).min(255.0) as u8;
    }

    pub fn clear(&mut self) {
        self.buf.fill(0);
    }

    fn sdf_rounded_rect(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
        let cx = x + w * 0.5;
        let cy = y + h * 0.5;
        let hw = w * 0.5;
        let hh = h * 0.5;
        let radius = r.min(hw).min(hh).max(0.0);
        let dx = (px - cx).abs() - (hw - radius);
        let dy = (py - cy).abs() - (hh - radius);
        let ax = dx.max(0.0);
        let ay = dy.max(0.0);
        ax.hypot(ay) + dx.max(dy).min(0.0) - radius
    }

    pub fn fill_rounded_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: Rgba) {
        let x0 = (x - 1.0).floor().max(0.0) as i32;
        let y0 = (y - 1.0).floor().max(0.0) as i32;
        let x1 = (x + w + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (y + h + 1.0).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                let d = Self::sdf_rounded_rect(
                    px as f32 + 0.5,
                    py as f32 + 0.5,
                    x,
                    y,
                    w,
                    h,
                    radius,
                );
                let coverage = 0.5 - d;
                self.blend(px, py, color, coverage);
            }
        }
    }

    pub fn stroke_rounded_rect(
        &mut self,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        radius: f32,
        thickness: f32,
        color: Rgba,
    ) {
        let half = thickness * 0.5;
        let x0 = (x - thickness - 1.0).floor().max(0.0) as i32;
        let y0 = (y - thickness - 1.0).floor().max(0.0) as i32;
        let x1 = (x + w + thickness + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (y + h + thickness + 1.0).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                let d = Self::sdf_rounded_rect(
                    px as f32 + 0.5,
                    py as f32 + 0.5,
                    x,
                    y,
                    w,
                    h,
                    radius,
                )
                .abs();
                let coverage = (half - d + 0.5).clamp(0.0, 1.0);
                self.blend(px, py, color, coverage);
            }
        }
    }

    pub fn fill_circle(&mut self, cx: f32, cy: f32, radius: f32, color: Rgba) {
        let x0 = (cx - radius - 1.0).floor().max(0.0) as i32;
        let y0 = (cy - radius - 1.0).floor().max(0.0) as i32;
        let x1 = (cx + radius + 1.0).ceil().min(self.width as f32) as i32;
        let y1 = (cy + radius + 1.0).ceil().min(self.height as f32) as i32;
        for py in y0..y1 {
            for px in x0..x1 {
                let d = ((px as f32 + 0.5 - cx).powi(2) + (py as f32 + 0.5 - cy).powi(2))
                    .sqrt()
                    - radius;
                self.blend(px, py, color, 0.5 - d);
            }
        }
    }

    /// Blits straight-alpha RGBA pixels (`dw`×`dh`, top-left at `dx,dy`) with
    /// opacity & optional grayscale.
    pub fn blit_rgba(
        &mut self,
        src: &[u8],
        dx: i32,
        dy: i32,
        dw: i32,
        dh: i32,
        opacity: f32,
        grayscale: bool,
    ) {
        if dw <= 0 || dh <= 0 {
            return;
        }
        let src_w = dw as usize;
        for row in 0..dh {
            let py = dy + row;
            if py < 0 || py >= self.height {
                continue;
            }
            for col in 0..dw {
                let px = dx + col;
                if px < 0 || px >= self.width {
                    continue;
                }
                let si = (row as usize * src_w + col as usize) * 4;
                if si + 3 >= src.len() {
                    continue;
                }
                let mut r = src[si];
                let mut g = src[si + 1];
                let mut b = src[si + 2];
                let a = src[si + 3];
                if a == 0 {
                    continue;
                }
                if grayscale {
                    let luma = (0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32) as u8;
                    r = luma;
                    g = luma;
                    b = luma;
                }
                let alpha = (a as f32 / 255.0) * opacity.clamp(0.0, 1.0);
                let idx = ((py * self.width + px) * 4) as usize;
                let inv = 1.0 - alpha;
                self.buf[idx] = (b as f32 * alpha + self.buf[idx] as f32 * inv).min(255.0) as u8;
                self.buf[idx + 1] =
                    (g as f32 * alpha + self.buf[idx + 1] as f32 * inv).min(255.0) as u8;
                self.buf[idx + 2] =
                    (r as f32 * alpha + self.buf[idx + 2] as f32 * inv).min(255.0) as u8;
                self.buf[idx + 3] =
                    (a as f32 * opacity.clamp(0.0, 1.0) + self.buf[idx + 3] as f32 * inv)
                        .min(255.0) as u8;
            }
        }
    }
}

// ---------- GDI+ text ----------

unsafe fn draw_text_lines(
    bits: *mut u8,
    width: i32,
    height: i32,
    lines: &[String],
    rect_x: f32,
    rect_w: f32,
    first_line_y: f32,
    line_height_px: f32,
    font_px: f32,
    face: &str,
    weight: i32,
    color_argb: u32,
    shadow_argb: Option<u32>,
) {
    if lines.is_empty() || width <= 0 || height <= 0 {
        return;
    }
    // SAFETY: `bits` points to a width*height*4 premultiplied BGRA buffer for the call duration.
    unsafe {
        let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromScan0(
            width,
            height,
            width * 4,
            PIXEL_FORMAT_32BPP_PARGB,
            Some(bits as *const u8),
            &mut bitmap,
        )
        .0
            != 0
            || bitmap.is_null()
        {
            return;
        }
        let mut graphics: *mut GpGraphics = std::ptr::null_mut();
        let g_ok = GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics).0 == 0
            && !graphics.is_null();
        if g_ok {
            let _ = GdipSetTextRenderingHint(graphics, TextRenderingHintAntiAliasGridFit);
            let _ = GdipSetSmoothingMode(graphics, SmoothingModeAntiAlias);
        }

        let mut family: *mut GpFontFamily = std::ptr::null_mut();
        let mut made_family = false;
        for name in [face, "Microsoft YaHei UI", "Segoe UI"] {
            if name.is_empty() {
                continue;
            }
            let h = HSTRING::from(name);
            if GdipCreateFontFamilyFromName(&h, std::ptr::null_mut(), &mut family).0 == 0
                && !family.is_null()
            {
                made_family = true;
                break;
            }
        }
        let mut font: *mut GpFont = std::ptr::null_mut();
        let mut made_font = false;
        let style = if weight >= 700 {
            FontStyleBold.0
        } else {
            FontStyleRegular.0
        };
        if made_family
            && GdipCreateFont(family, font_px, style, UnitPixel, &mut font).0 == 0
            && !font.is_null()
        {
            made_font = true;
        }

        let mut format: *mut GpStringFormat = std::ptr::null_mut();
        let mut made_format = false;
        if GdipCreateStringFormat(0, 0, &mut format).0 == 0 && !format.is_null() {
            made_format = true;
            let _ = GdipSetStringFormatAlign(format, StringAlignmentCenter);
            let _ = GdipSetStringFormatLineAlign(format, StringAlignmentNear);
            let _ = GdipSetStringFormatFlags(format, StringFormatFlagsNoWrap.0);
        }

        let mut brush: *mut GpSolidFill = std::ptr::null_mut();
        let mut made_brush = false;
        if GdipCreateSolidFill(color_argb, &mut brush).0 == 0 && !brush.is_null() {
            made_brush = true;
        }
        let mut shadow_brush: *mut GpSolidFill = std::ptr::null_mut();
        let mut made_shadow = false;
        if let Some(argb) = shadow_argb {
            if GdipCreateSolidFill(argb, &mut shadow_brush).0 == 0 && !shadow_brush.is_null() {
                made_shadow = true;
            }
        }

        if g_ok && made_font && made_format && made_brush {
            for (i, line) in lines.iter().enumerate() {
                let wide: Vec<u16> = line.encode_utf16().collect();
                if wide.is_empty() {
                    continue;
                }
                let len = wide.len() as i32;
                let h = HSTRING::from(line.as_str());
                let y = first_line_y + i as f32 * line_height_px;
                let layout = RectF {
                    X: rect_x,
                    Y: y,
                    Width: rect_w,
                    Height: line_height_px + 2.0,
                };
                if made_shadow {
                    let layout_shadow = RectF {
                        X: rect_x,
                        Y: y + (font_px * 0.08).max(1.0),
                        Width: rect_w,
                        Height: line_height_px + 2.0,
                    };
                    let _ = GdipDrawString(
                        graphics,
                        &h,
                        len,
                        font,
                        &layout_shadow,
                        format,
                        shadow_brush as *const GpBrush,
                    );
                }
                let _ = GdipDrawString(
                    graphics,
                    &h,
                    len,
                    font,
                    &layout,
                    format,
                    brush as *const GpBrush,
                );
            }
            let _ = GdipFlush(graphics, FlushIntentionSync);
        }

        if made_shadow {
            let _ = GdipDeleteBrush(shadow_brush as *mut GpBrush);
        }
        if made_brush {
            let _ = GdipDeleteBrush(brush as *mut GpBrush);
        }
        if made_format {
            let _ = GdipDeleteStringFormat(format);
        }
        if made_font {
            let _ = GdipDeleteFont(font);
        }
        if made_family {
            let _ = GdipDeleteFontFamily(family);
        }
        if !graphics.is_null() {
            let _ = GdipDeleteGraphics(graphics);
        }
        let _ = GdipDisposeImage(bitmap as *mut GpImage);
    }
}

unsafe fn measure_text_width(
    bits: *mut u8,
    width: i32,
    height: i32,
    font_px: f32,
    face: &str,
    text: &str,
) -> f32 {
    if text.is_empty() {
        return 0.0;
    }
    // SAFETY: same buffer contract as draw_text_lines.
    unsafe {
        let mut bitmap: *mut GpBitmap = std::ptr::null_mut();
        if GdipCreateBitmapFromScan0(
            width.max(1),
            height.max(1),
            width.max(1) * 4,
            PIXEL_FORMAT_32BPP_PARGB,
            Some(bits as *const u8),
            &mut bitmap,
        )
        .0
            != 0
            || bitmap.is_null()
        {
            return 0.0;
        }
        let mut graphics: *mut GpGraphics = std::ptr::null_mut();
        let g_ok = GdipGetImageGraphicsContext(bitmap as *mut GpImage, &mut graphics).0 == 0
            && !graphics.is_null();
        let mut family: *mut GpFontFamily = std::ptr::null_mut();
        let mut made_family = false;
        for name in [face, "Microsoft YaHei UI", "Segoe UI"] {
            if name.is_empty() {
                continue;
            }
            let h = HSTRING::from(name);
            if GdipCreateFontFamilyFromName(&h, std::ptr::null_mut(), &mut family).0 == 0
                && !family.is_null()
            {
                made_family = true;
                break;
            }
        }
        let mut font: *mut GpFont = std::ptr::null_mut();
        let made_font = made_family
            && GdipCreateFont(family, font_px, FontStyleRegular.0, UnitPixel, &mut font).0 == 0
            && !font.is_null();
        let mut format: *mut GpStringFormat = std::ptr::null_mut();
        let made_format = GdipCreateStringFormat(0, 0, &mut format).0 == 0 && !format.is_null();
        if made_format {
            let _ = GdipSetStringFormatFlags(format, StringFormatFlagsNoWrap.0);
            let _ = GdipSetStringFormatAlign(format, StringAlignmentNear);
        }
        let mut measured = 0.0f32;
        if g_ok && made_font && made_format {
            let wide: Vec<u16> = text.encode_utf16().collect();
            let h = HSTRING::from(text);
            let layout = RectF {
                X: 0.0,
                Y: 0.0,
                Width: 10000.0,
                Height: font_px * 3.0,
            };
            let mut bounding = RectF::default();
            let status = GdipMeasureString(
                graphics,
                &h,
                wide.len() as i32,
                font,
                &layout,
                format,
                &mut bounding,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            );
            if status.0 == 0 {
                measured = bounding.Width;
            }
        }
        if made_format {
            let _ = GdipDeleteStringFormat(format);
        }
        if made_font {
            let _ = GdipDeleteFont(font);
        }
        if made_family {
            let _ = GdipDeleteFontFamily(family);
        }
        if !graphics.is_null() {
            let _ = GdipDeleteGraphics(graphics);
        }
        let _ = GdipDisposeImage(bitmap as *mut GpImage);
        measured
    }
}

/// Greedy 2-line wrap with a character ellipsis on the second line.
/// Must be called with a valid GDI+ buffer context.
unsafe fn wrap_two_lines(
    bits: *mut u8,
    width: i32,
    height: i32,
    font_px: f32,
    max_width: f32,
    text: &str,
    face: &str,
) -> Vec<String> {
    // SAFETY: delegates to measure_text_width with the same buffer contract.
    unsafe {
        let chars: Vec<char> = text.chars().collect();
        if chars.is_empty() {
            return Vec::new();
        }
        let all: String = chars.iter().collect();
        if measure_text_width(bits, width, height, font_px, face, &all) <= max_width {
            return vec![all];
        }
        // Fit line 1
        let mut line1 = String::new();
        let mut split = 0usize;
        for (i, ch) in chars.iter().enumerate() {
            let mut candidate = line1.clone();
            candidate.push(*ch);
            if measure_text_width(bits, width, height, font_px, face, &candidate) <= max_width {
                line1 = candidate;
                split = i + 1;
            } else {
                break;
            }
        }
        if split == 0 && !chars.is_empty() {
            line1.push(chars[0]);
            split = 1;
        }
        // Try line 2 with ellipsis if needed.
        let rest: String = chars[split..].iter().collect();
        if rest.is_empty() {
            return vec![line1];
        }
        let mut line2 = String::new();
        let mut consumed = 0usize;
        let mut overflow = false;
        for (i, ch) in rest.chars().enumerate() {
            let mut candidate = line2.clone();
            candidate.push(ch);
            if measure_text_width(bits, width, height, font_px, face, &candidate) <= max_width {
                line2 = candidate;
                consumed = i + 1;
            } else {
                overflow = true;
                break;
            }
        }
        let rest_chars: Vec<char> = rest.chars().collect();
        let has_more = overflow || consumed < rest_chars.len();
        if has_more {
            // Trim line2 until "line2…" fits.
            let mut base: String = line2.clone();
            loop {
                let with_ellipsis = format!("{base}…");
                if measure_text_width(bits, width, height, font_px, face, &with_ellipsis)
                    <= max_width
                    || base.is_empty()
                {
                    line2 = with_ellipsis;
                    break;
                }
                base.pop();
            }
        }
        vec![line1, line2]
    }
}

struct ThemeColors {
    hover: Rgba,
    pressed: Rgba,
    accent: Rgba,
    text_argb: u32,
    shadow_argb: u32,
}

fn theme_colors(light: bool) -> ThemeColors {
    if light {
        ThemeColors {
            hover: [255, 255, 255, 46],
            pressed: [0, 0, 0, 36],
            accent: [0, 120, 215, 255],
            text_argb: 0xFFFF_FFFF,
            shadow_argb: 0xB4_00_00_00,
        }
    } else {
        ThemeColors {
            hover: [255, 255, 255, 30],
            pressed: [0, 0, 0, 52],
            accent: [76, 160, 255, 255],
            text_argb: 0xFFFF_FFFF,
            shadow_argb: 0xB4_00_00_00,
        }
    }
}

/// EasyFolder badge at the icon's bottom-right corner: accent disc with a white
/// ring for contrast plus a stylized "E". Size scales with the icon pixels.
fn draw_badge(
    canvas: &mut Canvas,
    x_px: i32,
    y_px: i32,
    icon_px: i32,
    accent: Rgba,
    highlight: bool,
    opacity: f32,
) {
    let ip = icon_px as f32;
    let r = (ip * 0.175).max(5.0);
    let cx = x_px as f32 + ip * 0.82;
    let cy = y_px as f32 + ip * 0.74;
    let ring_r = r + (ip * 0.03).max(1.0);
    let mut ring = [255u8, 255, 255, 255];
    ring[3] = (235.0 * opacity) as u8;
    canvas.fill_circle(cx, cy, ring_r, ring);
    let mut base = accent;
    base[3] = (255.0 * opacity) as u8;
    if highlight {
        base[0] = base[0].saturating_add(28);
        base[1] = base[1].saturating_add(28);
        base[2] = base[2].saturating_add(28);
    }
    canvas.fill_circle(cx, cy, r, base);

    let white = [255u8, 255, 255, (255.0 * opacity) as u8];
    let bar = r * 0.18;
    let h = r * 0.92;
    let w = r * 0.86;
    let left = cx - w * 0.5;
    let top = cy - h * 0.5;
    let rad = bar * 0.35;
    // Vertical spine + three horizontal bars → "E".
    canvas.fill_rounded_rect(left, top, bar, h, rad, white);
    canvas.fill_rounded_rect(left, top, w, bar, rad, white);
    canvas.fill_rounded_rect(left, cy - bar * 0.5, w * 0.78, bar, rad, white);
    canvas.fill_rounded_rect(left, top + h - bar, w, bar, rad, white);
}

/// Pixel metrics of one icon cell (shared by hit rects, sprites and the
/// full-overlay compositor).
struct TileMetrics {
    icon_px: i32,
    pitch_x: i32,
    x0: i32,
    cell_h: i32,
    gap: i32,
}

impl TileMetrics {
    fn for_tile(tile: &TileDraw, scale: f64) -> Self {
        let icon_px = (tile.size_dip * scale).round().max(1.0) as i32;
        let pitch_x = (tile.pitch_x_dip * scale).round().max(1.0) as i32;
        let pitch_y = (tile.pitch_y_dip * scale).round().max(1.0) as i32;
        let x0 = (pitch_x - icon_px) / 2;
        let gap = label_gap_px(scale);
        let cell_h = cell_height_px(icon_px, pitch_y, scale);
        Self {
            icon_px,
            pitch_x,
            x0,
            cell_h,
            gap,
        }
    }
}

fn sprite_key(tile: &TileDraw, scale: f64, theme_light: bool) -> SpriteKey {
    let mut flags = 0u8;
    if tile.hovered {
        flags |= 1;
    }
    if tile.pressed {
        flags |= 2;
    }
    if tile.drop_target {
        flags |= 4;
    }
    if tile.rename_highlight {
        flags |= 8;
    }
    if tile.floating {
        flags |= 16;
    }
    SpriteKey {
        icon_key: tile.icon_key.clone(),
        name: tile.name.clone(),
        scale_bits: scale.to_bits(),
        size_dip_bits: tile.size_dip.to_bits(),
        pitch_x_bits: tile.pitch_x_dip.to_bits(),
        pitch_y_bits: tile.pitch_y_dip.to_bits(),
        flags,
        theme_light,
    }
}

/// Copies a premultiplied BGRA cell bitmap onto the cleared surface (cells do
/// not overlap; clipping is handled per row/column).
fn blit_premultiplied(
    dst: &mut [u8],
    dst_w: i32,
    dst_h: i32,
    src: &[u8],
    src_w: i32,
    src_h: i32,
    dx: i32,
    dy: i32,
) {
    if src_w <= 0 || src_h <= 0 || dst_w <= 0 || dst_h <= 0 {
        return;
    }
    let y_start = (-dy).max(0);
    let y_end = (dst_h - dy).min(src_h);
    let x_start = (-dx).max(0);
    let x_end = (dst_w - dx).min(src_w);
    if y_end <= y_start || x_end <= x_start {
        return;
    }
    let copy_len = ((x_end - x_start) as usize) * 4;
    for row in y_start..y_end {
        let py = dy + row;
        let src_off = ((row * src_w + x_start) * 4) as usize;
        let dst_off = ((py * dst_w + dx + x_start) * 4) as usize;
        dst[dst_off..dst_off + copy_len].copy_from_slice(&src[src_off..src_off + copy_len]);
    }
}

/// Renders one tile cell (state background + icon + badge + label) into a
/// cell-sized premultiplied BGRA sprite. Independent of the tile's screen
/// position, so it can be cached across repaints.
fn render_tile_cell(
    res: &mut RenderResources,
    tile: &TileDraw,
    scale: f64,
    theme_light: bool,
) -> TileSprite {
    let metrics = TileMetrics::for_tile(tile, scale);
    let width = metrics.pitch_x.max(1) as u32;
    let height = metrics.cell_h.max(1) as u32;
    let mut buf = vec![0u8; (width as usize) * (height as usize) * 4];
    let colors = theme_colors(theme_light);
    let icon_px = metrics.icon_px;
    let x0 = metrics.x0;
    let x0_f = x0 as f32;
    let icon_f = icon_px as f32;

    {
        let mut canvas = Canvas {
            buf: &mut buf,
            width: width as i32,
            height: height as i32,
        };
        let s = scale as f32;
        let fw = width as f32;
        let fh = height as f32;
        let radius = (4.0 * s).max(2.0);

        // Hover / pressed / selection highlighting (subtle rounded box like Explorer).
        if tile.hovered && !tile.floating {
            canvas.fill_rounded_rect(0.0, 0.0, fw, fh, radius, colors.hover);
        }
        if tile.pressed && !tile.floating {
            canvas.fill_rounded_rect(0.0, 0.0, fw, fh, radius, colors.pressed);
        }
        if tile.rename_highlight || tile.drop_target {
            let mut fill = colors.accent;
            fill[3] = 42;
            canvas.fill_rounded_rect(0.0, 0.0, fw, fh, radius, fill);
            let thickness = (2.5 * s).max(1.5);
            canvas.stroke_rounded_rect(0.0, 0.0, fw, fh, radius, thickness, colors.accent);
        } else if tile.highlight > 0.01 {
            let mut accent = colors.accent;
            accent[3] = (accent[3] as f32 * tile.highlight.clamp(0.0, 1.0)) as u8;
            canvas.stroke_rounded_rect(0.0, 0.0, fw, fh, radius, (2.5 * s).max(1.5), accent);
        }

        // Icon image at exact desktop pixel size (cached); placeholder fallback.
        let icon = res
            .icons
            .get_scaled(&tile.icon_key, icon_px as u32)
            .or_else(|| res.icons.get_scaled(PH_FOLDER, icon_px as u32));
        let opacity = if tile.floating { 0.88 } else { 1.0 };
        if let Some(icon) = icon {
            canvas.blit_rgba(&icon, x0, 0, icon_px, icon_px, opacity, false);
        }

        // EasyFolder badge at the bottom-right of the icon.
        draw_badge(
            &mut canvas,
            x0,
            0,
            icon_px,
            colors.accent,
            tile.hovered || tile.drop_target,
            opacity,
        );

        // Drop target "+" badge at the icon's top-right corner.
        if tile.drop_target {
            let badge_r = (10.0 * s).max(6.0);
            let cx = x0_f + icon_f - badge_r * 0.4;
            let cy = badge_r * 0.6;
            canvas.fill_circle(cx, cy, badge_r, colors.accent);
            let bar_half = badge_r * 0.5;
            let bar_thick = badge_r * 0.22;
            let white = [255u8, 255, 255, 255];
            canvas.fill_rounded_rect(
                cx - bar_half,
                cy - bar_thick * 0.5,
                bar_half * 2.0,
                bar_thick,
                bar_thick * 0.5,
                white,
            );
            canvas.fill_rounded_rect(
                cx - bar_thick * 0.5,
                cy - bar_half,
                bar_thick,
                bar_half * 2.0,
                bar_thick * 0.5,
                white,
            );
        }
    }

    // Labels (GDI+): system icon-title font, max 2 lines, centered, ellipsis.
    if res.gdiplus.is_some() {
        let font_px = (res.label_font.size_dip * scale as f32).max(1.0);
        let line_h = (LABEL_LINE_HEIGHT_DIP as f32 * scale as f32).max(1.0);
        if res.wrapped_labels.len() > 2048 {
            res.wrapped_labels.clear();
        }
        let max_w = (width as f32 - (1.0 * scale as f32).round()).max(4.0);
        let cache_key = (
            tile.name.clone(),
            max_w.round() as u32,
            font_px.round() as u32,
        );
        let lines = match res.wrapped_labels.get(&cache_key) {
            Some(lines) => lines.clone(),
            None => {
                let face = res.label_font.face.clone();
                // SAFETY: `buf` is a valid width×height×4 buffer for the measurement pass.
                let computed = unsafe {
                    wrap_two_lines(
                        buf.as_mut_ptr(),
                        width as i32,
                        height as i32,
                        font_px,
                        max_w,
                        &tile.name,
                        &face,
                    )
                };
                res.wrapped_labels.insert(cache_key, computed.clone());
                computed
            }
        };
        if !lines.is_empty() {
            let text_x = ((width as f32 - max_w) * 0.5).max(0.0);
            let first_y = (icon_px + metrics.gap) as f32 - font_px * 0.06;
            // SAFETY: `buf` is valid for the duration of the call; GDI+ objects are released inside.
            unsafe {
                draw_text_lines(
                    buf.as_mut_ptr(),
                    width as i32,
                    height as i32,
                    &lines,
                    text_x,
                    max_w,
                    first_y,
                    line_h,
                    font_px,
                    &res.label_font.face,
                    res.label_font.weight,
                    colors.text_argb,
                    Some(colors.shadow_argb),
                );
            }
        }
    }

    TileSprite {
        width,
        height,
        data: buf,
    }
}

fn tile_sprite(
    res: &mut RenderResources,
    tile: &TileDraw,
    scale: f64,
    theme_light: bool,
) -> Rc<TileSprite> {
    // The new-tile pulse animates `highlight` every frame; bypass the cache so
    // the cache does not fill with transient frames.
    let animated = tile.highlight > 0.01;
    let key = sprite_key(tile, scale, theme_light);
    if !animated {
        if let Some(existing) = res.tile_sprites.get(&key) {
            return Rc::clone(existing);
        }
    }
    let sprite = Rc::new(render_tile_cell(res, tile, scale, theme_light));
    if !animated {
        if res.tile_sprites.len() >= TILE_SPRITE_CACHE_LIMIT {
            res.tile_sprites.clear();
        }
        res.tile_sprites.insert(key, Rc::clone(&sprite));
    }
    sprite
}

/// Renders all desktop icons for one overlay into `buf` (width × height
/// premultiplied BGRA). Coordinates in `TileDraw` are DIP relative to the
/// monitor work area; `scale` converts them to physical pixels.
///
/// Each icon cell is rendered once per visual state into a small cached sprite
/// and then copied into the cleared surface, so hover/drag frames never redo
/// per-tile GDI+ text or full-screen pixel blending.
pub fn render_overlay(
    res: &mut RenderResources,
    buf: &mut [u8],
    width_px: u32,
    height_px: u32,
    scale: f64,
    tiles: &[TileDraw],
    theme_light: bool,
) {
    let width = width_px as i32;
    let height = height_px as i32;
    let scale = if scale > 0.0 && scale.is_finite() {
        scale
    } else {
        1.0
    };
    buf.fill(0);
    if width <= 0 || height <= 0 {
        return;
    }
    for tile in tiles {
        let metrics = TileMetrics::for_tile(tile, scale);
        let x_px = (tile.x * scale).round() as i32;
        let y_px = (tile.y * scale).round() as i32;
        let cell_left = x_px - metrics.x0;
        if tile.hit_only {
            // Degraded `ShowSuperHidden=1` mode: draw nothing visible, but
            // layered windows pass mouse input through fully transparent
            // pixels. An alpha=1 (imperceptible) fill keeps the transparent
            // hit area receiving click / context menu / drag.
            let mut canvas = Canvas {
                buf,
                width,
                height,
            };
            canvas.fill_rounded_rect(
                cell_left as f32,
                y_px as f32,
                metrics.pitch_x as f32,
                metrics.cell_h as f32,
                0.0,
                [0, 0, 0, 1],
            );
            continue;
        }
        let sprite = tile_sprite(res, tile, scale, theme_light);
        blit_premultiplied(
            buf,
            width,
            height,
            &sprite.data,
            sprite.width as i32,
            sprite.height as i32,
            cell_left,
            y_px,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tile(x: f64, y: f64) -> TileDraw {
        TileDraw {
            folder_id: "f".into(),
            name: "开发工具".into(),
            x,
            y,
            size_dip: 33.0,
            pitch_x_dip: 75.0,
            pitch_y_dip: 83.0,
            icon_key: "ef:test".into(),
            hovered: false,
            pressed: false,
            drop_target: false,
            highlight: 0.0,
            rename_highlight: false,
            floating: false,
            hit_only: false,
        }
    }

    #[test]
    fn icon_store_accepts_raw_rgba_and_reports_cache_hits() {
        let mut store = IconStore::new();
        assert!(!store.has("raw", 4));
        let rgba = vec![200u8; 4 * 4 * 4];
        assert!(store.insert_rgba("raw", 4, rgba.clone()));
        assert!(store.has("raw", 4));
        let got = store.get_scaled("raw", 4).unwrap();
        assert_eq!(got.len(), rgba.len());
        // Wrong-size or malformed buffers are rejected.
        assert!(!store.insert_rgba("bad", 4, vec![0u8; 10]));
        assert!(!store.has("bad", 4));
        assert!(!store.insert_rgba("bad", 0, vec![]));
    }

    #[test]
    fn canvas_blend_is_premultiplied_and_clipped() {
        let mut buf = vec![0u8; 10 * 10 * 4];
        {
            let mut c = Canvas {
                buf: &mut buf,
                width: 10,
                height: 10,
            };
            c.fill_rounded_rect(2.0, 2.0, 4.0, 4.0, 1.0, [255, 0, 0, 255]);
            // Fully outside → clipped without panic
            c.fill_rounded_rect(-100.0, -100.0, 4.0, 4.0, 1.0, [0, 255, 0, 255]);
        }
        // center pixel is opaque red → premultiplied BGRA = 0,0,255,255
        let i = ((4 * 10) + 4) * 4;
        assert_eq!(&buf[i..i + 4], &[0, 0, 255, 255]);
        // corner pixel remains transparent
        assert_eq!(buf[0], 0);
        assert_eq!(buf[3], 0);
    }

    #[test]
    fn render_draws_icon_at_desktop_geometry_and_keeps_outside_transparent() {
        let mut res = RenderResources::new();
        let w = 320u32;
        let h = 220u32;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        // Icon 33 DIP at scale 1: top-left (30, 20) → cell left 30-21 = 9.
        let tile = sample_tile(30.0, 20.0);
        render_overlay(&mut res, &mut buf, w, h, 1.0, &[tile], false);

        // Pixel in the middle of the icon has non-zero alpha (placeholder fallback).
        let inside = ((20u32 + 16) * w + (30 + 16)) as usize * 4;
        assert!(buf[inside + 3] > 100, "icon should be painted");
        // Pixel well outside the cell stays fully transparent.
        let outside = (5 * w + 300) as usize * 4;
        assert_eq!(buf[outside + 3], 0);
        // Way below the cell (label bottom ≈ 20+33+4+2×17 = 91) is transparent.
        let below = (180u32 * w + 40) as usize * 4;
        assert_eq!(buf[below + 3], 0);
    }

    #[test]
    fn hit_only_tiles_paint_invisible_hit_area() {
        let mut res = RenderResources::new();
        let (w, h) = (240u32, 180u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let mut tile = sample_tile(30.0, 20.0);
        tile.hit_only = true;
        render_overlay(&mut res, &mut buf, w, h, 1.0, &[tile], false);
        // Invisible (alpha=1) fill keeps the layered window hit-testable while
        // showing no second icon over the native folder icon.
        let max_alpha = buf.iter().skip(3).step_by(4).copied().max().unwrap_or(0);
        assert_eq!(max_alpha, 1, "hit-only area must stay invisible (alpha=1)");
        let inside = ((20u32 + 16) * w + (30 + 16)) as usize * 4;
        assert_eq!(buf[inside + 3], 1, "cell interior must carry the hit alpha");
        let outside = (150u32 * w + 200) as usize * 4;
        assert_eq!(buf[outside + 3], 0, "outside the cell stays transparent");
    }

    #[test]
    fn highlight_drop_and_floating_states_change_pixels() {
        let mut res = RenderResources::new();
        let (w, h) = (240u32, 180u32);
        let mut base = vec![0u8; (w * h * 4) as usize];
        render_overlay(&mut res, &mut base, w, h, 1.0, &[sample_tile(30.0, 20.0)], false);

        let mut drop = sample_tile(30.0, 20.0);
        drop.drop_target = true;
        let mut drop_buf = vec![0u8; (w * h * 4) as usize];
        render_overlay(&mut res, &mut drop_buf, w, h, 1.0, &[drop], false);
        assert_ne!(base, drop_buf, "drop target highlight must alter pixels");

        let mut hl = sample_tile(30.0, 20.0);
        hl.rename_highlight = true;
        let mut hl_buf = vec![0u8; (w * h * 4) as usize];
        render_overlay(&mut res, &mut hl_buf, w, h, 1.0, &[hl], false);
        assert_ne!(base, hl_buf);
    }

    #[test]
    fn scaled_render_uses_physical_icon_pixels() {
        let mut res = RenderResources::new();
        let scale = 2.0f64;
        let w = (320.0 * scale) as u32;
        let h = (220.0 * scale) as u32;
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let tile = sample_tile(21.0, 1.0);
        render_overlay(&mut res, &mut buf, w, h, scale, &[tile], false);
        // At 200%: icon 66 px at (42, 2) physical; center pixel is painted.
        let px = 42 + 33;
        let py = 2 + 33;
        let idx = ((py as u32 * w) + px as u32) as usize * 4;
        assert!(buf[idx + 3] > 50, "icon at 200% should be painted at physical position");
        // Far right of the surface stays transparent.
        let idx2 = ((10u32 * w) + w - 3) as usize * 4;
        assert_eq!(buf[idx2 + 3], 0);
        // System icon-title font is normalized to DIP regardless of process DPI
        // awareness (SPI returns system-DPI-scaled lfHeight when PMv2-aware).
        let size_dip = res.label_font.size_dip;
        assert!(
            (8.0..=16.0).contains(&size_dip),
            "label font size_dip should be ~12 DIP, got {size_dip}"
        );
        let font_px = size_dip * 2.0;
        assert!((16.0..=32.0).contains(&font_px), "200% font_px out of range: {font_px}");
    }

    #[test]
    fn cjk_folder_name_fits_one_line_at_200_percent() {
        let res = RenderResources::new();
        let (w, h) = (400u32, 200u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let bits = buf.as_mut_ptr();
        let font_px = res.label_font.size_dip * 2.0;
        let max_w = 148.0f32;
        let face = res.label_font.face.clone();
        let lines = unsafe {
            wrap_two_lines(bits, w as i32, h as i32, font_px, max_w, "新建文件夹", &face)
        };
        assert_eq!(lines, vec!["新建文件夹".to_string()], "font_px={font_px}");
    }

    #[test]
    fn tile_sprites_are_cached_per_state_and_skip_hit_only() {
        let mut res = RenderResources::new();
        let (w, h) = (240u32, 180u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let tile = sample_tile(30.0, 20.0);
        render_overlay(&mut res, &mut buf, w, h, 1.0, &[tile.clone()], false);
        assert_eq!(res.tile_sprites.len(), 1);
        let first = buf.clone();
        // Moving the same tile reuses the cached cell sprite and yields identical pixels.
        let moved = sample_tile(120.0, 20.0);
        render_overlay(&mut res, &mut buf, w, h, 1.0, &[moved], false);
        assert_eq!(res.tile_sprites.len(), 1);
        // A visual state change creates a separate cached sprite.
        let mut hovered = tile.clone();
        hovered.hovered = true;
        render_overlay(&mut res, &mut buf, w, h, 1.0, &[hovered], false);
        assert_eq!(res.tile_sprites.len(), 2);
        // hit_only tiles never allocate a sprite.
        let mut hit = tile.clone();
        hit.hit_only = true;
        let mut hit_buf = vec![0u8; (w * h * 4) as usize];
        render_overlay(&mut res, &mut hit_buf, w, h, 1.0, &[hit], false);
        assert_eq!(res.tile_sprites.len(), 2);
        // Restoring the original tile still renders identically from cache.
        render_overlay(&mut res, &mut buf, w, h, 1.0, &[tile], false);
        assert_eq!(buf, first);
    }

    #[test]
    fn cell_sized_ghost_render_matches_full_surface_crop() {
        let mut res = RenderResources::new();
        let (w, h) = (240u32, 180u32);
        let mut full = vec![0u8; (w * h * 4) as usize];
        let mut floating = sample_tile(30.0, 20.0);
        floating.floating = true;
        render_overlay(&mut res, &mut full, w, h, 1.0, &[floating], false);
        // Ghost surface: cell 75×71 with icon at local x0=21 (tile.x = 21.0).
        let mut ghost = sample_tile(21.0, 0.0);
        ghost.floating = true;
        let (gw, gh) = (75u32, 71u32);
        let mut cell = vec![0u8; (gw * gh * 4) as usize];
        render_overlay(&mut res, &mut cell, gw, gh, 1.0, &[ghost], false);
        // Full-surface placement: cell_left = x_px(30) - x0(21) = 9, y = 20.
        for row in 0..gh {
            let src_off = (row * gw * 4) as usize;
            let dst_off = (((row + 20) * w + 9) * 4) as usize;
            assert_eq!(
                &full[dst_off..dst_off + (gw * 4) as usize],
                &cell[src_off..src_off + (gw * 4) as usize],
                "row {row} mismatch"
            );
        }
    }
}

