//! Per-overlay 32-bit premultiplied DIB surface presented via `UpdateLayeredWindow`.

use crate::core::errors::AppError;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
    AC_SRC_ALPHA, AC_SRC_OVER,
};
use windows::Win32::UI::WindowsAndMessaging::{UpdateLayeredWindow, ULW_ALPHA};

pub struct OverlaySurface {
    pub hdc: HDC,
    hbitmap: HBITMAP,
    old_bitmap: HGDIOBJ,
    bits: *mut u8,
    pub width: u32,
    pub height: u32,
}

// The surface is only touched on the desktop UI thread; raw GDI handles are not
// auto-traits, so mark it Send for storage in the static UI state (never shared).
unsafe impl Send for OverlaySurface {}

impl OverlaySurface {
    pub fn new(width: u32, height: u32) -> Result<Self, AppError> {
        let w = width.max(1);
        let h = height.max(1);
        // SAFETY: creates owned GDI objects, all released in Drop.
        unsafe {
            let hdc = CreateCompatibleDC(None);
            if hdc.is_invalid() {
                return Err(AppError::internal("CreateCompatibleDC failed for overlay surface"));
            }
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            };
            let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
            let hbitmap = CreateDIBSection(Some(hdc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|e| {
                    let _ = DeleteDC(hdc);
                    AppError::internal("CreateDIBSection failed").with_detail(e.to_string())
                })?;
            if bits.is_null() {
                let _ = DeleteDC(hdc);
                return Err(AppError::internal("CreateDIBSection returned null bits"));
            }
            let old_bitmap = SelectObject(hdc, HGDIOBJ(hbitmap.0));
            Ok(Self {
                hdc,
                hbitmap,
                old_bitmap,
                bits: bits as *mut u8,
                width: w,
                height: h,
            })
        }
    }

    pub fn buffer_mut(&mut self) -> &mut [u8] {
        // SAFETY: DIB memory is width*height*4 bytes and owned exclusively by this surface.
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.width as usize) * (self.height as usize) * 4) }
    }

    /// Pushes the surface to the layered window at (dst_x, dst_y) in screen physical pixels.
    pub fn present(&self, hwnd: HWND, dst_x: i32, dst_y: i32) -> Result<(), AppError> {
        // SAFETY: handles are valid for the lifetime of this surface; UpdateLayeredWindow copies pixels.
        unsafe {
            let screen_dc = GetDC(None);
            let point_dst = POINT { x: dst_x, y: dst_y };
            let size = SIZE {
                cx: self.width as i32,
                cy: self.height as i32,
            };
            let point_src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let result = UpdateLayeredWindow(
                hwnd,
                Some(screen_dc),
                Some(&point_dst),
                Some(&size),
                Some(self.hdc),
                Some(&point_src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(|e| AppError::internal("UpdateLayeredWindow failed").with_detail(e.to_string()));
            ReleaseDC(None, screen_dc);
            result
        }
    }
}

impl Drop for OverlaySurface {
    fn drop(&mut self) {
        // SAFETY: restores the original bitmap before deleting our objects.
        unsafe {
            SelectObject(self.hdc, self.old_bitmap);
            let _ = DeleteObject(HGDIOBJ(self.hbitmap.0));
            let _ = DeleteDC(self.hdc);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_dib_surface_with_zeroed_memory() {
        let mut s = OverlaySurface::new(64, 32).unwrap();
        assert_eq!(s.width, 64);
        assert_eq!(s.height, 32);
        let buf = s.buffer_mut();
        assert_eq!(buf.len(), 64 * 32 * 4);
        assert!(buf.iter().all(|&b| b == 0));
        buf[0] = 0xAB;
        assert_eq!(s.buffer_mut()[0], 0xAB);
    }
}
