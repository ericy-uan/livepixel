//! Gives the program its icon, its manifest and what Explorer says about it.
fn main() {
    println!("cargo:rerun-if-env-changed=WINDRES");
    println!("cargo:rerun-if-changed=res");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("res/LivePixelBar.ico")
        .set_manifest_file("res/LivePixelBar.manifest")
        .set("ProductName", "LivePixel")
        .set("FileDescription", "LivePixel")
        .set("CompanyName", "Element")
        .set("OriginalFilename", "LivePixelBar.exe")
        .set("InternalName", "LivePixelBar")
        .set("LegalCopyright", "Smooth contributors, GPL-3.0");
    if let Err(e) = r.compile() {
        // The program works without it, for those who build without the resource compiler.
        println!("cargo:warning=no icon: {e}");
    }
}
