//! Shortcut pipeline (method A): create/copy shortcuts inside a real EasyFolder
//! directory, dedupe, evaluate status, remove entries (docs/01 §8, docs/02 §5.4).

use crate::core::errors::{codes, AppError};
use crate::core::events::DomainEvent;
use crate::core::model::*;
use crate::core::validate::{is_filesystem_abs_path, normalize_windows_path};
use crate::state::AppState;
use crate::util::time::now_iso_utc;
use crate::util::win::wide_to_string;
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use windows::core::{Interface as _, HSTRING};
use windows::Win32::System::Com::{
    CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER, STGM_READ, STGM_READWRITE,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink, SLGP_RAWPATH};

// ---------- shortcut metadata ----------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LinkMeta {
    pub target_path: Option<String>,
    pub arguments: Option<String>,
    pub resolved: bool,
}

fn get_lnk_string(f: impl FnOnce(&mut [u16]) -> windows::core::Result<()>) -> Option<String> {
    let mut buf = vec![0u16; 32768];
    f(&mut buf).ok()?;
    let text = wide_to_string(&buf);
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}

/// Result of reading a `.lnk` without modifying it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LnkScan {
    pub meta: LinkMeta,
    pub raw_target: String,
    pub resolved_target: String,
    pub working_directory: String,
    pub icon_location: String,
    pub icon_index: i32,
    pub description: String,
    pub show_cmd: Option<i32>,
    pub hotkey: Option<u16>,
}

/// Read-only scan of a `.lnk` with `IShellLinkW` + `IPersistFile`.
/// Must run on a COM-initialized STA thread.
pub fn scan_lnk(path: &Path) -> Option<LnkScan> {
    // SAFETY: caller runs on a COM STA thread; all interfaces are released at scope end.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let path_h = HSTRING::from(path.to_string_lossy().into_owned());
        persist.Load(&path_h, STGM_READ).ok()?;

        let raw = get_lnk_string(|buf| {
            link.GetPath(buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
        })
        .unwrap_or_default();
        let resolved =
            get_lnk_string(|buf| link.GetPath(buf, std::ptr::null_mut(), 0)).unwrap_or_default();
        let arguments = get_lnk_string(|buf| link.GetArguments(buf)).unwrap_or_default();
        let working_directory =
            get_lnk_string(|buf| link.GetWorkingDirectory(buf)).unwrap_or_default();
        let description = get_lnk_string(|buf| link.GetDescription(buf)).unwrap_or_default();
        let mut icon_buf = vec![0u16; 32768];
        let mut icon_index: i32 = 0;
        let icon_location = if link.GetIconLocation(&mut icon_buf, &mut icon_index).is_ok() {
            wide_to_string(&icon_buf)
        } else {
            icon_index = 0;
            String::new()
        };
        let show_cmd = link.GetShowCmd().ok().map(|c| c.0);
        let hotkey = link.GetHotkey().ok().filter(|&k| k != 0);

        let raw_abs = is_filesystem_abs_path(&raw);
        let resolved_abs = is_filesystem_abs_path(&resolved);
        let target_path = if raw_abs {
            Some(raw.clone())
        } else if resolved_abs {
            Some(resolved.clone())
        } else if !raw.is_empty() {
            Some(raw.clone())
        } else if !resolved.is_empty() {
            Some(resolved.clone())
        } else {
            None
        };

        let resolved_flag = target_path.is_some();
        Some(LnkScan {
            meta: LinkMeta {
                target_path,
                arguments: if arguments.is_empty() {
                    None
                } else {
                    Some(arguments)
                },
                resolved: resolved_flag,
            },
            raw_target: raw,
            resolved_target: resolved,
            working_directory,
            icon_location,
            icon_index,
            description,
            show_cmd,
            hotkey,
        })
    }
}

/// Read-only metadata helper (`scan_lnk(...).meta`).
pub fn inspect_lnk(path: &Path) -> Option<LinkMeta> {
    scan_lnk(path).map(|scan| scan.meta)
}

/// Rewrites relative paths in a copied `.lnk` to absolute paths (kept for migration /
/// compatibility; method A copies raw shortcuts byte-for-byte).
pub fn normalize_lnk_cache(cache_path: &Path, scan: &LnkScan, origin_dir: &Path) -> Option<LinkMeta> {
    // SAFETY: caller runs on a COM STA thread; only `cache_path` is written.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let persist: IPersistFile = link.cast().ok()?;
        let cache_h = HSTRING::from(cache_path.to_string_lossy().into_owned());
        persist.Load(&cache_h, STGM_READWRITE).ok()?;

        let mut changed = false;
        let raw_abs = is_filesystem_abs_path(&scan.raw_target);
        let resolved_abs = is_filesystem_abs_path(&scan.resolved_target);
        if !raw_abs && resolved_abs {
            let target_h = HSTRING::from(scan.resolved_target.clone());
            if link.SetPath(&target_h).is_ok() {
                changed = true;
            }
        }
        if !scan.working_directory.is_empty() && !is_filesystem_abs_path(&scan.working_directory) {
            let joined = origin_dir.join(&scan.working_directory);
            if let Ok(abs) = normalize_windows_path(&joined.to_string_lossy()) {
                let wd_h = HSTRING::from(abs.to_string_lossy().into_owned());
                if link.SetWorkingDirectory(&wd_h).is_ok() {
                    changed = true;
                }
            }
        }
        if changed {
            if let Err(e) = persist.Save(&cache_h, true) {
                log::debug!(
                    "failed to save normalized shortcut copy {}: {e}",
                    cache_path.display()
                );
            }
        }
        Some(scan.meta.clone())
    }
}

fn decode_text(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// Lightweight `.url` parser: reads `URL=` from `[InternetShortcut]`.
pub fn parse_url_target(path: &Path) -> Option<String> {
    let bytes = fs::read(path).ok()?;
    let text = decode_text(&bytes);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.len() >= 4 && trimmed.as_bytes()[..4].eq_ignore_ascii_case(b"URL=") {
            let value = trimmed[4..].trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

/// Icon resource a newly created `.lnk` should point at directly (executables and
/// icon libraries). Documents and folders keep no explicit icon so Explorer
/// derives the file-type / folder icon.
fn icon_override_for_target(target: &Path) -> Option<(String, i32)> {
    let ext = target
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "exe" | "com" | "dll" | "ico" | "scr" | "cpl" => {
            Some((target.to_string_lossy().into_owned(), 0))
        }
        _ => None,
    }
}

/// Creates a real `.lnk` at `dest` pointing at the absolute `target` via `IShellLinkW`.
/// Sets the working directory to the target's parent and an explicit icon for
/// icon-bearing files so the shortcut never falls back to a generic icon.
/// Must run on a COM STA thread.
pub fn create_lnk_file(dest: &Path, target: &Path) -> Result<(), AppError> {
    // SAFETY: caller runs on a COM STA thread; strings outlive COM calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| AppError::shortcut_copy_failed("create ShellLink failed").with_detail(e.to_string()))?;
        let persist: IPersistFile = link
            .cast()
            .map_err(|e| AppError::shortcut_copy_failed("cast IPersistFile failed").with_detail(e.to_string()))?;
        let target_h = HSTRING::from(target.to_string_lossy().into_owned());
        link.SetPath(&target_h)
            .map_err(|e| AppError::shortcut_copy_failed("SetPath failed").with_detail(e.to_string()))?;
        if let Some(parent) = target.parent() {
            let parent_str = parent.to_string_lossy().into_owned();
            if !parent_str.is_empty() {
                if let Err(e) = link.SetWorkingDirectory(&HSTRING::from(parent_str)) {
                    log::debug!("create_lnk_file: SetWorkingDirectory failed: {e}");
                }
            }
        }
        if let Some((icon, index)) = icon_override_for_target(target) {
            if let Err(e) = link.SetIconLocation(&HSTRING::from(icon), index) {
                log::debug!("create_lnk_file: SetIconLocation failed: {e}");
            }
        }
        let dest_h = HSTRING::from(dest.to_string_lossy().into_owned());
        persist
            .Save(&dest_h, true)
            .map_err(|e| AppError::shortcut_copy_failed("save .lnk failed").with_detail(e.to_string()))?;
    }
    Ok(())
}

// ---------- shortcut normalization (copy without breaking relative paths) ----------

/// Expands `%VAR%` segments using the current process environment (pure; unknown
/// variables are left intact).
fn expand_percent_env(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let name = &after[..end];
            if !name.is_empty() {
                if let Ok(value) = std::env::var(name) {
                    out.push_str(&value);
                    rest = &after[end + 1..];
                    continue;
                }
            }
        }
        out.push('%');
        rest = after;
    }
    out.push_str(rest);
    out
}

/// Resolves a `.lnk` target to an absolute filesystem path, or `None` when the
/// target is not rebuild-safe (URLs, shell ids, unresolvable drive-relative paths).
fn resolve_lnk_target(raw: &str, resolved: &str, source_dir: &Path) -> Option<String> {
    for candidate in [resolved, raw] {
        let trimmed = candidate.trim().trim_matches('"');
        if trimmed.is_empty() {
            continue;
        }
        let expanded = expand_percent_env(trimmed);
        if is_filesystem_abs_path(&expanded) {
            return Some(
                normalize_windows_path(&expanded)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or(expanded),
            );
        }
    }
    // Relative target stored in the .lnk: resolve against the source .lnk directory.
    let trimmed = raw.trim().trim_matches('"');
    let relative_src = if !trimmed.is_empty() { trimmed } else { resolved.trim().trim_matches('"') };
    let relative = expand_percent_env(relative_src);
    if relative.is_empty() || relative.contains(':') || relative.starts_with("\\\\") {
        return None;
    }
    let joined = source_dir.join(&relative);
    normalize_windows_path(&joined.to_string_lossy())
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// Resolves a stored working directory to an absolute path (relative values are
/// anchored at the source `.lnk` directory).
fn resolve_lnk_working_dir(wd: &str, source_dir: &Path) -> Option<String> {
    let value = expand_percent_env(wd.trim().trim_matches('"'));
    if value.is_empty() {
        return None;
    }
    if is_filesystem_abs_path(&value) {
        return Some(
            normalize_windows_path(&value)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or(value),
        );
    }
    if value.contains(':') {
        return None;
    }
    normalize_windows_path(&source_dir.join(&value).to_string_lossy())
        .ok()
        .map(|p| p.to_string_lossy().into_owned())
}

/// Resolves a stored icon location to an absolute path. Absolute references are
/// preserved; relative ones are looked up next to the source `.lnk` first, then
/// next to the target. Unresolvable relative references are dropped so Explorer
/// derives the icon from the target instead of showing a generic icon.
fn resolve_lnk_icon_location(
    icon_path: &str,
    index: i32,
    source_dir: &Path,
    target: &str,
) -> Option<(String, i32)> {
    let raw = icon_path.trim().trim_matches('"');
    if raw.is_empty() {
        return None;
    }
    let expanded = expand_percent_env(raw);
    if is_filesystem_abs_path(&expanded) {
        let abs = normalize_windows_path(&expanded)
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or(expanded);
        return Some((abs, index));
    }
    if expanded.contains(':') {
        return None;
    }
    let mut bases: Vec<&Path> = vec![source_dir];
    if let Some(parent) = Path::new(target).parent() {
        if parent != source_dir {
            bases.push(parent);
        }
    }
    for base in bases {
        if let Ok(abs) = normalize_windows_path(&base.join(&expanded).to_string_lossy()) {
            if abs.exists() {
                return Some((abs.to_string_lossy().into_owned(), index));
            }
        }
    }
    None
}

/// All rebuildable fields of a `.lnk` (paths already normalized to absolute).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct LnkPayload {
    target: Option<String>,
    arguments: String,
    working_directory: Option<String>,
    icon_location: Option<(String, i32)>,
    description: String,
    show_cmd: Option<i32>,
    hotkey: Option<u16>,
}

/// Reads a `.lnk` and normalizes every path against the source `.lnk` directory.
/// Must run on a COM STA thread.
fn read_lnk_payload(path: &Path) -> Option<LnkPayload> {
    let scan = scan_lnk(path)?;
    let source_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let target = resolve_lnk_target(&scan.raw_target, &scan.resolved_target, source_dir);
    let working_directory = resolve_lnk_working_dir(&scan.working_directory, source_dir);
    let icon_location = resolve_lnk_icon_location(
        &scan.icon_location,
        scan.icon_index,
        source_dir,
        target.as_deref().unwrap_or(""),
    );
    Some(LnkPayload {
        target,
        arguments: scan.meta.arguments.unwrap_or_default(),
        working_directory,
        icon_location,
        description: scan.description,
        show_cmd: scan.show_cmd,
        hotkey: scan.hotkey,
    })
}

/// Writes a new `.lnk` from normalized payload. Must run on a COM STA thread.
fn create_lnk_from_payload(dest: &Path, payload: &LnkPayload) -> Result<(), AppError> {
    let Some(target) = payload.target.as_deref() else {
        return Err(AppError::shortcut_copy_failed("shortcut has no rebuildable target"));
    };
    // SAFETY: caller runs on a COM STA thread; strings outlive COM calls.
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| AppError::shortcut_copy_failed("create ShellLink failed").with_detail(e.to_string()))?;
        let persist: IPersistFile = link
            .cast()
            .map_err(|e| AppError::shortcut_copy_failed("cast IPersistFile failed").with_detail(e.to_string()))?;
        link.SetPath(&HSTRING::from(target))
            .map_err(|e| AppError::shortcut_copy_failed("SetPath failed").with_detail(e.to_string()))?;
        if !payload.arguments.is_empty() {
            let _ = link.SetArguments(&HSTRING::from(payload.arguments.as_str()));
        }
        if let Some(wd) = payload.working_directory.as_deref().filter(|s| !s.is_empty()) {
            let _ = link.SetWorkingDirectory(&HSTRING::from(wd));
        }
        if let Some((icon, index)) = &payload.icon_location {
            if !icon.is_empty() {
                let _ = link.SetIconLocation(&HSTRING::from(icon.as_str()), *index);
            }
        }
        if !payload.description.is_empty() {
            let _ = link.SetDescription(&HSTRING::from(payload.description.as_str()));
        }
        if let Some(show) = payload.show_cmd {
            let _ = link.SetShowCmd(windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD(show));
        }
        if let Some(hotkey) = payload.hotkey {
            let _ = link.SetHotkey(hotkey);
        }
        let dest_h = HSTRING::from(dest.to_string_lossy().into_owned());
        persist
            .Save(&dest_h, true)
            .map_err(|e| AppError::shortcut_copy_failed("save .lnk failed").with_detail(e.to_string()))?;
    }
    Ok(())
}

// ---------- item inspection / status ----------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemInfo {
    pub kind: ItemKind,
    pub display_name: String,
    pub target_path: Option<String>,
    pub status: ItemStatus,
}

fn strip_link_extension(name: &str) -> String {
    let lower = name.to_lowercase();
    if lower.ends_with(".lnk") || lower.ends_with(".url") {
        name[..name.len() - 4].to_string()
    } else {
        name.to_string()
    }
}

fn lnk_status(target: Option<&str>) -> ItemStatus {
    match target {
        Some(t) if !t.is_empty() => {
            if is_filesystem_abs_path(t) {
                if Path::new(t).exists() {
                    ItemStatus::Ok
                } else {
                    ItemStatus::Missing
                }
            } else {
                ItemStatus::Unknown
            }
        }
        _ => ItemStatus::Missing,
    }
}

/// Inspects one top-level entry (kind/display name/target/status). `.lnk` parsing
/// needs a COM STA thread.
pub fn inspect_item_path(path: &Path, file_name: &str) -> ItemInfo {
    let kind = crate::core::folders::classify_path(path, file_name);
    match kind {
        ItemKind::Link => {
            let lower = file_name.to_lowercase();
            let display_name = strip_link_extension(file_name);
            if lower.ends_with(".url") {
                let target = parse_url_target(path);
                let status = if path.is_file() {
                    ItemStatus::Unknown
                } else {
                    ItemStatus::Missing
                };
                ItemInfo {
                    kind,
                    display_name,
                    target_path: target,
                    status,
                }
            } else {
                let scan = if path.is_file() { scan_lnk(path) } else { None };
                let target = scan.as_ref().and_then(|s| s.meta.target_path.clone());
                let status = if !path.is_file() {
                    ItemStatus::Missing
                } else {
                    match &scan {
                        None => ItemStatus::Missing,
                        Some(_) => lnk_status(target.as_deref()),
                    }
                };
                ItemInfo {
                    kind,
                    display_name,
                    target_path: target,
                    status,
                }
            }
        }
        ItemKind::File | ItemKind::Folder => {
            let status = if path.exists() {
                ItemStatus::Ok
            } else {
                ItemStatus::Missing
            };
            ItemInfo {
                kind,
                display_name: file_name.to_string(),
                target_path: Some(path.to_string_lossy().into_owned()),
                status,
            }
        }
        ItemKind::ShellApp => ItemInfo {
            kind,
            display_name: file_name.to_string(),
            target_path: None,
            status: ItemStatus::Unknown,
        },
    }
}

// ---------- add / remove ----------

fn path_norm_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn target_dedupe_key(target: &str, arguments: Option<&str>) -> String {
    format!(
        "path:{}|args:{}",
        path_norm_key(Path::new(target)),
        arguments.unwrap_or("").trim().to_lowercase()
    )
}

fn file_dedupe_key(path: &Path, file_name: &str) -> String {
    let lower = file_name.to_lowercase();
    if lower.ends_with(".url") {
        if let Some(url) = parse_url_target(path) {
            return format!("url:{}", url.trim().to_lowercase());
        }
        return format!("file:{}", lower);
    }
    if lower.ends_with(".lnk") {
        if let Some(scan) = scan_lnk(path) {
            if let Some(target) = scan.meta.target_path.as_deref() {
                if is_filesystem_abs_path(target) {
                    return target_dedupe_key(target, scan.meta.arguments.as_deref());
                }
                return format!(
                    "rawlink:{}|{}",
                    target.trim().to_lowercase(),
                    scan.meta.arguments.as_deref().unwrap_or("").trim().to_lowercase()
                );
            }
        }
        return format!("file:{}", lower);
    }
    format!("path:{}|args:", path_norm_key(path))
}

fn split_name_ext(name: &str) -> (String, String) {
    match name.rfind('.') {
        Some(pos) if pos > 0 => (name[..pos].to_string(), name[pos + 1..].to_string()),
        _ => (name.to_string(), String::new()),
    }
}

fn unique_name(existing_lower: &mut HashSet<String>, desired: &str) -> String {
    if !existing_lower.contains(&desired.to_lowercase()) {
        existing_lower.insert(desired.to_lowercase());
        return desired.to_string();
    }
    let (stem, ext) = split_name_ext(desired);
    let mut n = 2u64;
    loop {
        let candidate = if ext.is_empty() {
            format!("{stem} ({n})")
        } else {
            format!("{stem} ({n}).{ext}")
        };
        if !existing_lower.contains(&candidate.to_lowercase()) {
            existing_lower.insert(candidate.to_lowercase());
            return candidate;
        }
        n += 1;
    }
}

fn reject(path: &str, code: AddRejectCode, message: &str) -> AddRejection {
    AddRejection {
        path: path.to_string(),
        code,
        message: message.to_string(),
    }
}

enum InputOutcome {
    Added(String),
    Duplicate,
    Rejected(AddRejection),
}

fn run_on_sta<T: Send + 'static>(
    state: &AppState,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, AppError> {
    if state.com.worker_count() > 0 && !crate::util::com::in_sta_worker() {
        state
            .com
            .execute(f)
            .ok_or_else(|| AppError::internal("COM STA pool unavailable"))
    } else {
        Ok(f())
    }
}

fn process_inputs_on_sta(folder: &Path, inputs: &[String]) -> Vec<InputOutcome> {
    let entries = crate::core::folders::list_directory_entries(folder);
    let mut existing_names: HashSet<String> = entries
        .iter()
        .map(|e| e.file_name.to_lowercase())
        .collect();
    let mut existing_keys: HashSet<String> = entries
        .iter()
        .map(|e| file_dedupe_key(&e.path, &e.file_name))
        .collect();

    let mut outcomes = Vec::with_capacity(inputs.len());
    for raw in inputs {
        let input_str = raw.trim();
        if input_str.is_empty() || input_str.contains('\0') {
            outcomes.push(InputOutcome::Rejected(reject(
                raw,
                AddRejectCode::InvalidPath,
                "invalid path",
            )));
            continue;
        }
        let input_path = PathBuf::from(input_str);
        let meta = match fs::metadata(&input_path) {
            Ok(m) => m,
            Err(e) => {
                let code = if e.kind() == std::io::ErrorKind::PermissionDenied {
                    AddRejectCode::AccessDenied
                } else {
                    AddRejectCode::NotFound
                };
                outcomes.push(InputOutcome::Rejected(reject(
                    raw,
                    code,
                    if code == AddRejectCode::AccessDenied {
                        "access denied"
                    } else {
                        "path does not exist"
                    },
                )));
                continue;
            }
        };
        if meta.is_dir() && crate::core::meta::is_easyfolder_dir(&input_path) {
            outcomes.push(InputOutcome::Rejected(reject(
                raw,
                AddRejectCode::NestedFolder,
                "cannot add an EasyFolder into another EasyFolder",
            )));
            continue;
        }

        let source_name = input_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if source_name.is_empty() {
            outcomes.push(InputOutcome::Rejected(reject(
                raw,
                AddRejectCode::InvalidPath,
                "missing file name",
            )));
            continue;
        }
        let key = file_dedupe_key(&input_path, &source_name);
        if existing_keys.contains(&key) {
            outcomes.push(InputOutcome::Duplicate);
            continue;
        }

        let lower = source_name.to_lowercase();
        let is_raw_shortcut = lower.ends_with(".lnk") || lower.ends_with(".url");
        let desired = if is_raw_shortcut {
            source_name.clone()
        } else {
            format!("{source_name}.lnk")
        };
        let dest_name = unique_name(&mut existing_names, &desired);
        let dest = folder.join(&dest_name);

        let create_result: Result<(), AppError> = if is_raw_shortcut {
            fs::copy(&input_path, &dest)
                .map(|_| ())
                .map_err(|e| {
                    let kind = e.kind();
                    if kind == std::io::ErrorKind::PermissionDenied {
                        AppError::access_denied("access denied copying shortcut")
                    } else {
                        AppError::shortcut_copy_failed("copy shortcut failed")
                            .with_detail(e.to_string())
                    }
                })
        } else {
            let target = normalize_windows_path(&input_path.to_string_lossy())
                .unwrap_or_else(|_| input_path.clone());
            create_lnk_file(&dest, &target)
        };

        match create_result {
            Ok(()) => {
                existing_keys.insert(key);
                outcomes.push(InputOutcome::Added(dest_name));
            }
            Err(e) => {
                let code = if e.code == codes::ACCESS_DENIED {
                    AddRejectCode::AccessDenied
                } else {
                    AddRejectCode::ShortcutCopyFailed
                };
                outcomes.push(InputOutcome::Rejected(reject(raw, code, &e.message)));
            }
        }
    }
    outcomes
}

/// Adds inputs to a real EasyFolder (method A): copies `.lnk`/`.url` verbatim and
/// creates `.lnk` shortcuts for files/folders. Never moves or deletes the source.
pub fn add_paths(
    state: &AppState,
    folder_id: &str,
    paths: Vec<String>,
    _origin: ItemOrigin,
) -> Result<AddResult, AppError> {
    let entry = crate::core::folders::find_entry(state, folder_id)?;
    let _lock = state.folder_lock(folder_id);
    let folder = entry.path.clone();
    let inputs = paths.clone();
    let outcomes = run_on_sta(state, move || process_inputs_on_sta(&folder, &inputs))?;

    let mut added_names: Vec<String> = Vec::new();
    let mut skipped_duplicates: Vec<String> = Vec::new();
    let mut rejected: Vec<AddRejection> = Vec::new();
    for (input, outcome) in paths.iter().zip(outcomes.into_iter()) {
        match outcome {
            InputOutcome::Added(name) => added_names.push(name),
            InputOutcome::Duplicate => skipped_duplicates.push(input.clone()),
            InputOutcome::Rejected(r) => rejected.push(r),
        }
    }

    let mut added_views = Vec::new();
    if !added_names.is_empty() {
        let mut updated = entry.clone();
        updated.meta.updated_at = now_iso_utc();
        if let Err(e) = crate::core::meta::write_meta(&updated.path, &updated.meta) {
            log::warn!("add_paths: failed to update meta.updatedAt: {e}");
        }
        state.upsert_folder_cache(updated);
        let detail = crate::core::folders::folder_detail(state, folder_id)?;
        let wanted: HashSet<String> = added_names.iter().map(|n| n.to_lowercase()).collect();
        added_views = detail
            .items
            .into_iter()
            .filter(|i| wanted.contains(&i.file_name.to_lowercase()))
            .collect();
        state.events.publish(DomainEvent::ItemsChanged {
            folder_id: folder_id.to_string(),
        });
        state.emit_folder_updated(folder_id, "add", Some(&added_names));
    }

    Ok(AddResult {
        folder_id: folder_id.to_string(),
        added: added_views,
        skipped_duplicates,
        rejected,
    })
}

/// Removes entries from a real EasyFolder: deletes `.lnk`/`.url` shortcut files;
/// recycles ordinary files/folders (recoverable). Original targets are untouched.
pub fn remove_items(
    state: &AppState,
    folder_id: &str,
    item_ids: &[String],
) -> Result<RemoveItemsResult, AppError> {
    let entry = crate::core::folders::find_entry(state, folder_id)?;
    let _lock = state.folder_lock(folder_id);
    let mut removed_ids = Vec::new();
    for id in item_ids {
        if id.trim().is_empty()
            || id.contains(['/', '\\', '\0'])
            || id == "."
            || id == ".."
            || id.eq_ignore_ascii_case(crate::core::meta::META_DIR)
        {
            continue;
        }
        let path = entry.path.join(id);
        if !path.exists() {
            continue;
        }
        let kind = crate::core::folders::classify_path(&path, id);
        match kind {
            ItemKind::Link => {
                if let Err(e) = fs::remove_file(&path) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(AppError::io("remove shortcut", &e));
                    }
                }
            }
            ItemKind::File | ItemKind::Folder => {
                crate::core::folders::recycle_path(state, &path)?;
            }
            ItemKind::ShellApp => {
                if let Err(e) = fs::remove_file(&path) {
                    if e.kind() != std::io::ErrorKind::NotFound {
                        return Err(AppError::io("remove entry", &e));
                    }
                }
            }
        }
        removed_ids.push(id.clone());
    }
    if !removed_ids.is_empty() {
        let mut updated = entry.clone();
        updated.meta.updated_at = now_iso_utc();
        if let Some(order) = &mut updated.meta.item_order {
            let removed_lower: HashSet<String> =
                removed_ids.iter().map(|s| s.to_lowercase()).collect();
            order.retain(|name| !removed_lower.contains(&name.to_lowercase()));
            if order.is_empty() {
                updated.meta.item_order = None;
            }
        }
        if let Err(e) = crate::core::meta::write_meta(&updated.path, &updated.meta) {
            log::warn!("remove_items: failed to update meta: {e}");
        }
        state.upsert_folder_cache(updated);
        state.events.publish(DomainEvent::ItemsChanged {
            folder_id: folder_id.to_string(),
        });
        state.emit_folder_updated(folder_id, "remove", Some(&removed_ids));
    }
    Ok(RemoveItemsResult { removed_ids })
}

// ---------- move out / copy shortcut to desktop ----------

/// Existing top-level names on the visible desktop (user Desktop + Public Desktop,
/// except in isolated fixtures mode) for case-insensitive conflict checks.
fn desktop_existing_names(state: &AppState) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut dirs = vec![state.desktop_dir.clone()];
    if !state.fixtures {
        if let Some(public) = std::env::var_os("PUBLIC") {
            let dir = PathBuf::from(public).join("Desktop");
            if dir.is_dir() {
                dirs.push(dir);
            }
        }
    }
    for dir in dirs {
        if let Ok(rd) = fs::read_dir(&dir) {
            for entry in rd.flatten() {
                names.insert(entry.file_name().to_string_lossy().to_lowercase());
            }
        }
    }
    names
}

fn is_raw_shortcut_file(path: &Path, file_name: &str) -> bool {
    if !path.is_file() {
        return false;
    }
    let lower = file_name.to_lowercase();
    lower.ends_with(".lnk") || lower.ends_with(".url") || lower.ends_with(".appref-ms")
}

/// Moves one item out of an EasyFolder to the desktop top level (same filesystem
/// rename, nothing is deleted or overwritten). The item keeps its file name; a
/// same-name desktop item rejects the move with `DUPLICATE_NAME`.
pub fn move_item_to_desktop(
    state: &AppState,
    folder_id: &str,
    item_id: &str,
) -> Result<DesktopExportResult, AppError> {
    let _lock = state.folder_lock(folder_id);
    let (entry, item_path, _kind) = crate::core::folders::item_path(state, folder_id, item_id)?;
    let desktop_dir = state.desktop_dir.clone();
    fs::create_dir_all(&desktop_dir).map_err(|e| AppError::io("create desktop dir", &e))?;

    let mut existing = desktop_existing_names(state);
    if existing.contains(&item_id.to_lowercase()) || desktop_dir.join(item_id).exists() {
        return Err(AppError::duplicate_name(format!(
            "桌面上已有同名项目：{item_id}"
        )));
    }
    let dest = desktop_dir.join(item_id);
    fs::rename(&item_path, &dest).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            AppError::access_denied("access denied moving item to desktop")
                .with_detail(e.to_string())
        } else {
            AppError::io("move item to desktop", &e)
        }
    })?;
    existing.insert(item_id.to_lowercase());

    let mut updated = entry.clone();
    updated.meta.updated_at = now_iso_utc();
    if let Some(order) = &mut updated.meta.item_order {
        let lower = item_id.to_lowercase();
        order.retain(|name| name.to_lowercase() != lower);
        if order.is_empty() {
            updated.meta.item_order = None;
        }
    }
    if let Err(e) = crate::core::meta::write_meta(&updated.path, &updated.meta) {
        log::warn!("move_item_to_desktop: failed to update meta: {e}");
    }
    state.upsert_folder_cache(updated);
    state.events.publish(DomainEvent::ItemsChanged {
        folder_id: folder_id.to_string(),
    });
    state.emit_folder_updated(folder_id, "remove", Some(&[item_id.to_string()]));
    if !state.fixtures {
        crate::desktop::shell::notify_desktop_updated(&desktop_dir.to_string_lossy());
    }
    Ok(DesktopExportResult {
        desktop_name: item_id.to_string(),
        desktop_path: dest.to_string_lossy().into_owned(),
    })
}

#[derive(Clone, Copy)]
enum UrlEncoding {
    Utf16Le,
    Utf8Bom,
    Utf8,
}

/// Decodes a `.url` payload while remembering its encoding; `None` for byte
/// streams that cannot be safely rewritten (e.g. ANSI/GBK with non-UTF-8 bytes).
fn decode_url_bytes(bytes: &[u8]) -> Option<(String, UrlEncoding)> {
    if bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xFE {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Some((String::from_utf16(&units).ok()?, UrlEncoding::Utf16Le))
    } else if bytes.len() >= 3 && bytes[0] == 0xEF && bytes[1] == 0xBB && bytes[2] == 0xBF {
        Some((
            String::from_utf8(bytes[3..].to_vec()).ok()?,
            UrlEncoding::Utf8Bom,
        ))
    } else {
        String::from_utf8(bytes.to_vec()).ok().map(|s| (s, UrlEncoding::Utf8))
    }
}

fn encode_url_text(text: &str, encoding: UrlEncoding) -> Vec<u8> {
    match encoding {
        UrlEncoding::Utf16Le => {
            let mut out = Vec::with_capacity(2 + text.len() * 2);
            out.extend_from_slice(&[0xFF, 0xFE]);
            for unit in text.encode_utf16() {
                out.extend_from_slice(&unit.to_le_bytes());
            }
            out
        }
        UrlEncoding::Utf8Bom => {
            let mut out = Vec::with_capacity(3 + text.len());
            out.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            out.extend_from_slice(text.as_bytes());
            out
        }
        UrlEncoding::Utf8 => text.as_bytes().to_vec(),
    }
}

fn parse_url_icon_file_from_text(text: &str) -> Option<String> {
    for line in text.lines() {
        let trimmed = line.trim();
        let Some(eq) = trimmed.find('=') else {
            continue;
        };
        if trimmed[..eq].trim().eq_ignore_ascii_case("IconFile") {
            let value = trimmed[eq + 1..].trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn parse_url_icon_file_bytes(bytes: &[u8]) -> Option<String> {
    parse_url_icon_file_from_text(&decode_text(bytes))
}

/// Rewrites a relative `IconFile=` line to an absolute path anchored at the
/// source `.url` directory (and expands `%VAR%` values). Returns `None` when no
/// rewrite is needed.
fn rewrite_url_icon_text(text: &str, source_dir: &Path) -> Option<String> {
    let mut changed = false;
    let mut out = String::with_capacity(text.len() + 64);
    for piece in text.split_inclusive('\n') {
        let (line, ending) = if let Some(l) = piece.strip_suffix("\r\n") {
            (l, "\r\n")
        } else if let Some(l) = piece.strip_suffix('\n') {
            (l, "\n")
        } else if let Some(l) = piece.strip_suffix('\r') {
            (l, "\r")
        } else {
            (piece, "")
        };
        let mut new_line = line.to_string();
        if let Some(eq) = line.find('=') {
            if line[..eq].trim().eq_ignore_ascii_case("IconFile") {
                let value = line[eq + 1..].trim().trim_matches('"');
                if !value.is_empty() {
                    let expanded = expand_percent_env(value);
                    let replacement = if is_filesystem_abs_path(&expanded) {
                        (expanded != value).then_some(expanded)
                    } else if !expanded.contains(':') {
                        normalize_windows_path(&source_dir.join(&expanded).to_string_lossy())
                            .ok()
                            .map(|p| p.to_string_lossy().into_owned())
                    } else {
                        None
                    };
                    if let Some(new_value) = replacement {
                        new_line = format!("{}{}", &line[..=eq], new_value);
                        changed = true;
                    }
                }
            }
        }
        out.push_str(&new_line);
        out.push_str(ending);
    }
    changed.then_some(out)
}

fn rewrite_url_icon_bytes(bytes: &[u8], source_dir: &Path) -> Option<Vec<u8>> {
    let (text, encoding) = decode_url_bytes(bytes)?;
    let rewritten = rewrite_url_icon_text(&text, source_dir)?;
    Some(encode_url_text(&rewritten, encoding))
}

#[derive(Debug, Clone)]
struct CopyDetail {
    method: &'static str,
    target: Option<String>,
    icon_location: Option<String>,
}

impl Default for CopyDetail {
    fn default() -> Self {
        Self {
            method: "copied-verbatim",
            target: None,
            icon_location: None,
        }
    }
}

fn copy_shortcut_bytes(src: &Path, dest: &Path) -> Result<(), AppError> {
    fs::copy(src, dest)
        .map(|_| ())
        .map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                AppError::access_denied("access denied copying shortcut to desktop")
            } else {
                AppError::shortcut_copy_failed("copy shortcut to desktop failed")
                    .with_detail(e.to_string())
            }
        })
}

fn write_shortcut_bytes(dest: &Path, bytes: &[u8]) -> Result<(), AppError> {
    fs::write(dest, bytes).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            AppError::access_denied("access denied copying shortcut to desktop")
        } else {
            AppError::shortcut_copy_failed("copy shortcut to desktop failed")
                .with_detail(e.to_string())
        }
    })
}

/// Copies a `.lnk` by rebuilding it with `IShellLinkW` from normalized (absolute)
/// target / working-directory / icon paths, falling back to a verbatim byte copy
/// when the source cannot be parsed into a rebuildable filesystem shortcut.
/// Must run on a COM STA thread.
fn copy_lnk_with_normalization(src: &Path, dest: &Path) -> Result<CopyDetail, AppError> {
    if let Some(payload) = read_lnk_payload(src) {
        if payload.target.is_some() {
            match create_lnk_from_payload(dest, &payload) {
                Ok(()) => {
                    let icon_location = payload
                        .icon_location
                        .as_ref()
                        .map(|(path, index)| format!("{path},{index}"));
                    return Ok(CopyDetail {
                        method: "rebuilt-lnk",
                        target: payload.target.clone(),
                        icon_location,
                    });
                }
                Err(e) => {
                    log::debug!(
                        "copy shortcut: rebuilding .lnk '{}' failed: {e}; falling back to byte copy",
                        src.display()
                    );
                    let _ = fs::remove_file(dest);
                }
            }
        }
    }
    copy_shortcut_bytes(src, dest)?;
    let scan = scan_lnk(src);
    let icon_location = scan.as_ref().and_then(|s| {
        (!s.icon_location.is_empty()).then(|| format!("{},{}", s.icon_location, s.icon_index))
    });
    Ok(CopyDetail {
        method: "copied-verbatim",
        target: scan.as_ref().and_then(|s| s.meta.target_path.clone()),
        icon_location,
    })
}

/// Copies a `.url`, rewriting a relative `IconFile=` to an absolute path so the
/// icon still resolves from the desktop. Absolute/unchanged payloads copy bytes
/// verbatim. Must run on a COM STA thread (uses `parse_url_target` only).
fn copy_url_with_normalized_icon(src: &Path, dest: &Path) -> Result<CopyDetail, AppError> {
    let bytes = fs::read(src).map_err(|e| AppError::io("read .url for copy", &e))?;
    let source_dir = src.parent().unwrap_or_else(|| Path::new("."));
    let (written, method) = match rewrite_url_icon_bytes(&bytes, source_dir) {
        Some(rewritten) => {
            write_shortcut_bytes(dest, &rewritten)?;
            (rewritten, "url-normalized-icon")
        }
        None => {
            copy_shortcut_bytes(src, dest)?;
            (bytes, "copied-verbatim")
        }
    };
    Ok(CopyDetail {
        method,
        target: parse_url_target(src),
        icon_location: parse_url_icon_file_bytes(&written),
    })
}

/// Creates a copy on the desktop while keeping the EasyFolder item untouched:
/// `.lnk` files are rebuilt with normalized absolute paths (fallback: verbatim
/// bytes), `.url` files get a relative `IconFile` rewritten, `.appref-ms` files
/// copy verbatim; other files and folders get a new `.lnk` shortcut pointing at
/// the real item. Name conflicts on the desktop use the Windows-style
/// `名称 (2)` suffix (never overwrites).
pub fn copy_item_shortcut_to_desktop(
    state: &AppState,
    folder_id: &str,
    item_id: &str,
) -> Result<DesktopExportResult, AppError> {
    let started = std::time::Instant::now();
    match copy_item_shortcut_to_desktop_inner(state, folder_id, item_id) {
        Ok((result, detail)) => {
            log::info!(
                "copy_item_shortcut_to_desktop: folder={folder_id} item={item_id} method={} target={:?} icon={:?} dest={} elapsed_ms={}",
                detail.method,
                detail.target,
                detail.icon_location,
                result.desktop_name,
                started.elapsed().as_millis()
            );
            Ok(result)
        }
        Err(e) => {
            log::warn!(
                "copy_item_shortcut_to_desktop: failed folder={folder_id} item={item_id} elapsed_ms={} error={e}",
                started.elapsed().as_millis()
            );
            Err(e)
        }
    }
}

fn copy_item_shortcut_to_desktop_inner(
    state: &AppState,
    folder_id: &str,
    item_id: &str,
) -> Result<(DesktopExportResult, CopyDetail), AppError> {
    let _lock = state.folder_lock(folder_id);
    let (_entry, item_path, _kind) = crate::core::folders::item_path(state, folder_id, item_id)?;
    let desktop_dir = state.desktop_dir.clone();
    fs::create_dir_all(&desktop_dir).map_err(|e| AppError::io("create desktop dir", &e))?;

    let raw_shortcut = is_raw_shortcut_file(&item_path, item_id);
    let desired = if raw_shortcut {
        item_id.to_string()
    } else {
        format!("{item_id}.lnk")
    };
    let mut existing = desktop_existing_names(state);
    let dest_name = unique_name(&mut existing, &desired);
    let dest = desktop_dir.join(&dest_name);

    let detail: CopyDetail = if raw_shortcut {
        let lower = item_id.to_lowercase();
        let src = item_path.clone();
        let dest_for_job = dest.clone();
        run_on_sta(state, move || -> Result<CopyDetail, AppError> {
            if lower.ends_with(".lnk") {
                copy_lnk_with_normalization(&src, &dest_for_job)
            } else if lower.ends_with(".url") {
                copy_url_with_normalized_icon(&src, &dest_for_job)
            } else {
                copy_shortcut_bytes(&src, &dest_for_job)?;
                Ok(CopyDetail::default())
            }
        })??
    } else {
        let target = normalize_windows_path(&item_path.to_string_lossy())
            .unwrap_or_else(|_| item_path.clone());
        let target_for_job = target.clone();
        let dest_for_job = dest.clone();
        run_on_sta(state, move || -> Result<CopyDetail, AppError> {
            create_lnk_file(&dest_for_job, &target_for_job)?;
            let icon_location = icon_override_for_target(&target_for_job)
                .map(|(path, index)| format!("{path},{index}"));
            Ok(CopyDetail {
                method: "new-lnk",
                target: Some(target_for_job.to_string_lossy().into_owned()),
                icon_location,
            })
        })??
    };
    if !state.fixtures {
        crate::desktop::shell::notify_desktop_item_created(
            &desktop_dir.to_string_lossy(),
            &dest.to_string_lossy(),
        );
    }
    Ok((
        DesktopExportResult {
            desktop_name: dest_name,
            desktop_path: dest.to_string_lossy().into_owned(),
        },
        detail,
    ))
}

/// Evaluates an entry's runtime status (COM STA needed for `.lnk`).
pub fn evaluate_status(folder_path: &Path, file_name: &str) -> ItemStatus {
    inspect_item_path(&folder_path.join(file_name), file_name).status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::folders;
    use crate::core::test_support::{
        create_lnk, create_lnk_with_icon, temp_state, write_text_file,
    };

    #[test]
    fn add_file_creates_lnk_and_duplicate_is_skipped() {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let target = dir.path().join("report.pdf");
        write_text_file(&target, "pdf");
        let path_str = target.to_string_lossy().into_owned();

        let first = add_paths(&state, &folder.id, vec![path_str.clone()], ItemOrigin::FileDialog).unwrap();
        assert_eq!(first.added.len(), 1, "rejected={:?}", first.rejected);
        assert_eq!(first.added[0].file_name, "report.pdf.lnk");
        assert_eq!(first.added[0].kind, ItemKind::Link);
        assert_eq!(first.added[0].display_name, "report.pdf");
        assert!(folder.path.join("report.pdf.lnk").is_file());
        // Original file untouched.
        assert!(target.is_file());

        let scan = scan_lnk(&folder.path.join("report.pdf.lnk")).unwrap();
        assert_eq!(
            scan.meta.target_path.as_deref().map(|s| s.to_lowercase()),
            Some(path_str.to_lowercase())
        );

        let second = add_paths(&state, &folder.id, vec![path_str.clone()], ItemOrigin::PopupDrop).unwrap();
        assert!(second.added.is_empty());
        assert_eq!(second.skipped_duplicates, vec![path_str]);
        assert_eq!(
            std::fs::read_dir(&folder.path)
                .unwrap()
                .flatten()
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().to_lowercase();
                    name != ".easyfolder" && name != "desktop.ini"
                })
                .count(),
            1
        );
    }

    #[test]
    fn add_folder_creates_lnk_for_dir_and_rejects_nested_easyfolder() {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let sub = dir.path().join("资料目录");
        std::fs::create_dir_all(&sub).unwrap();
        let res = add_paths(
            &state,
            &folder.id,
            vec![sub.to_string_lossy().into_owned()],
            ItemOrigin::FolderDialog,
        )
        .unwrap();
        assert_eq!(res.added.len(), 1, "rejected={:?}", res.rejected);
        assert_eq!(res.added[0].file_name, "资料目录.lnk");

        let nested = folders::create_folder(&state).unwrap();
        let res = add_paths(
            &state,
            &folder.id,
            vec![nested.path.to_string_lossy().into_owned()],
            ItemOrigin::FolderDialog,
        )
        .unwrap();
        assert!(res.added.is_empty());
        assert_eq!(res.rejected.len(), 1);
        assert_eq!(res.rejected[0].code, AddRejectCode::NestedFolder);
    }

    #[test]
    fn add_copies_lnk_and_url_bytes_and_preserves_arguments() {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let target = dir.path().join("tool.exe");
        write_text_file(&target, "MZ");
        let outer_lnk = dir.path().join("Outer App.lnk");
        create_lnk(
            &outer_lnk,
            target.to_str().unwrap(),
            Some("--flag"),
            Some(dir.path().to_str().unwrap()),
        );
        let outer_url = dir.path().join("Site.url");
        write_text_file(&outer_url, "[InternetShortcut]\r\nURL=https://example.com/x\r\n");

        let res = add_paths(
            &state,
            &folder.id,
            vec![
                outer_lnk.to_string_lossy().into_owned(),
                outer_url.to_string_lossy().into_owned(),
            ],
            ItemOrigin::FileDialog,
        )
        .unwrap();
        assert_eq!(res.added.len(), 2, "rejected={:?}", res.rejected);
        assert!(folder.path.join("Outer App.lnk").is_file());
        assert!(folder.path.join("Site.url").is_file());
        let copied = scan_lnk(&folder.path.join("Outer App.lnk")).unwrap();
        assert_eq!(copied.meta.arguments.as_deref(), Some("--flag"));
        assert_eq!(copied.working_directory, dir.path().to_string_lossy());
        // Bytes copied verbatim.
        assert_eq!(
            std::fs::read(&outer_lnk).unwrap(),
            std::fs::read(folder.path.join("Outer App.lnk")).unwrap()
        );
        assert_eq!(parse_url_target(&folder.path.join("Site.url")).as_deref(), Some("https://example.com/x"));
    }

    #[test]
    fn filename_conflict_uses_windows_style_suffix() {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        write_text_file(&folder.path.join("Existing.lnk.txt"), "x"); // not a shortcut; just noise
        // Two different targets with the same file name in different directories.
        let a = dir.path().join("a").join("same.txt");
        let b = dir.path().join("b").join("same.txt");
        write_text_file(&a, "a");
        write_text_file(&b, "b");
        let r1 = add_paths(&state, &folder.id, vec![a.to_string_lossy().into_owned()], ItemOrigin::FileDialog).unwrap();
        assert_eq!(r1.added[0].file_name, "same.txt.lnk");
        let r2 = add_paths(&state, &folder.id, vec![b.to_string_lossy().into_owned()], ItemOrigin::FileDialog).unwrap();
        assert_eq!(r2.added.len(), 1);
        assert_eq!(r2.added[0].file_name, "same.txt (2).lnk");
    }

    #[test]
    fn remove_deletes_shortcuts_and_recycles_plain_files() {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let target = dir.path().join("doc.txt");
        write_text_file(&target, "data");
        add_paths(&state, &folder.id, vec![target.to_string_lossy().into_owned()], ItemOrigin::FileDialog).unwrap();
        write_text_file(&folder.path.join("plain.txt"), "inside");

        let recycled = std::sync::Arc::new(std::sync::Mutex::new(Vec::<PathBuf>::new()));
        let rec = std::sync::Arc::clone(&recycled);
        state.set_recycle_hook(std::sync::Arc::new(move |p: &Path| {
            rec.lock().unwrap().push(p.to_path_buf());
            let trash = p.with_file_name(format!("{}.recycled", p.file_name().unwrap().to_string_lossy()));
            std::fs::rename(p, trash).map_err(|e| AppError::io("mock recycle", &e))
        }));

        let res = remove_items(
            &state,
            &folder.id,
            &["doc.txt.lnk".to_string(), "plain.txt".to_string(), "missing".to_string()],
        )
        .unwrap();
        assert_eq!(res.removed_ids, vec!["doc.txt.lnk".to_string(), "plain.txt".to_string()]);
        assert!(!folder.path.join("doc.txt.lnk").exists());
        assert!(!folder.path.join("plain.txt").exists());
        assert_eq!(recycled.lock().unwrap().len(), 1);
        // Original target untouched.
        assert!(target.is_file());
    }

    #[test]
    fn status_evaluation_for_lnk_url_file_folder() {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let target = dir.path().join("exists.exe");
        write_text_file(&target, "MZ");
        let good = folder.path.join("good.lnk");
        create_lnk(&good, target.to_str().unwrap(), None, None);
        let missing = folder.path.join("missing.lnk");
        create_lnk(&missing, dir.path().join("gone.exe").to_str().unwrap(), None, None);
        write_text_file(&folder.path.join("site.url"), "[InternetShortcut]\r\nURL=https://x.test/\r\n");
        write_text_file(&folder.path.join("note.txt"), "hello");

        let info_good = inspect_item_path(&good, "good.lnk");
        assert_eq!(info_good.status, ItemStatus::Ok);
        assert_eq!(info_good.display_name, "good");
        assert_eq!(inspect_item_path(&missing, "missing.lnk").status, ItemStatus::Missing);
        let info_url = inspect_item_path(&folder.path.join("site.url"), "site.url");
        assert_eq!(info_url.status, ItemStatus::Unknown);
        assert_eq!(info_url.target_path.as_deref(), Some("https://x.test/"));
        let info_file = inspect_item_path(&folder.path.join("note.txt"), "note.txt");
        assert_eq!(info_file.kind, ItemKind::File);
        assert_eq!(info_file.status, ItemStatus::Ok);
    }

    #[test]
    fn invalid_paths_are_rejected() {
        let (_dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let res = add_paths(&state, &folder.id, vec!["".into(), "Z:\\nope\\missing.bin".into()], ItemOrigin::PopupDrop).unwrap();
        assert_eq!(res.rejected.len(), 2);
        assert_eq!(res.rejected[0].code, AddRejectCode::InvalidPath);
        assert_eq!(res.rejected[1].code, AddRejectCode::NotFound);
    }

    #[test]
    fn nested_sta_add_paths_does_not_deadlock() {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let target = dir.path().join("nested.txt");
        write_text_file(&target, "x");
        let state2 = state.clone();
        let folder_id = folder.id.clone();
        let path = target.to_string_lossy().into_owned();
        // Simulates pick_and_add running on an STA worker and calling add_paths.
        let res = state
            .com
            .execute(move || add_paths(&state2, &folder_id, vec![path], ItemOrigin::FileDialog))
            .expect("STA worker available")
            .expect("add_paths ok");
        assert_eq!(res.added.len(), 1);
        assert_eq!(res.added[0].file_name, "nested.txt.lnk");
    }

    #[test]
    fn move_item_to_desktop_moves_file_and_prunes_item_order() {
        let (_dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        std::fs::write(folder.path.join("inside.txt"), b"data").unwrap();
        let mut meta = crate::core::meta::read_meta(&folder.path).unwrap();
        meta.item_order = Some(vec!["inside.txt".into()]);
        crate::core::meta::write_meta(&folder.path, &meta).unwrap();
        let mut cached = folder.clone();
        cached.meta = meta;
        state.upsert_folder_cache(cached);

        let res = move_item_to_desktop(&state, &folder.id, "inside.txt").unwrap();
        assert_eq!(res.desktop_name, "inside.txt");
        assert!(state.desktop_dir.join("inside.txt").is_file());
        assert!(!folder.path.join("inside.txt").exists());
        let after = crate::core::meta::read_meta(&folder.path).unwrap();
        assert!(after.item_order.is_none(), "moved item removed from itemOrder");

        // Same-name item on desktop rejects the move and keeps the source intact.
        std::fs::write(folder.path.join("conflict.txt"), b"inside").unwrap();
        std::fs::write(state.desktop_dir.join("conflict.txt"), b"desktop").unwrap();
        let err = move_item_to_desktop(&state, &folder.id, "conflict.txt").unwrap_err();
        assert_eq!(err.code, crate::core::errors::codes::DUPLICATE_NAME);
        assert!(folder.path.join("conflict.txt").is_file());
        assert_eq!(
            std::fs::read(state.desktop_dir.join("conflict.txt")).unwrap(),
            b"desktop"
        );
    }

    #[test]
    fn copy_shortcut_to_desktop_keeps_original_and_uses_windows_suffix() {
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let target = dir.path().join("report.pdf");
        write_text_file(&target, "pdf");
        let added = add_paths(
            &state,
            &folder.id,
            vec![target.to_string_lossy().into_owned()],
            ItemOrigin::FileDialog,
        )
        .unwrap();
        assert_eq!(added.added.len(), 1);
        assert_eq!(added.added[0].file_name, "report.pdf.lnk");

        let first = copy_item_shortcut_to_desktop(&state, &folder.id, "report.pdf.lnk").unwrap();
        assert_eq!(first.desktop_name, "report.pdf.lnk");
        let src_scan = scan_lnk(&folder.path.join("report.pdf.lnk")).unwrap();
        let dst_scan = scan_lnk(&state.desktop_dir.join("report.pdf.lnk")).unwrap();
        assert_eq!(
            dst_scan.meta.target_path.map(|s| s.to_lowercase()),
            src_scan.meta.target_path.map(|s| s.to_lowercase())
        );
        assert_eq!(
            dst_scan.working_directory.to_lowercase(),
            src_scan.working_directory.to_lowercase()
        );
        assert!(folder.path.join("report.pdf.lnk").is_file(), "original shortcut stays");

        let second = copy_item_shortcut_to_desktop(&state, &folder.id, "report.pdf.lnk").unwrap();
        assert_eq!(second.desktop_name, "report.pdf (2).lnk");
        assert!(state.desktop_dir.join("report.pdf (2).lnk").is_file());

        // Plain folder inside the EasyFolder becomes a new .lnk on the desktop.
        let sub = folder.path.join("资料");
        std::fs::create_dir(&sub).unwrap();
        let third = copy_item_shortcut_to_desktop(&state, &folder.id, "资料").unwrap();
        assert_eq!(third.desktop_name, "资料.lnk");
        assert!(state.desktop_dir.join("资料.lnk").is_file());
        assert!(sub.is_dir(), "original folder stays inside EasyFolder");
        let scan = scan_lnk(&state.desktop_dir.join("资料.lnk")).unwrap();
        assert!(scan
            .meta
            .target_path
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .ends_with("资料"));
    }

    #[test]
    fn create_lnk_file_sets_working_dir_and_icon_for_icon_bearing_targets() {
        crate::core::test_support::ensure_com();
        let (dir, state) = temp_state();
        let exe = dir.path().join("tool.exe");
        write_text_file(&exe, "MZ");
        let lnk = dir.path().join("tool.lnk");
        let (exe_job, lnk_job) = (exe.clone(), lnk.clone());
        run_on_sta(&state, move || create_lnk_file(&lnk_job, &exe_job))
            .unwrap()
            .unwrap();
        let scan = scan_lnk(&lnk).unwrap();
        assert_eq!(
            scan.meta.target_path.unwrap().to_lowercase(),
            exe.to_string_lossy().to_lowercase()
        );
        assert_eq!(
            scan.working_directory.to_lowercase(),
            dir.path().to_string_lossy().to_lowercase()
        );
        assert_eq!(
            scan.icon_location.to_lowercase(),
            exe.to_string_lossy().to_lowercase()
        );
        assert_eq!(scan.icon_index, 0);

        let doc = dir.path().join("note.txt");
        write_text_file(&doc, "hi");
        let doc_lnk = dir.path().join("note.txt.lnk");
        let (doc_job, lnk_job) = (doc.clone(), doc_lnk.clone());
        run_on_sta(&state, move || create_lnk_file(&lnk_job, &doc_job))
            .unwrap()
            .unwrap();
        let scan = scan_lnk(&doc_lnk).unwrap();
        assert_eq!(
            scan.meta.target_path.unwrap().to_lowercase(),
            doc.to_string_lossy().to_lowercase()
        );
        assert_eq!(
            scan.working_directory.to_lowercase(),
            dir.path().to_string_lossy().to_lowercase()
        );
        assert!(
            scan.icon_location.is_empty(),
            "documents keep their association-resolved icon"
        );
    }

    #[test]
    fn lnk_path_resolution_normalizes_relative_and_rejects_non_filesystem() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let exe = base.join("bin").join("app.exe");
        write_text_file(&exe, "MZ");

        assert_eq!(
            resolve_lnk_target("", "C:\\Tools\\App.exe", base)
                .unwrap()
                .to_lowercase(),
            "c:\\tools\\app.exe"
        );
        assert_eq!(
            resolve_lnk_target("bin\\app.exe", "", base)
                .unwrap()
                .to_lowercase(),
            exe.to_string_lossy().to_lowercase()
        );
        assert_eq!(
            resolve_lnk_target("..\\app.exe", "C:\\Tools\\App.exe", base)
                .map(|s| s.to_lowercase()),
            Some("c:\\tools\\app.exe".to_string())
        );
        assert!(resolve_lnk_target("https://example.com", "https://example.com", base).is_none());
        assert!(resolve_lnk_target("shell:AppsFolder\\x", "shell:AppsFolder\\x", base).is_none());
        assert!(resolve_lnk_target("", "", base).is_none());

        let wd = resolve_lnk_working_dir("bin", base).unwrap();
        assert_eq!(
            wd.to_lowercase(),
            base.join("bin").to_string_lossy().to_lowercase()
        );
        assert!(resolve_lnk_working_dir("", base).is_none());
        assert!(resolve_lnk_working_dir("https://x", base).is_none());

        // Relative icon resolves against the source directory when it exists...
        let ico = base.join("icons").join("a.ico");
        write_text_file(&ico, "ico");
        assert_eq!(
            resolve_lnk_icon_location("icons\\a.ico", 2, base, "").unwrap(),
            (ico.to_string_lossy().into_owned(), 2)
        );
        // ...falls back to the target parent, and drops unresolvable relative icons.
        let target_dir = base.join("target");
        let target_ico = target_dir.join("icons").join("b.ico");
        write_text_file(&target_ico, "ico");
        assert_eq!(
            resolve_lnk_icon_location(
                "icons\\b.ico",
                0,
                base,
                target_dir.join("app.exe").to_str().unwrap()
            )
            .unwrap(),
            (target_ico.to_string_lossy().into_owned(), 0)
        );
        assert!(resolve_lnk_icon_location("missing\\x.ico", 0, base, "").is_none());
        // Absolute icon references are preserved even if currently missing.
        assert_eq!(
            resolve_lnk_icon_location("D:\\Icons\\missing.ico", 1, base, "").unwrap(),
            (String::from("D:\\Icons\\missing.ico"), 1)
        );
    }

    #[test]
    fn env_expansion_and_url_icon_rewrite_handle_encodings() {
        let expanded = expand_percent_env("%SystemRoot%\\System32");
        assert!(!expanded.contains('%'), "{expanded}");
        assert!(is_filesystem_abs_path(&expanded));
        assert_eq!(expand_percent_env("%EF_NO_SUCH_VAR%\\x"), "%EF_NO_SUCH_VAR%\\x");

        let dir = tempfile::tempdir().unwrap();
        let base = dir.path();
        let expected = base.join("icons\\s.ico");
        let text = "[InternetShortcut]\r\nURL=https://e.test\r\nIconFile=icons\\s.ico\r\nIconIndex=0\r\n";
        let rewritten = rewrite_url_icon_text(text, base).unwrap();
        assert!(rewritten.contains(&format!("IconFile={}", expected.display())), "{rewritten}");
        assert!(rewritten.contains("\r\nIconIndex=0\r\n"), "line endings preserved");
        assert!(
            rewrite_url_icon_text(
                "[InternetShortcut]\nURL=https://e.test\nIconFile=C:\\x\\s.ico\n",
                base
            )
            .is_none(),
            "absolute IconFile needs no rewrite"
        );
        assert!(rewrite_url_icon_text(
            "[InternetShortcut]\nURL=https://e.test\nIconFile=%SystemRoot%\\x.ico\n",
            base
        )
        .is_some());

        let utf16 = encode_url_text(text, UrlEncoding::Utf16Le);
        let rewritten_bytes = rewrite_url_icon_bytes(&utf16, base).unwrap();
        assert_eq!(&rewritten_bytes[..2], &[0xFF, 0xFE]);
        assert!(decode_text(&rewritten_bytes)
            .contains(&format!("IconFile={}", expected.display())));

        // Non-UTF-8 ANSI bytes are left untouched (caller copies verbatim).
        let ansi = b"[InternetShortcut]\nURL=https://e.test\nIconFile=\xB1\xB8\xBC\xFE.ico\n";
        assert!(rewrite_url_icon_bytes(ansi, base).is_none());
    }

    #[test]
    fn copy_rebuilds_lnk_with_normalized_relative_icon() {
        crate::core::test_support::ensure_com();
        let (dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let target = dir.path().join("app.exe");
        write_text_file(&target, "MZ");
        let icon_abs = folder.path.join("icons").join("site.ico");
        write_text_file(&icon_abs, "ico");
        let src_lnk = folder.path.join("App.lnk");
        create_lnk_with_icon(
            &src_lnk,
            target.to_str().unwrap(),
            Some("--flag"),
            Some(dir.path().to_str().unwrap()),
            Some(("icons\\site.ico", 3)),
        );

        let res = copy_item_shortcut_to_desktop(&state, &folder.id, "App.lnk").unwrap();
        assert_eq!(res.desktop_name, "App.lnk");
        let scan = scan_lnk(&state.desktop_dir.join("App.lnk")).unwrap();
        assert_eq!(
            scan.meta.target_path.unwrap().to_lowercase(),
            target.to_string_lossy().to_lowercase()
        );
        assert_eq!(scan.meta.arguments.as_deref(), Some("--flag"));
        assert_eq!(scan.icon_index, 3);
        assert_eq!(
            scan.icon_location.to_lowercase(),
            icon_abs.to_string_lossy().to_lowercase(),
            "relative icon must be anchored to the source .lnk directory"
        );
        assert_eq!(
            scan.working_directory.to_lowercase(),
            dir.path().to_string_lossy().to_lowercase()
        );
        assert!(folder.path.join("App.lnk").is_file(), "original shortcut stays");
    }

    #[test]
    fn copy_url_rewrites_relative_iconfile_and_keeps_absolute_bytes() {
        let (dir, state) = temp_state();
        let _ = dir;
        let folder = folders::create_folder(&state).unwrap();
        let icon_abs = folder.path.join("icons").join("site.ico");
        write_text_file(&icon_abs, "ico");
        let url_path = folder.path.join("Site.url");
        write_text_file(
            &url_path,
            "[InternetShortcut]\r\nURL=https://example.com/x\r\nIconFile=icons\\site.ico\r\nIconIndex=0\r\n",
        );

        let res = copy_item_shortcut_to_desktop(&state, &folder.id, "Site.url").unwrap();
        assert_eq!(res.desktop_name, "Site.url");
        let text = std::fs::read_to_string(state.desktop_dir.join("Site.url")).unwrap();
        assert!(
            text.contains(&format!("IconFile={}", icon_abs.display())),
            "{text}"
        );
        assert!(text.contains("URL=https://example.com/x"));
        assert!(text.contains("IconIndex=0"));

        let content = format!(
            "[InternetShortcut]\r\nURL=https://example.com/y\r\nIconFile={}\r\n",
            icon_abs.display()
        );
        write_text_file(&folder.path.join("Abs.url"), &content);
        copy_item_shortcut_to_desktop(&state, &folder.id, "Abs.url").unwrap();
        assert_eq!(
            std::fs::read(state.desktop_dir.join("Abs.url")).unwrap(),
            content.as_bytes(),
            "absolute IconFile copies verbatim"
        );
    }

    #[test]
    fn copy_plain_exe_creates_lnk_with_icon_and_working_dir() {
        crate::core::test_support::ensure_com();
        let (_dir, state) = temp_state();
        let folder = folders::create_folder(&state).unwrap();
        let exe = folder.path.join("tool.exe");
        write_text_file(&exe, "MZ");

        let res = copy_item_shortcut_to_desktop(&state, &folder.id, "tool.exe").unwrap();
        assert_eq!(res.desktop_name, "tool.exe.lnk");
        let scan = scan_lnk(&state.desktop_dir.join("tool.exe.lnk")).unwrap();
        assert_eq!(
            scan.meta.target_path.unwrap().to_lowercase(),
            exe.to_string_lossy().to_lowercase()
        );
        assert_eq!(
            scan.working_directory.to_lowercase(),
            folder.path.to_string_lossy().to_lowercase()
        );
        assert_eq!(
            scan.icon_location.to_lowercase(),
            exe.to_string_lossy().to_lowercase()
        );
        assert_eq!(scan.icon_index, 0);
        assert!(exe.is_file(), "original exe stays in EasyFolder");
    }
}
