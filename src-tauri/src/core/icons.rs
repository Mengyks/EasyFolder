//! Entry icon rendering helpers (popup grid).
//!
//! Icons are extracted through `IShellItemImageFactory` on the COM STA pool,
//! cached under `%LOCALAPPDATA%\EasyFolder\icons\<hash>.png`, and returned to
//! the frontend as data URLs (with built-in placeholders as fallback).

use crate::core::errors::AppError;
use crate::core::model::{ItemKind, ItemStatus, ItemView};
use crate::core::references::ItemInfo;
use crate::state::AppState;
use base64::Engine as _;
use sha1::{Digest, Sha1};
use std::fs;
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK, SIIGBF_ICONONLY,
};

const PLACEHOLDER_APP: &[u8] = include_bytes!("../../../tests/fixtures/icons/app.png");
const PLACEHOLDER_FILE: &[u8] = include_bytes!("../../../tests/fixtures/icons/file.png");
const PLACEHOLDER_FOLDER: &[u8] = include_bytes!("../../../tests/fixtures/icons/folder.png");
const PLACEHOLDER_MISSING: &[u8] = include_bytes!("../../../tests/fixtures/icons/missing.png");

pub const ICON_SIZE: u32 = 128;

/// Kept as a lightweight handle for lifecycle/call-site compatibility; icon
/// extraction is synchronous on the core COM STA pool in phase 1.
pub struct IconService;

impl IconService {
    pub fn new(_workers: usize) -> Self {
        Self
    }
}

fn placeholder_for(kind: ItemKind, status: ItemStatus) -> &'static [u8] {
    if status == ItemStatus::Missing {
        return PLACEHOLDER_MISSING;
    }
    match kind {
        ItemKind::Link | ItemKind::ShellApp => PLACEHOLDER_APP,
        ItemKind::File => PLACEHOLDER_FILE,
        ItemKind::Folder => PLACEHOLDER_FOLDER,
    }
}

fn data_url(png: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(png)
    )
}

pub fn placeholder_url(kind: ItemKind, status: ItemStatus) -> String {
    data_url(placeholder_for(kind, status))
}

fn sha1_hex(data: &[u8]) -> String {
    let mut hasher = Sha1::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(40);
    for b in digest.iter().take(20) {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

/// Deterministic cache path relative to the data dir for one entry icon.
pub fn icon_cache_rel(path: &Path, kind: ItemKind, status: ItemStatus) -> String {
    let mtime = fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let kind_str = match kind {
        ItemKind::Link => "link",
        ItemKind::File => "file",
        ItemKind::Folder => "folder",
        ItemKind::ShellApp => "shellapp",
    };
    let status_str = match status {
        ItemStatus::Ok => "ok",
        ItemStatus::Missing => "missing",
        ItemStatus::Unknown => "unknown",
    };
    let key = format!(
        "{}|{}|{}|{}",
        path.to_string_lossy().replace('/', "\\").to_lowercase(),
        kind_str,
        status_str,
        mtime
    );
    format!("icons\\{}.png", &sha1_hex(key.as_bytes())[..32])
}

/// Extracts the icon at ~128×128 into the cache (must run on a COM STA thread).
/// Missing-status entries are not extracted (they use the built-in placeholder).
pub fn ensure_icon_cache_on_sta(path: &Path, kind: ItemKind, status: ItemStatus, data_dir: &Path) {
    if status == ItemStatus::Missing || kind == ItemKind::ShellApp || !path.exists() {
        return;
    }
    let rel = icon_cache_rel(path, kind, status);
    let dest = data_dir.join(&rel);
    if dest.is_file() {
        return;
    }
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    match extract_icon_png(path) {
        Ok(png) => {
            if let Err(e) = fs::write(&dest, png) {
                log::debug!("icon cache write failed for {}: {e}", dest.display());
            }
        }
        Err(e) => log::debug!("icon extraction failed for {}: {e}", path.display()),
    }
}

/// Returns a data URL for an entry icon: cached PNG if available, else placeholder.
pub fn icon_url_for(
    state: &AppState,
    path: &Path,
    kind: ItemKind,
    status: ItemStatus,
) -> String {
    if status == ItemStatus::Missing || kind == ItemKind::ShellApp {
        return placeholder_url(kind, status);
    }
    let rel = icon_cache_rel(path, kind, status);
    let full = state.data_dir.join(&rel);
    if let Ok(bytes) = fs::read(&full) {
        if !bytes.is_empty() {
            return data_url(&bytes);
        }
    }
    placeholder_url(kind, status)
}

/// Builds the frontend-visible `ItemView` for one real directory entry.
pub fn build_item_view(
    state: &AppState,
    folder_id: &str,
    file_name: &str,
    path: &Path,
    info: ItemInfo,
) -> ItemView {
    let _ = folder_id;
    let icon_url = icon_url_for(state, path, info.kind, info.status);
    ItemView {
        id: file_name.to_string(),
        kind: info.kind,
        display_name: info.display_name,
        file_name: file_name.to_string(),
        target_path: info.target_path,
        icon_url,
        status: info.status,
    }
}

fn bgra_to_rgba(buf: &[u8], width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity(buf.len());
    for px in buf.chunks_exact(4) {
        out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
    }
    let _ = (width, height);
    out
}

/// Extracts a ~128×128 icon PNG for a filesystem path through `IShellItemImageFactory`.
/// Must run on a COM STA thread.
pub fn extract_icon_png(path: &Path) -> Result<Vec<u8>, AppError> {
    // SAFETY: COM STA thread; every GDI object obtained is released before returning.
    unsafe {
        let factory: IShellItemImageFactory = SHCreateItemFromParsingName(
            &HSTRING::from(path.to_string_lossy().into_owned()),
            None::<&windows::Win32::System::Com::IBindCtx>,
        )
        .map_err(|e| AppError::internal("SHCreateItemFromParsingName failed").with_detail(e.to_string()))?;

        let hbitmap: HBITMAP = factory
            .GetImage(
                SIZE {
                    cx: ICON_SIZE as i32,
                    cy: ICON_SIZE as i32,
                },
                SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
            )
            .map_err(|e| AppError::internal("GetImage failed").with_detail(e.to_string()))?;
        if hbitmap.is_invalid() {
            return Err(AppError::internal("GetImage returned an invalid bitmap"));
        }

        let result = (|| -> Result<Vec<u8>, AppError> {
            let mut bmp = BITMAP::default();
            let got = GetObjectW(
                HGDIOBJ(hbitmap.0),
                std::mem::size_of::<BITMAP>() as i32,
                Some(&mut bmp as *mut BITMAP as *mut std::ffi::c_void),
            );
            if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
                return Err(AppError::internal("GetObjectW on icon bitmap failed"));
            }
            let width = bmp.bmWidth as u32;
            let height = bmp.bmHeight as u32;

            let hdc: HDC = GetDC(None);
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bmi.bmiHeader.biWidth = bmp.bmWidth;
            bmi.bmiHeader.biHeight = -bmp.bmHeight; // top-down
            bmi.bmiHeader.biPlanes = 1;
            bmi.bmiHeader.biBitCount = 32;
            bmi.bmiHeader.biCompression = BI_RGB.0;

            let mut pixels = vec![0u8; width as usize * height as usize * 4];
            let lines = GetDIBits(
                hdc,
                hbitmap,
                0,
                height,
                Some(pixels.as_mut_ptr() as *mut std::ffi::c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            ReleaseDC(None, hdc);
            if lines == 0 {
                return Err(AppError::internal("GetDIBits failed"));
            }

            let rgba = bgra_to_rgba(&pixels, width, height);
            let img = image::RgbaImage::from_raw(width, height, rgba)
                .ok_or_else(|| AppError::internal("invalid RGBA buffer"))?;
            let img = if width != ICON_SIZE || height != ICON_SIZE {
                image::imageops::resize(
                    &img,
                    ICON_SIZE,
                    ICON_SIZE,
                    image::imageops::FilterType::Lanczos3,
                )
            } else {
                img
            };
            let mut out = Vec::new();
            {
                use image::ImageEncoder as _;
                let encoder = image::codecs::png::PngEncoder::new(&mut out);
                encoder
                    .write_image(
                        img.as_raw(),
                        ICON_SIZE,
                        ICON_SIZE,
                        image::ExtendedColorType::Rgba8,
                    )
                    .map_err(|e| AppError::internal("PNG encode failed").with_detail(e.to_string()))?;
            }
            Ok(out)
        })();

        let _ = DeleteObject(HGDIOBJ(hbitmap.0));
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholder_url_is_png_data_url() {
        let url = placeholder_url(ItemKind::File, ItemStatus::Ok);
        assert!(url.starts_with("data:image/png;base64,"));
        let url_missing = placeholder_url(ItemKind::Link, ItemStatus::Missing);
        assert_ne!(url, url_missing);
    }

    #[test]
    fn cache_rel_is_stable_and_kind_sensitive() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.txt");
        fs::write(&p, "x").unwrap();
        let a = icon_cache_rel(&p, ItemKind::File, ItemStatus::Ok);
        let b = icon_cache_rel(&p, ItemKind::File, ItemStatus::Ok);
        let c = icon_cache_rel(&p, ItemKind::Folder, ItemStatus::Ok);
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(a.starts_with("icons\\") && a.ends_with(".png"));
    }
}
