//! S-B spike harness (folder repositioning route B).
//! Run: cargo run --example spike_sb -- <command>
//!
//! Commands:
//!   read [filter]             Read desktop shell view info (view mode, icon size,
//!                             spacing, flags, per-item positions) — read-only.
//!   rects [filter]            Read desktop ListView item rects (read-only diagnostic).
//!   item <name>               Print a single desktop item's info.
//!   move <name> <x> <y>       S-B3: SelectAndPositionItems.

use std::ffi::c_void;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, IServiceProvider, CLSCTX_ALL,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Memory::{
    VirtualAllocEx, VirtualFreeEx, MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_VM_OPERATION, PROCESS_VM_READ, PROCESS_VM_WRITE,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IFolderView2, IEnumIDList, IShellBrowser, IShellItem, IShellView, IShellWindows,
    SHCreateItemFromIDList, SHGetKnownFolderPath, SHParseDisplayName, ShellWindows,
    FOLDERID_Desktop, FOLDERVIEWMODE, SID_STopLevelBrowser, SWC_DESKTOP, SWFO_NEEDDISPATCH,
    SVGIO_ALLVIEW, SVSI_POSITIONITEM,
};
use windows::Win32::Storage::FileSystem::{
    SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM, FILE_FLAGS_AND_ATTRIBUTES,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetWindowLongPtrW, GetWindowRect, SendMessageW, GWL_STYLE,
};

fn desktop_path() -> String {
    unsafe {
        let p = SHGetKnownFolderPath(
            &FOLDERID_Desktop,
            windows::Win32::UI::Shell::KNOWN_FOLDER_FLAG(0),
            None,
        )
        .expect("SHGetKnownFolderPath(FOLDERID_Desktop) failed");
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as *const c_void));
        s
    }
}

/// Finds the desktop shell view through IShellWindows -> IShellBrowser -> IShellView.
unsafe fn desktop_view() -> Result<(IFolderView2, IShellView, HWND)> {
    let shell_windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
    let v_loc = VARIANT::from(0i32); // CSIDL_DESKTOP = 0
    let v_root = VARIANT::default();
    let mut hwnd: i32 = 0;
    let disp = shell_windows.FindWindowSW(
        &v_loc,
        &v_root,
        SWC_DESKTOP,
        &mut hwnd,
        SWFO_NEEDDISPATCH,
    )?;
    let provider: IServiceProvider = disp.cast()?;
    let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
    let view = browser.QueryActiveShellView()?;
    let fv: IFolderView2 = view.cast()?;
    let view_hwnd = view.GetWindow()?;
    Ok((fv, view, view_hwnd))
}

/// Rust-owned copy of a PIDL; the original COM allocation is freed.
struct OwnedPidl(Vec<u8>);

impl OwnedPidl {
    unsafe fn take(ptr: *mut ITEMIDLIST) -> Option<Self> {
        if ptr.is_null() {
            return None;
        }
        let mut size = 0usize;
        let mut cur = ptr as *const u8;
        loop {
            let cb = u16::from_le_bytes([*cur, *cur.add(1)]) as usize;
            size += 2;
            if cb == 0 {
                break;
            }
            cur = cur.add(cb);
            size += cb - 2;
        }
        let bytes = std::slice::from_raw_parts(ptr as *const u8, size).to_vec();
        CoTaskMemFree(Some(ptr as *const c_void));
        Some(OwnedPidl(bytes))
    }
    fn as_ptr(&self) -> *const ITEMIDLIST {
        self.0.as_ptr() as *const ITEMIDLIST
    }
    fn bytes(&self) -> &[u8] {
        &self.0
    }
}

unsafe fn pidl_for_path(path: &str) -> Option<OwnedPidl> {
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    let h = windows::core::HSTRING::from(path);
    match SHParseDisplayName(
        &h,
        None,
        &mut pidl,
        0,
        Some(&mut 0u32),
    ) {
        Ok(()) => OwnedPidl::take(pidl),
        Err(e) => {
            println!("SHParseDisplayName({path:?}) failed: {e:?}");
            None
        }
    }
}

unsafe fn view_child_pidl_by_name(name: &str) -> Option<OwnedPidl> {
    let (fv, _view, _h) = desktop_view().ok()?;
    let folder: windows::Win32::UI::Shell::IShellFolder = fv.GetFolder().ok()?;
    let h = windows::core::HSTRING::from(name);
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    match folder.ParseDisplayName(
        HWND::default(),
        None,
        &h,
        None,
        &mut pidl,
        std::ptr::null_mut(),
    ) {
        Ok(()) => OwnedPidl::take(pidl),
        Err(e) => {
            println!("view folder ParseDisplayName({name:?}) failed: {e:?}");
            None
        }
    }
}

unsafe fn item_name(item: &IShellItem) -> String {
    item.GetDisplayName(windows::Win32::UI::Shell::SIGDN_NORMALDISPLAY)
        .map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s
        })
        .unwrap_or_else(|_| "<no-display-name>".into())
}

unsafe fn item_path(item: &IShellItem) -> String {
    item.GetDisplayName(windows::Win32::UI::Shell::SIGDN_FILESYSPATH)
        .map(|p| {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const c_void));
            s
        })
        .unwrap_or_else(|_| "<no-path>".into())
}

fn view_mode_name(mode: FOLDERVIEWMODE) -> &'static str {
    match mode.0 {
        1 => "ICON",
        2 => "SMALLICON",
        3 => "LIST",
        4 => "DETAILS",
        6 => "TILE",
        8 => "CONTENT",
        _ => "UNKNOWN",
    }
}

fn flags_string(flags: u32) -> String {
    let all: [(u32, &str); 16] = [
        (0x1, "AUTOARRANGE"),
        (0x2, "ABBREVIATEDNAMES"),
        (0x4, "SNAPTOGRID"),
        (0x8, "OWNERDATA"),
        (0x10, "BESTFITWINDOW"),
        (0x20, "DESKTOP"),
        (0x40, "SINGLESEL"),
        (0x100, "TRANSPARENT"),
        (0x200, "NOCLIENTEDGE"),
        (0x400, "NOSCROLL"),
        (0x800, "ALIGNLEFT"),
        (0x1000, "NOICONS"),
        (0x20000, "HIDEFILENAMES"),
        (0x200000, "FULLROWSELECT"),
        (0x400000, "NOFILTERS"),
        (0x40000000, "0x40000000"),
    ];
    let mut parts = Vec::new();
    for (bit, name) in all {
        if flags & bit != 0 {
            parts.push(name);
        }
    }
    if parts.is_empty() {
        "0".into()
    } else {
        parts.join("|")
    }
}

/// Locates the desktop SysListView32 (read-only diagnostic).
unsafe fn desktop_listview() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, FindWindowExW};
    struct State {
        found: Option<HWND>,
    }
    unsafe extern "system" fn enum_proc(
        hwnd: HWND,
        lparam: windows::Win32::Foundation::LPARAM,
    ) -> windows::core::BOOL {
        let state = &mut *(lparam.0 as *mut State);
        if state.found.is_some() {
            return windows::core::BOOL(0);
        }
        if let Ok(def) = FindWindowExW(Some(hwnd), None, windows::core::w!("SHELLDLL_DefView"), None) {
            if let Ok(lv) = FindWindowExW(Some(def), None, windows::core::w!("SysListView32"), None) {
                state.found = Some(lv);
                return windows::core::BOOL(0);
            }
        }
        windows::core::BOOL(1)
    }
    let mut state = State { found: None };
    let _ = EnumWindows(
        Some(enum_proc),
        windows::Win32::Foundation::LPARAM(&mut state as *mut State as isize),
    );
    state.found
}

/// Cross-process buffer inside explorer.exe's desktop ListView process.
struct Remote {
    process: HANDLE,
    base: *mut c_void,
}

impl Remote {
    unsafe fn new(hwnd: HWND, size: usize) -> Option<Self> {
        use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return None;
        }
        let process = OpenProcess(
            PROCESS_VM_OPERATION | PROCESS_VM_READ | PROCESS_VM_WRITE,
            false,
            pid,
        )
        .ok()?;
        let base = VirtualAllocEx(
            process,
            None,
            size.max(0x1000),
            MEM_COMMIT | MEM_RESERVE,
            PAGE_READWRITE,
        );
        if base.is_null() {
            let _ = CloseHandle(process);
            return None;
        }
        Some(Remote { process, base })
    }
    unsafe fn write(&self, bytes: &[u8]) -> bool {
        use windows::Win32::System::Diagnostics::Debug::WriteProcessMemory;
        WriteProcessMemory(
            self.process,
            self.base as *const c_void,
            bytes.as_ptr() as *const c_void,
            bytes.len(),
            None,
        )
        .is_ok()
    }
    unsafe fn read(&self, len: usize) -> Option<Vec<u8>> {
        self.read_at(0, len)
    }
    unsafe fn read_at(&self, offset: usize, len: usize) -> Option<Vec<u8>> {
        use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
        let mut buf = vec![0u8; len];
        ReadProcessMemory(
            self.process,
            (self.base as usize + offset) as *const c_void,
            buf.as_mut_ptr() as *mut c_void,
            len,
            None,
        )
        .ok()?;
        Some(buf)
    }
    fn addr(&self) -> isize {
        self.base as isize
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        unsafe {
            let _ = VirtualFreeEx(self.process, self.base, 0, MEM_RELEASE);
            let _ = CloseHandle(self.process);
        }
    }
}

fn window_rect(hwnd: HWND) -> String {
    unsafe {
        let mut r = RECT::default();
        let _ = GetWindowRect(hwnd, &mut r);
        format!(
            "({},{})-({},{}) {}x{}",
            r.left,
            r.top,
            r.right,
            r.bottom,
            r.right - r.left,
            r.bottom - r.top
        )
    }
}

unsafe fn cmd_read(filter: Option<&str>) {
    let (fv, _view, view_hwnd) = match desktop_view() {
        Ok(v) => v,
        Err(e) => {
            println!("desktop_view FAILED: {e:?}");
            return;
        }
    };
    println!("desktop path: {}", desktop_path());
    println!("shell view hwnd: {:x} rect={}", view_hwnd.0 as isize, window_rect(view_hwnd));
    match fv.GetCurrentViewMode() {
        Ok(m) => println!(
            "GetCurrentViewMode: {} ({})",
            m,
            view_mode_name(FOLDERVIEWMODE(m as i32))
        ),
        Err(e) => println!("GetCurrentViewMode FAILED: {e:?}"),
    }
    let mut mode = FOLDERVIEWMODE::default();
    let mut icon_size = -1i32;
    match fv.GetViewModeAndIconSize(&mut mode, &mut icon_size) {
        Ok(()) => println!(
            "GetViewModeAndIconSize: mode={} ({}) imageSize={icon_size}",
            mode.0,
            view_mode_name(mode)
        ),
        Err(e) => println!("GetViewModeAndIconSize FAILED: {e:?}"),
    }
    match fv.GetCurrentFolderFlags() {
        Ok(fl) => println!("GetCurrentFolderFlags: 0x{fl:08x} [{}]", flags_string(fl)),
        Err(e) => println!("GetCurrentFolderFlags FAILED: {e:?}"),
    }
    match fv.GetSpacing(&mut POINT::default()) {
        Ok(()) => {
            let mut sp = POINT::default();
            let _ = fv.GetSpacing(&mut sp);
            println!("GetSpacing: ({}, {})", sp.x, sp.y);
        }
        Err(e) => println!("GetSpacing FAILED: {e:?}"),
    }
    match fv.GetDefaultSpacing() {
        Ok(sp) => println!("GetDefaultSpacing: ({}, {})", sp.x, sp.y),
        Err(e) => println!("GetDefaultSpacing FAILED: {e:?}"),
    }
    match fv.GetSortColumnCount() {
        Ok(0) => println!("GetSortColumnCount: 0 (not sorted)"),
        Ok(n) => {
            let mut cols = vec![windows::Win32::UI::Shell::SORTCOLUMN::default(); n as usize];
            match fv.GetSortColumns(&mut cols) {
                Ok(()) => {
                    for (i, c) in cols.iter().enumerate() {
                        println!(
                            "sort column[{i}]: key={:?} direction={:?}",
                            c.propkey, c.direction
                        );
                    }
                }
                Err(e) => println!("GetSortColumns FAILED: {e:?}"),
            }
        }
        Err(e) => println!("GetSortColumnCount FAILED: {e:?}"),
    }
    let count = fv.ItemCount(SVGIO_ALLVIEW).unwrap_or(-1);
    println!("ItemCount(ALLVIEW): {count}");
    let en: IEnumIDList = fv.Items(SVGIO_ALLVIEW).expect("Items");
    let mut total = 0usize;
    loop {
        let mut arr: [*mut ITEMIDLIST; 1] = [std::ptr::null_mut()];
        let mut fetched: u32 = 0;
        let hr = en.Next(&mut arr[..], Some(&mut fetched));
        if hr.is_err() || fetched == 0 || arr[0].is_null() {
            if !arr[0].is_null() {
                CoTaskMemFree(Some(arr[0] as *const c_void));
            }
            break;
        }
        let pidl = arr[0];
        let item_res: std::result::Result<IShellItem, _> = SHCreateItemFromIDList(pidl);
        let (name, path) = match &item_res {
            Ok(it) => (item_name(it), item_path(it)),
            Err(_) => ("<err>".into(), "<err>".into()),
        };
        let pos = fv.GetItemPosition(pidl);
        let want = match filter {
            Some(f) => {
                name.to_lowercase().contains(&f.to_lowercase())
                    || path.to_lowercase().contains(&f.to_lowercase())
            }
            None => true,
        };
        if want {
            match pos {
                Ok(p) => println!(
                    "[{total:3}] {name:40} pos=({:5},{:5}) path={path}",
                    p.x, p.y
                ),
                Err(e) => println!("[{total:3}] {name:40} pos=ERR({e:?}) path={path}"),
            }
        }
        CoTaskMemFree(Some(pidl as *const c_void));
        total += 1;
        if total > 1000 {
            break;
        }
    }
    println!("enumerated {total} view items");
}

unsafe fn cmd_rects(filter: Option<&str>) {
    let lv = match desktop_listview() {
        Some(h) => h,
        None => {
            println!("SysListView32 not found");
            return;
        }
    };
    println!(
        "SysListView32 hwnd={:x} rect={} style=0x{:x}",
        lv.0 as isize,
        window_rect(lv),
        GetWindowLongPtrW(lv, GWL_STYLE) as u32
    );
    let count = SendMessageW(
        lv,
        windows::Win32::UI::Controls::LVM_GETITEMCOUNT,
        Some(WPARAM(0)),
        None,
    );
    println!("LVM_GETITEMCOUNT: {}", count.0);

    let rc = Remote::new(lv, 0x4000).expect("remote alloc");
    for i in 0..count.0 {
        let mut text = String::new();
        {
            let mut lvitem = windows::Win32::UI::Controls::LVITEMW::default();
            lvitem.iItem = i as i32;
            lvitem.iSubItem = 0;
            lvitem.pszText = windows::core::PWSTR((rc.base as usize + 0x200) as *mut u16);
            lvitem.cchTextMax = 260;
            let bytes = std::slice::from_raw_parts(
                &lvitem as *const _ as *const u8,
                std::mem::size_of::<windows::Win32::UI::Controls::LVITEMW>(),
            );
            if rc.write(bytes) {
                let len = SendMessageW(
                    lv,
                    windows::Win32::UI::Controls::LVM_GETITEMTEXTW,
                    Some(WPARAM(i as usize)),
                    Some(windows::Win32::Foundation::LPARAM(rc.addr())),
                )
                .0;
                if len > 0 {
                    if let Some(buf) = rc.read_at(0x200, 520) {
                        let wide: Vec<u16> = buf
                            .chunks_exact(2)
                            .map(|c| u16::from_le_bytes([c[0], c[1]]))
                            .take(len as usize)
                            .collect();
                        text = String::from_utf16_lossy(&wide);
                    }
                }
            }
        }
        if let Some(f) = filter {
            if !text.to_lowercase().contains(&f.to_lowercase()) {
                continue;
            }
        }
        let mut rects = [RECT::default(); 3];
        let mut rect_ok = [false; 3];
        for code in 0..3usize {
            let r = RECT {
                left: code as i32,
                top: 0,
                right: 0,
                bottom: 0,
            }; // LVIR_* passed in .left
            let bytes = std::slice::from_raw_parts(&r as *const _ as *const u8, std::mem::size_of::<RECT>());
            if rc.write(bytes) {
                let ok = SendMessageW(
                    lv,
                    windows::Win32::UI::Controls::LVM_GETITEMRECT,
                    Some(WPARAM(i as usize)),
                    Some(windows::Win32::Foundation::LPARAM(rc.addr())),
                );
                if ok.0 != 0 {
                    if let Some(buf) = rc.read(std::mem::size_of::<RECT>()) {
                        rects[code] = std::ptr::read_unaligned(buf.as_ptr() as *const RECT);
                        rect_ok[code] = true;
                    }
                }
            }
        }
        rc.write(&[0u8; 8]);
        let okpos = SendMessageW(
            lv,
            windows::Win32::UI::Controls::LVM_GETITEMPOSITION,
            Some(WPARAM(i as usize)),
            Some(windows::Win32::Foundation::LPARAM(rc.addr())),
        );
        let pos = if okpos.0 != 0 {
            rc.read(8).map(|b| {
                (
                    i32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                    i32::from_le_bytes([b[4], b[5], b[6], b[7]]),
                )
            })
        } else {
            None
        };
        let fmt = |ok: bool, r: RECT| {
            if ok {
                format!(
                    "({},{})-({},{}) {}x{}",
                    r.left,
                    r.top,
                    r.right,
                    r.bottom,
                    r.right - r.left,
                    r.bottom - r.top
                )
            } else {
                "<err>".into()
            }
        };
        println!(
            "[{i:3}] {text:36} lvpos={:?} bounds={} icon={} label={}",
            pos,
            fmt(rect_ok[0], rects[0]),
            fmt(rect_ok[1], rects[1]),
            fmt(rect_ok[2], rects[2])
        );
    }
}

unsafe fn find_item_pidl_and_index(name: &str) -> Option<(usize, OwnedPidl, String)> {
    let (fv, _view, _hwnd) = desktop_view().ok()?;
    let en: IEnumIDList = fv.Items(SVGIO_ALLVIEW).ok()?;
    let mut idx = 0usize;
    loop {
        let mut arr: [*mut ITEMIDLIST; 1] = [std::ptr::null_mut()];
        let mut fetched: u32 = 0;
        let hr = en.Next(&mut arr[..], Some(&mut fetched));
        if hr.is_err() || fetched == 0 || arr[0].is_null() {
            if !arr[0].is_null() {
                CoTaskMemFree(Some(arr[0] as *const c_void));
            }
            break;
        }
        let pidl_for_name = arr[0];
        let item_for_name: Option<IShellItem> = SHCreateItemFromIDList(pidl_for_name).ok();
        let owned = OwnedPidl::take(arr[0]);
        if let (Some(it), Some(owned)) = (item_for_name, owned) {
            let nm = item_name(&it);
            let path = item_path(&it);
            if nm.eq_ignore_ascii_case(name)
                || path.to_lowercase().ends_with(&format!("\\{}", name.to_lowercase()))
            {
                return Some((idx, owned, nm));
            }
        }
        idx += 1;
        if idx > 1000 {
            break;
        }
    }
    None
}

unsafe fn cmd_item(name: &str) {
    let (fv, _view, _hwnd) = desktop_view().expect("desktop view");
    match find_item_pidl_and_index(name) {
        Some((idx, pidl, nm)) => {
            let pos = fv.GetItemPosition(pidl.as_ptr());
            println!(
                "found item idx={idx} name={nm:?} pos={:?}",
                pos.map(|p| (p.x, p.y))
            );
        }
        None => println!("item {name:?} not found in desktop view"),
    }
}

unsafe fn cmd_move(name: &str, x: i32, y: i32) {
    let (fv, _view, _hwnd) = desktop_view().expect("desktop view");
    let Some((idx, pidl, nm)) = find_item_pidl_and_index(name) else {
        println!("item {name:?} not found");
        return;
    };
    let before = fv.GetItemPosition(pidl.as_ptr()).map(|p| (p.x, p.y));
    println!("before: idx={idx} name={nm:?} pos={before:?}");
    let pt = POINT { x, y };
    let ptrs: [*const ITEMIDLIST; 1] = [pidl.as_ptr()];
    let r = fv.SelectAndPositionItems(1, ptrs.as_ptr(), Some(&pt), SVSI_POSITIONITEM.0 as u32);
    println!("SelectAndPositionItems({x},{y}) -> {r:?}");
    std::thread::sleep(std::time::Duration::from_millis(400));
    let after = fv.GetItemPosition(pidl.as_ptr()).map(|p| (p.x, p.y));
    println!("after: pos={after:?}");
}


const TEST_FOLDER: &str = "EasyFolder-Spike-Test";

unsafe fn set_attr_str(path: &std::path::Path, flags: FILE_FLAGS_AND_ATTRIBUTES) {
    let h = windows::core::HSTRING::from(path.to_string_lossy().as_ref());
    let _ = SetFileAttributesW(&h, flags);
}

unsafe fn cmd_create_test(name: &str) {
    let mut dir = std::path::PathBuf::from(desktop_path());
    dir.push(name);
    if dir.exists() {
        println!("test folder already exists: {}", dir.display());
    } else {
        std::fs::create_dir_all(&dir).unwrap();
        let meta_dir = dir.join(".easyfolder");
        std::fs::create_dir_all(&meta_dir).unwrap();
        let id = uuid::Uuid::new_v4().to_string();
        let meta = format!(
            "{{\n  \"schemaVersion\": 1,\n  \"id\": \"{id}\",\n  \"createdAt\": \"2026-12-23T00:00:00Z\",\n  \"updatedAt\": \"2026-12-23T00:00:00Z\",\n  \"popup\": {{ \"width\": 400, \"height\": 340 }}\n}}\n"
        );
        std::fs::write(meta_dir.join("meta.json"), meta).unwrap();
        set_attr_str(&meta_dir, FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM);
        println!("created test folder: {} id={id}", dir.display());
    }
    std::thread::sleep(std::time::Duration::from_millis(700));
    println!("desktop files: {:?}", std::fs::read_dir(&dir).map(|it| it.flatten().map(|e| e.file_name()).collect::<Vec<_>>()));
    println!("dir attrs: 0x{:x}", std::fs::metadata(&dir).map(|m| { use std::os::windows::fs::MetadataExt; m.file_attributes() }).unwrap_or(0));
    let meta_dir = dir.join(".easyfolder");
    println!(".easyfolder attrs: 0x{:x}", std::fs::metadata(&meta_dir).map(|m| { use std::os::windows::fs::MetadataExt; m.file_attributes() }).unwrap_or(0));
    let lv = desktop_listview();
    if let Some(lv) = lv {
        let c = SendMessageW(lv, windows::Win32::UI::Controls::LVM_GETITEMCOUNT, Some(WPARAM(0)), None);
        println!("LVM_GETITEMCOUNT after create: {}", c.0);
    }
    match find_item_pidl_and_index(name) {
        Some((idx, pidl, nm)) => {
            let (fv, _v, _h) = desktop_view().unwrap();
            let pos = fv.GetItemPosition(pidl.as_ptr()).map(|p| (p.x, p.y));
            println!("test item visible in view: idx={idx} name={nm:?} pos={pos:?}");
        }
        None => println!("test item NOT found in view"),
    }
}

unsafe fn cmd_delete_test(name: &str) {
    let mut dir = std::path::PathBuf::from(desktop_path());
    dir.push(name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir).unwrap();
        println!("deleted test folder: {}", dir.display());
    } else {
        println!("test folder not found: {}", dir.display());
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    match find_item_pidl_and_index(name) {
        Some(_) => println!("still present in view after delete"),
        None => println!("removed from view"),
    }
}

unsafe fn cmd_iconsize(size: i32) {
    let (fv, _v, _h) = desktop_view().expect("desktop view");
    let before = fv.GetViewModeAndIconSize(&mut FOLDERVIEWMODE::default(), &mut -1i32);
    let mut m = FOLDERVIEWMODE::default();
    let mut s = -1i32;
    let _ = fv.GetViewModeAndIconSize(&mut m, &mut s);
    println!("before: mode={} size={} (result={before:?})", m.0, s);
    let r = fv.SetViewModeAndIconSize(windows::Win32::UI::Shell::FVM_ICON, size);
    println!("SetViewModeAndIconSize(ICON, {size}) -> {r:?}");
    std::thread::sleep(std::time::Duration::from_millis(700));
    let mut m2 = FOLDERVIEWMODE::default();
    let mut s2 = -1i32;
    let _ = fv.GetViewModeAndIconSize(&mut m2, &mut s2);
    let mut sp = POINT::default();
    let _ = fv.GetSpacing(&mut sp);
    println!("after: mode={} size={} spacing=({}, {})", m2.0, s2, sp.x, sp.y);
    // read first 3 items positions and bounds through listview
    let lv = desktop_listview();
    if let Some(lv) = lv {
        let rc = Remote::new(lv, 0x4000).expect("remote");
        for i in 0..3usize {
            let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
            let bytes = std::slice::from_raw_parts(&r as *const _ as *const u8, std::mem::size_of::<RECT>());
            rc.write(bytes);
            let _ = SendMessageW(lv, windows::Win32::UI::Controls::LVM_GETITEMRECT, Some(WPARAM(i)), Some(windows::Win32::Foundation::LPARAM(rc.addr())));
            if let Some(buf) = rc.read(std::mem::size_of::<RECT>()) {
                r = std::ptr::read_unaligned(buf.as_ptr() as *const RECT);
                println!("  lv[{i}] bounds=({},{})-({},{}) {}x{}", r.left, r.top, r.right, r.bottom, r.right-r.left, r.bottom-r.top);
            }
        }
    }
}


unsafe fn cmd_viewop(op: &str, name: &str) {
    let (fv, view, _h) = desktop_view().expect("desktop view");
    match op {
        "save" => {
            let r = view.SaveViewState();
            println!("SaveViewState -> {r:?}");
        }
        "refresh" => {
            let r = view.Refresh();
            println!("Refresh -> {r:?}");
        }
        other => println!("unknown view op {other}"),
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    if let Some((_idx, pidl, nm)) = find_item_pidl_and_index(name) {
        let pos = fv.GetItemPosition(pidl.as_ptr()).map(|p| (p.x, p.y));
        println!("item {nm:?} pos after {op}: {pos:?}");
    } else {
        println!("item {name:?} not found after {op}");
    }
    if let Some((_idx, pidl, nm)) = find_item_pidl_and_index(name) {
        let _ = nm;
        let _ = pidl;
    }
}


unsafe fn test_folder_status(name: &str, label: &str) {
    let (fv, _v, _h) = desktop_view().expect("desktop view");
    let count = fv.ItemCount(SVGIO_ALLVIEW).unwrap_or(-1);
    let lvcount = desktop_listview().map(|lv| {
        SendMessageW(lv, windows::Win32::UI::Controls::LVM_GETITEMCOUNT, Some(WPARAM(0)), None).0
    });
    let found = find_item_pidl_and_index(name);
    println!(
        "[{label}] ItemCount={count} lvCount={lvcount:?} in_view={} pos={:?}",
        found.is_some(),
        found.as_ref().map(|(_, p, _)| {
            let (fv, _, _) = desktop_view().unwrap();
            fv.GetItemPosition(p.as_ptr()).map(|pt| (pt.x, pt.y)).ok()
        }).flatten()
    );
}

unsafe fn cmd_attr(name: &str, flags: u32) {
    let mut path = std::path::PathBuf::from(desktop_path());
    path.push(name);
    if !path.exists() {
        println!("not found: {}", path.display());
        return;
    }
    let r = SetFileAttributesW(
        &windows::core::HSTRING::from(path.to_string_lossy().as_ref()),
        FILE_FLAGS_AND_ATTRIBUTES(flags),
    );
    println!("SetFileAttributesW(0x{flags:x}) -> {r:?}");
    // Force shell to notice the attribute change.
    let wpath = windows::core::HSTRING::from(path.to_string_lossy().as_ref());
    windows::Win32::UI::Shell::SHChangeNotify(
        windows::Win32::UI::Shell::SHCNE_UPDATEITEM,
        windows::Win32::UI::Shell::SHCNF_PATHW,
        Some(wpath.as_ptr() as *const c_void),
        None,
    );
    std::thread::sleep(std::time::Duration::from_millis(1200));
    test_folder_status(name, &format!("attr=0x{flags:x}"));
    use std::os::windows::fs::MetadataExt;
    println!("  fs attrs now: 0x{:x}", std::fs::metadata(&path).map(|m| m.file_attributes()).unwrap_or(0));
}

unsafe fn cmd_sfvm(name: &str, op: &str) {
    let (fv, view, view_hwnd) = desktop_view().expect("desktop view");
    let mut path_buf = std::path::PathBuf::from(desktop_path());
    path_buf.push(name);
    let pidl = match find_item_pidl_and_index(name) {
        Some((_idx, p, _nm)) => p,
        None => match view_child_pidl_by_name(name) {
            Some(p) => {
                println!("pidl via view folder ParseDisplayName len={}", p.bytes().len());
                p
            }
            None => match pidl_for_path(&path_buf.to_string_lossy()) {
                Some(p) => p,
                None => {
                    println!("item {name:?} not found");
                    return;
                }
            },
        },
    };
    let bytes = pidl.bytes().to_vec();
    println!("pidl len={} op={op} view_hwnd={:x}", bytes.len(), view_hwnd.0 as isize);
    // Put the pidl in explorer.exe's address space.
    let rc = Remote::new(view_hwnd, bytes.len() + 64).expect("remote alloc");
    if !rc.write(&bytes) {
        println!("remote write failed");
        return;
    }
    let msg = match op {
        "remove" => windows::Win32::UI::Shell::SFVM_REMOVEOBJECT,
        "add" | "addpath" => windows::Win32::UI::Shell::SFVM_ADDOBJECT,
        other => {
            println!("unknown op {other}");
            return;
        }
    };
    let r = windows::Win32::UI::Shell::SHShellFolderView_Message(
        view_hwnd,
        msg,
        windows::Win32::Foundation::LPARAM(rc.addr()),
    );
    println!("SHShellFolderView_Message(msg={msg}, remote pidl) -> {}", r.0);
    std::thread::sleep(std::time::Duration::from_millis(800));
    test_folder_status(name, op);
    let _ = view;
    let _ = fv;
}

unsafe fn cmd_qi_shellfolderview() {
    let (_fv, view, _h) = desktop_view().expect("desktop view");
    let r: Result<windows::Win32::UI::Shell::IShellFolderView> = view.cast();
    match r {
        Ok(_) => println!("QI IShellFolderView: OK"),
        Err(e) => println!("QI IShellFolderView: FAIL {e:?}"),
    }
    let r2: Result<windows::Win32::UI::Shell::IShellFolderViewDual> = view.cast();
    match r2 {
        Ok(_) => println!("QI IShellFolderViewDual: OK"),
        Err(e) => println!("QI IShellFolderViewDual: FAIL {e:?}"),
    }
}


unsafe fn cmd_notify(kind: &str, name: &str) {
    use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNE_UPDATEDIR, SHCNE_UPDATEITEM, SHCNF_FLUSH, SHCNF_PATHW};
    match kind {
        "updatedir" => {
            let h = windows::core::HSTRING::from(desktop_path());
            windows::Win32::UI::Shell::SHChangeNotify(
                SHCNE_UPDATEDIR,
                windows::Win32::UI::Shell::SHCNF_FLAGS(SHCNF_PATHW.0 | SHCNF_FLUSH.0),
                Some(h.as_ptr() as *const c_void),
                None,
            );
        }
        "updateitem" => {
            let mut path = std::path::PathBuf::from(desktop_path());
            path.push(name);
            let h = windows::core::HSTRING::from(path.to_string_lossy().as_ref());
            windows::Win32::UI::Shell::SHChangeNotify(
                SHCNE_UPDATEITEM,
                windows::Win32::UI::Shell::SHCNF_FLAGS(SHCNF_PATHW.0 | SHCNF_FLUSH.0),
                Some(h.as_ptr() as *const c_void),
                None,
            );
        }
        "assoc" => {
            windows::Win32::UI::Shell::SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_FLUSH, None, None);
        }
        other => { println!("unknown notify kind {other}"); return; }
    }
    std::thread::sleep(std::time::Duration::from_millis(900));
    test_folder_status(name, kind);
}


// ---------------- S-B4: desktop directory watcher ----------------

unsafe fn cmd_watchtest() {
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_NOTIFY_CHANGE_ATTRIBUTES,
        FILE_NOTIFY_CHANGE_DIR_NAME, FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_SIZE,
        FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    let desktop = desktop_path();
    let h = CreateFileW(
        &windows::core::HSTRING::from(desktop.as_str()),
        0x1, // FILE_LIST_DIRECTORY
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        None,
        OPEN_EXISTING,
        FILE_FLAGS_AND_ATTRIBUTES(FILE_FLAG_BACKUP_SEMANTICS.0),
        None,
    );
    let h = match h {
        Ok(h) => h,
        Err(e) => {
            println!("CreateFileW(desktop) failed: {e:?}");
            return;
        }
    };
    let probe = std::path::PathBuf::from(&desktop).join("ef-watch-probe.txt");
    let probe2 = std::path::PathBuf::from(&desktop).join("ef-watch-probe2.txt");
    let _ = std::fs::remove_file(&probe);
    let _ = std::fs::remove_file(&probe2);
    let probe_thread = probe.clone();
    let probe2_thread = probe2.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(350));
        let _ = std::fs::write(&probe_thread, "x");
        std::thread::sleep(std::time::Duration::from_millis(300));
        let _ = std::fs::rename(&probe_thread, &probe2_thread);
        std::thread::sleep(std::time::Duration::from_millis(300));
        let _ = std::fs::remove_file(&probe2_thread);
    });
    let mut buf = vec![0u8; 8192];
    let mut total = 0usize;
    let start = std::time::Instant::now();
    while total < 5 && start.elapsed() < std::time::Duration::from_secs(4) {
        let mut returned = 0u32;
        let r = ReadDirectoryChangesW(
            h,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as u32,
            false,
            FILE_NOTIFY_CHANGE_FILE_NAME
                | FILE_NOTIFY_CHANGE_DIR_NAME
                | FILE_NOTIFY_CHANGE_ATTRIBUTES
                | FILE_NOTIFY_CHANGE_SIZE,
            Some(&mut returned),
            None,
            None,
        );
        if let Err(e) = r {
            println!("ReadDirectoryChangesW failed: {e:?}");
            break;
        }
        if returned == 0 {
            println!("  (buffer overflow, 0 bytes)");
            continue;
        }
        let mut off = 0usize;
        loop {
            let info = std::ptr::read_unaligned(
                buf.as_ptr().add(off) as *const windows::Win32::Storage::FileSystem::FILE_NOTIFY_INFORMATION,
            );
            let name_len = info.FileNameLength as usize / 2;
            let name_ptr = buf
                .as_ptr()
                .add(off + std::mem::offset_of!(windows::Win32::Storage::FileSystem::FILE_NOTIFY_INFORMATION, FileName))
                as *const u16;
            let name_slice = std::slice::from_raw_parts(name_ptr, name_len);
            let name = String::from_utf16_lossy(name_slice);
            println!("  event action={} name={name:?}", info.Action.0);
            total += 1;
            if info.NextEntryOffset == 0 {
                break;
            }
            off += info.NextEntryOffset as usize;
        }
    }
    let _ = CloseHandle(h);
    let _ = std::fs::remove_file(&probe);
    let _ = std::fs::remove_file(&probe2);
    println!("watchtest done, events={total}");
}

// ---------------- S-B5: shortcut creation / parsing ----------------

unsafe fn create_lnk(
    path: &std::path::Path,
    target: &str,
    args: Option<&str>,
    workdir: Option<&str>,
) -> bool {
    use windows::Win32::System::Com::{IPersistFile, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let link: IShellLinkW = match CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) {
        Ok(l) => l,
        Err(e) => {
            println!("  CoCreateInstance(ShellLink) failed: {e:?}");
            return false;
        }
    };
    let _ = link.SetPath(&windows::core::HSTRING::from(target));
    if let Some(a) = args {
        let _ = link.SetArguments(&windows::core::HSTRING::from(a));
    }
    if let Some(w) = workdir {
        let _ = link.SetWorkingDirectory(&windows::core::HSTRING::from(w));
    }
    let persist: IPersistFile = match link.cast() {
        Ok(p) => p,
        Err(e) => {
            println!("  cast IPersistFile failed: {e:?}");
            return false;
        }
    };
    match persist.Save(
        &windows::core::HSTRING::from(path.to_string_lossy().as_ref()),
        true,
    ) {
        Ok(()) => true,
        Err(e) => {
            println!("  Save failed: {e:?}");
            false
        }
    }
}

unsafe fn cmd_shortcut() {
    use easyfolder_lib::core::references::{parse_url_target, scan_lnk};
    let base = std::env::temp_dir().join(format!("ef-spike-sb-shortcut-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let ef = base.join("EasyFolder-Test");
    let target_dir = base.join("Target Folder");
    std::fs::create_dir_all(&ef).unwrap();
    std::fs::create_dir_all(&target_dir).unwrap();

    let folder_lnk = ef.join("Target Folder.lnk");
    let ok = create_lnk(&folder_lnk, &target_dir.to_string_lossy(), None, None);
    println!("[1] create folder .lnk: {ok}");
    if let Some(meta) = scan_lnk(&folder_lnk) {
        println!(
            "    scan_lnk target={:?} args={:?} resolved={} wd={:?}",
            meta.meta.target_path, meta.meta.arguments, meta.meta.resolved, meta.working_directory
        );
        println!(
            "    target is folder: {}",
            std::path::Path::new(meta.meta.target_path.as_deref().unwrap_or("")).is_dir()
        );
        println!(
            "    is_easyfolder target (nested check): {}",
            target_dir.join(".easyfolder").is_dir()
        );
    }

    let marker = base.join("marker.vbs");
    std::fs::write(
        &marker,
        "Set fso = CreateObject(\"Scripting.FileSystemObject\")\r\nDim f\r\nSet f = fso.CreateTextFile(\"marker.txt\", True)\r\nf.WriteLine \"ok\"\r\nf.Close\r\n",
    )
    .unwrap();
    let outer_lnk = base.join("Outer App.lnk");
    let args = format!("\"{}\"", marker.display());
    let ok = create_lnk(
        &outer_lnk,
        r"C:\Windows\System32\wscript.exe",
        Some(&args),
        Some(&base.to_string_lossy()),
    );
    println!("[2] create outer .lnk with args/workdir: {ok}");
    let copied = ef.join("Outer App.lnk");
    std::fs::copy(&outer_lnk, &copied).unwrap();
    if let Some(meta) = scan_lnk(&copied) {
        println!(
            "    copied .lnk target={:?} args_match={} wd={:?}",
            meta.meta.target_path,
            meta.meta.arguments.as_deref() == Some(args.as_str()),
            meta.working_directory
        );
    }

    let outer_url = base.join("Site.url");
    std::fs::write(
        &outer_url,
        "[InternetShortcut]\r\nURL=https://example.com/path?q=1\r\n",
    )
    .unwrap();
    let url_copy = ef.join("Site.url");
    std::fs::copy(&outer_url, &url_copy).unwrap();
    println!("[3] copied .url target={:?}", parse_url_target(&url_copy));

    let conflict = ef.join("Outer App (2).lnk");
    std::fs::copy(&outer_lnk, &conflict).unwrap();
    println!(
        "[4] conflict copy exists={} names={:?}",
        conflict.exists(),
        std::fs::read_dir(&ef)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
    );

    std::fs::create_dir_all(target_dir.join(".easyfolder")).unwrap();
    std::fs::write(target_dir.join(".easyfolder").join("meta.json"), "{}").unwrap();
    println!(
        "[5] nested EasyFolder marker detected: {}",
        target_dir.join(".easyfolder").join("meta.json").exists()
    );

    let marker_txt = base.join("marker.txt");
    let _ = std::fs::remove_file(&marker_txt);
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let mut sei = SHELLEXECUTEINFOW::default();
    sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
    sei.fMask = SEE_MASK_NOCLOSEPROCESS;
    let hfile = windows::core::HSTRING::from(copied.to_string_lossy().as_ref());
    sei.lpFile = windows::core::PCWSTR(hfile.as_ptr());
    sei.nShow = SW_SHOWNORMAL.0;
    let launched = ShellExecuteExW(&mut sei).is_ok();
    println!("[6] ShellExecuteExW on copied .lnk: {launched}");
    let mut waited = 0;
    while waited < 3000 && !marker_txt.exists() {
        std::thread::sleep(std::time::Duration::from_millis(100));
        waited += 100;
    }
    println!("    marker.txt created={} (waited {waited}ms)", marker_txt.exists());
    if !sei.hProcess.is_invalid() {
        let _ = CloseHandle(sei.hProcess);
    }

    let _ = std::fs::remove_dir_all(&base);
}

// ---------------- S-B6: icon render / metrics ----------------

unsafe fn cmd_render() {
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
        BI_RGB, DIB_RGB_COLORS, HDC, HGDIOBJ,
    };
    use windows::Win32::UI::Controls::IImageList;
    use windows::Win32::UI::Shell::{
        SHCreateItemFromParsingName, SHGetImageList, IShellItemImageFactory, SIIGBF_BIGGERSIZEOK,
        SIIGBF_ICONONLY, SHIL_EXTRALARGE, SHIL_JUMBO, SHIL_LARGE, SHIL_SMALL, SHIL_SYSSMALL,
    };
    let mut test_dir = std::path::PathBuf::from(desktop_path());
    test_dir.push(TEST_FOLDER);

    println!("[image lists]");
    for (name, idx) in [
        ("SMALL", SHIL_SMALL),
        ("LARGE", SHIL_LARGE),
        ("EXTRALARGE", SHIL_EXTRALARGE),
        ("JUMBO", SHIL_JUMBO),
        ("SYSSMALL", SHIL_SYSSMALL),
    ] {
        match SHGetImageList::<IImageList>(idx as i32) {
            Ok(list) => {
                let mut cx = 0i32;
                let mut cy = 0i32;
                match list.GetIconSize(&mut cx, &mut cy) {
                    Ok(()) => println!("  SHIL_{name}: {cx}x{cy}"),
                    Err(e) => println!("  SHIL_{name}: GetIconSize err {e:?}"),
                }
            }
            Err(e) => println!("  SHIL_{name}: SHGetImageList err {e:?}"),
        }
    }

    println!("[IShellItemImageFactory folder icon]");
    let factory: std::result::Result<IShellItemImageFactory, _> = SHCreateItemFromParsingName(
        &windows::core::HSTRING::from(test_dir.to_string_lossy().as_ref()),
        None::<&windows::Win32::System::Com::IBindCtx>,
    );
    match factory {
        Err(e) => println!("  SHCreateItemFromParsingName failed: {e:?}"),
        Ok(f) => {
            for req in [32i32, 33, 48, 64, 66, 96, 128, 256] {
                match f.GetImage(
                    windows::Win32::Foundation::SIZE { cx: req, cy: req },
                    SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK,
                ) {
                    Ok(hbmp) => {
                        let mut bmp = BITMAP::default();
                        let got = GetObjectW(
                            HGDIOBJ(hbmp.0),
                            std::mem::size_of::<BITMAP>() as i32,
                            Some(&mut bmp as *mut BITMAP as *mut c_void),
                        );
                        let (w, h) = (bmp.bmWidth, bmp.bmHeight);
                        let hdc: HDC = GetDC(None);
                        let mut bmi = BITMAPINFO::default();
                        bmi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
                        bmi.bmiHeader.biWidth = w;
                        bmi.bmiHeader.biHeight = -h;
                        bmi.bmiHeader.biPlanes = 1;
                        bmi.bmiHeader.biBitCount = 32;
                        bmi.bmiHeader.biCompression = BI_RGB.0;
                        let mut pixels = vec![0u8; (w.max(0) as usize) * (h.max(0) as usize) * 4];
                        let lines = GetDIBits(
                            hdc,
                            hbmp,
                            0,
                            h as u32,
                            Some(pixels.as_mut_ptr() as *mut c_void),
                            &mut bmi,
                            DIB_RGB_COLORS,
                        );
                        ReleaseDC(None, hdc);
                        let (mut opaque, mut minx, mut miny, mut maxx, mut maxy) =
                            (0usize, w, h, -1, -1);
                        if lines > 0 {
                            for y in 0..h {
                                for x in 0..w {
                                    let a = pixels[((y * w + x) * 4 + 3) as usize];
                                    if a > 0 {
                                        if x < minx { minx = x; }
                                        if y < miny { miny = y; }
                                        if x > maxx { maxx = x; }
                                        if y > maxy { maxy = y; }
                                        if a >= 200 { opaque += 1; }
                                    }
                                }
                            }
                        }
                        println!(
                            "  request {req:3}px -> bitmap {w}x{h} got={got} lines={lines} bbox=({minx},{miny})-({maxx},{maxy}) strong_alpha_px={opaque}"
                        );
                        if req == 66 {
                            let rgba: Vec<u8> = pixels
                                .chunks_exact(4)
                                .flat_map(|b| [b[2], b[1], b[0], b[3]])
                                .collect();
                            if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, rgba) {
                                let out = std::path::PathBuf::from(".spike-tmp").join("folder-66.png");
                                let _ = std::fs::create_dir_all(".spike-tmp");
                                let _ = img.save(&out);
                                println!("  saved {}", out.display());
                            }
                        }
                        let _ = DeleteObject(HGDIOBJ(hbmp.0));
                    }
                    Err(e) => println!("  request {req:3}px -> GetImage err {e:?}"),
                }
            }
        }
    }

    println!("[SystemParametersInfoForDpi font]");
    fn font_at(dpi: u32) {
        use windows::Win32::Graphics::Gdi::LOGFONTW;
        let mut lf = LOGFONTW::default();
        let r = unsafe {
            windows::Win32::UI::HiDpi::SystemParametersInfoForDpi(
                windows::Win32::UI::WindowsAndMessaging::SPI_GETICONTITLELOGFONT.0,
                0,
                Some(&mut lf as *mut LOGFONTW as *mut c_void),
                0,
                dpi,
            )
        };
        let face_len = lf
            .lfFaceName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(lf.lfFaceName.len());
        let face = String::from_utf16_lossy(&lf.lfFaceName[..face_len]);
        println!(
            "  dpi={dpi}: ok={} height={} weight={} italic={} charset={:?} face={face:?}",
            r.is_ok(),
            lf.lfHeight,
            lf.lfWeight,
            lf.lfItalic,
            lf.lfCharSet,
        );
    }
    font_at(96);
    font_at(144);
    font_at(192);
}


unsafe fn cmd_restorepos(name: &str, x: i32, y: i32) {
    let (fv, view, _h) = desktop_view().expect("desktop view");
    let mut path = std::path::PathBuf::from(desktop_path());
    path.push(name);
    let before_attrs = std::fs::metadata(&path).map(|m| {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes()
    }).unwrap_or(0);
    println!("restorepos: attrs before=0x{before_attrs:x} target=({x},{y})");
    let _ = fv.SetRedraw(false);
    let r = SetFileAttributesW(
        &windows::core::HSTRING::from(path.to_string_lossy().as_ref()),
        FILE_FLAGS_AND_ATTRIBUTES(0x10),
    );
    println!("  clear attrs -> {r:?}");
    let hd = windows::core::HSTRING::from(desktop_path());
    windows::Win32::UI::Shell::SHChangeNotify(
        windows::Win32::UI::Shell::SHCNE_UPDATEDIR,
        windows::Win32::UI::Shell::SHCNF_FLAGS(
            windows::Win32::UI::Shell::SHCNF_PATHW.0 | windows::Win32::UI::Shell::SHCNF_FLUSH.0,
        ),
        Some(hd.as_ptr() as *const c_void),
        None,
    );
    let mut pidl = None;
    for _ in 0..40 {
        std::thread::sleep(std::time::Duration::from_millis(50));
        if let Some((_i, p, _n)) = find_item_pidl_and_index(name) {
            pidl = Some(p);
            break;
        }
    }
    let mut msg = String::from("item did not reappear in 2s");
    if let Some(p) = pidl {
        let pt = POINT { x, y };
        let ptrs: [*const ITEMIDLIST; 1] = [p.as_ptr()];
        let rr = fv.SelectAndPositionItems(
            1,
            ptrs.as_ptr(),
            Some(&pt),
            SVSI_POSITIONITEM.0 as u32,
        );
        let sv = view.SaveViewState();
        msg = format!("SelectAndPositionItems -> {rr:?}, SaveViewState -> {sv:?}");
    }
    let _ = fv.SetRedraw(true);
    println!("  {msg}");
    std::thread::sleep(std::time::Duration::from_millis(400));
    match find_item_pidl_and_index(name) {
        Some((_i, p, _n)) => {
            let pos = fv.GetItemPosition(p.as_ptr()).map(|q| (q.x, q.y));
            println!("  final pos={pos:?}");
        }
        None => println!("  still missing after restore"),
    }
}

fn main() {
    unsafe {
        use windows::Win32::UI::HiDpi::{
            SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        };
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("read");
    unsafe {
        match cmd {
            "read" => cmd_read(args.get(1).map(|s| s.as_str())),
            "rects" => cmd_rects(args.get(1).map(|s| s.as_str())),
            "item" => {
                if let Some(n) = args.get(1) {
                    cmd_item(n)
                } else {
                    println!("usage: item <name>")
                }
            }
            "create-test" => cmd_create_test(args.get(1).map(|s| s.as_str()).unwrap_or(TEST_FOLDER)),
            "delete-test" => cmd_delete_test(args.get(1).map(|s| s.as_str()).unwrap_or(TEST_FOLDER)),
            "iconsize" => cmd_iconsize(args.get(1).and_then(|s| s.parse().ok()).unwrap_or(33)),
            "attr" => {
                if args.len() >= 3 {
                    cmd_attr(&args[1], u32::from_str_radix(args[2].trim_start_matches("0x"), 16).unwrap_or(0x10))
                } else { println!("usage: attr <name> <hexflags>") }
            }
            "sfvm" => {
                if args.len() >= 3 { cmd_sfvm(&args[1], &args[2]) } else { println!("usage: sfvm <name> <remove|add>") }
            }
            "qi" => cmd_qi_shellfolderview(),
            "watchtest" => cmd_watchtest(),
            "shortcut" => cmd_shortcut(),
            "render" => cmd_render(),
            "restorepos" => {
                if args.len() >= 4 {
                    cmd_restorepos(&args[1], args[2].parse().unwrap_or(0), args[3].parse().unwrap_or(0))
                } else { println!("usage: restorepos <name> <x> <y>") }
            }
            "notify" => {
                if args.len() >= 3 { cmd_notify(&args[1], &args[2]) } else { println!("usage: notify <updatedir|updateitem|assoc> <name>") }
            }
            "viewop" => {
                if args.len() >= 3 {
                    cmd_viewop(&args[1], &args[2])
                } else {
                    println!("usage: viewop <save|refresh> <item>")
                }
            }
            "move" => {
                if args.len() >= 4 {
                    cmd_move(
                        &args[1],
                        args[2].parse().unwrap_or(0),
                        args[3].parse().unwrap_or(0),
                    )
                } else {
                    println!("usage: move <name> <x> <y>")
                }
            }
            other => println!("unknown command: {other}"),
        }
    }
    let _ = LRESULT(0);
}
