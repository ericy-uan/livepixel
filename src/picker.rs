use windows::{
    core::w,
    Win32::{Foundation::HWND, System::Com::*, UI::Shell::*},
};
pub unsafe fn browse(owner: HWND, folder: bool) -> Option<String> {
    let dialog: IFileOpenDialog =
        CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
    let mut opts = dialog.GetOptions().ok()?
        | FOS_FORCEFILESYSTEM
        | FOS_DONTADDTORECENT
        | FOS_NODEREFERENCELINKS;
    if folder {
        opts |= FOS_PICKFOLDERS
    }
    dialog.SetOptions(opts).ok()?;
    dialog.SetTitle(w!("Assign to LivePixel")).ok()?;
    dialog.Show(Some(owner)).ok()?;
    let path = dialog
        .GetResult()
        .ok()?
        .GetDisplayName(SIGDN_FILESYSPATH)
        .ok()?;
    let text = path.to_string().ok();
    CoTaskMemFree(Some(path.0.cast()));
    text
}
