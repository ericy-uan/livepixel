use windows::{
    core::{implement, BOOL, HRESULT, HSTRING},
    Win32::{
        Foundation::*,
        System::{Com::IDataObject, Ole::*, SystemServices::*},
        UI::Shell::*,
    },
};

#[implement(IDropSource)]
struct CopySource;
impl IDropSource_Impl for CopySource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if !keys.contains(MK_LBUTTON) {
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }
    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}
pub fn drag(path: &str) -> bool {
    unsafe {
        let Ok(item): windows::core::Result<IShellItem> =
            SHCreateItemFromParsingName(&HSTRING::from(path), None)
        else {
            return false;
        };
        let Ok(data): windows::core::Result<IDataObject> =
            item.BindToHandler(None, &BHID_DataObject)
        else {
            return false;
        };
        let source: IDropSource = CopySource.into();
        let mut result = DROPEFFECT_NONE;
        DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut result).is_ok()
    }
}
pub fn receive(w: WPARAM, files: &mut Vec<String>) {
    unsafe {
        let drop = HDROP(w.0 as _);
        let count = DragQueryFileW(drop, u32::MAX, None);
        for i in 0..count {
            let mut name = vec![0u16; DragQueryFileW(drop, i, None) as usize + 1];
            let n = DragQueryFileW(drop, i, Some(&mut name));
            let path = String::from_utf16_lossy(&name[..n as usize]);
            if n > 0 {
                files.retain(|f| f != &path);
                files.insert(0, path)
            }
        }
        DragFinish(drop);
    }
}
