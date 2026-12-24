//! S5 spike harness (updated for method A real-folder shortcuts):
//! verifies `.lnk` / `.url` copy semantics + launch after deleting the original.
//! Run: cargo run --example spike_s5

use easyfolder_lib::core::references::{parse_url_target, scan_lnk};
use std::fs;
use std::path::{Path, PathBuf};

fn create_lnk(path: &Path, target: &str) -> bool {
    unsafe {
        use windows::core::{Interface as _, HSTRING};
        use windows::Win32::System::Com::{CoCreateInstance, IPersistFile, CLSCTX_INPROC_SERVER};
        use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
        let link: IShellLinkW = match CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) {
            Ok(l) => l,
            Err(e) => {
                println!("  CoCreateInstance failed: {e}");
                return false;
            }
        };
        let persist: IPersistFile = match link.cast() {
            Ok(p) => p,
            Err(e) => {
                println!("  cast IPersistFile failed: {e}");
                return false;
            }
        };
        if let Err(e) = link.SetPath(&HSTRING::from(target)) {
            println!("  SetPath failed: {e}");
            return false;
        }
        persist
            .Save(&HSTRING::from(path.to_string_lossy().into_owned()), true)
            .is_ok()
    }
}

fn launch_file(path: &Path) -> bool {
    use windows::core::PCWSTR;
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let h = windows::core::HSTRING::from(path.to_string_lossy().into_owned());
    unsafe {
        let mut sei = SHELLEXECUTEINFOW::default();
        sei.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        sei.fMask = SEE_MASK_NOCLOSEPROCESS;
        sei.lpFile = PCWSTR(h.as_ptr());
        sei.nShow = SW_SHOWNORMAL.0;
        if ShellExecuteExW(&mut sei).is_ok() {
            if !sei.hProcess.is_invalid() {
                let _ = windows::Win32::Foundation::CloseHandle(sei.hProcess);
            }
            true
        } else {
            false
        }
    }
}

fn main() {
    unsafe {
        use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let base: PathBuf = std::env::temp_dir().join(format!("ef-spike-s5-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let folder = base.join("EasyFolder-Test");
    fs::create_dir_all(&folder).unwrap();

    // 1. Create a real .lnk -> copy into the EasyFolder folder -> delete original -> launch copy.
    println!("[1] .lnk copy launch after deleting original");
    let vbs = base.join("marker.vbs");
    fs::write(
        &vbs,
        "Set fso = CreateObject(\"Scripting.FileSystemObject\")\r\nDim f\r\nSet f = fso.CreateTextFile(\"marker.txt\", True)\r\nf.WriteLine \"ok\"\r\nf.Close\r\n",
    )
    .unwrap();
    let outer = base.join("Marker App.lnk");
    assert!(create_lnk(&outer, r"C:\Windows\System32\wscript.exe"));
    let copy = folder.join("Marker App.lnk");
    fs::copy(&outer, &copy).unwrap();
    fs::remove_file(&outer).unwrap();
    assert!(fs::read(&copy).unwrap().len() > 0);
    println!("  copied .lnk exists, launching copy via ShellExecuteExW...");
    let _ = launch_file(&copy);
    let marker = base.join("marker.txt");
    let mut waited = 0;
    while waited < 3000 && !marker.exists() {
        std::thread::sleep(std::time::Duration::from_millis(100));
        waited += 100;
    }
    println!("  marker created={} (waited {waited}ms)", marker.exists());

    // 2. .url parsing with/without URL=.
    println!("[2] .url parsing");
    let url = folder.join("Site.url");
    fs::write(&url, "[InternetShortcut]\r\nURL=https://example.com/path?q=1\r\n").unwrap();
    println!("  with URL=: {:?}", parse_url_target(&url));
    let bad = folder.join("NoUrl.url");
    fs::write(&bad, "[InternetShortcut]\r\n").unwrap();
    println!("  without URL=: {:?}", parse_url_target(&bad));

    // 3. scan_lnk on copy still resolves the target.
    println!("[3] scan_lnk copy");
    if let Some(scan) = scan_lnk(&copy) {
        println!("  target={:?} args={:?}", scan.meta.target_path, scan.meta.arguments);
    }

    let _ = fs::remove_dir_all(&base);
    println!("spike_s5 done");
}
