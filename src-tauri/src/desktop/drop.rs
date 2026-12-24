//! OLE drop target for overlay windows (docs/05 §6).
//! OLE calls these methods on the desktop STA thread that registered the target.

use crate::desktop::ui::{drop_drag_over, drop_drop, drop_leave};
use crate::util::win::wide_to_string;
use windows::core::{implement, Ref, Result};
use windows::Win32::Foundation::POINTL;
use windows::Win32::System::Com::{
    IDataObject, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, TYMED_HGLOBAL,
};
use windows::Win32::System::Ole::{
    IDropTarget, IDropTarget_Impl, ReleaseStgMedium, CF_HDROP, DROPEFFECT,
};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::Shell::{DragQueryFileW, HDROP};

#[implement(IDropTarget)]
pub struct TileDropTarget;

impl IDropTarget_Impl for TileDropTarget_Impl {
    fn DragEnter(
        &self,
        _pdataobj: Ref<IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        drop_drag_over(pt.x, pt.y, pdweffect);
        Ok(())
    }

    fn DragOver(
        &self,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        drop_drag_over(pt.x, pt.y, pdweffect);
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        drop_leave();
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Ref<IDataObject>,
        _grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> Result<()> {
        drop_drop(pdataobj.as_ref(), pt.x, pt.y, pdweffect);
        Ok(())
    }
}

/// Extracts filesystem paths from a `CF_HDROP` data object. Returns empty when the
/// object only carries virtual Shell items (e.g. "This PC", Recycle Bin).
pub fn extract_hdrop_paths(data: &IDataObject) -> Vec<String> {
    // SAFETY: standard OLE data extraction; medium is released before returning.
    unsafe {
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
        };
        let mut medium: STGMEDIUM = match data.GetData(&format) {
            Ok(m) => m,
            Err(_) => return Vec::new(),
        };
        let hdrop = HDROP(medium.u.hGlobal.0);
        let count = DragQueryFileW(hdrop, 0xFFFF_FFFF, None);
        let mut paths = Vec::with_capacity(count as usize);
        for index in 0..count {
            let mut buf = vec![0u16; 32768];
            let len = DragQueryFileW(hdrop, index, Some(&mut buf));
            if len > 0 {
                paths.push(wide_to_string(&buf[..len as usize]));
            }
        }
        ReleaseStgMedium(&mut medium);
        paths
    }
}
